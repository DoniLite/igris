//! Observed sessions and control: sessions started by hand, seen through
//! their hooks; stopping, protecting, confirming, and resuming tasks. Every
//! stop, request, confirmation, and resume is appended to
//! `tasks/audit.log`.

use super::{Entry, Tasks, lock, save};
use igris::adapters::{clock, inbox, signals};
use igris::domain::registry::Registry;
use igris::domain::task::{
    CancelRequest, Message, Signal, Task, TaskKind, TaskStatus, agent_id, observed_id,
};
use serde::Deserialize;
use std::fs::OpenOptions;
use std::io::Write;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::Ordering;

/// What a hook reports.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Observation {
    pub harness: String,
    pub session: String,
    #[serde(default)]
    pub agent: Option<String>,
    #[serde(default)]
    pub agent_type: Option<String>,
    #[serde(default)]
    pub cwd: Option<String>,
    /// The harness's hook event name, such as `SessionStart`,
    /// `PreToolUse`, `SubagentStart`, `SubagentStop`, or `SessionEnd`.
    #[serde(default)]
    pub event: String,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Cancelled {
    /// A launched task's process tree is being ended.
    Requested,
    /// A protected task: waiting for a person to confirm.
    Pending,
    /// An observed session or subagent got a stop signal; `note` says when
    /// the stop reaches further than asked.
    Signalled { note: Option<String> },
    /// Nothing to stop.
    Finished,
}

/// Where a message went.
#[derive(Debug, PartialEq, Eq)]
pub struct Messaged {
    /// The task whose inbox holds it.
    pub to: String,
    /// Set when it went further than the task named.
    pub note: Option<String>,
}

/// Why a message was not queued.
#[derive(Debug, PartialEq, Eq)]
pub enum Refused {
    NotFound,
    /// Empty, too large, or secret-like.
    Invalid(String),
    /// The task has ended, or its inbox is full.
    Conflict(String),
}

const CODEX_NOTE: &str =
    "Codex hooks cannot stop one subagent: the stop applies to the whole session";

impl Tasks {
    fn record(&self, id: &str) -> PathBuf {
        self.dir.join(id).join("task.json")
    }

    fn persist(&self, task: &Task) {
        let record = self.record(&task.id);
        if let Some(dir) = record.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let _ = save(&record, task);
    }

    fn audit(&self, action: &str, id: &str, by: &str, detail: &str) {
        let _ = std::fs::create_dir_all(&self.dir);
        if let Ok(mut file) = OpenOptions::new()
            .create(true)
            .append(true)
            .open(self.dir.join("audit.log"))
        {
            let _ = writeln!(file, "{} {action} {id} by={by} {detail}", clock::now());
        }
    }

    /// Asks a task to stop. A protected task only records the request.
    pub fn cancel(
        &self,
        id: &str,
        scope: Option<&str>,
        by: &str,
    ) -> Option<(Arc<Entry>, Cancelled)> {
        let entry = self.get(id, scope)?;
        let task = entry.task();
        if task.status.finished() {
            return Some((entry, Cancelled::Finished));
        }
        if task.protected {
            let mut task = lock(&entry.task);
            task.cancel_request = Some(CancelRequest {
                by: by.to_owned(),
                at: clock::now(),
            });
            self.persist(&task);
            drop(task);
            self.audit(
                "cancel-requested",
                id,
                by,
                "protected: waiting for confirmation",
            );
            return Some((entry, Cancelled::Pending));
        }
        let outcome = self.stop(&entry, by);
        Some((entry, outcome))
    }

    /// Queues a message for a running task. A subagent shares its session's
    /// Igris server, so a message to it goes to the session.
    pub fn message(
        &self,
        id: &str,
        scope: Option<&str>,
        by: &str,
        text: &str,
    ) -> Result<Messaged, Refused> {
        let task = self.get(id, scope).ok_or(Refused::NotFound)?.task();
        if task.status.finished() {
            return Err(Refused::Conflict(format!(
                "task `{id}` has ended; a message reaches only a running task"
            )));
        }
        let (to, note) = match (&task.kind, &task.parent) {
            (TaskKind::Observed, Some(parent)) => (
                parent.clone(),
                Some(format!(
                    "a subagent shares its session's Igris server: the message goes to session `{parent}`"
                )),
            ),
            _ => (task.id.clone(), None),
        };
        let message = Message::new(by, text, &clock::now()).map_err(Refused::Invalid)?;
        inbox::push(&self.messages, &to, &message).map_err(Refused::Conflict)?;
        self.audit(
            "message",
            &to,
            &message.from,
            &format!("bytes={}", message.text.len()),
        );
        Ok(Messaged { to, note })
    }

