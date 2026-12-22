//! Merge of Igris-owned entries into JSON lists of a configuration document.

use crate::ManagedList;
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
}

impl Owned {
    /// Every entry of `self` and `other`, for the intermediate state record.
    pub fn union(&self, other: &Owned) -> Owned {
        let mut union = self.clone();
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
    let mut document = match current {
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

    let mut text = serde_json::to_string_pretty(&document)
        .map_err(|error| format!("cannot serialize: {error}"))?;
    text.push('\n');
    Ok(Plan {
        document: Some(text),
        owned: new_owned,
        added,
        removed,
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
