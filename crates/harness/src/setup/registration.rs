//! Registrations made through a harness's own CLI, such as `claude mcp
//! add-json`, where the harness keeps the file to itself.

use super::*;
use crate::apply::{read_if_exists, remove_if_exists, write_atomically};
use serde_json::Value;
use std::path::{Path, PathBuf};

/// An entry the harness's own CLI adds, for configuration files the harness
/// manages itself. Igris records what it registered and later removes or
/// replaces only that.
#[derive(Debug, Clone, PartialEq)]
pub struct Registration {
    /// Names the entry in output and in the state file name.
    pub name: String,
    pub program: &'static str,
    /// Succeeds when an entry with this name exists, whoever added it.
    pub check: Vec<String>,
    pub add: Vec<String>,
    pub remove: Vec<String>,
    /// What Igris registers, recorded to recognize its own entry.
    pub value: Value,
    /// No longer wanted: taken out if Igris registered it, as on remove.
    pub retired: bool,
}

/// Runs `program` with arguments; `Ok(true)` on success, `Ok(false)` on a
/// failing exit, `Err` when the program cannot run.
pub type Runner<'a> = &'a dyn Fn(&str, &[String]) -> Result<bool, String>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RegistrationAction {
    UpToDate,
    Add,
    /// Igris's own entry changed: remove it, then add the new one.
    Replace,
    Remove,
    /// Igris registered it, but it is gone: only forget it.
    Forget,
    /// An entry with this name exists and Igris did not add it.
    Kept,
    /// Not registered by Igris and nothing to remove.
    Nothing,
}

#[derive(Debug)]
pub struct PreparedRegistration {
    pub registration: Registration,
    pub action: RegistrationAction,
    present: bool,
    state_path: PathBuf,
}

/// Decides what to do with each registration; runs only the read-only
/// check command.
pub fn prepare_registrations(
    setup: &Setup,
    state_dir: &Path,
    remove: bool,
    run: Runner<'_>,
) -> Result<Vec<PreparedRegistration>, String> {
    setup
        .registrations
        .iter()
        .map(|registration| {
            let state_path = state_dir
                .join("setup")
                .join(setup.harness)
                .join(format!("{}.registration.json", registration.name));
            let recorded: Option<Value> = match read_if_exists(&state_path)? {
                Some(text) => Some(serde_json::from_str(&text).map_err(|error| {
                    format!("invalid Igris state {}: {error}", state_path.display())
                })?),
                None => None,
            };
            let present = run(registration.program, &registration.check)
                .map_err(|error| format!("cannot run `{}`: {error}", registration.program))?;
            let ours = recorded.is_some();
            let action = match (remove || registration.retired, ours, present) {
                (false, true, true) if recorded.as_ref() == Some(&registration.value) => {
                    RegistrationAction::UpToDate
                }
                (false, true, _) => RegistrationAction::Replace,
                (false, false, true) => RegistrationAction::Kept,
                (false, false, false) => RegistrationAction::Add,
                (true, true, true) => RegistrationAction::Remove,
                (true, true, false) => RegistrationAction::Forget,
                (true, false, _) => RegistrationAction::Nothing,
            };
            Ok(PreparedRegistration {
                registration: registration.clone(),
                action,
                present,
                state_path,
            })
        })
        .collect()
}

