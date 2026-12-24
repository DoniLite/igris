//! `igris update`: replaces the running executable with the latest stable
//! release, after checking its checksum and, when `gh` is available, its
//! build provenance.

use ::update::{self, DEFAULT_SOURCE};
use std::env;
use std::path::Path;

use super::{daemon, option_value, setup};
use ::daemon::lifecycle::{self, Status};
use ::daemon::runtime::Paths;

const REPOSITORY: &str = "DoniLite/igris";

pub(super) fn run(args: &[String]) -> Result<(), String> {
    let check_only = args.iter().any(|arg| arg == "--check");
    let source = option_value(args, "--source")
        .or_else(|| env::var("IGRIS_RELEASE_SOURCE").ok())
        .unwrap_or_else(|| DEFAULT_SOURCE.to_owned());
    let current = env!("CARGO_PKG_VERSION");
    let target =
        env::current_exe().map_err(|error| format!("cannot find the igris executable: {error}"))?;
    update::remove_previous(&target);
    // An evolved install is never downloaded over (spec 0015 E1).
    let places = super::locations(args)?;
    let install_file = update::install::path(&places.registry);
    let mut install = update::install::load(&install_file)?;
    install.may_download()?;

    let release = update::fetch_release(&source)?;
    if !update::is_newer(&release.version, current) {
        println!(
            "igris {current} is up to date (latest release: {})",
            release.version
        );
        return Ok(());
    }
    if check_only {
        println!(
            "igris {} is available (installed: {current}); run `igris update`",
            release.version
        );
        return Ok(());
    }
    let asset = update::asset_name().ok_or("releases do not cover this platform")?;
    let bytes = update::download_verified(&source, &release, asset)?;
    println!("checksum of {asset} verified");
    if source == DEFAULT_SOURCE {
        check_provenance(asset, &bytes)?;
    } else {
        println!("note: provenance not checked for a custom release source");
    }
    // A running daemon would go on serving the old version: stop it for
    // the replacement and start the new executable after.
    let registry_path = &places.registry;
    let paths = Paths::for_registry(registry_path)?;
    let daemon_was_running = matches!(lifecycle::status(&paths)?, Status::Running(_));
    if daemon_was_running {
        lifecycle::stop(&paths)?;
        println!("daemon stopped for the update");
    }
    let replaced = update::replace_executable(&target, &bytes);
    if daemon_was_running && let Err(error) = daemon::start(&target, &paths, &places) {
        println!("warning: the daemon did not start again: {error}");
    }
    let previous = replaced?;
    install.version = Some(release.version.clone());
    install.previous = Some(update::install::Previous {
        path: previous.display().to_string(),
        version: current.to_owned(),
    });
    update::install::save(&install_file, &install)?;
    println!(
        "updated igris {current} -> {} at {}; `igris evolve rollback` goes back to {current}",
        release.version,
        target.display()
    );
    Ok(())
}

/// `igris evolve rollback`: back to the executable the last update or
/// activation replaced, restarting the daemon; a second rollback undoes it.
pub(super) fn rollback(args: &[String]) -> Result<(), String> {
    let target =
        env::current_exe().map_err(|error| format!("cannot find the igris executable: {error}"))?;
    let places = super::locations(args)?;
    let install_file = update::install::path(&places.registry);
    let mut install = update::install::load(&install_file)?;
    let current = install
        .version
        .clone()
        .unwrap_or_else(|| env!("CARGO_PKG_VERSION").to_owned());
    let paths = Paths::for_registry(&places.registry)?;
    let daemon_was_running = matches!(lifecycle::status(&paths)?, Status::Running(_));
    if daemon_was_running {
        lifecycle::stop(&paths)?;
    }
    let swapped = update::rollback(&target);
    if daemon_was_running && let Err(error) = daemon::start(&target, &paths, &places) {
        println!("warning: the daemon did not start again: {error}");
    }
    swapped?;
    let back = install
        .previous
        .as_ref()
        .map(|previous| previous.version.clone());
    install.previous = Some(update::install::Previous {
        path: update::previous_path(&target).display().to_string(),
        version: current.clone(),
    });
    install.version = back.clone();
    update::install::save(&install_file, &install)?;
    println!(
        "rolled back igris {current} -> {} at {}; run `igris evolve rollback` again to undo",
        back.as_deref().unwrap_or("the previous executable"),
        target.display()
    );
    Ok(())
}

