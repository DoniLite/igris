//! The daemon follows the owner's workspace (spec 0025 R1): it watches the
//! folder, and once local changes settle it checks, commits and pushes
//! them; it takes the remote's commits every two minutes. Each reaction
//! is one line of the activity log beside the daemon's state.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// How often the folder is looked at.
pub(crate) const WATCH_EVERY: Duration = Duration::from_secs(2);
/// How long changes must stay still before a round.
pub(crate) const SETTLE: Duration = Duration::from_secs(5);
/// How often the remote is asked for new commits.
pub(crate) const REMOTE_EVERY: Duration = Duration::from_secs(2 * 60);
/// The first look at the remote after the daemon starts.
pub(crate) const REMOTE_FIRST: Duration = Duration::from_secs(60);

/// What the watcher does at one look.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Action {
    Wait,
    /// Local changes settled, or the remote is due.
    Round,
}

/// The watcher's memory between looks.
#[derive(Debug)]
pub(crate) struct Watch {
    started: Instant,
    /// The status last seen, and since when it has not changed.
    seen: String,
    since: Instant,
    /// The status a round last left behind: changes it could not commit
    /// (an invalid file) do not start another round until they change.
    handled: String,
    last_remote: Option<Instant>,
}

impl Watch {
    pub(crate) fn new(now: Instant) -> Self {
        Watch {
            started: now,
            seen: String::new(),
            since: now,
            handled: String::new(),
            last_remote: None,
        }
    }

    /// Given the workspace's status now, whether to run a round. With
    /// `auto` off, only the remote is followed.
    pub(crate) fn decide(&mut self, status: &str, now: Instant, auto: bool) -> Action {
        if status != self.seen {
            self.seen = status.to_owned();
            self.since = now;
        }
        let local = auto
            && !self.seen.is_empty()
            && self.seen != self.handled
            && now.duration_since(self.since) >= SETTLE;
        let remote = match self.last_remote {
            None => now.duration_since(self.started) >= REMOTE_FIRST,
            Some(last) => now.duration_since(last) >= REMOTE_EVERY,
        };
        if local || remote {
            Action::Round
        } else {
            Action::Wait
        }
    }

    /// A round ran at `now` and left `status` behind.
    pub(crate) fn ran(&mut self, status: &str, now: Instant) {
        self.handled = status.to_owned();
        self.seen = status.to_owned();
        self.since = now;
        self.last_remote = Some(now);
    }
}

/// The activity log: one line per reaction, kept under `LOG_LIMIT`.
pub fn activity_log(state_dir: &Path) -> PathBuf {
    state_dir.join("activity.log")
}

const LOG_LIMIT: u64 = 256 * 1024;

/// Appends `line`, dated, to the activity log; past `LOG_LIMIT`, only the
/// newer half is kept. A log that cannot be written is not an error.
pub(crate) fn note(state_dir: &Path, line: &str) {
    use std::io::Write;
    let path = activity_log(state_dir);
    if std::fs::metadata(&path).is_ok_and(|metadata| metadata.len() > LOG_LIMIT)
        && let Ok(text) = std::fs::read_to_string(&path)
    {
        let cut = text.len() / 2;
        let start = text[cut..].find('\n').map_or(text.len(), |at| cut + at + 1);
        let _ = std::fs::write(&path, &text[start..]);
    }
    let line = igris::domain::task::printable(line);
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
    {
        let _ = writeln!(file, "{} {line}", igris::adapters::clock::now());
    }
}

/// The lines a round adds to the activity log.
pub(crate) fn round_lines(round: &igris::application::space_sync::Round) -> Vec<String> {
    let mut lines = Vec::new();
    if let Some(commit) = &round.committed {
        lines.push(format!(
            "workspace: committed this machine's changes as {commit}{}",
            if round.pushed { " and pushed them" } else { "" }
        ));
    } else if round.pushed {
        lines.push("workspace: pushed commits made here".to_owned());
    }
    for (path, reason) in &round.skipped {
        lines.push(format!("workspace: left out {path}: {reason}"));
    }
    if round.moved && round.committed.is_none() {
        lines.push("workspace: took the remote's changes".to_owned());
    }
    if let Some(problem) = &round.problem {
        lines.push(format!("workspace: {problem}"));
    }
    lines
}

