//! Merge of Igris-owned entries into JSON lists of a configuration document.

use crate::{ManagedKey, ManagedList};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::BTreeMap;

/// Entries Igris added, by list path (`permissions.deny`), kept in Igris's
/// local state.
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Owned {
    #[serde(default)]
    pub lists: BTreeMap<String, Vec<Value>>,
    /// Values Igris wrote at a key, by dotted path.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub keys: BTreeMap<String, Value>,
}

impl Owned {
    /// Every entry of `self` and `other`, for the intermediate state record.
    pub fn union(&self, other: &Owned) -> Owned {
        let mut union = self.clone();
        for (key, value) in &other.keys {
            union.keys.insert(key.clone(), value.clone());
        }
        for (key, entries) in &other.lists {
            let target = union.lists.entry(key.clone()).or_default();
            for entry in entries {
                if !target.contains(entry) {
                    target.push(entry.clone());
                }
            }
        }
        union
    }
}

/// The result of merging generated entries into a document.
#[derive(Debug)]
pub struct Plan {
    /// The new document; `None` removes the file.
    pub document: Option<String>,
    /// The entries Igris owns after the merge.
    pub owned: Owned,
    pub added: Vec<Value>,
    pub removed: Vec<Value>,
    /// Keys Igris wanted but left alone because someone else set them.
    pub kept: Vec<String>,
}

impl Plan {
    pub fn changes_nothing(&self) -> bool {
        self.added.is_empty() && self.removed.is_empty()
    }
}

/// Merges `wanted` lists into the `current` document. Entries in `owned`
/// were added by Igris earlier and are replaced; every other entry and key
/// is preserved. Lists Igris owned but no longer renders are cleaned up.
pub fn plan(current: Option<&str>, owned: &Owned, wanted: &[ManagedList]) -> Result<Plan, String> {
    plan_with_keys(current, owned, wanted, &[])
}

/// Plans Igris-owned list entries and keys of one JSON document.
pub fn plan_with_keys(
    current: Option<&str>,
    owned: &Owned,
    wanted: &[ManagedList],
    managed_keys: &[ManagedKey],
) -> Result<Plan, String> {
    // An empty or blank file holds no settings yet, like an absent one.
    let blank = |text: &str| text.chars().all(|c| matches!(c, ' ' | '\t' | '\r' | '\n'));
    let mut document = match current.filter(|text| !blank(text)) {
        Some(text) => serde_json::from_str::<Value>(text)
            .map_err(|error| format!("not valid JSON: {error}"))?,
        None => Value::Object(Map::new()),
    };
    if !document.is_object() {
        return Err("the document must be a JSON object".to_owned());
    }

    let mut keys: Vec<Vec<String>> = wanted
        .iter()
        .map(|list| list.path.iter().map(|part| part.to_string()).collect())
        .collect();
    for key in owned.lists.keys() {
        let path: Vec<String> = key.split('.').map(str::to_owned).collect();
        if !keys.contains(&path) {
            keys.push(path);
        }
    }

    let mut added = Vec::new();
    let mut removed = Vec::new();
    let mut new_owned = Owned::default();
    for path in keys {
        let key = path.join(".");
        let previous = owned.lists.get(&key).cloned().unwrap_or_default();
        let entries = wanted
            .iter()
            .find(|list| {
                list.path
                    .iter()
                    .copied()
                    .eq(path.iter().map(String::as_str))
            })
            .map(|list| list.entries.clone())
            .unwrap_or_default();

        let existing = read_list(&document, &path)?;
        let present = existing.is_some();
        let existing = existing.unwrap_or_default();
        let mut merged: Vec<Value> = existing
            .iter()
            .filter(|entry| !previous.contains(entry))
            .cloned()
            .collect();
        let mut now_owned = Vec::new();
        for entry in entries {
            if !merged.contains(&entry) {
                merged.push(entry.clone());
                now_owned.push(entry);
            }
        }
        added.extend(
            merged
                .iter()
                .filter(|entry| !existing.contains(entry))
                .cloned(),
        );
        removed.extend(
            existing
                .iter()
                .filter(|entry| !merged.contains(entry))
                .cloned(),
        );
        if !now_owned.is_empty() {
            new_owned.lists.insert(key, now_owned);
        }
        if present || !merged.is_empty() {
            write_list(&mut document, &path, merged)?;
        }
    }

    let mut kept = Vec::new();
    let mut paths: Vec<Vec<String>> = managed_keys
        .iter()
        .map(|key| key.path.iter().map(|part| part.to_string()).collect())
        .collect();
    for key in owned.keys.keys() {
        let path: Vec<String> = key.split('.').map(str::to_owned).collect();
        if !paths.contains(&path) {
            paths.push(path);
        }
    }
    for path in paths {
        let key = path.join(".");
        let previous = owned.keys.get(&key);
        let wanted = managed_keys
            .iter()
            .find(|wanted| {
                wanted
                    .path
                    .iter()
                    .copied()
                    .eq(path.iter().map(String::as_str))
            })
            .map(|wanted| &wanted.value);
        let current = read_key(&document, &path).cloned();
        let ours = current.is_some() && current.as_ref() == previous;
        match wanted {
            Some(value) if current.as_ref() == Some(value) => {
                if ours {
                    new_owned.keys.insert(key, value.clone());
                }
            }
            Some(value) if current.is_none() || ours => {
                if let Some(old) = current {
                    removed.push(old);
                }
                write_key(&mut document, &path, Some(value.clone()))?;
                added.push(value.clone());
                new_owned.keys.insert(key, value.clone());
            }
            Some(_) => kept.push(key),
            None if ours => {
                write_key(&mut document, &path, None)?;
                removed.extend(current);
            }
            None => {}
        }
    }

    let mut text = serde_json::to_string_pretty(&document)
        .map_err(|error| format!("cannot serialize: {error}"))?;
    text.push('\n');
    Ok(Plan {
        document: Some(text),
        owned: new_owned,
        added,
        removed,
        kept,
    })
}