    /// A person confirms the cancellation of a protected task.
    pub fn confirm(&self, id: &str, by: &str) -> Result<(Arc<Entry>, Cancelled), String> {
        let entry = self
            .get(id, None)
            .ok_or_else(|| format!("no task `{id}`"))?;
        if entry.task().status.finished() {
            return Ok((entry, Cancelled::Finished));
        }
        self.audit("cancel-confirmed", id, by, "");
        let outcome = self.stop(&entry, by);
        let mut task = lock(&entry.task);
        task.cancel_request = None;
        self.persist(&task);
        drop(task);
        Ok((entry, outcome))
    }

    fn stop(&self, entry: &Arc<Entry>, by: &str) -> Cancelled {
        let task = entry.task();
        if task.kind == TaskKind::Launched {
            entry.cancel.store(true, Ordering::Relaxed);
            entry.log(&format!("igris: cancellation requested by {by}"));
            self.audit("cancel", &task.id, by, "");
            return Cancelled::Requested;
        }
        // Codex attributes no tool call to a subagent: stop its session.
        let (target, note) = match (&task.parent, task.harness.as_str()) {
            (Some(parent), "codex") => (parent.clone(), Some(CODEX_NOTE.to_owned())),
            _ => (task.id.clone(), None),
        };
        let signal = Signal {
            by: by.to_owned(),
            reason: "the task was cancelled".to_owned(),
            at: clock::now(),
        };
        if let Err(error) = signals::write(&self.signals, &target, &signal) {
            entry.log(&format!("igris: {error}"));
        }
        for id in [task.id.as_str(), target.as_str()] {
            if let Some(stopped) = self.get(id, None) {
                let mut stopped = lock(&stopped.task);
                if !stopped.status.finished() {
                    stopped.status = TaskStatus::Stopping;
                    self.persist(&stopped);
                }
            }
        }
        self.audit("stop", &target, by, note.as_deref().unwrap_or(""));
        Cancelled::Signalled { note }
    }

    /// Lifts the stop signal of an observed session or subagent.
    pub fn resume(&self, id: &str, by: &str) -> Result<Arc<Entry>, String> {
        let entry = self
            .get(id, None)
            .ok_or_else(|| format!("no task `{id}`"))?;
        if entry.task().kind == TaskKind::Launched {
            return Err("a launched task cannot be resumed; start a new one".to_owned());
        }
        signals::remove(&self.signals, id)?;
        let mut task = lock(&entry.task);
        if task.status == TaskStatus::Stopping {
            task.status = TaskStatus::Running;
        }
        self.persist(&task);
        drop(task);
        self.audit("resume", id, by, "");
        Ok(entry)
    }

    /// Marks a task protected: a cancel then waits for a person.
    pub fn protect(&self, id: &str, scope: Option<&str>, by: &str) -> Option<Arc<Entry>> {
        let entry = self.get(id, scope)?;
        let mut task = lock(&entry.task);
        task.protected = true;
        self.persist(&task);
        drop(task);
        self.audit("protect", id, by, "");
        Some(entry)
    }

