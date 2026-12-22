//! `igris setup`: adds the Igris MCP server and hooks to each harness's
//! user configuration. Preview by default; `--apply` writes; `--remove`
//! takes out what Igris added.

use igris_integration_shared::setup::{self, RegistrationAction, Setup};
use std::env;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::process::Command;

use super::{autostart, option_value, policy::locations};

pub(super) const HARNESSES: [&str; 4] = ["claude-code", "codex", "opencode", "hermes"];
/// Everything `igris setup` sets up: the harnesses, then the daemon's
/// start at logon.
pub(super) const TARGETS: [&str; 5] = [
    "claude-code",
    "codex",
    "opencode",
    "hermes",
    autostart::TARGET,
];

pub(super) fn run(args: &[String]) -> Result<(), String> {
    let apply = args.iter().any(|arg| arg == "--apply");
    let remove = args.iter().any(|arg| arg == "--remove");
    let (registry_path, _, state_dir) = locations(args)?;
    let exe = match option_value(args, "--exe") {
        Some(path) => PathBuf::from(path),
        None => env::current_exe()
            .map_err(|error| format!("cannot find the igris executable: {error}"))?,
    };
    let exe = exe.display().to_string().replace('\\', "/");
    let home_option = option_value(args, "--home").map(PathBuf::from);
    let chosen = chosen_harnesses(args)?;
    let explicit = !chosen.is_empty();
    let harnesses = if explicit {
        chosen
    } else {
        TARGETS.map(str::to_owned).to_vec()
    };

    let mut failed = false;
    for harness in &harnesses {
        if harness == autostart::TARGET {
            let setup = daemon_setup(&exe, &registry_path, home_option.as_deref())?;
            println!("== {} (start at logon)", autostart::TARGET);
            let registrations = if home_option.is_some() {
                Registrations::Shown
            } else {
                Registrations::Run
            };
            if let Err(error) = report(&setup, &state_dir, apply, remove, registrations) {
                println!("   error: {error}");
                failed = true;
            }
            continue;
        }
        let dir = harness_dir(harness, home_option.as_deref(), &|name| env::var(name).ok())?;
        println!("== {harness} ({})", dir.display());
        if !explicit && !dir.exists() {
            println!("   not found; skipped (pass --harness {harness} to set it up anyway)");
            continue;
        }
        let setup = harness_setup(harness, &exe, &dir);
        let registrations = if home_option.is_some() {
            Registrations::Shown
        } else {
            Registrations::Run
        };
        if let Err(error) = report(&setup, &state_dir, apply, remove, registrations) {
            println!("   error: {error}");
            failed = true;
        }
    }
    if !apply {
        println!("\nPreview only. Run again with --apply to write these changes.");
    }
    if failed {
        Err("setup did not complete for every harness".to_owned())
    } else {
        Ok(())
    }
}

fn chosen_harnesses(args: &[String]) -> Result<Vec<String>, String> {
    let mut chosen = Vec::new();
    for pair in args.windows(2) {
        if pair[0] == "--harness" {
            if !TARGETS.contains(&pair[1].as_str()) {
                return Err(format!(
                    "unsupported harness `{}`; supported: {}",
                    pair[1],
                    TARGETS.join(", ")
                ));
            }
            chosen.push(pair[1].clone());
        }
    }
    Ok(chosen)
}

/// The harness's user configuration directory. `home` replaces the user's
/// home and ignores the harnesses' own variables, for disposable setups.
pub(super) fn harness_dir(
    harness: &str,
    home: Option<&Path>,
    var: &dyn Fn(&str) -> Option<String>,
) -> Result<PathBuf, String> {
    let own_variable = match harness {
        "claude-code" => Some("CLAUDE_CONFIG_DIR"),
        "codex" => Some("CODEX_HOME"),
        "hermes" => Some("HERMES_HOME"),
        _ => None,
    };
    if home.is_none()
        && let Some(dir) = own_variable.and_then(var).filter(|dir| !dir.is_empty())
    {
        return Ok(PathBuf::from(dir));
    }
    let home = match home {
        Some(home) => home.to_path_buf(),
        None => var("USERPROFILE")
            .or_else(|| var("HOME"))
            .map(PathBuf::from)
            .ok_or("cannot find the home directory; pass --home DIR")?,
    };
    Ok(match harness {
        "claude-code" => home.join(".claude"),
        "codex" => home.join(".codex"),
        "opencode" => home.join(".config").join("opencode"),
        _ => home.join(".hermes"),
    })
}

