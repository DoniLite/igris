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

fn checked_path(state_dir: &Path) -> std::path::PathBuf {
    state_dir.join("update-check.json")
}

/// What the daemon's daily release check found (spec 0025 R4): the latest
/// version, and when (Unix seconds).
fn checked(state_dir: &Path) -> Option<(String, u64)> {
    let text = std::fs::read_to_string(checked_path(state_dir)).ok()?;
    let value: serde_json::Value = serde_json::from_str(&text).ok()?;
    Some((value["latest"].as_str()?.to_owned(), value["at"].as_u64()?))
}

/// The latest release the last check found, if one ran.
pub(super) fn checked_latest(state_dir: &Path) -> Option<String> {
    checked(state_dir)
        .map(|(latest, _)| latest)
        .filter(|latest| !latest.is_empty())
}

pub(super) fn keep_checked(state_dir: &Path, latest: &str, at: u64) -> Result<(), String> {
    std::fs::create_dir_all(state_dir)
        .map_err(|error| format!("cannot create {}: {error}", state_dir.display()))?;
    std::fs::write(
        checked_path(state_dir),
        serde_json::json!({"latest": latest, "at": at}).to_string(),
    )
    .map_err(|error| format!("cannot write the update check: {error}"))
}

/// Asks the release source for the latest version at most once a day;
/// the background doctor reports a newer one. A failed check waits for
/// the next day, like a successful one.
pub(super) fn check_daily(state_dir: &Path) {
    let now = igris::adapters::clock::unix_now();
    let last = checked(state_dir);
    if last
        .as_ref()
        .is_some_and(|(_, at)| now.saturating_sub(*at) < 24 * 60 * 60)
    {
        return;
    }
    let source = env::var("IGRIS_RELEASE_SOURCE").unwrap_or_else(|_| DEFAULT_SOURCE.to_owned());
    let latest = update::fetch_release(&source)
        .map(|release| release.version)
        .unwrap_or_else(|_| last.map(|(latest, _)| latest).unwrap_or_default());
    let _ = keep_checked(state_dir, &latest, now);
}