    /// Records what a hook saw: the session, and the subagent it fired in.
    pub fn observe(
        &self,
        seen: &Observation,
        registry: Option<&Registry>,
    ) -> Result<Arc<Entry>, String> {
        let session_id = observed_id(&seen.harness, &seen.session)
            .ok_or_else(|| "the report names no session".to_owned())?;
        let project = seen.cwd.as_deref().and_then(|cwd| {
            let cwd = std::path::absolute(cwd).ok()?.display().to_string();
            registry?.project_containing(&cwd).cloned()
        });
        let blank = |id: &str, parent: Option<String>, title: String| Task {
            id: id.to_owned(),
            kind: TaskKind::Observed,
            harness: seen.harness.clone(),
            project: project.as_ref().map(|p| p.id.clone()).unwrap_or_default(),
            organization: project
                .as_ref()
                .map(|p| p.organization.clone())
                .unwrap_or_default(),
            title,
            protected: false,
            created_by: "person".to_owned(),
            parent,
            worktree: seen.cwd.clone(),
            branch: None,
            status: TaskStatus::Running,
            created: clock::now(),
            started: Some(clock::now()),
            ended: None,
            result: None,
            exit_code: None,
            error: None,
            cancel_request: None,
            group: None,
            route: None,
            model: None,
        };
        let session = self.find_or_add(&session_id, || {
            blank(
                &session_id,
                None,
                format!("{} session {}", seen.harness, short(&seen.session)),
            )
        });
        // Antigravity has no session end: its `Stop` ends a turn, and the
        // next call reopens the session.
        if seen.event == "SessionEnd" || seen.event == "Stop" {
            for entry in self.list(None) {
                let task = entry.task();
                if (task.id == session_id || task.parent.as_deref() == Some(session_id.as_str()))
                    && self.end(&entry)
                    && seen.event == "SessionEnd"
                {
                    // Grants peers gave this session end with it; an
                    // Antigravity turn is not the end of its session.
                    self.announce_end(&task.id);
                }
            }
            return Ok(session);
        }
        self.reopen(&session);
        let Some(agent) = &seen.agent else {
            return Ok(session);
        };
        let child_id = agent_id(&session_id, agent).ok_or_else(|| "invalid agent id".to_owned())?;
        let child = self.find_or_add(&child_id, || {
            blank(
                &child_id,
                Some(session_id.clone()),
                format!(
                    "{} subagent {}",
                    seen.agent_type.as_deref().unwrap_or("unnamed"),
                    short(agent)
                ),
            )
        });
        if seen.event == "SubagentStop" {
            if self.end(&child) {
                self.announce_end(&child_id);
            }
        } else {
            self.reopen(&child);
        }
        Ok(child)
    }

    fn find_or_add(&self, id: &str, create: impl FnOnce() -> Task) -> Arc<Entry> {
        let mut entries = lock(&self.entries);
        if let Some(entry) = entries.iter().find(|entry| entry.task().id == id) {
            return entry.clone();
        }
        let task = create();
        self.persist(&task);
        let entry = Arc::new(Entry::new(task));
        entries.push(entry.clone());
        entry
    }

    /// A session seen again after it was recorded as ended runs again.
    fn reopen(&self, entry: &Arc<Entry>) {
        let mut task = lock(&entry.task);
        if task.status.finished() {
            task.status = TaskStatus::Running;
            task.ended = None;
            task.error = None;
            self.persist(&task);
        }
    }

    /// Records the end of an observed task; false when it had ended.
    fn end(&self, entry: &Arc<Entry>) -> bool {
        let mut task = lock(&entry.task);
        if task.status.finished() {
            return false;
        }
        task.status = if task.status == TaskStatus::Stopping {
            TaskStatus::Cancelled
        } else {
            TaskStatus::Succeeded
        };
        task.ended = Some(clock::now());
        let _ = signals::remove(&self.signals, &task.id);
        self.persist(&task);
        true
    }
}

