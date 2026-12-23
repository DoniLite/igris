//! Session records: living handoff documents a harness keeps current as
//! work evolves, so another harness can resume.
//!
//! Every update is partial. History (`done`, `decisions`) accumulates;
//! current state (`title`, `goal`, `status`, `next_steps`,
//! `open_questions`, `notes`) is replaced when given.

use serde::{Deserialize, Serialize};

/// Accumulated lists keep at most this many items.
pub const HISTORY_LIMIT: usize = 100;
/// Changed files listed in a record; the rest is counted.
pub const CHANGED_FILES_LIMIT: usize = 50;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    InProgress,
    Blocked,
    Done,
}

impl Status {
    pub fn parse(text: &str) -> Result<Self, String> {
        match text {
            "in_progress" => Ok(Status::InProgress),
            "blocked" => Ok(Status::Blocked),
            "done" => Ok(Status::Done),
            _ => Err(format!(
                "status must be in_progress, blocked, or done, not `{text}`"
            )),
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Status::InProgress => "in_progress",
            Status::Blocked => "blocked",
            Status::Done => "done",
        }
    }
}

/// A partial update sent by the agent. Absent fields leave the record as is.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SessionUpdate {
    pub title: Option<String>,
    pub goal: Option<String>,
    pub status: Option<Status>,
    pub done: Vec<String>,
    pub decisions: Vec<String>,
    pub next_steps: Option<Vec<String>>,
    pub open_questions: Option<Vec<String>>,
    pub notes: Option<String>,
}

/// Facts Igris computes itself; refreshed on every update.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SessionFacts {
    pub harness: String,
    pub project: String,
    pub organization: String,
    #[serde(default)]
    pub branch: Option<String>,
    #[serde(default)]
    pub start_commit: Option<String>,
    #[serde(default)]
    pub current_commit: Option<String>,
    #[serde(default)]
    pub changed_files: Vec<String>,
    #[serde(default)]
    pub changed_files_total: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SessionRecord {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub goal: String,
    pub status: Status,
    #[serde(default)]
    pub done: Vec<String>,
    #[serde(default)]
    pub decisions: Vec<String>,
    #[serde(default)]
    pub next_steps: Vec<String>,
    #[serde(default)]
    pub open_questions: Vec<String>,
    #[serde(default)]
    pub notes: String,
    pub created: String,
    pub updated: String,
    pub updates: u32,
    pub facts: SessionFacts,
}

impl SessionUpdate {
    /// Checks size limits and secret-like values, naming the field.
    pub fn validate(&self) -> Result<(), String> {
        check_text("title", self.title.as_deref(), 80)?;
        check_text("goal", self.goal.as_deref(), 300)?;
        check_text("notes", self.notes.as_deref(), 2_000)?;
        check_list("done", &self.done, 15, 200)?;
        check_list("decisions", &self.decisions, 10, 300)?;
        check_list(
            "next_steps",
            self.next_steps.as_deref().unwrap_or_default(),
            10,
            200,
        )?;
        check_list(
            "open_questions",
            self.open_questions.as_deref().unwrap_or_default(),
            10,
            200,
        )
    }
}

impl SessionRecord {
    pub fn new(id: &str, facts: SessionFacts, now: &str) -> Self {
        SessionRecord {
            id: id.to_owned(),
            title: String::new(),
            goal: String::new(),
            status: Status::InProgress,
            done: Vec::new(),
            decisions: Vec::new(),
            next_steps: Vec::new(),
            open_questions: Vec::new(),
            notes: String::new(),
            created: now.to_owned(),
            updated: now.to_owned(),
            updates: 0,
            facts,
        }
    }

    /// Applies a validated partial update and refreshed facts.
    pub fn apply(&mut self, update: &SessionUpdate, facts: SessionFacts, now: &str) {
        if let Some(title) = &update.title {
            self.title = title.clone();
        }
        if let Some(goal) = &update.goal {
            self.goal = goal.clone();
        }
        if let Some(status) = update.status {
            self.status = status;
        }
        if let Some(next_steps) = &update.next_steps {
            self.next_steps = next_steps.clone();
        }
        if let Some(open_questions) = &update.open_questions {
            self.open_questions = open_questions.clone();
        }
        if let Some(notes) = &update.notes {
            self.notes = notes.clone();
        }
        append(&mut self.done, &update.done);
        append(&mut self.decisions, &update.decisions);
        self.facts = facts;
        self.updated = now.to_owned();
        self.updates += 1;
    }

    /// The title to display: the given one, else the goal, else the id.
    pub fn display_title(&self) -> &str {
        [&self.title, &self.goal]
            .into_iter()
            .find(|text| !text.is_empty())
            .map_or(self.id.as_str(), String::as_str)
    }
}

