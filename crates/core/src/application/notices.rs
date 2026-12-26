//! Harness notices (spec 0025 R4): short lines, each with the action that
//! settles it, that a harness shows the person when a session starts. They
//! come from what the daemon found in the background (its problems and its
//! doctor run) and from what the session-start hook sees itself. A notice
//! is shown again only when its text changed or a day has passed, and
//! `igris notices mute ID` hides it until it changes.

use crate::application::problems::Problem;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// How long a notice shown once stays quiet, in seconds.
pub const QUIET_FOR: u64 = 24 * 60 * 60;

/// One notice: what is wrong or unfinished, and what to do.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Notice {
    /// Stable while the notice says the same thing.
    pub id: String,
    pub text: String,
}

impl Notice {
    pub fn new(id: impl Into<String>, text: impl Into<String>) -> Self {
        Notice {
            id: id.into(),
            text: text.into(),
        }
    }
}

/// What was shown and what is muted, kept in the state folder.
#[derive(Debug, Default, Serialize, Deserialize)]
struct Record {
    /// Each notice shown: its text then, and when (Unix seconds).
    #[serde(default)]
    shown: BTreeMap<String, (String, u64)>,
    /// Each muted notice, with the text it had when muted.
    #[serde(default)]
    muted: BTreeMap<String, String>,
}

fn record_path(state_dir: &Path) -> PathBuf {
    state_dir.join("notices.json")
}

/// Where the daemon keeps its last background doctor run.
pub fn doctor_path(state_dir: &Path) -> PathBuf {
    state_dir.join("doctor.json")
}

fn load(state_dir: &Path) -> Record {
    std::fs::read_to_string(record_path(state_dir))
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

fn save(state_dir: &Path, record: &Record) -> Result<(), String> {
    write(
        &record_path(state_dir),
        &serde_json::to_string_pretty(record).map_err(|e| e.to_string())?,
    )
}

fn write(file: &Path, text: &str) -> Result<(), String> {
    if let Some(parent) = file.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|error| format!("cannot create {}: {error}", parent.display()))?;
    }
    std::fs::write(file, text).map_err(|error| format!("cannot write {}: {error}", file.display()))
}

/// Keeps a doctor report (`igris doctor --json`) for the hooks to read.
pub fn save_doctor(state_dir: &Path, report: &Value) -> Result<(), String> {
    write(&doctor_path(state_dir), &report.to_string())
}

/// The problems the daemon keeps, as notices.
pub fn from_problems(problems: &[Problem]) -> Vec<Notice> {
    problems
        .iter()
        .map(|problem| {
            let message = problem
                .message
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ");
            Notice::new(problem.id.clone(), format!("{message}; {}", problem.fix))
        })
        .collect()
}

/// The last background doctor run's problems and notices. Its
/// "background" group repeats the problems, which come on their own.
pub fn from_doctor(state_dir: &Path) -> Vec<Notice> {
    let Some(report) = std::fs::read_to_string(doctor_path(state_dir))
        .ok()
        .and_then(|text| serde_json::from_str::<Value>(&text).ok())
    else {
        return Vec::new();
    };
    report["findings"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|finding| matches!(finding["severity"].as_str(), Some("problem" | "notice")))
        .filter(|finding| finding["scope"].as_str() != Some("background"))
        .filter_map(|finding| {
            let message = finding["message"].as_str()?;
            let text = match finding["harness"].as_str() {
                Some(harness) => format!("{harness}: {message}"),
                None => message.to_owned(),
            };
            Some(Notice::new(format!("doctor-{}", short_hash(&text)), text))
        })
        .collect()
}

/// Eight hex digits of a stable hash (FNV-1a): a doctor finding has no id
/// of its own, and a new text is a new notice.
fn short_hash(text: &str) -> String {
    let mut hash: u32 = 0x811c_9dc5;
    for byte in text.bytes() {
        hash ^= u32::from(byte);
        hash = hash.wrapping_mul(0x0100_0193);
    }
    format!("{hash:08x}")
}

/// Every notice for a session here: the daemon's problems and doctor
/// run, a missing workspace, ideas waiting for review, and the checkout
/// the session works in when no project of the registry covers it.
pub fn gather(
    state_dir: &Path,
    registry: Option<&crate::domain::registry::Registry>,
    unregistered: Option<&Path>,
) -> Vec<Notice> {
    let mut found = from_problems(&crate::application::problems::load(state_dir));
    found.extend(from_doctor(state_dir));
    match registry.and_then(|registry| registry.space_root()) {
        None => found.push(Notice::new(
            "setup:workspace",
            "no Igris workspace on this machine yet, so harnesses get no shared rules or context: `igris space start` creates or joins one",
        )),
        Some(root) => {
            let waiting = crate::application::ideas::list(root)
                .unwrap_or_default()
                .iter()
                .filter(|idea| idea.status == "review")
                .count();
            if waiting > 0 {
                let count = match waiting {
                    1 => "1 idea waits".to_owned(),
                    n => format!("{n} ideas wait"),
                };
                found.push(Notice::new(
                    "ideas:review",
                    format!("{count} for review: `igris idea list`"),
                ));
            }
        }
    }
    if let Some(checkout) = unregistered {
        let parent = checkout.parent().unwrap_or(checkout);
        found.push(Notice::new(
            format!("setup:checkout:{}", checkout.display().to_string().replace('\\', "/")),
            format!(
                "this checkout is not an Igris project, so its sessions get no context: `igris space start --projects {}` adds it",
                parent.display().to_string().replace('\\', "/")
            ),
        ));
    }
    found
}

