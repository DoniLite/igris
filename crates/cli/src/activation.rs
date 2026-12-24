//! `igris evolve check|activate|confirm` (spec 0015 E2): a checked
//! candidate becomes the active executable once a person confirms it, and
//! goes back by itself when the daemon or doctor do worse with it.

use ::daemon::lifecycle::{self, Status};
use ::daemon::runtime::Paths;
use ::update::install::{self, Channel, pending};
use std::io::{BufRead, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::process::Command;

use super::{daemon, locations, option_value, update};

/// `igris evolve check --candidate PATH`: the release build, the whole
/// test suite, and the version, recorded for activation.
pub(super) fn check(args: &[String]) -> Result<(), String> {
    check_at(&candidate(args)?)
}

/// Checks `candidate` and says how to activate it.
pub(super) fn check_at(candidate: &Path) -> Result<(), String> {
    println!(
        "checking {}: release build and the whole test suite, which takes a while",
        candidate.display()
    );
    let checked = evolution::check_candidate(candidate)?;
    println!(
        "checked: igris {} at {} ({}, candidate {})",
        checked.version,
        checked.binary.display(),
        checked.digest,
        checked.patch_set
    );
    println!(
        "activate it with `igris evolve activate --candidate {}`",
        candidate.display()
    );
    Ok(())
}

/// `igris evolve activate --candidate PATH`: in a terminal, asks the person
/// and activates; elsewhere, such as an agent's shell, records a request a
/// person confirms with `igris evolve confirm ID`.
pub(super) fn activate(args: &[String]) -> Result<(), String> {
    activate_candidate(args, &candidate(args)?)
}

/// Activates `candidate`, checking it first when it has not passed its
/// checks yet.
pub(super) fn activate_candidate(args: &[String], candidate: &Path) -> Result<(), String> {
    let checked = match evolution::checked_candidate(candidate)? {
        Some(checked) => checked,
        None => {
            println!("the candidate has not passed its checks yet; checking it now");
            evolution::check_candidate(candidate)?
        }
    };
    if !std::io::stdin().is_terminal() {
        let places = locations(args)?;
        let id = request(&places.registry, candidate, &checked)?;
        println!(
            "a person confirms an activation: `igris evolve confirm {id}` in a terminal within 10 minutes"
        );
        return Ok(());
    }
    confirm_and_apply(args, &checked, "terminal", None)
}

/// Records an activation request for a person to confirm.
fn request(
    registry: &Path,
    candidate: &Path,
    checked: &evolution::Checked,
) -> Result<String, String> {
    pending::create(
        registry,
        &candidate.display().to_string(),
        &checked.digest,
        &checked.version,
    )
}

/// `igris evolve confirm ID [--refuse]`: a person applies or refuses a
/// pending activation, in a terminal only.
pub(super) fn confirm(args: &[String]) -> Result<(), String> {
    let id = args
        .iter()
        .find(|arg| {
            !arg.starts_with("--") && Some(arg.as_str()) != option_value(args, "--path").as_deref()
        })
        .ok_or("usage: igris evolve confirm ID [--refuse]")?;
    let places = locations(args)?;
    if !std::io::stdin().is_terminal() {
        return Err(format!(
            "a person confirms an activation in a terminal: run `igris evolve confirm {id}` there"
        ));
    }
    let request = pending::load(&places.registry, id)?;
    if args.iter().any(|arg| arg == "--refuse") {
        pending::remove(&places.registry, id);
        println!("refused activation `{id}`");
        return Ok(());
    }
    let candidate = PathBuf::from(&request.candidate);
    let checked = evolution::checked_candidate(&candidate)?
        .filter(|checked| checked.digest == request.digest)
        .ok_or_else(|| {
            format!(
                "the candidate at {} changed since it was asked for; ask again",
                candidate.display()
            )
        })?;
    confirm_and_apply(args, &checked, "terminal", Some((&places.registry, id)))
}

/// Asks the person, then applies; a pending request is used up once the
/// person has answered, whatever the answer.
fn confirm_and_apply(
    args: &[String],
    checked: &evolution::Checked,
    confirmed: &str,
    request: Option<(&Path, &str)>,
) -> Result<(), String> {
    let target = update::target(args)?;
    println!(
        "activate igris {} (candidate {})",
        checked.version, checked.patch_set
    );
    println!(
        "  build:   {} ({})",
        checked.binary.display(),
        checked.digest
    );
    println!(
        "  replaces {}, kept for `igris evolve rollback`",
        target.display()
    );
    println!(
        "  this install then follows the evolved channel: `igris update` no longer downloads over it"
    );
    print!("type `activate` to confirm: ");
    std::io::stdout()
        .flush()
        .map_err(|error| error.to_string())?;
    let mut answer = String::new();
    std::io::stdin()
        .lock()
        .read_line(&mut answer)
        .map_err(|error| error.to_string())?;
    if let Some((registry, id)) = request {
        pending::remove(registry, id);
    }
    if answer.trim() != "activate" {
        return Err("not activated".to_owned());
    }
    for line in apply(args, &target, checked, confirmed)? {
        println!("{line}");
    }
    Ok(())
}

/// Replaces the executable with the checked build, then checks that the
/// new one reports its version, that the daemon comes back with it, and
/// that doctor finds no more problems than before; otherwise everything
/// goes back as it was.
/// Prints nothing: answers what it did, for a terminal or an MCP client.
pub(super) fn apply(
    args: &[String],
    target: &Path,
    checked: &evolution::Checked,
    confirmed: &str,
) -> Result<Vec<String>, String> {
    let mut said = Vec::new();
    let places = locations(args)?;
    let paths = Paths::for_registry(&places.registry)?;
    let bytes = std::fs::read(&checked.binary)
        .map_err(|error| format!("cannot read {}: {error}", checked.binary.display()))?;
    // The bytes staged are the bytes hashed: a file swapped between a
    // read and a separate hash is never activated.
    if evolution::bytes_digest(&bytes) != checked.digest {
        return Err("the checked build changed; check the candidate again".to_owned());
    }
    let install_file = install::path(target);
    let state = install::load(&install_file)?;
    let next = state.replaced(
        &::update::previous_path(target).display().to_string(),
        &checked.version,
        Channel::Evolved,
        Some(&checked.patch_set),
    );
    let before = doctor_problems(target, &places.registry)?;
    // Recorded first, before the daemon stops: a run cut short leaves an
    // install marked evolved, which `igris update` leaves alone, never an
    // evolved executable it would download over.
    install::save(&install_file, &next)?;
    let daemon_was_running = matches!(lifecycle::status(&paths)?, Status::Running(_));
    if daemon_was_running && let Err(error) = lifecycle::stop(&paths) {
        let _ = install::save(&install_file, &state);
        return Err(error);
    }
    let activated = ::update::activate(target, &bytes, || {
        let output = Command::new(target)
            .arg("--version")
            .output()
            .map_err(|error| format!("the new executable does not start: {error}"))?;
        let reported = String::from_utf8_lossy(&output.stdout).trim().to_owned();
        if reported != format!("igris {}", checked.version) {
            return Err(format!("the new executable reports `{reported}`"));
        }
        let started = || -> Result<(), String> {
            if daemon_was_running {
                daemon::launch(target, &paths, &places)
                    .map_err(|error| format!("the daemon did not start with it: {error}"))?;
            }
            match doctor_problems(target, &places.registry) {
                Ok(after) if after <= before => Ok(()),
                Ok(after) => Err(format!(
                    "doctor finds {after} problem(s) with it, {before} before"
                )),
                Err(problem) => Err(format!("doctor does not run with it: {problem}")),
            }
        };
        // A daemon started from the new executable stops before it goes,
        // so the file can be put back.
        started().inspect_err(|_| {
            if daemon_was_running {
                let _ = lifecycle::stop(&paths);
            }
        })
    });
    if let Err(problem) = activated {
        if let Err(error) = install::save(&install_file, &state) {
            said.push(format!(
                "warning: the install state still says evolved ({error}); `igris evolve channel stable` puts it right"
            ));
        }
        if daemon_was_running && !matches!(lifecycle::status(&paths)?, Status::Running(_)) {
            let _ = daemon::launch(target, &paths, &places);
        }
        return Err(format!("not activated: {problem}"));
    }
    let from = state
        .version
        .clone()
        .unwrap_or_else(|| env!("CARGO_PKG_VERSION").to_owned());
    said.extend(update::record(
        target,
        &install_file,
        &next,
        "activate",
        &from,
        &format!("{} ({})", checked.version, checked.patch_set),
        confirmed,
    ));
    said.push(format!(
        "activated igris {} (candidate {}) at {}; `igris evolve rollback` goes back",
        checked.version,
        checked.patch_set,
        target.display()
    ));
    Ok(said)
}

/// How many problems `doctor` of the executable at `exe` reports.
fn doctor_problems(exe: &Path, registry: &Path) -> Result<u64, String> {
    let output = Command::new(exe)
        .args(["doctor", "--json", "--path"])
        .arg(registry)
        .output()
        .map_err(|error| format!("cannot run {}: {error}", exe.display()))?;
    let report: serde_json::Value = serde_json::from_slice(&output.stdout).map_err(|_| {
        format!(
            "doctor gave no report: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        )
    })?;
    report["problems"]
        .as_u64()
        .ok_or_else(|| "doctor's report counts no problems".to_owned())
}

fn candidate(args: &[String]) -> Result<PathBuf, String> {
    let path = option_value(args, "--candidate").ok_or("this needs --candidate PATH")?;
    std::path::absolute(&path).map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_activation_asked_for_outside_a_terminal_waits_for_a_person() {
        let dir = std::env::temp_dir().join(format!("igris-activation-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("dir");
        let registry = dir.join("registry.toml");
        let checked = evolution::Checked {
            binary: dir.join("igris-candidate"),
            version: "0.1.0".to_owned(),
            digest: "sha256:ab".to_owned(),
            patch_set: "abc".to_owned(),
        };
        let id = request(&registry, &dir.join("candidate"), &checked).expect("request");
        let waiting = pending::load(&registry, &id).expect("waiting");
        assert_eq!(waiting.digest, "sha256:ab");
        // Confirming needs a terminal: tests have none.
        let args = vec![
            id.clone(),
            "--path".to_owned(),
            registry.display().to_string(),
        ];
        let refused = confirm(&args).expect_err("no terminal");
        assert!(refused.contains("in a terminal"), "{refused}");
        assert!(pending::load(&registry, &id).is_ok(), "still waiting");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The activation itself with real executables and a running daemon:
    /// `IGRIS_E2E_CURRENT` (the installed build) and `IGRIS_E2E_CANDIDATE`
    /// (a checked build). Run by hand: `cargo test -p igris-cli
    /// activation_with_real_builds -- --ignored`.
    #[test]
    #[ignore]
    fn activation_with_real_builds_goes_back_by_itself_when_its_checks_fail() {
        let current = PathBuf::from(std::env::var("IGRIS_E2E_CURRENT").expect("IGRIS_E2E_CURRENT"));
        let built =
            PathBuf::from(std::env::var("IGRIS_E2E_CANDIDATE").expect("IGRIS_E2E_CANDIDATE"));
        let dir = std::env::temp_dir().join(format!("igris-activation-e2e-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("bin")).expect("dir");
        let target = dir
            .join("bin")
            .join(if cfg!(windows) { "igris.exe" } else { "igris" });
        std::fs::copy(&current, &target).expect("install");
        let registry = dir.join("registry.toml");
        std::fs::write(
            &registry,
            format!(
                "{}\n[daemon]\nport = 47972\n",
                igris::application::registry::init_template()
            ),
        )
        .expect("registry");
        let args = vec![
            "--path".to_owned(),
            registry.display().to_string(),
            "--exe".to_owned(),
            target.display().to_string(),
        ];
        let places = locations(&args).expect("places");
        let paths = Paths::for_registry(&registry).expect("paths");
        daemon::start(&target, &paths, &places).expect("daemon");
        let installed = std::fs::read(&target).expect("installed");

        // A build that does not report the version is refused and undone.
        let broken = dir.join("broken.exe");
        std::fs::write(&broken, b"not igris").expect("broken");
        let refused = apply(
            &args,
            &target,
            &evolution::Checked {
                digest: evolution::file_digest(&broken).expect("digest"),
                binary: broken,
                version: "0.1.0".to_owned(),
                patch_set: "broken".to_owned(),
            },
            "test",
        )
        .expect_err("broken build");
        assert!(refused.contains("rolled back"), "{refused}");
        assert_eq!(std::fs::read(&target).expect("back"), installed);
        assert!(
            matches!(
                lifecycle::status(&paths).expect("status"),
                Status::Running(_)
            ),
            "the daemon runs again"
        );
        assert!(!install::path(&target).exists(), "nothing recorded");

        // The checked build becomes active, the daemon comes back with it.
        let checked = evolution::Checked {
            digest: evolution::file_digest(&built).expect("digest"),
            binary: built.clone(),
            version: env!("CARGO_PKG_VERSION").to_owned(),
            patch_set: "e2e".to_owned(),
        };
        apply(&args, &target, &checked, "test").expect("activated");
        assert_eq!(
            std::fs::read(&target).expect("active"),
            std::fs::read(&built).expect("built")
        );
        assert_eq!(
            std::fs::read(::update::previous_path(&target)).expect("kept"),
            installed
        );
        let state = install::load(&install::path(&target)).expect("state");
        assert_eq!(state.channel, Channel::Evolved);
        assert_eq!(state.patch_set.as_deref(), Some("e2e"));
        assert!(matches!(
            lifecycle::status(&paths).expect("status"),
            Status::Running(_)
        ));
        let log = std::fs::read_to_string(target.with_file_name("igris.install.log")).expect("log");
        assert!(log.contains("\"activate\""), "{log}");
        lifecycle::stop(&paths).expect("stop");
        let _ = std::fs::remove_dir_all(dir);
    }
}