/// Keeps what a round could not do as problems (spec 0025 R3): each file
/// left out, and the conflict or failed exchange that stopped it. They
/// replace the round's problems on record, so a fixed one clears.
pub(crate) fn keep_round_problems(
    state_dir: &Path,
    round: &igris::application::space_sync::Round,
    now: &str,
) {
    use igris::application::problems::{self, Problem};
    let mut found: Vec<Problem> = round
        .skipped
        .iter()
        .map(|(path, reason)| {
            Problem::new(
                format!("workspace:skipped:{path}"),
                format!("the workspace file {path} does not go out: {reason}"),
                "fix it or move it out of the workspace; `igris space check` says why",
            )
        })
        .collect();
    if let Some(problem) = &round.problem {
        let fix = if problem.contains("igris space sync") {
            "run `igris space sync`, which keeps both versions"
        } else {
            "check the workspace remote (network, rights); `igris space sync` tries again now"
        };
        // The round's text may already say what to do: the fix says it once.
        let message = problem
            .split_once(": run `igris space sync`")
            .map_or(problem.as_str(), |(what, _)| what);
        found.push(Problem::new("workspace:round", message, fix));
    }
    if let Err(error) = problems::replace(state_dir, "workspace:", found, now) {
        note(state_dir, &format!("problems could not be kept: {error}"));
    }
}