/// The texts of `due` for the package's Notices section: the daemon's
/// problems are left out, the package lists them in their own section.
pub fn for_package(state_dir: &Path, due: &[Notice]) -> Vec<String> {
    let problems = crate::application::problems::load(state_dir);
    due.iter()
        .filter(|notice| !problems.iter().any(|problem| problem.id == notice.id))
        .map(|notice| notice.text.clone())
        .collect()
}

/// Notices a message lists; the others are counted.
const MESSAGE_LINES: usize = 5;

/// The message a harness shows the person: the notices due, at most
/// five, and how to see or hide them.
pub fn message(due: &[Notice]) -> String {
    let mut text = "Igris:".to_owned();
    for notice in due.iter().take(MESSAGE_LINES) {
        text.push_str(&format!("\n- {}", notice.text));
    }
    if due.len() > MESSAGE_LINES {
        text.push_str(&format!("\n- and {} more", due.len() - MESSAGE_LINES));
    }
    text.push_str(
        "\n`igris notices` lists them; `igris notices mute ID` hides one until it changes.",
    );
    text
}

/// The notices to show now, recorded as shown: not muted with the same
/// text, and new, changed, or last shown a day ago.
pub fn due(state_dir: &Path, notices: &[Notice], now: u64) -> Result<Vec<Notice>, String> {
    let mut record = load(state_dir);
    let due: Vec<Notice> = notices
        .iter()
        .filter(|notice| record.muted.get(&notice.id) != Some(&notice.text))
        .filter(|notice| match record.shown.get(&notice.id) {
            Some((text, at)) => text != &notice.text || now.saturating_sub(*at) >= QUIET_FOR,
            None => true,
        })
        .cloned()
        .collect();
    if !due.is_empty() {
        for notice in &due {
            record
                .shown
                .insert(notice.id.clone(), (notice.text.clone(), now));
        }
        save(state_dir, &record)?;
    }
    Ok(due)
}

/// Every notice, and whether it is muted.
pub fn listed(state_dir: &Path, notices: &[Notice]) -> Vec<(Notice, bool)> {
    let record = load(state_dir);
    notices
        .iter()
        .map(|notice| {
            let muted = record.muted.get(&notice.id) == Some(&notice.text);
            (notice.clone(), muted)
        })
        .collect()
}