fn read_list(document: &Value, path: &[String]) -> Result<Option<Vec<Value>>, String> {
    let mut node = document;
    for part in path {
        match node.get(part) {
            Some(child) => node = child,
            None => return Ok(None),
        }
    }
    node.as_array()
        .cloned()
        .map(Some)
        .ok_or_else(|| format!("`{}` must be a JSON array", path.join(".")))
}

fn read_key<'a>(document: &'a Value, path: &[String]) -> Option<&'a Value> {
    path.iter().try_fold(document, |node, part| node.get(part))
}

/// Sets or removes the key at `path`, creating parent objects to set it.
fn write_key(document: &mut Value, path: &[String], value: Option<Value>) -> Result<(), String> {
    let (last, parents) = path.split_last().ok_or("empty key path")?;
    let mut node = document;
    for part in parents {
        let object = node
            .as_object_mut()
            .ok_or_else(|| format!("`{}` must be a JSON object", path.join(".")))?;
        node = match value {
            Some(_) => object
                .entry(part.clone())
                .or_insert_with(|| Value::Object(Map::new())),
            None => match object.get_mut(part) {
                Some(child) => child,
                None => return Ok(()),
            },
        };
    }
    let object = node
        .as_object_mut()
        .ok_or_else(|| format!("`{}` parent must be a JSON object", path.join(".")))?;
    match value {
        Some(value) => {
            object.insert(last.clone(), value);
        }
        None => {
            object.remove(last);
        }
    }
    Ok(())
}