/// Takes what `igris setup --reconcile --json` answered: each change is a
/// line of the activity log, and its problems replace the setup problems
/// on record (a new one is logged once). `false` when the answer cannot
/// be read.
pub(crate) fn take_reconcile(state_dir: &Path, answer: &str, now: &str) -> bool {
    use igris::application::problems::{self, Problem};
    let Ok(value) = serde_json::from_str::<serde_json::Value>(answer) else {
        return false;
    };
    for line in value["changed"].as_array().into_iter().flatten() {
        if let Some(line) = line.as_str() {
            note(state_dir, &format!("harnesses: {line}"));
        }
    }
    let found: Vec<Problem> = value["problems"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|problem| serde_json::from_value(problem.clone()).ok())
        .collect();
    match problems::replace(state_dir, "setup:", found, now) {
        Ok(fresh) => {
            for problem in fresh {
                note(
                    state_dir,
                    &format!("problem: {}; {}", problem.message, problem.fix),
                );
            }
            true
        }
        Err(error) => {
            note(state_dir, &format!("problems could not be kept: {error}"));
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_round_starts_once_changes_settle_and_not_again_for_the_same_ones() {
        let start = Instant::now();
        let at = |seconds: u64| start + Duration::from_secs(seconds);
        let mut watch = Watch::new(start);
        assert_eq!(watch.decide("", at(3), true), Action::Wait);
        assert_eq!(watch.decide("?? mcp/x.toml", at(6), true), Action::Wait);
        // Still changing: the settle window starts again.
        assert_eq!(
            watch.decide("?? mcp/x.toml\n?? mcp/y.toml", at(9), true),
            Action::Wait
        );
        assert_eq!(
            watch.decide("?? mcp/x.toml\n?? mcp/y.toml", at(12), true),
            Action::Wait
        );
        assert_eq!(
            watch.decide("?? mcp/x.toml\n?? mcp/y.toml", at(15), true),
            Action::Round
        );
        // The round left an invalid file behind: no new round for it.
        watch.ran("?? mcp/y.toml", at(15));
        assert_eq!(watch.decide("?? mcp/y.toml", at(30), true), Action::Wait);
        // Until it changes.
        assert_eq!(watch.decide(" M mcp/y.toml", at(33), true), Action::Wait);
        assert_eq!(watch.decide(" M mcp/y.toml", at(39), true), Action::Round);
    }

    #[test]
    fn the_remote_is_followed_every_two_minutes_even_with_auto_sync_off() {
        let start = Instant::now();
        let at = |seconds: u64| start + Duration::from_secs(seconds);
        let mut watch = Watch::new(start);
        assert_eq!(
            watch.decide("?? notes.md", at(30), false),
            Action::Wait,
            "no local round"
        );
        assert_eq!(watch.decide("?? notes.md", at(59), false), Action::Wait);
        assert_eq!(
            watch.decide("?? notes.md", at(60), false),
            Action::Round,
            "first remote look"
        );
        watch.ran("?? notes.md", at(60));
        assert_eq!(watch.decide("?? notes.md", at(179), false), Action::Wait);
        assert_eq!(watch.decide("?? notes.md", at(180), false), Action::Round);
    }

    #[test]
    fn a_round_s_problems_are_kept_until_a_round_no_longer_finds_them() {
        use igris::application::{problems, space_sync::Round};
        let dir = std::env::temp_dir().join(format!("igris-round-problems-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let round = Round {
            skipped: vec![("rules/x.md".to_owned(), "missing `applies`".to_owned())],
            problem: Some(
                "the workspace changed here and on another machine in the same files: run `igris space sync` to keep both versions".to_owned(),
            ),
            ..Round::default()
        };
        keep_round_problems(&dir, &round, "t1");
        let found = problems::load(&dir);
        let ids: Vec<&str> = found.iter().map(|problem| problem.id.as_str()).collect();
        assert_eq!(ids, ["workspace:skipped:rules/x.md", "workspace:round"]);
        assert!(
            found[0].message.contains("rules/x.md")
                && found[0].message.contains("missing `applies`")
        );
        assert_eq!(
            found[1].fix,
            "run `igris space sync`, which keeps both versions"
        );
        assert_eq!(
            found[1].message,
            "the workspace changed here and on another machine in the same files"
        );
        let push = Round {
            problem: Some(
                "the push to the workspace remote failed (denied); changes stay committed here"
                    .to_owned(),
            ),
            ..Round::default()
        };
        keep_round_problems(&dir, &push, "t1");
        let found = problems::load(&dir);
        assert!(
            found[0].fix.starts_with("check the workspace remote"),
            "{found:?}"
        );
        // A setup problem is another source: a round leaves it alone.
        problems::replace(
            &dir,
            "setup:",
            vec![problems::Problem::new("setup:connect:x", "m", "f")],
            "t1",
        )
        .expect("setup");
        keep_round_problems(&dir, &Round::default(), "t2");
        let ids: Vec<String> = problems::load(&dir)
            .into_iter()
            .map(|problem| problem.id)
            .collect();
        assert_eq!(ids, ["setup:connect:x"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_reconcile_answer_is_logged_and_its_problems_kept() {
        let dir =
            std::env::temp_dir().join(format!("igris-reconcile-answer-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("dir");
        let answer = r#"{"changed":["codex: C:/h/.codex/config.toml (1 added, 0 removed)"],"problems":[{"id":"setup:connect:opencode","message":"opencode is installed but not connected to Igris","fix":"connect it with `igris setup --harness opencode --apply`"}]}"#;
        assert!(take_reconcile(&dir, answer, "2026-12-26T10:00:00Z"));
        let log = std::fs::read_to_string(activity_log(&dir)).expect("log");
        assert!(
            log.contains("harnesses: codex: C:/h/.codex/config.toml (1 added, 0 removed)"),
            "{log}"
        );
        assert!(
            log.contains("problem: opencode is installed but not connected to Igris"),
            "{log}"
        );
        let problems = igris::application::problems::load(&dir);
        assert_eq!(problems.len(), 1);
        assert_eq!(problems[0].at, "2026-12-26T10:00:00Z");
        // Found again: kept, not logged again; then cleared.
        assert!(take_reconcile(&dir, answer, "2026-12-26T11:00:00Z"));
        let log = std::fs::read_to_string(activity_log(&dir)).expect("log");
        assert_eq!(log.matches("problem: opencode").count(), 1, "{log}");
        assert!(take_reconcile(
            &dir,
            r#"{"changed":[],"problems":[]}"#,
            "later"
        ));
        assert!(igris::application::problems::load(&dir).is_empty());
        assert!(!take_reconcile(&dir, "not json", "later"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn each_reaction_is_one_line_of_the_activity_log() {
        let dir = std::env::temp_dir().join(format!("igris-activity-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("dir");
        let round = igris::application::space_sync::Round {
            committed: Some("abc1234".to_owned()),
            skipped: vec![(
                "mcp/y.toml".to_owned(),
                "invalid: see `igris space check`".to_owned(),
            )],
            pushed: true,
            moved: true,
            problem: None,
        };
        for line in round_lines(&round) {
            note(&dir, &line);
        }
        note(&dir, "forged\nline");
        let text = std::fs::read_to_string(activity_log(&dir)).expect("log");
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 3, "{text}");
        assert!(
            lines[0].ends_with(
                "workspace: committed this machine's changes as abc1234 and pushed them"
            ),
            "{text}"
        );
        assert!(
            lines[1].ends_with("workspace: left out mcp/y.toml: invalid: see `igris space check`"),
            "{text}"
        );
        assert!(lines[2].ends_with("forged line"), "one line each: {text}");
        // Past its limit, the log keeps its newer half.
        let filler = "x".repeat(1024);
        for _ in 0..300 {
            note(&dir, &filler);
        }
        let size = std::fs::metadata(activity_log(&dir)).expect("log").len();
        assert!(size <= LOG_LIMIT + 2048, "{size}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