/// Starting the daemon at logon on this system. `home` replaces the user's
/// home, for disposable setups.
pub(super) fn daemon_setup(
    exe: &str,
    registry_path: &Path,
    home: Option<&Path>,
) -> Result<Setup, String> {
    let home = match home {
        Some(home) => home.to_path_buf(),
        None => env::var_os("USERPROFILE")
            .or_else(|| env::var_os("HOME"))
            .map(PathBuf::from)
            .ok_or("cannot find the home directory; pass --home DIR")?,
    };
    let registry = std::path::absolute(registry_path)
        .map_err(|error| format!("cannot resolve {}: {error}", registry_path.display()))?;
    let registry = registry.display().to_string().replace('\\', "/");
    Ok(autostart::setup(
        autostart::current_os(),
        exe,
        &registry,
        &home,
    ))
}

pub(super) fn harness_setup(harness: &str, exe: &str, dir: &Path) -> Setup {
    match harness {
        "claude-code" => igris_integration_claude::setup(exe, dir),
        "codex" => igris_integration_codex::setup(exe, dir),
        "opencode" => igris_integration_opencode::setup(exe, dir),
        _ => igris_integration_hermes::setup(exe, dir),
    }
}

/// Whether registrations call the harness's CLI. With `--home` they are
/// only shown: the CLI writes the real user configuration whatever the
/// home directory given to Igris.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Registrations {
    Run,
    Shown,
}

fn report(
    setup: &Setup,
    state_dir: &Path,
    apply: bool,
    remove: bool,
    registrations: Registrations,
) -> Result<(), String> {
    let files = setup::prepare(setup, state_dir, remove)?;
    // Taking out: unregister first, while the files it names still exist.
    if remove {
        report_registrations(setup, state_dir, apply, remove, registrations)?;
    }
    for file in &files {
        let plan = &file.plan;
        if plan.changes_nothing() {
            println!("   {}: up to date", file.path.display());
        } else {
            println!("   {}:", file.path.display());
            for entry in &plan.added {
                println!("     + {entry}");
            }
            for entry in &plan.removed {
                println!("     - {entry}");
            }
        }
        for key in &plan.kept {
            println!("     = `{key}` is already set, not by Igris; left unchanged");
        }
        if apply {
            setup::write(file)?;
        }
    }
    if !remove {
        report_registrations(setup, state_dir, apply, remove, registrations)?;
    }
    if !remove {
        for step in &setup.manual {
            println!("   to do by hand: {}", step.replace('\n', "\n     "));
        }
        for note in &setup.notes {
            println!("   note: {note}");
        }
    }
    Ok(())
}

fn report_registrations(
    setup: &Setup,
    state_dir: &Path,
    apply: bool,
    remove: bool,
    registrations: Registrations,
) -> Result<(), String> {
    if setup.registrations.is_empty() {
        return Ok(());
    }
    if registrations == Registrations::Shown {
        for registration in &setup.registrations {
            println!(
                "   {} not registered with --home (`{}` would change your real configuration): {} {}",
                registration.name,
                registration.program,
                registration.program,
                registration.add.join(" ")
            );
        }
        return Ok(());
    }
    let run = cli_runner();
    let prepared = match setup::prepare_registrations(setup, state_dir, remove, &run) {
        Ok(prepared) => prepared,
        Err(error) => {
            for registration in &setup.registrations {
                println!(
                    "   {}: {error}; to do by hand: {} {}",
                    registration.name,
                    registration.program,
                    registration.add.join(" ")
                );
            }
            return Ok(());
        }
    };
    for item in &prepared {
        let name = item.registration.name;
        let program = item.registration.program;
        let text = match item.action {
            RegistrationAction::UpToDate => format!("{name}: up to date"),
            RegistrationAction::Add => format!("{name}: + {}", item.registration.value),
            RegistrationAction::Replace => {
                format!("{name}: replaced by {}", item.registration.value)
            }
            RegistrationAction::Remove => format!("{name}: - removed through `{program}`"),
            RegistrationAction::Forget => format!("{name}: already removed; forgotten"),
            RegistrationAction::Kept => {
                format!("{name}: = already registered, not by Igris; left unchanged")
            }
            RegistrationAction::Nothing => continue,
        };
        println!("   {text}");
        if apply {
            setup::write_registration(item, &run)?;
        }
    }
    Ok(())
}