fn short(id: &str) -> String {
    id.chars().take(8).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::sync::Mutex;

    struct Scratch(PathBuf);

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn tasks(name: &str) -> (Scratch, Tasks) {
        let dir = std::env::temp_dir().join(format!("igris-control-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let tasks = Tasks::open(dir.join("tasks"), dir.join("signals")).expect("open");
        (Scratch(dir), tasks)
    }

    fn seen(harness: &str, agent: Option<&str>, event: &str) -> Observation {
        Observation {
            harness: harness.to_owned(),
            session: "s1".to_owned(),
            agent: agent.map(str::to_owned),
            agent_type: agent.map(|_| "Explore".to_owned()),
            cwd: None,
            event: event.to_owned(),
        }
    }

    #[test]
    fn sessions_and_subagents_become_tasks_that_end_with_them() {
        let (_scratch, tasks) = tasks("observe");
        let session = tasks
            .observe(&seen("claude-code", None, "SessionStart"), None)
            .expect("session");
        assert_eq!(session.task().id, "o-claude-code-s1");
        let child = tasks
            .observe(&seen("claude-code", Some("a7"), "SubagentStart"), None)
            .expect("child");
        assert_eq!(child.task().parent.as_deref(), Some("o-claude-code-s1"));
        assert_eq!(child.task().title, "Explore subagent a7");
        tasks
            .observe(&seen("claude-code", Some("a7"), "SubagentStop"), None)
            .expect("stop");
        assert_eq!(child.task().status, TaskStatus::Succeeded);
        assert_eq!(session.task().status, TaskStatus::Running);
        tasks
            .observe(&seen("claude-code", None, "PreToolUse"), None)
            .expect("again");
        assert_eq!(
            tasks.list(None).len(),
            2,
            "a second report duplicated the session"
        );
        tasks
            .observe(&seen("claude-code", None, "SessionEnd"), None)
            .expect("end");
        assert_eq!(session.task().status, TaskStatus::Succeeded);
        let reopened = Tasks::open(tasks.dir.clone(), tasks.signals.clone()).expect("reopen");
        assert_eq!(
            reopened.list(None).len(),
            2,
            "observed records were not kept"
        );
    }

    #[test]
    fn ended_sessions_are_announced_but_an_antigravity_turn_is_not() {
        let (_scratch, tasks) = tasks("announce");
        let heard: Arc<Mutex<Vec<String>>> = Arc::default();
        let sink = heard.clone();
        tasks.on_end(Arc::new(move |id: &str| {
            sink.lock().expect("heard").push(id.to_owned())
        }));
        tasks
            .observe(&seen("antigravity", None, "SessionStart"), None)
            .expect("session");
        tasks
            .observe(&seen("antigravity", None, "Stop"), None)
            .expect("turn");
        tasks
            .observe(&seen("claude-code", Some("a7"), "SubagentStart"), None)
            .expect("child");
        tasks
            .observe(&seen("claude-code", Some("a7"), "SubagentStop"), None)
            .expect("child stop");
        tasks
            .observe(&seen("claude-code", None, "SessionEnd"), None)
            .expect("end");
        assert_eq!(
            *heard.lock().expect("heard"),
            ["o-claude-code-s1.a7", "o-claude-code-s1"]
        );
    }

    #[test]
    fn an_antigravity_turn_ends_at_stop_and_reopens_at_the_next_call() {
        let (_scratch, tasks) = tasks("agy-stop");
        let session = tasks
            .observe(&seen("antigravity", None, "SessionStart"), None)
            .expect("session");
        tasks
            .observe(&seen("antigravity", None, "Stop"), None)
            .expect("stop");
        assert_eq!(session.task().status, TaskStatus::Succeeded);
        tasks
            .observe(&seen("antigravity", None, "PreToolUse"), None)
            .expect("next turn");
        assert_eq!(session.task().status, TaskStatus::Running);
    }

    #[test]
    fn stopping_a_session_writes_a_signal_until_resumed_or_ended() {
        let (_scratch, tasks) = tasks("stop");
        tasks
            .observe(&seen("claude-code", None, "SessionStart"), None)
            .expect("session");
        let child = tasks
            .observe(&seen("claude-code", Some("a7"), "SubagentStart"), None)
            .expect("child");
        let (_, outcome) = tasks.cancel(&child.task().id, None, "cli").expect("known");
        assert_eq!(outcome, Cancelled::Signalled { note: None });
        let signal = signals::read(&tasks.signals, "o-claude-code-s1.a7").expect("signal");
        assert_eq!(signal.message(), "stopped by cli: the task was cancelled");
        assert!(
            signals::read(&tasks.signals, "o-claude-code-s1").is_none(),
            "the whole session was stopped"
        );
        tasks.resume(&child.task().id, "cli").expect("resume");
        assert!(signals::read(&tasks.signals, "o-claude-code-s1.a7").is_none());
        assert_eq!(child.task().status, TaskStatus::Running);
        tasks.cancel(&child.task().id, None, "cli").expect("again");
        tasks
            .observe(&seen("claude-code", Some("a7"), "SubagentStop"), None)
            .expect("stop");
        assert_eq!(child.task().status, TaskStatus::Cancelled);
        assert!(
            signals::read(&tasks.signals, "o-claude-code-s1.a7").is_none(),
            "the signal outlived its subagent"
        );
        let audit = fs::read_to_string(tasks.dir.join("audit.log")).expect("audit");
        assert_eq!(
            audit.lines().filter(|line| line.contains(" stop ")).count(),
            2
        );
        assert!(audit.contains(" resume o-claude-code-s1.a7 by=cli"));
    }

    #[test]
    fn a_codex_subagent_stop_stops_its_session_and_says_so() {
        let (_scratch, tasks) = tasks("codex");
        let child = tasks
            .observe(&seen("codex", Some("a1"), "SubagentStart"), None)
            .expect("child");
        let (_, outcome) = tasks.cancel(&child.task().id, None, "cli").expect("known");
        assert_eq!(
            outcome,
            Cancelled::Signalled {
                note: Some(CODEX_NOTE.to_owned())
            }
        );
        assert!(signals::read(&tasks.signals, "o-codex-s1").is_some());
        assert_eq!(
            tasks
                .get("o-codex-s1", None)
                .expect("session")
                .task()
                .status,
            TaskStatus::Stopping
        );
    }

    #[test]
    fn messages_queue_for_a_running_session_and_its_subagents_share_it() {
        let (_scratch, tasks) = tasks("message");
        let session = tasks
            .observe(&seen("claude-code", None, "SessionStart"), None)
            .expect("session");
        let child = tasks
            .observe(&seen("claude-code", Some("a7"), "SubagentStart"), None)
            .expect("child");
        let sent = tasks
            .message(&session.task().id, None, "session:x", "rebase first")
            .expect("queued");
        assert_eq!(
            sent,
            Messaged {
                to: "o-claude-code-s1".to_owned(),
                note: None
            }
        );
        let sent = tasks
            .message(&child.task().id, None, "session:x", "and run the tests")
            .expect("queued");
        assert_eq!(sent.to, "o-claude-code-s1");
        assert!(
            sent.note.is_some(),
            "a subagent message did not say where it went"
        );
        let queued = inbox::take(&tasks.messages, "o-claude-code-s1");
        assert_eq!(queued.len(), 2);
        assert_eq!(queued[0].from, "session:x");
        assert_eq!(
            tasks.message("o-claude-code-s1", Some("Other"), "x", "hi"),
            Err(Refused::NotFound)
        );
        assert!(matches!(
            tasks.message(
                "o-claude-code-s1",
                None,
                "x",
                "sk-proj-abcdefghijklmnopqrstu"
            ),
            Err(Refused::Invalid(_))
        ));
        tasks
            .observe(&seen("claude-code", None, "SessionEnd"), None)
            .expect("end");
        assert!(matches!(
            tasks.message("o-claude-code-s1", None, "x", "too late"),
            Err(Refused::Conflict(_))
        ));
        let audit = fs::read_to_string(tasks.dir.join("audit.log")).expect("audit");
        assert_eq!(
            audit
                .matches(" message o-claude-code-s1 by=session:x")
                .count(),
            2
        );
        assert!(
            !audit.contains("rebase first"),
            "the audit log kept a message text"
        );
    }

    #[test]
    fn a_protected_task_waits_for_a_person() {
        let (_scratch, tasks) = tasks("protect");
        let session = tasks
            .observe(&seen("hermes", None, "SessionStart"), None)
            .expect("session");
        let id = session.task().id;
        tasks.protect(&id, None, "cli").expect("protect");
        let (_, outcome) = tasks.cancel(&id, None, "session:x").expect("known");
        assert_eq!(outcome, Cancelled::Pending);
        assert_eq!(session.task().status, TaskStatus::Running);
        assert_eq!(
            session
                .task()
                .cancel_request
                .map(|request| request.by)
                .as_deref(),
            Some("session:x")
        );
        assert!(
            signals::read(&tasks.signals, &id).is_none(),
            "a pending request stopped the task"
        );
        let (_, outcome) = tasks.confirm(&id, "cli").expect("confirm");
        assert_eq!(outcome, Cancelled::Signalled { note: None });
        assert!(signals::read(&tasks.signals, &id).is_some());
        assert_eq!(session.task().cancel_request, None);
        let audit = fs::read_to_string(tasks.dir.join("audit.log")).expect("audit");
        assert!(audit.contains(" cancel-requested ") && audit.contains(" cancel-confirmed "));
    }
}
