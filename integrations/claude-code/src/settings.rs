//! Merge of generated permission rules into a Claude Code settings file.
//!
//! Igris records the rules it added. A later merge replaces only those, so
//! rules a person wrote are never changed or removed.

use crate::rules::PermissionRules;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Rules Igris added to one settings file, kept in Igris's local state.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Owned {
    #[serde(default)]
    pub deny: Vec<String>,
    #[serde(default)]
    pub ask: Vec<String>,
}

/// The result of merging generated rules into a settings file.
#[derive(Debug)]
pub struct Plan {
    /// The new settings document, pretty-printed.
    pub settings: String,
    /// The rules Igris owns after the merge.
    pub owned: Owned,
    pub added: Vec<String>,
    pub removed: Vec<String>,
}

impl Plan {
    pub fn changes_nothing(&self) -> bool {
        self.added.is_empty() && self.removed.is_empty()
    }
}

/// Merges `generated` into the `current` settings document. Rules listed in
/// `owned` were added by Igris earlier and are replaced; every other rule
/// and setting is preserved.
pub fn plan(
    current: Option<&str>,
    owned: &Owned,
    generated: &PermissionRules,
) -> Result<Plan, String> {
    let mut document = match current {
        Some(text) => serde_json::from_str::<Value>(text)
            .map_err(|error| format!("settings are not valid JSON: {error}"))?,
        None => Value::Object(Default::default()),
    };
    let root = document
        .as_object_mut()
        .ok_or("settings must be a JSON object")?;
    let permissions = root
        .entry("permissions")
        .or_insert_with(|| Value::Object(Default::default()))
        .as_object_mut()
        .ok_or("settings `permissions` must be a JSON object")?;

    let mut added = Vec::new();
    let mut removed = Vec::new();
    let mut new_owned = Owned::default();
    for (key, previous, wanted, now_owned) in [
        ("deny", &owned.deny, &generated.deny, &mut new_owned.deny),
        ("ask", &owned.ask, &generated.ask, &mut new_owned.ask),
    ] {
        let existing = string_list(permissions.get(key), key)?;
        let mut merged: Vec<String> = existing
            .iter()
            .filter(|rule| !previous.contains(rule))
            .cloned()
            .collect();
        for rule in wanted {
            if !merged.contains(rule) {
                merged.push(rule.clone());
                now_owned.push(rule.clone());
            }
        }
        added.extend(
            merged
                .iter()
                .filter(|rule| !existing.contains(rule))
                .cloned(),
        );
        removed.extend(
            existing
                .iter()
                .filter(|rule| !merged.contains(rule))
                .cloned(),
        );
        if !merged.is_empty() || permissions.contains_key(key) {
            permissions.insert(
                key.to_owned(),
                Value::Array(merged.into_iter().map(Value::String).collect()),
            );
        }
    }
    if permissions.is_empty() {
        root.remove("permissions");
    }

    let mut settings = serde_json::to_string_pretty(&document)
        .map_err(|error| format!("cannot serialize settings: {error}"))?;
    settings.push('\n');
    Ok(Plan {
        settings,
        owned: new_owned,
        added,
        removed,
    })
}

fn string_list(value: Option<&Value>, key: &str) -> Result<Vec<String>, String> {
    let Some(value) = value else {
        return Ok(Vec::new());
    };
    value
        .as_array()
        .and_then(|items| {
            items
                .iter()
                .map(|item| item.as_str().map(str::to_owned))
                .collect::<Option<Vec<_>>>()
        })
        .ok_or_else(|| format!("settings `permissions.{key}` must be an array of strings"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn generated(deny: &[&str], ask: &[&str]) -> PermissionRules {
        PermissionRules {
            deny: deny.iter().map(|rule| rule.to_string()).collect(),
            ask: ask.iter().map(|rule| rule.to_string()).collect(),
        }
    }

    fn list(settings: &str, key: &str) -> Vec<String> {
        let value: Value = serde_json::from_str(settings).expect("valid JSON");
        value["permissions"][key]
            .as_array()
            .map(|items| {
                items
                    .iter()
                    .map(|item| item.as_str().expect("string").to_owned())
                    .collect()
            })
            .unwrap_or_default()
    }

    #[test]
    fn a_missing_settings_file_receives_the_generated_rules() {
        let plan = plan(
            None,
            &Owned::default(),
            &generated(&["Read(//c/x/**)"], &["Bash(git push*)"]),
        )
        .expect("plan");
        assert_eq!(list(&plan.settings, "deny"), vec!["Read(//c/x/**)"]);
        assert_eq!(list(&plan.settings, "ask"), vec!["Bash(git push*)"]);
        assert_eq!(plan.owned.deny, vec!["Read(//c/x/**)"]);
        assert_eq!(plan.added.len(), 2);
    }

    #[test]
    fn other_settings_and_rules_written_by_a_person_are_kept() {
        let current =
            r#"{"model":"opus","permissions":{"allow":["Bash(ls *)"],"deny":["Read(./secret)"]}}"#;
        let plan = plan(
            Some(current),
            &Owned::default(),
            &generated(&["Read(//c/x/**)"], &[]),
        )
        .expect("plan");
        let value: Value = serde_json::from_str(&plan.settings).expect("valid JSON");
        assert_eq!(value["model"], "opus");
        assert_eq!(list(&plan.settings, "allow"), vec!["Bash(ls *)"]);
        assert_eq!(
            list(&plan.settings, "deny"),
            vec!["Read(./secret)", "Read(//c/x/**)"]
        );
    }

    #[test]
    fn a_rule_igris_no_longer_generates_is_removed_but_a_person_s_rule_stays() {
        let current = r#"{"permissions":{"deny":["Read(./secret)","Read(//c/old/**)"]}}"#;
        let owned = Owned {
            deny: vec!["Read(//c/old/**)".to_owned()],
            ask: Vec::new(),
        };
        let plan = plan(Some(current), &owned, &generated(&[], &[])).expect("plan");
        assert_eq!(list(&plan.settings, "deny"), vec!["Read(./secret)"]);
        assert_eq!(plan.removed, vec!["Read(//c/old/**)"]);
        assert!(plan.owned.deny.is_empty());
    }

    #[test]
    fn a_rule_the_person_already_had_is_not_claimed_by_igris() {
        let current = r#"{"permissions":{"ask":["Bash(git push*)"]}}"#;
        let plan = plan(
            Some(current),
            &Owned::default(),
            &generated(&[], &["Bash(git push*)"]),
        )
        .expect("plan");
        assert!(plan.owned.ask.is_empty());
        assert!(plan.changes_nothing());
    }

    #[test]
    fn applying_the_same_rules_twice_changes_nothing() {
        let rules = generated(&["Read(//c/x/**)"], &["Bash(git push*)"]);
        let first = plan(None, &Owned::default(), &rules).expect("first");
        let second = plan(Some(&first.settings), &first.owned, &rules).expect("second");
        assert!(second.changes_nothing());
        assert_eq!(second.owned, first.owned);
    }

    #[test]
    fn malformed_settings_are_reported_instead_of_overwritten() {
        assert!(plan(Some("{not json"), &Owned::default(), &generated(&[], &[])).is_err());
        assert!(
            plan(
                Some(r#"{"permissions":{"deny":"Read(x)"}}"#),
                &Owned::default(),
                &generated(&[], &[])
            )
            .is_err()
        );
        assert!(plan(Some("[]"), &Owned::default(), &generated(&[], &[])).is_err());
    }
}