/// Runs harness CLIs found on the process `PATH`.
pub(super) fn cli_runner() -> impl Fn(&str, &[String]) -> Result<bool, String> {
    let path = env::var_os("PATH").unwrap_or_default();
    let extensions = env::var("PATHEXT").unwrap_or_else(|_| ".EXE;.CMD;.BAT".to_owned());
    move |program: &str, args: &[String]| run_program(program, args, &path, &extensions)
}

/// Runs a harness CLI found on `path`, with its output captured.
fn run_program(
    program: &str,
    args: &[String],
    path: &OsStr,
    extensions: &str,
) -> Result<bool, String> {
    let executable = find_program(program, path, extensions).ok_or("not found on PATH")?;
    let output = Command::new(&executable)
        .args(args)
        .output()
        .map_err(|error| format!("cannot run {}: {error}", executable.display()))?;
    // A failing check only means the entry is absent: nothing to print.
    let check = args
        .iter()
        .take(2)
        .any(|word| ["get", "query", "is-enabled"].contains(&word.as_str()));
    if !output.status.success() && !check {
        let stderr = String::from_utf8_lossy(&output.stderr);
        println!("     {program}: {}", stderr.trim());
    }
    Ok(output.status.success())
}

/// The first `program` on `path`, trying each Windows extension too.
fn find_program(program: &str, path: &OsStr, extensions: &str) -> Option<PathBuf> {
    let names: Vec<String> = std::iter::once(program.to_owned())
        .chain(
            extensions
                .split(';')
                .filter(|extension| !extension.is_empty())
                .map(|extension| format!("{program}{}", extension.to_ascii_lowercase())),
        )
        .collect();
    env::split_paths(path).find_map(|dir| {
        names
            .iter()
            .map(|name| dir.join(name))
            .find(|candidate| candidate.is_file())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vars(pairs: &'static [(&'static str, &'static str)]) -> impl Fn(&str) -> Option<String> {
        move |name| {
            pairs
                .iter()
                .find(|(key, _)| *key == name)
                .map(|(_, value)| (*value).to_owned())
        }
    }

    #[test]
    fn harness_directories_follow_their_own_variables() {
        let env = vars(&[("USERPROFILE", "C:/u"), ("CODEX_HOME", "D:/codex")]);
        assert_eq!(
            harness_dir("claude-code", None, &env).expect("dir"),
            Path::new("C:/u/.claude")
        );
        assert_eq!(
            harness_dir("codex", None, &env).expect("dir"),
            Path::new("D:/codex")
        );
        assert_eq!(
            harness_dir("opencode", None, &env).expect("dir"),
            Path::new("C:/u/.config/opencode")
        );
        assert_eq!(
            harness_dir("hermes", None, &env).expect("dir"),
            Path::new("C:/u/.hermes")
        );
    }

    #[test]
    fn an_explicit_home_ignores_harness_variables() {
        let env = vars(&[("CODEX_HOME", "D:/codex")]);
        assert_eq!(
            harness_dir("codex", Some(Path::new("T:/tmp")), &env).expect("dir"),
            Path::new("T:/tmp/.codex")
        );
    }

    #[test]
    fn programs_are_found_with_windows_extensions() {
        let dir = std::env::temp_dir().join(format!("igris-find-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("bin")).expect("dir");
        std::fs::write(dir.join("bin/claude.cmd"), "@echo off").expect("cmd");
        let path = env::join_paths([dir.join("empty"), dir.join("bin")]).expect("path");
        assert_eq!(
            find_program("claude", &path, ".EXE;.CMD"),
            Some(dir.join("bin/claude.cmd"))
        );
        assert_eq!(find_program("codex", &path, ".EXE;.CMD"), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn unknown_harnesses_are_refused() {
        let args = ["--harness".to_owned(), "cursor".to_owned()];
        assert!(chosen_harnesses(&args).is_err());
    }
}
