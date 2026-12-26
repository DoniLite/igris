//! Tasks of this node. Launched tasks (`launch`, `supervise`, `tree`) run a
//! harness CLI in its own Git worktree with its whole process tree under
//! the daemon's control; observed tasks (`control`) are sessions started by
//! hand, seen through their hooks. Records live in `tasks/<id>/` next to
//! the registry; a launched task found running when the daemon starts is
//! marked failed, because it ended with its node.

mod control;
mod launch;
mod supervise;
pub mod tree;

#[cfg(test)]
pub(crate) mod testing;

pub use control::{Cancelled, Messaged, Observation, Refused};
pub use launch::{Launch, Refusal, Request, give_secrets, offers, prepare, prepare_with_shared};
use supervise::supervise;

use igris::adapters::clock;
use igris::domain::task::{Task, TaskKind, TaskStatus};
use serde_json::{Value, json};
use std::collections::VecDeque;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

/// Log lines kept per task.
pub const LOG_LIMIT: usize = 500;
/// Longest log line kept, in bytes.
const LINE_LIMIT: usize = 2048;
/// Lines of standard output kept to find a plain-text final message.
const TAIL_LIMIT: usize = 20;
/// Time between asking a task to stop and ending its process tree.
const GRACE: Duration = Duration::from_secs(10);

#[derive(Default)]
struct Log {
    lines: VecDeque<String>,
    dropped: usize,
}

/// One task and what the daemon knows of it while it runs.
pub struct Entry {
    pub(crate) task: Mutex<Task>,
    log: Mutex<Log>,
    pub(crate) cancel: AtomicBool,
}

pub(crate) fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

impl Entry {
    pub fn task(&self) -> Task {
        lock(&self.task).clone()
    }

    pub(crate) fn new(task: Task) -> Entry {
        Entry {
            task: Mutex::new(task),
            log: Mutex::new(Log::default()),
            cancel: AtomicBool::new(false),
        }
    }

    pub(crate) fn log(&self, line: &str) {
        let mut log = lock(&self.log);
        if log.lines.len() == LOG_LIMIT {
            log.lines.pop_front();
            log.dropped += 1;
        }
        log.lines.push_back(clip(line, LINE_LIMIT));
    }

    /// The task as JSON, with its log when `with_log`.
    pub fn describe(&self, with_log: bool) -> Value {
        let mut value = json!(self.task());
        // The last line of its log, for views that follow many tasks.
        if let Some(last) = lock(&self.log).lines.back() {
            value["last_line"] = json!(igris::domain::task::clip_note(last));
        }
        if with_log {
            let log = lock(&self.log);
            value["log"] = json!(log.lines);
            value["log_dropped"] = json!(log.dropped);
        }
        value
    }
}

pub struct Tasks {
    pub(crate) dir: PathBuf,
    /// Where stop signals for observed sessions go.
    pub(crate) signals: PathBuf,
    /// Where messages queued for tasks go, beside `signals`.
    pub(crate) messages: PathBuf,
    pub(crate) entries: Mutex<Vec<Arc<Entry>>>,
    /// Told the id of each task or observed session that ends.
    pub(crate) ended: std::sync::OnceLock<Ended>,
    /// Launched tasks found unfinished at start: they ended with the node,
    /// told once something listens.
    restarted: Mutex<Vec<String>>,
}

/// What hears that a task or observed session ended.
pub type Ended = Arc<dyn Fn(&str) + Send + Sync>;

