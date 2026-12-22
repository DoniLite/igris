//! User-level harness setup: the Igris MCP server and hooks, added to each
//! harness's own configuration files. Igris records what it added and later
//! changes or removes only that, so a person's entries are never touched.

use crate::apply::{read_if_exists, remove_if_exists, write_atomically, write_state};
use crate::merge::{self, Owned, Plan};
use crate::{ManagedKey, ManagedList};
use serde_json::Value;
use std::path::{Path, PathBuf};
use toml_edit::{DocumentMut, Item, Table};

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

/// An entry the harness's own CLI adds, for configuration files the harness
/// manages itself. Igris records what it registered and later removes or
/// replaces only that.
#[derive(Debug, Clone, PartialEq)]
pub struct Registration {
    /// Names the entry in output and in the state file name.
    pub name: &'static str,
    pub program: &'static str,
    /// Succeeds when an entry with this name exists, whoever added it.
    pub check: Vec<String>,
    pub add: Vec<String>,
    pub remove: Vec<String>,
    /// What Igris registers, recorded to recognize its own entry.
    pub value: Value,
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
            let action = match (remove, ours, present) {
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

fn plan_whole(
    path: &Path,
    content: &str,
    previous: &Owned,
    current: Option<&str>,
    remove: bool,
) -> Plan {
    let name = Value::String(
        path.file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default(),
    );
    let mine = previous.keys.get(WHOLE_KEY).and_then(Value::as_str);
    let owning = |text: &str| Owned {
        keys: [(WHOLE_KEY.to_owned(), Value::String(text.to_owned()))].into(),
        ..Owned::default()
    };
    let mut plan = Plan {
        document: None,
        owned: Owned::default(),
        added: Vec::new(),
        removed: Vec::new(),
        kept: Vec::new(),
    };
    match (current, remove) {
        (None, false) => {
            plan.document = Some(content.to_owned());
            plan.owned = owning(content);
            plan.added.push(name);
        }
        (None, true) => {}
        (Some(text), false) if text == content => plan.owned = owning(content),
        (Some(text), _) if mine == Some(text) => {
            plan.removed.push(name.clone());
            if !remove {
                plan.document = Some(content.to_owned());
                plan.owned = owning(content);
                plan.added.push(name);
            }
        }
        (Some(_), true) => {}
        (Some(_), false) => plan.kept.push(name.as_str().unwrap_or_default().to_owned()),
    }
    plan
}

/// Plans keys of a TOML file: the decision is the JSON one, applied to the
/// TOML document in place so everything else keeps its text.
fn prepare_toml(
    file: &SetupFile,
    state_path: PathBuf,
    previous: Owned,
    current: Option<String>,
    remove: bool,
) -> Result<PreparedFile, String> {
    if !file.lists.is_empty() {
        return Err(format!(
            "{}: Igris manages only keys in TOML files",
            file.path.display()
        ));
    }
    let text = current.unwrap_or_default();
    let invalid = |error: String| format!("{}: not valid TOML: {error}", file.path.display());
    let mut document: DocumentMut = text
        .parse()
        .map_err(|error: toml_edit::TomlError| invalid(error.to_string()))?;
    let as_json: Value = toml::from_str(&text).map_err(|error| invalid(error.to_string()))?;
    let keys = if remove {
        Vec::new()
    } else {
        file.keys.clone()
    };
    let json_text = serde_json::to_string(&as_json).map_err(|error| error.to_string())?;
    let mut plan = merge::plan_with_keys(Some(&json_text), &previous, &[], &keys)
        .map_err(|error| format!("{}: {error}", file.path.display()))?;
    let planned: Value = serde_json::from_str(plan.document.as_deref().unwrap_or("{}"))
        .map_err(|error| error.to_string())?;
    let mut paths: Vec<Vec<String>> = file
        .keys
        .iter()
        .map(|key| key.path.iter().map(|part| part.to_string()).collect())
        .collect();
    paths.extend(
        previous
            .keys
            .keys()
            .map(|key| key.split('.').map(str::to_owned).collect()),
    );
    for path in paths {
        let before = lookup(&as_json, &path);
        let after = lookup(&planned, &path);
        if before != after {
            set_toml(&mut document, &path, after)
                .map_err(|error| format!("{}: {error}", file.path.display()))?;
        }
    }
    plan.document = Some(document.to_string());
    Ok(PreparedFile {
        path: file.path.clone(),
        state_path,
        plan,
        previous,
    })
}

fn lookup<'a>(value: &'a Value, path: &[String]) -> Option<&'a Value> {
    path.iter().try_fold(value, |node, part| node.get(part))
}

