//! TOML keys Igris owns, edited in place with `toml_edit` so comments and
//! layout stay.

use super::*;
use crate::merge::{self, Owned};
use serde_json::Value;
use std::path::PathBuf;
use toml_edit::{DocumentMut, Item, Table};

/// Plans keys of a TOML file: the decision is the JSON one, applied to the
/// TOML document in place so everything else keeps its text.
pub(super) fn prepare_toml(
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::setup::testing::*;

    const CONFIG: &str = "# my settings\nmodel = \"gpt-5\" # inline note\n\n[mcp_servers.other]\ncommand = \"other\"\n";
    use serde_json::json;
    use std::fs;

    fn codex(dir: &Path, command: &str) -> Setup {
        Setup {
            harness: "codex",
            gaps: Vec::new(),
            files: vec![SetupFile {
                path: dir.join("home/config.toml"),
                format: Format::Toml,
                lists: Vec::new(),
                keys: vec![ManagedKey {
                    path: crate::key_path(&["mcp_servers", "igris"]),
                    value: json!({"command": command, "args": ["mcp", "serve"]}),
                }],
            }],
            registrations: Vec::new(),
            manual: Vec::new(),
            notes: Vec::new(),
        }
    }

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
}
