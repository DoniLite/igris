//! `igris setup`: adds the Igris MCP server and hooks to each harness's
//! user configuration. Preview by default; `--apply` writes; `--remove`
//! takes out what Igris added.

use harness::setup::{self, RegistrationAction, Setup};
use std::env;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::process::Command;

use super::{autostart, harnesses, locations, option_value};

/// Everything `igris setup` sets up: the harnesses, then the daemon's
/// start at logon.
pub(super) fn targets() -> Vec<&'static str> {
    let mut targets = harnesses::names();
    targets.push(autostart::TARGET);
    targets
}

pub(super) fn run(args: &[String]) -> Result<(), String> {
    let apply = args.iter().any(|arg| arg == "--apply");
    let remove = args.iter().any(|arg| arg == "--remove");
    let places = locations(args)?;
    let places_policies = places.policies.clone();
    let (registry_path, state_dir) = (places.registry, places.state);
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
        targets().into_iter().map(str::to_owned).collect()
    };

    if !remove {
        let found = existing(&places_copy(&registry_path, &places_policies, &state_dir));
        if !found.is_empty() {
            println!("== existing install");
            for line in &found {
                println!("   {line}");
            }
        }
    }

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
        let known = harnesses::find(harness).expect("chosen harnesses are known");
        let dir = known.config_dir(home_option.as_deref(), &|name| env::var(name).ok())?;
        println!("== {harness} ({})", dir.display());
        if !explicit && !dir.exists() {
            println!("   not found; skipped (pass --harness {harness} to set it up anyway)");
            continue;
        }
        let setup = (known.setup)(&exe, &dir);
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
            // An alias stands for its harness.
            let name = harnesses::find(&pair[1]).map_or(pair[1].as_str(), |harness| harness.name);
            if !targets().contains(&name) {
                return Err(format!(
                    "unsupported harness `{}`; supported: {}",
                    pair[1],
                    targets().join(", ")
                ));
            }
            chosen.push(name.to_owned());
        }
    }
    Ok(chosen)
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
    let executable =
        igris::adapters::program::find_in(program, path, extensions).ok_or("not found on PATH")?;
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

fn places_copy(registry: &Path, policies: &Path, state: &Path) -> super::Locations {
    super::Locations {
        registry: registry.to_path_buf(),
        policies: policies.to_path_buf(),
        state: state.to_path_buf(),
    }
}

/// What a previous install left on this machine. Setup keeps all of it and
/// deletes nothing; another folder comes in through an import plan.
fn existing(places: &super::Locations) -> Vec<String> {
    let mut found = Vec::new();
    if !places.registry.is_file() {
        return found;
    }
    found.push(format!("registry {}: kept", places.registry.display()));
    if let Ok(registry) = igris::application::registry::load(&places.registry) {
        if let Some(workspace) = &registry.workspace {
            let root = Path::new(&workspace.path);
            if root.join(igris::domain::space::MARKER).is_file() {
                found.push(format!(
                    "workspace {}: kept; bring another folder in with `igris space import DIR` (a plan first, nothing deleted)",
                    workspace.path
                ));
            }
        }
        if let Some(path) = registry
            .memory
            .as_ref()
            .and_then(|memory| memory.path.as_ref())
            && Path::new(path).is_dir()
        {
            found.push(format!("memory folder {path}: kept"));
        }
    }
    if places.policies.is_dir() {
        found.push(format!("policies {}: kept", places.policies.display()));
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_existing_install_is_found_and_kept() {
        let dir = std::env::temp_dir().join(format!("igris-setup-existing-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let space = dir.join("workspace");
        igris::application::space::init(
            &space,
            igris::domain::space::WorkspaceKind::Personal,
            "Doni",
        )
        .expect("init");
        std::fs::create_dir_all(dir.join("policies")).expect("policies");
        let registry = dir.join("registry.toml");
        std::fs::write(
            &registry,
            format!(
                "schema_version = 1\n[machine]\nid = \"a\"\nos = \"windows\"\n[control_plane]\nremote = \"r\"\nrevision = \"main\"\n[workspace]\npath = '{}'\n",
                space.display()
            ),
        )
        .expect("registry");
        let places = super::super::Locations {
            registry: registry.clone(),
            policies: dir.join("policies"),
            state: dir.join("state"),
        };
        let found = existing(&places);
        let text = found.join("\n");
        assert!(
            text.contains("registry") && text.contains("workspace") && text.contains("policies"),
            "{text}"
        );
        assert!(found.iter().all(|line| line.contains("kept")), "{text}");
        assert!(text.contains("igris space import"), "{text}");
        let fresh = super::super::Locations {
            registry: dir.join("none/registry.toml"),
            policies: dir.join("none/policies"),
            state: dir.join("none/state"),
        };
        assert!(existing(&fresh).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn unknown_harnesses_are_refused() {
        let args = ["--harness".to_owned(), "cursor".to_owned()];
        assert!(chosen_harnesses(&args).is_err());
        let alias = ["--harness".to_owned(), "agy".to_owned()];
        assert_eq!(chosen_harnesses(&alias), Ok(vec!["antigravity".to_owned()]));
    }
}
