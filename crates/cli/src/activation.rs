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
    let candidate = candidate(args)?;
    println!(
        "checking {}: release build and the whole test suite, which takes a while",
        candidate.display()
    );
    let checked = evolution::check_candidate(&candidate)?;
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
    let candidate = candidate(args)?;
    let checked = match evolution::checked_candidate(&candidate)? {
        Some(checked) => checked,
        None => {
            println!("the candidate has not passed its checks yet; checking it now");
            evolution::check_candidate(&candidate)?
        }
    };
    if !std::io::stdin().is_terminal() {
        let places = locations(args)?;
        let id = request(&places.registry, &candidate, &checked)?;
        println!(
            "a person confirms an activation: `igris evolve confirm {id}` in a terminal within 10 minutes"
        );
        return Ok(());
    }
    confirm_and_apply(args, &checked, "terminal")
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
    pending::remove(&places.registry, id);
    confirm_and_apply(args, &checked, "terminal")
}

fn confirm_and_apply(
    args: &[String],
    checked: &evolution::Checked,
    confirmed: &str,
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
    if answer.trim() != "activate" {
        return Err("not activated".to_owned());
    }
    apply(args, &target, checked, confirmed)
}

/// Replaces the executable with the checked build, then checks that the
/// new one reports its version, that the daemon comes back with it, and
/// that doctor finds no more problems than before; otherwise everything
/// goes back as it was.
fn apply(
    args: &[String],
    target: &Path,
    checked: &evolution::Checked,
    confirmed: &str,
) -> Result<(), String> {
    let places = locations(args)?;
    let paths = Paths::for_registry(&places.registry)?;
    let bytes = std::fs::read(&checked.binary)
        .map_err(|error| format!("cannot read {}: {error}", checked.binary.display()))?;
    if evolution::file_digest(&checked.binary)? != checked.digest {
        return Err("the checked build changed; check the candidate again".to_owned());
    }
    let install_file = install::path(target);
    let mut state = install::load(&install_file)?;
    let before = doctor_problems(target, &places.registry)?;
    let daemon_was_running = matches!(lifecycle::status(&paths)?, Status::Running(_));
    if daemon_was_running {
        lifecycle::stop(&paths)?;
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
                daemon::start(target, &paths, &places)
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
        if daemon_was_running && !matches!(lifecycle::status(&paths)?, Status::Running(_)) {
            let _ = daemon::start(target, &paths, &places);
        }
        return Err(format!("not activated: {problem}"));
    }
    let from = state
        .version
        .clone()
        .unwrap_or_else(|| env!("CARGO_PKG_VERSION").to_owned());
    state.previous = Some(install::Previous {
        path: ::update::previous_path(target).display().to_string(),
        version: from.clone(),
    });
    state.version = Some(checked.version.clone());
    state.patch_set = Some(checked.patch_set.clone());
    state.channel = Channel::Evolved;
    update::remember(
        target,
        &install_file,
        &state,
        "activate",
        &from,
        &format!("{} ({})", checked.version, checked.patch_set),
        confirmed,
    );
    println!(
        "activated igris {} (candidate {}) at {}; `igris evolve rollback` goes back",
        checked.version,
        checked.patch_set,
        target.display()
    );
    Ok(())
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
}