impl Tasks {
    /// Loads the records under `dir`. Launched tasks found unfinished are
    /// marked failed: they ended with the node. Observed sessions may still
    /// run, so they keep their status.
    pub fn open(dir: PathBuf, signals: PathBuf) -> Result<Tasks, String> {
        let mut entries = Vec::new();
        let mut restarted = Vec::new();
        if dir.is_dir() {
            let read = fs::read_dir(&dir)
                .map_err(|error| format!("cannot read {}: {error}", dir.display()))?;
            for item in read.flatten() {
                let record = item.path().join("task.json");
                let Ok(text) = fs::read_to_string(&record) else {
                    continue;
                };
                let Ok(mut task) = serde_json::from_str::<Task>(&text) else {
                    continue;
                };
                if !task.status.finished() && task.kind == TaskKind::Launched {
                    task.status = TaskStatus::Failed;
                    task.error = Some("node restarted".to_owned());
                    task.ended.get_or_insert_with(clock::now);
                    save(&record, &task)?;
                    restarted.push(task.id.clone());
                }
                let lines: VecDeque<String> = fs::read_to_string(item.path().join("log.txt"))
                    .map(|text| text.lines().map(str::to_owned).collect())
                    .unwrap_or_default();
                entries.push(Arc::new(Entry {
                    task: Mutex::new(task),
                    log: Mutex::new(Log { lines, dropped: 0 }),
                    cancel: AtomicBool::new(false),
                }));
            }
        }
        entries.sort_by(|a, b| a.task().created.cmp(&b.task().created));
        Ok(Tasks {
            dir,
            messages: signals.parent().unwrap_or(Path::new(".")).join("messages"),
            signals,
            entries: Mutex::new(entries),
            ended: std::sync::OnceLock::new(),
            restarted: Mutex::new(restarted),
        })
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Where the last outcome of each harness is kept (spec 0026 F2),
    /// beside the tasks folder and the registry.
    pub fn health_file(&self) -> PathBuf {
        self.dir
            .parent()
            .unwrap_or(Path::new("."))
            .join("harness-health.json")
    }

    /// Starts a prepared task on its own supervising thread.
    /// Sets what hears that a task or observed session ended; once.
    pub fn on_end(&self, ended: Ended) {
        let _ = self.ended.set(ended);
        for id in std::mem::take(&mut *lock(&self.restarted)) {
            self.announce_end(&id);
        }
    }

    pub(crate) fn announce_end(&self, id: &str) {
        if let Some(ended) = self.ended.get() {
            ended(id);
        }
    }

    pub fn start(&self, launch: Launch) -> Result<Arc<Entry>, String> {
        let entry = Arc::new(Entry {
            task: Mutex::new(launch.task.clone()),
            log: Mutex::new(Log::default()),
            cancel: AtomicBool::new(false),
        });
        let record = self.dir.join(&launch.task.id).join("task.json");
        save(&record, &launch.task)?;
        let health = self.health_file();
        lock(&self.entries).push(entry.clone());
        let worker = entry.clone();
        let ended = self.ended.get().cloned();
        let id = launch.task.id.clone();
        std::thread::Builder::new()
            .name(format!("igris-{}", launch.task.id))
            .spawn(move || {
                supervise(worker, launch, &record, &health);
                if let Some(ended) = ended {
                    ended(&id);
                }
            })
            .map_err(|error| format!("cannot start the task: {error}"))?;
        Ok(entry)
    }

    /// Tasks, oldest first; only one organization's when `scope` is set.
    pub fn list(&self, scope: Option<&str>) -> Vec<Arc<Entry>> {
        lock(&self.entries)
            .iter()
            .filter(|entry| scope.is_none_or(|scope| entry.task().organization == scope))
            .cloned()
            .collect()
    }

    pub fn get(&self, id: &str, scope: Option<&str>) -> Option<Arc<Entry>> {
        self.list(scope)
            .into_iter()
            .find(|entry| entry.task().id == id)
    }
}

pub(crate) fn save(record: &Path, task: &Task) -> Result<(), String> {
    let text = serde_json::to_string_pretty(task).map_err(|error| error.to_string())?;
    let temporary = record.with_extension("json.tmp");
    fs::write(&temporary, text)
        .and_then(|()| fs::rename(&temporary, record))
        .map_err(|error| format!("cannot write {}: {error}", record.display()))
}

fn clip(line: &str, limit: usize) -> String {
    if line.len() <= limit {
        return line.to_owned();
    }
    let mut end = limit;
    while !line.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}…", &line[..end])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tasks::testing::*;
    use igris::domain::task::Task;

    #[test]
    fn tasks_found_unfinished_at_start_are_failed() {
        let (scratch, _) = scratch("restart", "");
        let dir = scratch.dir.join("tasks");
        let task = Task {
            id: "t-1".to_owned(),
            kind: TaskKind::Launched,
            harness: "fake".to_owned(),
            project: "app".to_owned(),
            organization: "acme".to_owned(),
            title: "t".to_owned(),
            protected: false,
            created_by: "cli".to_owned(),
            parent: None,
            worktree: None,
            branch: None,
            status: TaskStatus::Running,
            created: clock::now(),
            started: None,
            ended: None,
            result: None,
            exit_code: None,
            error: None,
            cancel_request: None,
            group: None,
            route: None,
            model: None,
        };
        fs::create_dir_all(dir.join("t-1")).expect("dir");
        save(&dir.join("t-1/task.json"), &task).expect("save");
        let tasks = Tasks::open(dir.clone(), scratch.dir.join("signals")).expect("open");
        let found = tasks.get("t-1", None).expect("listed").task();
        assert_eq!(found.status, TaskStatus::Failed);
        assert_eq!(found.error.as_deref(), Some("node restarted"));
        let saved: Task =
            serde_json::from_str(&fs::read_to_string(dir.join("t-1/task.json")).expect("read"))
                .expect("json");
        assert_eq!(saved.status, TaskStatus::Failed);
        assert!(tasks.list(Some("other")).is_empty());
        // Grants peers gave the task end with it, once something listens.
        let heard: Arc<Mutex<Vec<String>>> = Arc::default();
        let sink = heard.clone();
        tasks.on_end(Arc::new(move |id: &str| {
            sink.lock().expect("heard").push(id.to_owned())
        }));
        assert_eq!(*heard.lock().expect("heard"), ["t-1"]);
        let again = Tasks::open(dir, scratch.dir.join("signals")).expect("reopen");
        let quiet: Arc<Mutex<Vec<String>>> = Arc::default();
        let sink = quiet.clone();
        again.on_end(Arc::new(move |id: &str| {
            sink.lock().expect("quiet").push(id.to_owned())
        }));
        assert!(quiet.lock().expect("quiet").is_empty(), "announced twice");
    }
}