/// Mutes notice `id` until its text changes; an error names an unknown id.
pub fn mute(state_dir: &Path, notices: &[Notice], id: &str) -> Result<(), String> {
    let notice = notices
        .iter()
        .find(|notice| notice.id == id)
        .ok_or_else(|| format!("no notice `{id}` now; `igris notices` lists them"))?;
    let mut record = load(state_dir);
    record.muted.insert(notice.id.clone(), notice.text.clone());
    save(state_dir, &record)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("igris-notices-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn a_notice_is_shown_again_only_when_it_changed_or_a_day_passed() {
        let state = scratch("due");
        let first = [Notice::new("a", "do this"), Notice::new("b", "do that")];
        assert_eq!(due(&state, &first, 1000).expect("due").len(), 2);
        assert!(due(&state, &first, 2000).expect("same day").is_empty());
        let changed = [Notice::new("a", "do this now"), Notice::new("b", "do that")];
        assert_eq!(
            due(&state, &changed, 3000).expect("changed"),
            [Notice::new("a", "do this now")]
        );
        let later = due(&state, &changed, 1000 + QUIET_FOR).expect("a day later");
        assert_eq!(later, [Notice::new("b", "do that")]);
        let _ = std::fs::remove_dir_all(&state);
    }

    #[test]
    fn a_muted_notice_stays_hidden_until_it_changes() {
        let state = scratch("mute");
        let now = [Notice::new("a", "do this")];
        assert!(mute(&state, &now, "nope").is_err());
        mute(&state, &now, "a").expect("mute");
        assert!(due(&state, &now, 1).expect("muted").is_empty());
        assert_eq!(listed(&state, &now), [(Notice::new("a", "do this"), true)]);
        let changed = [Notice::new("a", "do this differently")];
        assert_eq!(due(&state, &changed, 2).expect("changed").len(), 1);
        assert!(!listed(&state, &changed)[0].1);
        let _ = std::fs::remove_dir_all(&state);
    }

    #[test]
    fn the_doctor_s_problems_and_notices_become_notices_without_the_background_group() {
        let state = scratch("doctor");
        assert!(from_doctor(&state).is_empty());
        let report = serde_json::json!({"findings": [
            {"severity": "ok", "scope": "daemon", "harness": null, "message": "running"},
            {"severity": "problem", "scope": "harnesses", "harness": "codex", "message": "`codex --version` failed"},
            {"severity": "notice", "scope": "daemon", "harness": null, "message": "not running; `igris daemon start` starts it"},
            {"severity": "problem", "scope": "background", "harness": null, "message": "a conflict"},
            {"severity": "gap", "scope": "app", "harness": "codex", "message": "not enforced"},
        ]});
        save_doctor(&state, &report).expect("save");
        let found = from_doctor(&state);
        let texts: Vec<&str> = found.iter().map(|notice| notice.text.as_str()).collect();
        assert_eq!(
            texts,
            [
                "codex: `codex --version` failed",
                "not running; `igris daemon start` starts it"
            ]
        );
        assert!(found[0].id.starts_with("doctor-") && found[0].id != found[1].id);
        assert_eq!(from_doctor(&state)[0].id, found[0].id, "stable");
        let _ = std::fs::remove_dir_all(&state);
    }

    #[test]
    fn a_machine_without_a_workspace_or_a_checkout_outside_the_registry_is_a_notice() {
        let state = scratch("gather");
        let ids = |found: Vec<Notice>| {
            found
                .into_iter()
                .map(|notice| notice.id)
                .collect::<Vec<_>>()
        };
        assert_eq!(ids(gather(&state, None, None)), ["setup:workspace"]);
        let found = gather(&state, None, Some(Path::new("C:/code/app")));
        assert_eq!(found[1].id, "setup:checkout:C:/code/app");
        assert!(
            found[1]
                .text
                .contains("`igris space start --projects C:/code`"),
            "{}",
            found[1].text
        );
        crate::application::problems::replace(
            &state,
            "workspace:",
            vec![Problem::new("workspace:round", "a conflict", "fix")],
            "t",
        )
        .expect("problems");
        assert_eq!(
            ids(gather(&state, None, None)),
            ["workspace:round", "setup:workspace"]
        );
        let _ = std::fs::remove_dir_all(&state);
    }

    #[test]
    fn the_message_lists_five_notices_and_counts_the_rest() {
        let due: Vec<Notice> = (1..=7)
            .map(|n| Notice::new(format!("n{n}"), format!("do {n}")))
            .collect();
        let text = message(&due);
        assert!(text.starts_with("Igris:\n- do 1\n"), "{text}");
        assert!(text.contains("- do 5\n- and 2 more\n"), "{text}");
        assert!(!text.contains("do 6"), "{text}");
        assert!(
            text.ends_with("`igris notices mute ID` hides one until it changes."),
            "{text}"
        );
    }

    #[test]
    fn the_package_section_leaves_out_the_problems_it_lists_already() {
        let state = scratch("package");
        crate::application::problems::replace(
            &state,
            "workspace:",
            vec![Problem::new("workspace:round", "a conflict", "fix")],
            "t",
        )
        .expect("problems");
        let due = [
            Notice::new("workspace:round", "a conflict; fix"),
            Notice::new("daemon:stopped", "start it"),
        ];
        assert_eq!(for_package(&state, &due), ["start it"]);
        let _ = std::fs::remove_dir_all(&state);
    }

    #[test]
    fn ideas_waiting_for_review_are_one_notice() {
        let state = scratch("ideas");
        let root = state.join("space");
        crate::application::space::init(
            &root,
            crate::domain::space::WorkspaceKind::Personal,
            "Doni",
        )
        .expect("init");
        let registry_path = state.join("registry.toml");
        std::fs::write(
            &registry_path,
            format!(
                "schema_version = 1\n[machine]\nid = \"m\"\nos = \"windows\"\n[control_plane]\nremote = \"r\"\nrevision = \"main\"\n[workspace]\npath = '{}'\n",
                root.display()
            ),
        )
        .expect("registry");
        let registry = crate::application::registry::load(&registry_path).expect("load");
        assert!(gather(&state, Some(&registry), None).is_empty());
        for title in ["one", "two"] {
            crate::application::ideas::add(
                &root,
                title,
                "text",
                &crate::domain::space::Scope::All,
                "me",
                "2026-12-26",
            )
            .expect("idea");
        }
        assert_eq!(
            gather(&state, Some(&registry), None),
            [Notice::new(
                "ideas:review",
                "2 ideas wait for review: `igris idea list`"
            )]
        );
        let _ = std::fs::remove_dir_all(&state);
    }

    #[test]
    fn problems_become_notices_with_their_fix() {
        let problem = Problem::new(
            "workspace:round",
            "a conflict\nhere",
            "run `igris space sync`",
        );
        assert_eq!(
            from_problems(&[problem]),
            [Notice::new(
                "workspace:round",
                "a conflict here; run `igris space sync`"
            )]
        );
    }
}
