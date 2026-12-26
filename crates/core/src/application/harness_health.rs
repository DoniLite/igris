//! The last outcome of each harness on this node (spec 0026 F2): a small
//! JSON file beside the tasks. A failure that blocks keeps the harness, or
//! one of its profiles, out of what the node offers until a later run of
//! it succeeds or the person clears it.

use crate::domain::harness_health::{self, Failure};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::Path;

/// One failure on record.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Record {
    pub harness: String,
    /// The profile the run used, for a refused model; `None` for the
    /// harness as a whole.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    pub failure: Failure,
    pub at: String,
    /// The line that showed it, already redacted like the task's log.
    pub message: String,
    pub hint: String,
}

/// The file beside the registry (and the tasks folder) holding them.
pub fn beside(registry_path: &Path) -> std::path::PathBuf {
    registry_path
        .parent()
        .unwrap_or(Path::new("."))
        .join("harness-health.json")
}

/// The records kept at `path`; none when it is missing or unreadable.
pub fn load(path: &Path) -> Vec<Record> {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

fn save(path: &Path, records: &[Record]) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|error| format!("cannot create {}: {error}", parent.display()))?;
    }
    let text = serde_json::to_string_pretty(records).map_err(|error| error.to_string())?;
    std::fs::write(path, text).map_err(|error| format!("cannot write {}: {error}", path.display()))
}

/// Records the outcome of a run of `harness` with `model`: `None` for a
/// success, which clears its harness-wide failures and the refusal of that
/// same model; a model refusal is kept for that model, anything else for
/// the harness as a whole, replacing the previous one.
pub fn record(
    path: &Path,
    harness: &str,
    model: Option<&str>,
    outcome: Option<(Failure, String)>,
    at: &str,
) -> Result<(), String> {
    let mut records = load(path);
    let before = records.clone();
    match outcome {
        None => records.retain(|known| {
            known.harness != harness
                || (known.failure == Failure::Model && known.model.as_deref() != model)
        }),
        Some((failure, message)) => {
            let model = (failure == Failure::Model)
                .then(|| model.map(str::to_owned))
                .flatten();
            records.retain(|known| {
                known.harness != harness
                    || (known.failure == Failure::Model) != (failure == Failure::Model)
                    || known.model != model
            });
            records.push(Record {
                harness: harness.to_owned(),
                hint: harness_health::hint(harness, failure, model.as_deref()),
                model,
                failure,
                at: at.to_owned(),
                message,
            });
        }
    }
    if records == before {
        return Ok(());
    }
    save(path, &records)
}

/// Forgets the failures of `harness`; whether there were any.
pub fn clear(path: &Path, harness: &str) -> Result<bool, String> {
    let mut records = load(path);
    let before = records.len();
    records.retain(|known| known.harness != harness);
    if records.len() == before {
        return Ok(false);
    }
    save(path, &records)?;
    Ok(true)
}

/// What a node offers once blocking failures are taken out: a harness
/// whose last run failed for its login, its install, or its default model
/// is left out, and so is a profile its account refused.
/// One line per harness problem in a node's answer (`"health"`): a
/// login, model, quota or install failure with what to do. An ordinary
/// failed run says nothing about the harness, so it is left out, and so
/// is an entry this version cannot read.
pub fn lines(records: &serde_json::Value) -> Vec<String> {
    records
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|value| serde_json::from_value::<Record>(value.clone()).ok())
        .filter(|record| record.failure != Failure::Other)
        .map(|record| line(&record))
        .collect()
}

/// How a failure on record reads: which harness (and profile), what
/// failed, when, the line that showed it, and what to do.
pub fn line(record: &Record) -> String {
    let which = match &record.model {
        Some(model) => format!("{} with `{model}`", record.harness),
        None => record.harness.clone(),
    };
    let mut line = format!(
        "{which}: last run failed, {} ({}): {}",
        record.failure.describe(),
        record.at,
        record.message
    );
    if !record.hint.is_empty() {
        line.push_str(&format!("; {}", record.hint));
    }
    line
}

pub fn usable(
    mut offers: BTreeMap<String, Vec<String>>,
    records: &[Record],
) -> BTreeMap<String, Vec<String>> {
    for known in records.iter().filter(|known| known.failure.blocks()) {
        match &known.model {
            None => {
                offers.remove(&known.harness);
            }
            Some(model) => {
                if let Some(profiles) = offers.get_mut(&known.harness) {
                    profiles.retain(|profile| profile != model);
                }
            }
        }
    }
    offers
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("igris-health-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir.join("harness-health.json")
    }

    #[test]
    fn a_success_clears_harness_failures_and_the_same_model_only() {
        let path = scratch("record");
        record(
            &path,
            "codex",
            None,
            Some((Failure::Auth, "not logged in".into())),
            "t1",
        )
        .expect("auth");
        record(
            &path,
            "codex",
            Some("quick"),
            Some((Failure::Model, "model_not_found".into())),
            "t2",
        )
        .expect("model");
        record(
            &path,
            "claude-code",
            None,
            Some((Failure::Install, "crash".into())),
            "t3",
        )
        .expect("install");
        assert_eq!(load(&path).len(), 3);
        assert_eq!(load(&path)[1].model.as_deref(), Some("quick"));
        assert!(load(&path)[0].hint.contains("codex login"));

        record(&path, "codex", Some("code"), None, "t4").expect("success");
        let left = load(&path);
        assert_eq!(left.len(), 2, "{left:?}");
        assert!(
            left.iter()
                .any(|known| known.model.as_deref() == Some("quick"))
        );
        record(&path, "codex", Some("quick"), None, "t5").expect("success");
        assert!(
            load(&path)
                .iter()
                .all(|known| known.harness == "claude-code")
        );
        assert!(clear(&path, "claude-code").expect("clear"));
        assert!(!clear(&path, "claude-code").expect("again"));
        assert!(load(&path).is_empty());
        let _ = std::fs::remove_dir_all(path.parent().expect("dir"));
    }

    #[test]
    fn a_new_harness_failure_replaces_the_previous_one() {
        let path = scratch("replace");
        record(
            &path,
            "hermes",
            None,
            Some((Failure::Install, "crash".into())),
            "t1",
        )
        .expect("one");
        record(
            &path,
            "hermes",
            None,
            Some((Failure::Auth, "no access token".into())),
            "t2",
        )
        .expect("two");
        let left = load(&path);
        assert_eq!(left.len(), 1);
        assert_eq!(left[0].failure, Failure::Auth);
        let _ = std::fs::remove_dir_all(path.parent().expect("dir"));
    }

    #[test]
    fn blocking_failures_are_taken_out_of_the_offers() {
        let offers: BTreeMap<String, Vec<String>> = [
            ("claude-code".to_owned(), vec!["quick".to_owned()]),
            (
                "codex".to_owned(),
                vec!["code".to_owned(), "quick".to_owned()],
            ),
            ("hermes".to_owned(), vec![]),
        ]
        .into_iter()
        .collect();
        let at = |harness: &str, model: Option<&str>, failure| Record {
            harness: harness.to_owned(),
            model: model.map(str::to_owned),
            failure,
            at: "t".to_owned(),
            message: String::new(),
            hint: String::new(),
        };
        let records = [
            at("claude-code", None, Failure::Auth),
            at("codex", Some("quick"), Failure::Model),
            at("hermes", None, Failure::Quota),
        ];
        let usable = usable(offers, &records);
        assert!(!usable.contains_key("claude-code"));
        assert_eq!(usable["codex"], ["code"]);
        assert!(
            usable.contains_key("hermes"),
            "a quota failure does not block"
        );
    }
}