/// Sets (as a table) or removes the TOML entry at `path`.
fn set_toml(
    document: &mut DocumentMut,
    path: &[String],
    value: Option<&Value>,
) -> Result<(), String> {
    let (last, parents) = path.split_last().ok_or("empty key path")?;
    let mut table = document.as_table_mut();
    for part in parents {
        if value.is_none() && !table.contains_key(part) {
            return Ok(());
        }
        let item = table.entry(part).or_insert_with(|| {
            let mut parent = Table::new();
            parent.set_implicit(true);
            Item::Table(parent)
        });
        table = item
            .as_table_mut()
            .ok_or_else(|| format!("`{}` must be a table", path.join(".")))?;
    }
    match value {
        Some(Value::Object(fields)) => {
            let mut entry = Table::new();
            for (key, field) in fields {
                entry.insert(key, Item::Value(toml_value(field)?));
            }
            table.insert(last, Item::Table(entry));
        }
        Some(other) => {
            table.insert(last, Item::Value(toml_value(other)?));
        }
        None => {
            table.remove(last);
        }
    }
    Ok(())
}

fn toml_value(value: &Value) -> Result<toml_edit::Value, String> {
    Ok(match value {
        Value::String(text) => text.as_str().into(),
        Value::Bool(flag) => (*flag).into(),
        Value::Number(number) => match number.as_i64() {
            Some(integer) => integer.into(),
            None => number.as_f64().ok_or("unsupported number")?.into(),
        },
        Value::Array(items) => {
            let mut array = toml_edit::Array::new();
            for item in items {
                array.push(toml_value(item)?);
            }
            array.into()
        }
        Value::Object(fields) => {
            let mut inline = toml_edit::InlineTable::new();
            for (key, field) in fields {
                inline.insert(key, toml_value(field)?);
            }
            inline.into()
        }
        Value::Null => return Err("TOML has no null".to_owned()),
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
    use serde_json::json;
    use std::fs;

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(name: &str) -> Self {
            let path =
                std::env::temp_dir().join(format!("igris-setup-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).expect("temp dir");
            TempDir(path)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn setup(dir: &Path) -> Setup {
        Setup {
            harness: "claude-code",
            files: vec![SetupFile {
                path: dir.join("home/settings.json"),
                format: Format::Json,
                lists: vec![ManagedList {
                    path: vec!["hooks", "SessionStart"],
                    entries: vec![json!({"hooks": [{"type": "command", "command": "igris"}]})],
                }],
                keys: vec![ManagedKey {
                    path: vec!["mcp", "igris"],
                    value: json!({"command": "igris"}),
                }],
            }],
            registrations: Vec::new(),
            manual: Vec::new(),
            notes: Vec::new(),
        }
    }

    fn document(path: &Path) -> Value {
        serde_json::from_str(&fs::read_to_string(path).expect("file")).expect("json")
    }

    fn apply(setup: &Setup, state: &Path, remove: bool) -> Vec<PreparedFile> {
        let files = prepare(setup, state, remove).expect("prepare");
        for file in &files {
            write(file).expect("write");
        }
        files
    }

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

    fn codex(dir: &Path, command: &str) -> Setup {
        Setup {
            harness: "codex",
            files: vec![SetupFile {
                path: dir.join("home/config.toml"),
                format: Format::Toml,
                lists: Vec::new(),
                keys: vec![ManagedKey {
                    path: vec!["mcp_servers", "igris"],
                    value: json!({"command": command, "args": ["mcp", "serve"]}),
                }],
            }],
            registrations: Vec::new(),
            manual: Vec::new(),
            notes: Vec::new(),
        }
    }

    const CONFIG: &str = "# my settings\nmodel = \"gpt-5\" # inline note\n\n[mcp_servers.other]\ncommand = \"other\"\n";

    #[test]
    fn a_toml_key_is_added_keeping_comments_and_layout() {
        let dir = TempDir::new("toml");
        let config = dir.0.join("home/config.toml");
        fs::create_dir_all(config.parent().expect("parent")).expect("home");
        fs::write(&config, CONFIG).expect("config");
        apply(
            &codex(&dir.0, "C:/bin/igris.exe"),
            &dir.0.join("state"),
            false,
        );
        let text = fs::read_to_string(&config).expect("config");
        assert!(text.starts_with(CONFIG), "{text}");
        let value: toml::Table = toml::from_str(&text).expect("toml");
        assert_eq!(
            value["mcp_servers"]["igris"]["command"].as_str(),
            Some("C:/bin/igris.exe")
        );
        assert_eq!(
            value["mcp_servers"]["igris"]["args"][1].as_str(),
            Some("serve")
        );
        let again = prepare(
            &codex(&dir.0, "C:/bin/igris.exe"),
            &dir.0.join("state"),
            false,
        )
        .expect("again");
        assert!(again[0].plan.changes_nothing());
    }

    #[test]
    fn a_toml_key_is_updated_then_removed_leaving_the_rest() {
        let dir = TempDir::new("toml-remove");
        let config = dir.0.join("home/config.toml");
        fs::create_dir_all(config.parent().expect("parent")).expect("home");
        fs::write(&config, CONFIG).expect("config");
        apply(&codex(&dir.0, "old"), &dir.0.join("state"), false);
        apply(&codex(&dir.0, "new"), &dir.0.join("state"), false);
        let value: toml::Table =
            toml::from_str(&fs::read_to_string(&config).expect("config")).expect("toml");
        assert_eq!(
            value["mcp_servers"]["igris"]["command"].as_str(),
            Some("new")
        );
        apply(&codex(&dir.0, "new"), &dir.0.join("state"), true);
        assert_eq!(
            fs::read_to_string(&config).expect("config").trim_end(),
            CONFIG.trim_end()
        );
    }

    #[test]
    fn a_toml_key_someone_else_set_is_left_alone() {
        let dir = TempDir::new("toml-kept");
        let config = dir.0.join("home/config.toml");
        fs::create_dir_all(config.parent().expect("parent")).expect("home");
        let mine = "[mcp_servers.igris]\ncommand = \"C:/mine/igris.exe\"\n";
        fs::write(&config, mine).expect("config");
        let files = apply(
            &codex(&dir.0, "C:/bin/igris.exe"),
            &dir.0.join("state"),
            false,
        );
        assert_eq!(files[0].plan.kept, ["mcp_servers.igris"]);
        assert_eq!(fs::read_to_string(&config).expect("config"), mine);
    }

    use std::cell::RefCell;

    /// A fake `claude` CLI: `get` succeeds when the server is present.
    struct FakeCli {
        present: RefCell<bool>,
        calls: RefCell<Vec<String>>,
    }

    impl FakeCli {
        fn new(present: bool) -> Self {
            FakeCli {
                present: RefCell::new(present),
                calls: RefCell::new(Vec::new()),
            }
        }

        fn run(&self, program: &str, args: &[String]) -> Result<bool, String> {
            self.calls
                .borrow_mut()
                .push(format!("{program} {}", args.join(" ")));
            Ok(match args[1].as_str() {
                "get" => *self.present.borrow(),
                "add-json" => !self.present.replace(true),
                "remove" => self.present.replace(false),
                _ => false,
            })
        }

        fn calls(&self) -> Vec<String> {
            self.calls
                .borrow()
                .iter()
                .map(|call| call.split(' ').nth(2).unwrap_or("").to_owned())
                .collect()
        }
    }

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
            name: "mcp-server",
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

    fn whole(dir: &Path, content: &str) -> Setup {
        Setup {
            harness: "daemon",
            files: vec![SetupFile {
                path: dir.join("igris.service"),
                format: Format::Whole(content.to_owned()),
                lists: Vec::new(),
                keys: Vec::new(),
            }],
            registrations: Vec::new(),
            manual: Vec::new(),
            notes: Vec::new(),
        }
    }

    #[test]
    fn a_whole_file_is_written_replaced_and_removed_while_igris_owns_it() {
        let dir = TempDir::new("whole");
        let state = dir.0.join("state");
        let path = dir.0.join("igris.service");
        apply(&whole(&dir.0, "v1\n"), &state, false);
        assert_eq!(fs::read_to_string(&path).expect("written"), "v1\n");
        assert!(
            apply(&whole(&dir.0, "v1\n"), &state, false)[0]
                .plan
                .changes_nothing()
        );
        apply(&whole(&dir.0, "v2\n"), &state, false);
        assert_eq!(fs::read_to_string(&path).expect("replaced"), "v2\n");
        apply(&whole(&dir.0, "v2\n"), &state, true);
        assert!(!path.exists());
    }

    #[test]
    fn a_whole_file_someone_wrote_or_edited_is_left_alone() {
        let dir = TempDir::new("whole-kept");
        let state = dir.0.join("state");
        let path = dir.0.join("igris.service");
        fs::write(&path, "mine\n").expect("person's file");
        let prepared = apply(&whole(&dir.0, "v1\n"), &state, false);
        assert_eq!(prepared[0].plan.kept, vec!["igris.service".to_owned()]);
        assert_eq!(fs::read_to_string(&path).expect("kept"), "mine\n");
        apply(&whole(&dir.0, "v1\n"), &state, true);
        assert_eq!(fs::read_to_string(&path).expect("kept"), "mine\n");

        fs::remove_file(&path).expect("reset");
        apply(&whole(&dir.0, "v1\n"), &state, false);
        fs::write(&path, "v1 edited\n").expect("edit");
        apply(&whole(&dir.0, "v2\n"), &state, false);
        apply(&whole(&dir.0, "v2\n"), &state, true);
        assert_eq!(fs::read_to_string(&path).expect("edited"), "v1 edited\n");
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