fn write_list(document: &mut Value, path: &[String], entries: Vec<Value>) -> Result<(), String> {
    let (last, parents) = path.split_last().ok_or("empty list path")?;
    let mut node = document;
    for part in parents {
        node = node
            .as_object_mut()
            .ok_or_else(|| format!("`{}` must be a JSON object", path.join(".")))?
            .entry(part.clone())
            .or_insert_with(|| Value::Object(Map::new()));
    }
    node.as_object_mut()
        .ok_or_else(|| format!("`{}` parent must be a JSON object", path.join(".")))?
        .insert(last.clone(), Value::Array(entries));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn list(path: Vec<&'static str>, entries: &[Value]) -> ManagedList {
        ManagedList {
            path,
            entries: entries.to_vec(),
        }
    }

    fn deny(entries: &[&str]) -> ManagedList {
        list(
            vec!["permissions", "deny"],
            &entries.iter().map(|entry| json!(entry)).collect::<Vec<_>>(),
        )
    }

    fn at(document: &Option<String>, pointer: &str) -> Value {
        let value: Value =
            serde_json::from_str(document.as_deref().expect("a document")).expect("valid JSON");
        value.pointer(pointer).cloned().unwrap_or(Value::Null)
    }

    fn server(command: &str) -> ManagedKey {
        ManagedKey {
            path: vec!["mcp", "servers", "igris"],
            value: json!({"type": "local", "command": [command, "mcp", "serve"]}),
        }
    }

    #[test]
    fn an_empty_or_blank_file_is_an_empty_document() {
        for text in ["", "\n", " \r\n\t\n"] {
            let plan = plan_with_keys(Some(text), &Owned::default(), &[], &[server("igris")])
                .unwrap_or_else(|error| panic!("{text:?}: {error}"));
            assert_eq!(
                at(&plan.document, "/mcp/servers/igris/command/0"),
                json!("igris")
            );
        }
        assert!(
            plan(Some("\u{a0}"), &Owned::default(), &[]).is_err(),
            "only JSON whitespace counts as blank"
        );
        assert!(
            plan(Some("{"), &Owned::default(), &[]).is_err(),
            "broken JSON still refused"
        );
    }

    #[test]
    fn an_absent_key_is_set_and_owned() {
        let plan = plan_with_keys(
            Some(r#"{"mcp":{"servers":{"other":{}}}}"#),
            &Owned::default(),
            &[],
            &[server("igris")],
        )
        .expect("plan");
        assert_eq!(
            at(&plan.document, "/mcp/servers/igris/command/0"),
            json!("igris")
        );
        assert_eq!(at(&plan.document, "/mcp/servers/other"), json!({}));
        assert_eq!(
            plan.owned.keys.get("mcp.servers.igris"),
            Some(&server("igris").value)
        );
        assert!(!plan.changes_nothing());
    }

    #[test]
    fn a_key_someone_else_set_is_left_alone() {
        let mine = r#"{"mcp":{"servers":{"igris":{"type":"local","command":["C:/mine/igris.exe","mcp","serve"]}}}}"#;
        let plan =
            plan_with_keys(Some(mine), &Owned::default(), &[], &[server("igris")]).expect("plan");
        assert_eq!(
            at(&plan.document, "/mcp/servers/igris/command/0"),
            json!("C:/mine/igris.exe")
        );
        assert!(plan.owned.keys.is_empty());
        assert_eq!(plan.kept, ["mcp.servers.igris"]);
        assert!(plan.changes_nothing());
    }

    #[test]
    fn an_owned_key_is_updated_and_removed_when_no_longer_wanted() {
        let first = plan_with_keys(None, &Owned::default(), &[], &[server("old")]).expect("first");
        let second = plan_with_keys(
            first.document.as_deref(),
            &first.owned,
            &[],
            &[server("new")],
        )
        .expect("second");
        assert_eq!(
            at(&second.document, "/mcp/servers/igris/command/0"),
            json!("new")
        );
        let removed =
            plan_with_keys(second.document.as_deref(), &second.owned, &[], &[]).expect("removed");
        assert_eq!(at(&removed.document, "/mcp/servers/igris"), Value::Null);
        assert!(removed.owned.keys.is_empty());
        assert_eq!(removed.removed, [server("new").value]);
    }

    #[test]
    fn an_owned_key_edited_by_someone_is_released_not_removed() {
        let first =
            plan_with_keys(None, &Owned::default(), &[], &[server("igris")]).expect("first");
        let edited = r#"{"mcp":{"servers":{"igris":{"type":"local","command":["edited"]}}}}"#;
        let plan = plan_with_keys(Some(edited), &first.owned, &[], &[]).expect("plan");
        assert_eq!(
            at(&plan.document, "/mcp/servers/igris/command/0"),
            json!("edited")
        );
        assert!(plan.owned.keys.is_empty() && plan.changes_nothing());
    }

    #[test]
    fn a_missing_document_receives_the_generated_entries() {
        let plan = plan(None, &Owned::default(), &[deny(&["Read(//c/x/**)"])]).expect("plan");
        assert_eq!(
            at(&plan.document, "/permissions/deny"),
            json!(["Read(//c/x/**)"])
        );
        assert_eq!(
            plan.owned.lists["permissions.deny"],
            vec![json!("Read(//c/x/**)")]
        );
        assert_eq!(plan.added, vec![json!("Read(//c/x/**)")]);
    }

    #[test]
    fn other_keys_and_entries_written_by_a_person_are_kept() {
        let current =
            r#"{"model":"opus","permissions":{"allow":["Bash(ls *)"],"deny":["Read(./secret)"]}}"#;
        let plan = plan(
            Some(current),
            &Owned::default(),
            &[deny(&["Read(//c/x/**)"])],
        )
        .expect("plan");
        assert_eq!(at(&plan.document, "/model"), json!("opus"));
        assert_eq!(
            at(&plan.document, "/permissions/allow"),
            json!(["Bash(ls *)"])
        );
        assert_eq!(
            at(&plan.document, "/permissions/deny"),
            json!(["Read(./secret)", "Read(//c/x/**)"])
        );
    }

    #[test]
    fn an_entry_igris_no_longer_generates_is_removed_but_a_person_s_entry_stays() {
        let current = r#"{"permissions":{"deny":["Read(./secret)","Read(//c/old/**)"]}}"#;
        let mut owned = Owned::default();
        owned
            .lists
            .insert("permissions.deny".into(), vec![json!("Read(//c/old/**)")]);
        let plan = plan(Some(current), &owned, &[]).expect("plan");
        assert_eq!(
            at(&plan.document, "/permissions/deny"),
            json!(["Read(./secret)"])
        );
        assert_eq!(plan.removed, vec![json!("Read(//c/old/**)")]);
        assert!(plan.owned.lists.is_empty());
    }

    #[test]
    fn an_entry_the_person_already_had_is_not_claimed_by_igris() {
        let current = r#"{"permissions":{"deny":["Read(x)"]}}"#;
        let plan = plan(Some(current), &Owned::default(), &[deny(&["Read(x)"])]).expect("plan");
        assert!(plan.owned.lists.is_empty());
        assert!(plan.changes_nothing());
    }

    #[test]
    fn applying_the_same_entries_twice_changes_nothing() {
        let wanted = [deny(&["Read(//c/x/**)"])];
        let first = plan(None, &Owned::default(), &wanted).expect("first");
        let second = plan(first.document.as_deref(), &first.owned, &wanted).expect("second");
        assert!(second.changes_nothing());
        assert_eq!(second.owned, first.owned);
    }

    #[test]
    fn object_entries_in_top_level_lists_are_supported() {
        let statement = json!({"action": "tool.use", "resource": "read:C:/x/*", "effect": "deny"});
        let current =
            r#"{"policies":[{"action":"provider.use","resource":"openai","effect":"deny"}]}"#;
        let plan = plan(
            Some(current),
            &Owned::default(),
            &[list(vec!["policies"], std::slice::from_ref(&statement))],
        )
        .expect("plan");
        assert_eq!(at(&plan.document, "/policies/1"), statement);
        assert_eq!(at(&plan.document, "/policies/0/resource"), json!("openai"));
    }

    #[test]
    fn malformed_documents_are_reported_instead_of_overwritten() {
        assert!(plan(Some("{not json"), &Owned::default(), &[]).is_err());
        assert!(plan(Some("[]"), &Owned::default(), &[]).is_err());
        assert!(
            plan(
                Some(r#"{"permissions":{"deny":"Read(x)"}}"#),
                &Owned::default(),
                &[deny(&["Read(y)"])]
            )
            .is_err()
        );
    }
}