/// Builds a session id: `<YYYYMMDD-HHMMSS>-<harness>-<4 hex>`. The harness
/// name is reduced to lowercase letters, digits, and `-`.
pub fn session_id(timestamp: &str, harness: &str, random: u16) -> String {
    let digits: String = timestamp.chars().filter(char::is_ascii_digit).collect();
    let (date, time) = digits.split_at(digits.len().min(8));
    let time = &time[..time.len().min(6)];
    let mut name = String::new();
    for character in harness.trim().chars() {
        if character.is_ascii_alphanumeric() {
            name.push(character.to_ascii_lowercase());
        } else if !name.ends_with('-') {
            name.push('-');
        }
    }
    let name = name.trim_matches('-');
    let name = if name.is_empty() { "unknown" } else { name };
    format!("{date}-{time}-{name}-{random:04x}")
}

/// Returns true for text that looks like a credential.
/// Whether `word` is a URL carrying a password: `scheme://user:pass@host`.
fn url_with_password(word: &str) -> bool {
    let Some((_, rest)) = word.split_once("://") else {
        return false;
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    authority
        .rsplit_once('@')
        .and_then(|(user, _)| user.split_once(':'))
        .is_some_and(|(_, password)| !password.is_empty())
}

pub fn looks_like_secret(text: &str) -> bool {
    if text.contains("-----BEGIN") && text.contains("PRIVATE KEY") {
        return true;
    }
    if text.split_whitespace().any(url_with_password) {
        return true;
    }
    text.split(|character: char| {
        !(character.is_ascii_alphanumeric() || matches!(character, '-' | '_'))
    })
    .any(|word| {
        let long = |prefix: &str, min: usize| word.starts_with(prefix) && word.len() >= min;
        long("sk-", 20)
            || ["ghp_", "gho_", "ghu_", "ghs_", "ghr_"]
                .iter()
                .any(|prefix| long(prefix, 30))
            || long("github_pat_", 30)
            || long("glpat-", 20)
            || ["xoxb-", "xoxp-", "xoxa-", "xoxr-", "xoxs-"]
                .iter()
                .any(|prefix| long(prefix, 15))
            || (word.len() == 20
                && word.starts_with("AKIA")
                && word
                    .chars()
                    .all(|character| character.is_ascii_uppercase() || character.is_ascii_digit()))
    })
}

fn append(history: &mut Vec<String>, items: &[String]) {
    for item in items {
        if !history.contains(item) {
            history.push(item.clone());
        }
    }
    if history.len() > HISTORY_LIMIT {
        history.drain(..history.len() - HISTORY_LIMIT);
    }
}

fn check_text(field: &str, text: Option<&str>, limit: usize) -> Result<(), String> {
    let Some(text) = text else {
        return Ok(());
    };
    if text.chars().count() > limit {
        return Err(format!(
            "`{field}` is longer than {limit} characters; shorten it"
        ));
    }
    if looks_like_secret(text) {
        return Err(format!(
            "`{field}` contains a value that looks like a credential; remove it"
        ));
    }
    Ok(())
}

fn check_list(field: &str, items: &[String], count: usize, limit: usize) -> Result<(), String> {
    if items.len() > count {
        return Err(format!("`{field}` has more than {count} items; send fewer"));
    }
    items
        .iter()
        .try_for_each(|item| check_text(field, Some(item), limit))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn facts() -> SessionFacts {
        SessionFacts {
            harness: "claude-code".into(),
            project: "app".into(),
            organization: "Gurren".into(),
            ..SessionFacts::default()
        }
    }

    fn record() -> SessionRecord {
        SessionRecord::new(
            "20261222-101500-claude-code-ab12",
            facts(),
            "2026-12-22T10:15:00Z",
        )
    }

    fn texts(items: &[&str]) -> Vec<String> {
        items.iter().map(|item| item.to_string()).collect()
    }

    #[test]
    fn history_accumulates_across_updates() {
        let mut record = record();
        let first = SessionUpdate {
            done: texts(&["wrote the parser"]),
            decisions: texts(&["keep TOML"]),
            ..SessionUpdate::default()
        };
        let second = SessionUpdate {
            done: texts(&["wrote the parser", "added tests"]),
            ..SessionUpdate::default()
        };
        record.apply(&first, facts(), "t1");
        record.apply(&second, facts(), "t2");
        assert_eq!(record.done, texts(&["wrote the parser", "added tests"]));
        assert_eq!(record.decisions, texts(&["keep TOML"]));
        assert_eq!(record.updates, 2);
        assert_eq!(record.updated, "t2");
        assert_eq!(record.created, "2026-12-22T10:15:00Z");
    }

    #[test]
    fn current_state_is_replaced_only_when_given() {
        let mut record = record();
        record.apply(
            &SessionUpdate {
                goal: Some("ship S1".into()),
                next_steps: Some(texts(&["write tests"])),
                open_questions: Some(texts(&["where is memory?"])),
                status: Some(Status::Blocked),
                ..SessionUpdate::default()
            },
            facts(),
            "t1",
        );
        record.apply(
            &SessionUpdate {
                next_steps: Some(texts(&["implement"])),
                ..SessionUpdate::default()
            },
            facts(),
            "t2",
        );
        assert_eq!(record.goal, "ship S1");
        assert_eq!(record.next_steps, texts(&["implement"]));
        assert_eq!(record.open_questions, texts(&["where is memory?"]));
        assert_eq!(record.status, Status::Blocked);
    }

    #[test]
    fn facts_are_refreshed_on_every_update() {
        let mut record = record();
        let mut refreshed = facts();
        refreshed.current_commit = Some("abc1234".into());
        record.apply(&SessionUpdate::default(), refreshed, "t1");
        assert_eq!(record.facts.current_commit.as_deref(), Some("abc1234"));
    }

    #[test]
    fn accumulated_history_keeps_the_latest_items() {
        let mut record = record();
        for batch in 0..11 {
            let done = (0..10).map(|item| format!("item {batch}-{item}")).collect();
            record.apply(
                &SessionUpdate {
                    done,
                    ..SessionUpdate::default()
                },
                facts(),
                "t",
            );
        }
        assert_eq!(record.done.len(), HISTORY_LIMIT);
        assert_eq!(record.done.last().unwrap(), "item 10-9");
        assert_eq!(record.done.first().unwrap(), "item 1-0");
    }

    #[test]
    fn the_display_title_falls_back_to_the_goal_then_the_id() {
        let mut record = record();
        assert_eq!(record.display_title(), "20261222-101500-claude-code-ab12");
        record.goal = "ship S1".into();
        assert_eq!(record.display_title(), "ship S1");
        record.title = "Session store".into();
        assert_eq!(record.display_title(), "Session store");
    }

    #[test]
    fn a_field_over_its_limit_is_rejected_by_name() {
        let update = SessionUpdate {
            title: Some("x".repeat(81)),
            ..SessionUpdate::default()
        };
        assert!(update.validate().unwrap_err().contains("title"));
        let update = SessionUpdate {
            done: vec!["x".into(); 16],
            ..SessionUpdate::default()
        };
        assert!(update.validate().unwrap_err().contains("done"));
        let update = SessionUpdate {
            decisions: vec!["x".repeat(301)],
            ..SessionUpdate::default()
        };
        assert!(update.validate().unwrap_err().contains("decisions"));
    }

    #[test]
    fn a_secret_like_value_is_rejected_by_field() {
        let update = SessionUpdate {
            notes: Some("token ghp_abcdefghijklmnopqrstuvwxyz0123456789".into()),
            ..SessionUpdate::default()
        };
        assert!(update.validate().unwrap_err().contains("notes"));
    }

    #[test]
    fn a_valid_update_passes() {
        let update = SessionUpdate {
            title: Some("Session store".into()),
            done: texts(&["wrote it"]),
            ..SessionUpdate::default()
        };
        assert!(update.validate().is_ok());
    }

    #[test]
    fn secret_detection_covers_common_credential_shapes() {
        assert!(looks_like_secret("-----BEGIN OPENSSH PRIVATE KEY-----"));
        assert!(looks_like_secret("key sk-proj-abcdefghijklmnopqrstu"));
        assert!(looks_like_secret("github_pat_11ABCDEFG0123456789_abcdef"));
        assert!(looks_like_secret("AKIAIOSFODNN7EXAMPLE"));
        assert!(looks_like_secret("xoxb-123456789012-abcdefghij"));
        assert!(!looks_like_secret("ask the user before pushing"));
        assert!(!looks_like_secret("risk: skip tests"));
        assert!(looks_like_secret(
            "pull https://deploy:hunter22@git.acme.example/app.git"
        ));
        assert!(!looks_like_secret(
            "clone git@github.com:me/app.git or https://me@host/app"
        ));
        assert!(!looks_like_secret("see https://example.com/a:b@c"));
    }

    #[test]
    fn a_session_id_starts_with_a_sortable_timestamp() {
        assert_eq!(
            session_id("2026-12-22T10:15:00Z", "Claude Code", 0xab12),
            "20261222-101500-claude-code-ab12"
        );
        assert_eq!(
            session_id("2026-12-22T10:15:00Z", "", 1),
            "20261222-101500-unknown-0001"
        );
    }
}