/// Performs a prepared registration. The state is recorded before adding,
/// so an interrupted add is never mistaken for a person's entry.
pub fn write_registration(prepared: &PreparedRegistration, run: Runner<'_>) -> Result<(), String> {
    let registration = &prepared.registration;
    let call = |args: &[String]| -> Result<(), String> {
        let program = registration.program;
        match run(program, args)? {
            true => Ok(()),
            false => Err(format!("`{program} {}` failed", args.join(" "))),
        }
    };
    match prepared.action {
        RegistrationAction::Add | RegistrationAction::Replace => {
            if prepared.action == RegistrationAction::Replace && prepared.present {
                call(&registration.remove)?;
            }
            let mut text = serde_json::to_string_pretty(&registration.value)
                .map_err(|error| error.to_string())?;
            text.push('\n');
            write_atomically(&prepared.state_path, &text)?;
            call(&registration.add)
        }
        RegistrationAction::Remove => {
            call(&registration.remove)?;
            remove_if_exists(&prepared.state_path)
        }
        RegistrationAction::Forget => remove_if_exists(&prepared.state_path),
        RegistrationAction::UpToDate | RegistrationAction::Kept | RegistrationAction::Nothing => {
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::setup::testing::*;
    use serde_json::json;

    fn registering(dir: &Path, command: &str) -> Setup {
        let value = json!({"command": command, "args": ["mcp", "serve"]});
        let words = |list: &[&str]| {
            list.iter()
                .map(|word| (*word).to_owned())
                .collect::<Vec<_>>()
        };
        let mut setup = setup(dir);
        setup.files.clear();
        setup.registrations.push(Registration {
            name: "mcp-server".to_owned(),
            program: "claude",
            check: words(&["mcp", "get", "igris"]),
            add: words(&[
                "mcp",
                "add-json",
                "--scope",
                "user",
                "igris",
                &value.to_string(),
            ]),
            remove: words(&["mcp", "remove", "--scope", "user", "igris"]),
            value,
            retired: false,
        });
        setup
    }

    fn register(
        setup: &Setup,
        state: &Path,
        remove: bool,
        cli: &FakeCli,
    ) -> Vec<RegistrationAction> {
        let run = |program: &str, args: &[String]| cli.run(program, args);
        let prepared = prepare_registrations(setup, state, remove, &run).expect("prepare");
        for registration in &prepared {
            write_registration(registration, &run).expect("write");
        }
        prepared
            .into_iter()
            .map(|registration| registration.action)
            .collect()
    }

    #[test]
    fn a_registration_is_added_once_and_removed_by_igris() {
        let dir = TempDir::new("register");
        let state = dir.0.join("state");
        let cli = FakeCli::new(false);
        assert_eq!(
            register(&registering(&dir.0, "igris"), &state, false, &cli),
            [RegistrationAction::Add]
        );
        assert_eq!(
            register(&registering(&dir.0, "igris"), &state, false, &cli),
            [RegistrationAction::UpToDate]
        );
        assert_eq!(
            register(&registering(&dir.0, "moved"), &state, false, &cli),
            [RegistrationAction::Replace]
        );
        assert_eq!(
            register(&registering(&dir.0, "moved"), &state, true, &cli),
            [RegistrationAction::Remove]
        );
        assert!(!*cli.present.borrow());
        assert_eq!(
            cli.calls(),
            [
                "get", "add-json", "get", "get", "remove", "add-json", "get", "remove"
            ]
        );
    }

    #[test]
    fn a_registration_someone_else_made_is_never_touched() {
        let dir = TempDir::new("register-kept");
        let state = dir.0.join("state");
        let cli = FakeCli::new(true);
        assert_eq!(
            register(&registering(&dir.0, "igris"), &state, false, &cli),
            [RegistrationAction::Kept]
        );
        assert_eq!(
            register(&registering(&dir.0, "igris"), &state, true, &cli),
            [RegistrationAction::Nothing]
        );
        assert!(*cli.present.borrow());
        assert!(
            !cli.calls()
                .iter()
                .any(|call| call == "remove" || call == "add-json")
        );
    }

    #[test]
    fn a_registration_removed_by_hand_is_added_back_or_forgotten() {
        let dir = TempDir::new("register-gone");
        let state = dir.0.join("state");
        let cli = FakeCli::new(false);
        register(&registering(&dir.0, "igris"), &state, false, &cli);
        cli.present.replace(false);
        assert_eq!(
            register(&registering(&dir.0, "igris"), &state, false, &cli),
            [RegistrationAction::Replace]
        );
        cli.present.replace(false);
        assert_eq!(
            register(&registering(&dir.0, "igris"), &state, true, &cli),
            [RegistrationAction::Forget]
        );
        assert_eq!(
            register(&registering(&dir.0, "igris"), &state, true, &cli),
            [RegistrationAction::Nothing]
        );
    }

    #[test]
    fn a_missing_cli_is_an_error_naming_it() {
        let dir = TempDir::new("register-missing");
        let run = |_: &str, _: &[String]| -> Result<bool, String> { Err("not found".to_owned()) };
        let error = prepare_registrations(
            &registering(&dir.0, "igris"),
            &dir.0.join("state"),
            false,
            &run,
        )
        .expect_err("missing");
        assert!(error.contains("claude"), "{error}");
    }
}