/// `igris evolve channel stable|evolved`: which releases this install
/// follows, changed only when asked.
pub(super) fn channel(args: &[String]) -> Result<(), String> {
    use update::install::Channel;
    let places = super::locations(args)?;
    let install_file = update::install::path(&places.registry);
    let mut install = update::install::load(&install_file)?;
    let wanted = match args
        .iter()
        .find(|arg| !arg.starts_with("--"))
        .map(String::as_str)
    {
        Some("stable") => Channel::Stable,
        Some("evolved") => Channel::Evolved,
        _ => return Err("usage: igris evolve channel stable|evolved".to_owned()),
    };
    if install.channel == wanted {
        println!("this install already follows the {} channel", wanted.name());
        return Ok(());
    }
    install.channel = wanted;
    update::install::save(&install_file, &install)?;
    match wanted {
        Channel::Stable => println!(
            "this install now follows stable releases: the next `igris update` downloads one, and your evolutions stop applying here"
        ),
        Channel::Evolved => println!(
            "this install now follows the evolved channel: `igris update` no longer downloads over it"
        ),
    }
    Ok(())
}

/// `igris evolve status [--json]`: channel, versions, and patch set.
pub(super) fn status(args: &[String]) -> Result<(), String> {
    let places = super::locations(args)?;
    let install = update::install::load(&update::install::path(&places.registry))?;
    if args.iter().any(|arg| arg == "--json") {
        let value = serde_json::json!({
            "channel": install.channel.name(),
            "running": env!("CARGO_PKG_VERSION"),
            "version": install.version,
            "patch_set": install.patch_set,
            "previous": install.previous,
        });
        println!("{value:#}");
        return Ok(());
    }
    println!("{}", status_text(&install));
    Ok(())
}

/// The install's state in a few lines, for `status` and `--version --verbose`.
pub(super) fn status_text(install: &update::install::Install) -> String {
    let mut lines = vec![
        format!("channel: {}", install.channel.name()),
        format!("running: igris {}", env!("CARGO_PKG_VERSION")),
    ];
    if let Some(version) = install
        .version
        .as_deref()
        .filter(|version| *version != env!("CARGO_PKG_VERSION"))
    {
        lines.push(format!("installed: igris {version}"));
    }
    if let Some(set) = &install.patch_set {
        lines.push(format!("patch set: {set}"));
    }
    lines.push(match &install.previous {
        Some(previous) => format!(
            "previous: igris {} at {} (`igris evolve rollback`)",
            previous.version, previous.path
        ),
        None => "previous: none kept".to_owned(),
    });
    lines.join("\n")
}

/// Verifies the GitHub build attestation with `gh` when it is installed.
fn check_provenance(asset: &str, bytes: &[u8]) -> Result<(), String> {
    let run = setup::cli_runner();
    let file = env::temp_dir().join(format!("igris-update-{}-{asset}", std::process::id()));
    std::fs::write(&file, bytes)
        .map_err(|error| format!("cannot write {}: {error}", file.display()))?;
    let args = verify_args(&file);
    let result = run("gh", &args);
    let _ = std::fs::remove_file(&file);
    match result {
        Ok(true) => {
            println!("build provenance verified with gh");
            Ok(())
        }
        Ok(false) => Err(format!(
            "gh could not verify the build provenance of {asset}; refusing it"
        )),
        Err(_) => {
            println!(
                "note: build provenance not checked (install the GitHub CLI `gh` to check it)"
            );
            Ok(())
        }
    }
}

fn verify_args(file: &Path) -> Vec<String> {
    vec![
        "attestation".to_owned(),
        "verify".to_owned(),
        file.display().to_string(),
        "--repo".to_owned(),
        REPOSITORY.to_owned(),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn registry(name: &str) -> (std::path::PathBuf, Vec<String>) {
        let dir = env::temp_dir().join(format!("igris-cli-update-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("dir");
        let registry = dir.join("registry.toml");
        std::fs::write(&registry, igris::application::registry::init_template()).expect("registry");
        let args = vec!["--path".to_owned(), registry.display().to_string()];
        (dir, args)
    }

    #[test]
    fn an_evolved_install_refuses_a_download_before_asking_for_a_release() {
        let (dir, args) = registry("evolved");
        let with = |extra: &[&str]| -> Vec<String> {
            extra
                .iter()
                .map(|arg| (*arg).to_owned())
                .chain(args.clone())
                .collect()
        };
        channel(&with(&["evolved"])).expect("switch");
        let install = update::install::load(&dir.join("install.toml")).expect("load");
        assert_eq!(install.channel, update::install::Channel::Evolved);
        // The source does not answer: the refusal comes first.
        let refused = run(&with(&["--source", "http://127.0.0.1:1"])).expect_err("evolved");
        assert!(refused.contains("evolved"), "{refused}");
        let refused =
            run(&with(&["--check", "--source", "http://127.0.0.1:1"])).expect_err("evolved");
        assert!(refused.contains("evolved"), "{refused}");
        channel(&with(&["stable"])).expect("back");
        let unreachable = run(&with(&["--source", "http://127.0.0.1:1"])).expect_err("offline");
        assert!(!unreachable.contains("evolved"), "{unreachable}");
        assert!(channel(&with(&["nightly"])).is_err());
        assert!(status_text(&install).contains("channel: evolved"));
        let _ = std::fs::remove_dir_all(dir);
    }
}