pub(super) fn run(args: &[String]) -> Result<(), String> {
    let check_only = args.iter().any(|arg| arg == "--check");
    let source = option_value(args, "--source")
        .or_else(|| env::var("IGRIS_RELEASE_SOURCE").ok())
        .unwrap_or_else(|| DEFAULT_SOURCE.to_owned());
    let current = env!("CARGO_PKG_VERSION");
    let target = target(args)?;
    update::tidy(&target);
    // An evolved install is never downloaded over (spec 0015 E1); its
    // state lives with the executable, whatever registry is named.
    let places = super::locations(args)?;
    let install_file = update::install::path(&target);
    let install = update::install::load(&install_file)?;

    let release = update::fetch_release(&source)?;
    if !update::is_newer(&release.version, current) {
        println!(
            "igris {current} is up to date (latest release: {})",
            release.version
        );
        return Ok(());
    }
    let evolved = install.channel == update::install::Channel::Evolved;
    if check_only {
        println!(
            "igris {} is available (installed: {current}); run `igris update`{}",
            release.version,
            if evolved {
                ", which rebuilds it with your evolutions"
            } else {
                ""
            }
        );
        return Ok(());
    }
    if evolved {
        // An evolved install is never downloaded over (spec 0015 E1): the
        // release's verified source is rebuilt with its evolutions (E4).
        let commit = update::release_commit(&source, &release)?;
        if source == DEFAULT_SOURCE {
            check_provenance("COMMIT", format!("{commit}\n").as_bytes())?;
        } else {
            println!("note: provenance not checked for a custom release source");
        }
        return super::evolution::rebuild_release(args, &release.version, &commit);
    }
    install.may_download()?;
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
    let install = install.replaced(
        &previous.display().to_string(),
        &release.version,
        install.channel,
        None,
    );
    // The executable is replaced: failing to record it does not undo that.
    remember(
        &target,
        &install_file,
        &install,
        "update",
        current,
        &release.version,
        "person",
    );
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
    let target = target(args)?;
    update::tidy(&target);
    let places = super::locations(args)?;
    let install_file = update::install::path(&target);
    let install = update::install::load(&install_file)?;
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
    let install = install.rolled_back(&update::previous_path(&target).display().to_string());
    remember(
        &target,
        &install_file,
        &install,
        "rollback",
        &current,
        back.as_deref().unwrap_or("previous"),
        "person",
    );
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
    let install_file = update::install::path(&target(args)?);
    let mut install = update::install::load(&install_file)?;
    let wanted = match first_word(args) {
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
    let install = update::install::load(&update::install::path(&target(args)?))?;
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

/// The first argument that is neither an option nor an option's value.
fn first_word(args: &[String]) -> Option<&str> {
    let mut skip = false;
    for arg in args {
        if skip {
            skip = false;
        } else if arg.starts_with("--") {
            skip = true;
        } else {
            return Some(arg);
        }
    }
    None
}

/// The executable to update or roll back: `--exe PATH`, else this one.
pub(super) fn target(args: &[String]) -> Result<std::path::PathBuf, String> {
    match option_value(args, "--exe") {
        Some(path) => std::path::absolute(&path).map_err(|error| error.to_string()),
        None => {
            env::current_exe().map_err(|error| format!("cannot find the igris executable: {error}"))
        }
    }
}

/// Records a change of executable in the install state and its log; the
/// change happened, so a failure here is a warning, not an error.
pub(super) fn remember(
    target: &std::path::Path,
    file: &std::path::Path,
    install: &update::install::Install,
    action: &str,
    from: &str,
    to: &str,
    confirmed: &str,
) {
    if let Some(warning) = record(target, file, install, action, from, to, confirmed) {
        println!("{warning}");
    }
}

/// Saves the install state and logs the change; answers a warning when
/// that failed, printing nothing.
pub(super) fn record(
    target: &std::path::Path,
    file: &std::path::Path,
    install: &update::install::Install,
    action: &str,
    from: &str,
    to: &str,
    confirmed: &str,
) -> Option<String> {
    let saved = update::install::save(file, install).and_then(|()| {
        update::install::record(
            target,
            action,
            from,
            to,
            install.patch_set.as_deref(),
            confirmed,
        )
    });
    saved.err().map(|problem| {
        format!(
            "warning: the {action} took effect, but recording it failed ({problem}); `igris evolve status` may show the old state"
        )
    })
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

/// Verifies the GitHub build attestation with `gh` when it is installed
/// and signed in: `gh attestation verify` needs a login.
fn check_provenance(asset: &str, bytes: &[u8]) -> Result<(), String> {
    provenance_with(&setup::cli_runner(), asset, bytes)
}

fn provenance_with<F>(run: &F, asset: &str, bytes: &[u8]) -> Result<(), String>
where
    F: Fn(&str, &[String]) -> Result<bool, String>,
{
    match run("gh", &["auth".to_owned(), "status".to_owned()]) {
        Ok(true) => {}
        Ok(false) => {
            println!(
                "note: build provenance not checked (`gh` is not signed in; run `gh auth login` to check it)"
            );
            return Ok(());
        }
        Err(_) => {
            println!(
                "note: build provenance not checked (install the GitHub CLI `gh` to check it)"
            );
            return Ok(());
        }
    }
    let file = env::temp_dir().join(format!("igris-update-{}-{asset}", std::process::id()));
    std::fs::write(&file, bytes)
        .map_err(|error| format!("cannot write {}: {error}", file.display()))?;
    let result = run("gh", &verify_args(&file));
    let _ = std::fs::remove_file(&file);
    match result {
        Ok(true) => {
            println!("build provenance verified with gh");
            Ok(())
        }
        _ => Err(format!(
            "gh could not verify the build provenance of {asset}; refusing it"
        )),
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

    #[test]
    fn provenance_is_noted_not_refused_when_gh_is_not_signed_in() {
        let calls = std::cell::RefCell::new(Vec::new());
        let run = |program: &str, args: &[String]| {
            calls
                .borrow_mut()
                .push(format!("{program} {}", args.join(" ")));
            Ok(false)
        };
        assert_eq!(provenance_with(&run, "igris-x", b"bytes"), Ok(()));
        let calls = calls.into_inner();
        assert_eq!(
            calls,
            vec!["gh auth status".to_owned()],
            "never verified without a login"
        );
    }

    #[test]
    fn provenance_refuses_an_asset_gh_cannot_verify_when_signed_in() {
        let run = |_: &str, args: &[String]| Ok(args.first().map(String::as_str) == Some("auth"));
        assert!(provenance_with(&run, "igris-x", b"bytes").is_err());
    }

    #[test]
    fn provenance_accepts_an_asset_gh_verifies() {
        let run = |_: &str, _: &[String]| Ok(true);
        assert_eq!(provenance_with(&run, "igris-x", b"bytes"), Ok(()));
    }

    fn registry(name: &str) -> (std::path::PathBuf, Vec<String>) {
        let dir = env::temp_dir().join(format!("igris-cli-update-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("dir");
        let registry = dir.join("registry.toml");
        std::fs::write(&registry, igris::application::registry::init_template()).expect("registry");
        let exe = dir.join(if cfg!(windows) { "igris.exe" } else { "igris" });
        std::fs::write(&exe, b"igris").expect("exe");
        let args = vec![
            "--path".to_owned(),
            registry.display().to_string(),
            "--exe".to_owned(),
            exe.display().to_string(),
        ];
        (dir, args)
    }

    /// Serves a release of `version` without a `COMMIT` until the test
    /// ends; answers its URL and how many requests named the binary.
    fn release_without_commit(
        version: &str,
    ) -> (String, std::sync::Arc<std::sync::atomic::AtomicUsize>) {
        use std::io::{BufRead, BufReader, Write};
        let version_file = format!("{version}\n");
        let digest = evolution::bytes_digest(version_file.as_bytes());
        let hex = digest.trim_start_matches("sha256:");
        let sums = format!("{hex}  VERSION\n");
        let downloads = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let seen = downloads.clone();
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
        let address = listener.local_addr().expect("address");
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let mut reader = BufReader::new(stream.try_clone().expect("clone"));
                let mut request = String::new();
                reader.read_line(&mut request).expect("request");
                loop {
                    let mut header = String::new();
                    if reader.read_line(&mut header).unwrap_or(0) <= 2 {
                        break;
                    }
                }
                let body = if request.contains("/SHA256SUMS ") {
                    Some(sums.clone())
                } else if request.contains("/VERSION ") {
                    Some(version_file.clone())
                } else {
                    if request.contains("/igris-") {
                        seen.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    }
                    None
                };
                let mut stream = stream;
                let _ = match body {
                    Some(body) => write!(
                        stream,
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    ),
                    None => write!(
                        stream,
                        "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                    ),
                };
            }
        });
        (format!("http://{address}"), downloads)
    }

    #[test]
    fn an_evolved_install_is_rebuilt_from_a_release_and_never_downloaded_over() {
        let (dir, args) = registry("evolved");
        let with = |extra: &[&str]| -> Vec<String> {
            extra
                .iter()
                .map(|arg| (*arg).to_owned())
                .chain(args.clone())
                .collect()
        };
        channel(&with(&["evolved"])).expect("switch");
        let install = update::install::load(&dir.join("igris.install.toml")).expect("load");
        assert_eq!(install.channel, update::install::Channel::Evolved);
        let (source, downloads) = release_without_commit("99.0.0");
        // `--check` says the release is rebuilt with the evolutions.
        run(&with(&["--check", "--source", &source])).expect("check");
        // A release recording no source commit is not rebuilt, and nothing
        // is downloaded over the evolved executable.
        let refused = run(&with(&["--source", &source])).expect_err("no commit");
        assert!(refused.contains("COMMIT"), "{refused}");
        // Another registry does not make this executable stable.
        let other = dir.join("other").join("registry.toml");
        std::fs::create_dir_all(other.parent().expect("dir")).expect("dir");
        std::fs::write(&other, igris::application::registry::init_template()).expect("other");
        let mut elsewhere = with(&["--source", &source]);
        elsewhere[3] = other.display().to_string();
        assert_eq!(elsewhere[2], "--path");
        let refused = run(&elsewhere).expect_err("still evolved");
        assert!(refused.contains("COMMIT"), "{refused}");
        assert_eq!(
            downloads.load(std::sync::atomic::Ordering::SeqCst),
            0,
            "an evolved executable is never downloaded over"
        );
        channel(&with(&["stable"])).expect("back");
        let unreachable = run(&with(&["--source", "http://127.0.0.1:1"])).expect_err("offline");
        assert!(!unreachable.contains("evolved"), "{unreachable}");
        assert!(channel(&with(&["nightly"])).is_err());
        assert!(status_text(&install).contains("channel: evolved"));
        let _ = std::fs::remove_dir_all(dir);
    }
}
