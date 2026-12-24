//! User-level harness setup: the Igris MCP server and hooks, added to each
//! harness's own configuration files. Igris records what it added and later
//! changes or removes only that, so a person's entries are never touched.

mod registration;
#[cfg(test)]
mod testing;
mod toml_keys;
mod whole;

use toml_keys::prepare_toml;
use whole::plan_whole;

pub use registration::{
    PreparedRegistration, Registration, RegistrationAction, Runner, prepare_registrations,
    write_registration,
};

use crate::apply::{read_if_exists, remove_if_exists, write_atomically, write_state};
use crate::merge::{self, Owned, Plan};
use crate::{ManagedKey, ManagedList};
use serde_json::Value;
use std::path::{Path, PathBuf};

/// What setting up one harness takes.
#[derive(Debug, Clone, PartialEq)]
pub struct Setup {
    pub harness: &'static str,
    /// JSON files Igris writes into.
    pub files: Vec<SetupFile>,
    /// Entries added through the harness's own command-line tool.
    pub registrations: Vec<Registration>,
    /// Steps Igris cannot perform itself, printed for the person to do.
    pub manual: Vec<String>,
    /// What the harness cannot enforce even when set up, reported by
    /// `igris doctor` as gaps.
    pub gaps: Vec<String>,
    /// Things to know after setup, such as trusting new hooks.
    pub notes: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Format {
    Json,
    /// TOML, edited in place so comments and layout are kept. Only keys
    /// are supported.
    Toml,
    /// A file Igris owns whole, with this content: written when missing,
    /// replaced or removed only while it still holds what Igris wrote.
    Whole(String),
}

/// The key a whole file's content is recorded under in the state.
const WHOLE_KEY: &str = "file";

#[derive(Debug, Clone, PartialEq)]
pub struct SetupFile {
    pub path: PathBuf,
    pub format: Format,
    pub lists: Vec<ManagedList>,
    pub keys: Vec<ManagedKey>,
}

#[derive(Debug)]
pub struct PreparedFile {
    pub path: PathBuf,
    pub state_path: PathBuf,
    pub plan: Plan,
    previous: Owned,
}

impl PreparedFile {
    /// Igris has written entries into this file before.
    pub fn applied(&self) -> bool {
        !self.previous.lists.values().all(Vec::is_empty) || !self.previous.keys.is_empty()
    }
}

/// Plans every file of `setup`; with `remove`, plans taking Igris's
/// entries out instead.
pub fn prepare(setup: &Setup, state_dir: &Path, remove: bool) -> Result<Vec<PreparedFile>, String> {
    setup
        .files
        .iter()
        .map(|file| prepare_file(setup.harness, file, state_dir, remove))
        .collect()
}

fn prepare_file(
    harness: &str,
    file: &SetupFile,
    state_dir: &Path,
    remove: bool,
) -> Result<PreparedFile, String> {
    let name = file
        .path
        .file_name()
        .ok_or_else(|| format!("{} has no file name", file.path.display()))?
        .to_string_lossy();
    let state_path = state_dir
        .join("setup")
        .join(harness)
        .join(format!("{name}.json"));
    let previous: Owned = match read_if_exists(&state_path)? {
        Some(text) => serde_json::from_str(&text)
            .map_err(|error| format!("invalid Igris state {}: {error}", state_path.display()))?,
        None => Owned::default(),
    };
    let current = read_if_exists(&file.path)?;
    if let Format::Whole(content) = &file.format {
        let plan = plan_whole(&file.path, content, &previous, current.as_deref(), remove);
        return Ok(PreparedFile {
            path: file.path.clone(),
            state_path,
            plan,
            previous,
        });
    }
    if file.format == Format::Toml {
        return prepare_toml(file, state_path, previous, current, remove);
    }
    if let Some(text) = &current
        && serde_json::from_str::<Value>(text).is_err()
        && has_comments(text)
    {
        return Err(format!(
            "{} has comments or trailing commas; Igris does not rewrite it, add the entries by hand",
            file.path.display()
        ));
    }
    let (lists, keys) = if remove {
        (Vec::new(), Vec::new())
    } else {
        (file.lists.clone(), file.keys.clone())
    };
    let plan = merge::plan_with_keys(current.as_deref(), &previous, &lists, &keys)
        .map_err(|error| format!("{}: {error}", file.path.display()))?;
    Ok(PreparedFile {
        path: file.path.clone(),
        state_path,
        plan,
        previous,
    })
}

/// A rough check, only used to explain why a file does not parse.
fn has_comments(text: &str) -> bool {
    text.contains("//") || text.contains("/*") || text.contains(",}") || text.contains(",]")
}

/// Writes one prepared file. The state is recorded with the union of old
/// and new entries first, so an interrupted write never leaves an Igris
/// entry looking like a person's.
pub fn write(file: &PreparedFile) -> Result<(), String> {
    if file.plan.changes_nothing() {
        // Entries the person removed are no longer Igris's to clean up.
        if file.plan.owned != file.previous {
            write_state(&file.state_path, &file.plan.owned)?;
        }
        return Ok(());
    }
    write_state(&file.state_path, &file.previous.union(&file.plan.owned))?;
    if let Some(document) = &file.plan.document {
        write_atomically(&file.path, document)?;
    } else if file.previous.keys.contains_key(WHOLE_KEY) && !file.plan.removed.is_empty() {
        remove_if_exists(&file.path)?;
    }
    write_state(&file.state_path, &file.plan.owned)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::setup::testing::*;
    use serde_json::json;
    use std::fs;

    #[test]
    fn setup_adds_entries_next_to_existing_ones_and_is_idempotent() {
        let dir = TempDir::new("add");
        let setup = setup(&dir.0);
        let settings = &setup.files[0].path;
        fs::create_dir_all(settings.parent().expect("parent")).expect("home");
        fs::write(settings, r#"{"theme":"dark","hooks":{"SessionStart":[{"hooks":[{"type":"command","command":"mine"}]}]}}"#).expect("settings");
        apply(&setup, &dir.0.join("state"), false);
        let value = document(settings);
        assert_eq!(value["theme"], "dark");
        assert_eq!(
            value["hooks"]["SessionStart"]
                .as_array()
                .expect("list")
                .len(),
            2
        );
        assert_eq!(value["mcp"]["igris"]["command"], "igris");
        let again = prepare(&setup, &dir.0.join("state"), false).expect("again");
        assert!(again.iter().all(|file| file.plan.changes_nothing()));
    }

    #[test]
    fn a_blanked_file_drops_what_igris_owned_in_it() {
        let dir = TempDir::new("blanked");
        let setup = setup(&dir.0);
        let settings = &setup.files[0].path;
        let state = dir.0.join("state");
        apply(&setup, &state, false);
        // The person empties the file; Igris's entries are gone with it.
        fs::write(settings, "\n").expect("blank");
        apply(&setup, &state, true);
        // A setting the person writes afterwards is theirs, not Igris's.
        fs::write(settings, r#"{"mcp":{"igris":{"command":"igris"}}}"#).expect("mine");
        apply(&setup, &state, true);
        assert_eq!(document(settings)["mcp"]["igris"]["command"], "igris");
    }

    #[test]
    fn remove_takes_out_only_what_igris_added() {
        let dir = TempDir::new("remove");
        let setup = setup(&dir.0);
        let settings = &setup.files[0].path;
        fs::create_dir_all(settings.parent().expect("parent")).expect("home");
        fs::write(
            settings,
            r#"{"hooks":{"SessionStart":[{"hooks":[{"type":"command","command":"mine"}]}]}}"#,
        )
        .expect("settings");
        apply(&setup, &dir.0.join("state"), false);
        apply(&setup, &dir.0.join("state"), true);
        let value = document(settings);
        assert_eq!(
            value["hooks"]["SessionStart"],
            json!([{"hooks":[{"type":"command","command":"mine"}]}])
        );
        assert_eq!(value["mcp"].get("igris"), None);
    }

    #[test]
    fn a_file_with_comments_is_refused_not_rewritten() {
        let dir = TempDir::new("jsonc");
        let setup = setup(&dir.0);
        let settings = &setup.files[0].path;
        fs::create_dir_all(settings.parent().expect("parent")).expect("home");
        fs::write(settings, "{\n  // mine\n  \"theme\": \"dark\"\n}\n").expect("settings");
        let error = prepare(&setup, &dir.0.join("state"), false).expect_err("refused");
        assert!(error.contains("comments"), "{error}");
    }
}
