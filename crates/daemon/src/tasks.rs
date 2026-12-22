//! Launched tasks: a harness CLI run in its own Git worktree, its whole
//! process tree under the daemon's control, a time limit, a bounded log.
//! Records live in `tasks/<id>/` next to the registry; a task found running
//! when the daemon starts is marked failed, because tasks end with their
//! node.

use igris::adapters::{clock, program, worktree};
use igris::domain::registry::Registry;
use igris::domain::task::{
    self, DEFAULT_TIME_LIMIT, Executor, Input, Output, Task, TaskKind, TaskStatus,
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::VecDeque;
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// Log lines kept per task.
pub const LOG_LIMIT: usize = 500;
/// Longest log line kept, in bytes.
const LINE_LIMIT: usize = 2048;
/// Lines of standard output kept to find a plain-text final message.
const TAIL_LIMIT: usize = 20;
/// Time between asking a task to stop and ending its process tree.
const GRACE: Duration = Duration::from_secs(10);

/// What a requester asks for. `organization`, when given, is the scope the
/// requester is limited to: an agent's own organization.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    pub harness: String,
    pub project: String,
    pub title: String,
    pub instruction: String,
    #[serde(default)]
    pub base: Option<String>,
    #[serde(default)]
    pub organization: Option<String>,
    #[serde(default)]
    pub created_by: Option<String>,
    /// A cancel then waits for a person to confirm it.
    #[serde(default)]
    pub protected: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Refusal {
    Invalid(String),
    NotFound(String),
    Failed(String),
}

/// Everything needed to start one task.
pub struct Launch {
    pub task: Task,
    pub executor: Executor,
    pub program: PathBuf,
    /// The owner's extra arguments from `[executors.<harness>]`.
    pub extra: Vec<String>,
    pub workdir: PathBuf,
    pub instruction: String,
    pub time_limit: Duration,
}

/// Checks a request against the registry and creates the task's worktree.
pub fn prepare(
    registry: &Registry,
    tasks_dir: &Path,
    executors: &[Executor],
    request: Request,
    random: u16,
) -> Result<Launch, Refusal> {
    task::validate_request(&request.title, &request.instruction).map_err(Refusal::Invalid)?;
    let project = registry
        .projects
        .iter()
        .find(|project| project.id == request.project)
        .ok_or_else(|| Refusal::NotFound(format!("no project `{}`", request.project)))?;
    if let Some(scope) = &request.organization
        && scope != &project.organization
    {
        // Answer as if it did not exist: a scoped requester does not learn
        // about other organizations' projects.
        return Err(Refusal::NotFound(format!(
            "no project `{}`",
            request.project
        )));
    }
    let executor = executors
        .iter()
        .find(|executor| executor.harness == request.harness)
        .ok_or_else(|| {
            Refusal::Invalid(format!(
                "no executor for `{}`; known: {}",
                request.harness,
                executors
                    .iter()
                    .map(|executor| executor.harness.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            ))
        })?;
    let program = program::find(&executor.program)
        .ok_or_else(|| Refusal::Failed(format!("`{}` is not on PATH", executor.program)))?;
    let settings = registry.executors.get(&request.harness);
    let now = clock::now();
    let id = task::task_id(&now, &request.harness, random);
    let dir = tasks_dir.join(&id);
    fs::create_dir_all(&dir)
        .map_err(|error| Refusal::Failed(format!("cannot create {}: {error}", dir.display())))?;
    let workdir = dir.join("worktree");
    let branch = format!("igris/task/{id}");
    let base = request.base.as_deref().unwrap_or("HEAD");
    worktree::add(Path::new(&project.path), &workdir, &branch, base).map_err(Refusal::Failed)?;
    Ok(Launch {
        task: Task {
            id,
            kind: TaskKind::Launched,
            harness: request.harness.clone(),
            project: project.id.clone(),
            organization: project.organization.clone(),
            title: request.title.trim().to_owned(),
            protected: request.protected,
            created_by: request.created_by.unwrap_or_else(|| "cli".to_owned()),
            parent: None,
            worktree: Some(workdir.display().to_string()),
            branch: Some(branch),
            status: TaskStatus::Queued,
            created: now,
            started: None,
            ended: None,
            result: None,
            exit_code: None,
            error: None,
            cancel_request: None,
        },
        executor: executor.clone(),
        program,
        extra: settings
            .map(|settings| settings.args.clone())
            .unwrap_or_default(),
        workdir,
        instruction: request.instruction,
        time_limit: Duration::from_secs(
            settings
                .and_then(|settings| settings.time_limit)
                .unwrap_or(DEFAULT_TIME_LIMIT),
        ),
    })
}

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
    pub(crate) entries: Mutex<Vec<Arc<Entry>>>,
}

impl Tasks {
    /// Loads the records under `dir`. Launched tasks found unfinished are
    /// marked failed: they ended with the node. Observed sessions may still
    /// run, so they keep their status.
    pub fn open(dir: PathBuf, signals: PathBuf) -> Result<Tasks, String> {
        let mut entries = Vec::new();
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
            signals,
            entries: Mutex::new(entries),
        })
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Starts a prepared task on its own supervising thread.
    pub fn start(&self, launch: Launch) -> Result<Arc<Entry>, String> {
        let entry = Arc::new(Entry {
            task: Mutex::new(launch.task.clone()),
            log: Mutex::new(Log::default()),
            cancel: AtomicBool::new(false),
        });
        let record = self.dir.join(&launch.task.id).join("task.json");
        save(&record, &launch.task)?;
        lock(&self.entries).push(entry.clone());
        let worker = entry.clone();
        std::thread::Builder::new()
            .name(format!("igris-{}", launch.task.id))
            .spawn(move || supervise(worker, launch, &record))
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

/// Runs the process, watches for cancellation and the time limit, and
/// records the outcome.
fn supervise(entry: Arc<Entry>, launch: Launch, record: &Path) {
    let dir = record.parent().unwrap_or(Path::new(".")).to_path_buf();
    let result_file = dir.join("result.txt");
    let outcome = run(&entry, &launch, &result_file);
    let mut task = lock(&entry.task);
    task.ended = Some(clock::now());
    match outcome {
        Ok(Ended {
            code,
            stopped,
            result_line,
            tail,
        }) => {
            task.exit_code = code;
            let printed: Vec<String> = match launch.executor.output {
                Output::ResultEvent => result_line.into_iter().collect(),
                _ => tail.into_iter().collect(),
            };
            let file = read_bounded(&result_file);
            task.result = task::final_message(launch.executor.output, &printed, file.as_deref());
            match stopped {
                Some(Stop::Cancelled) => task.status = TaskStatus::Cancelled,
                Some(Stop::TimedOut) => {
                    task.status = TaskStatus::Failed;
                    task.error = Some(format!(
                        "time limit reached ({} s)",
                        launch.time_limit.as_secs()
                    ));
                }
                None if code == Some(0) => task.status = TaskStatus::Succeeded,
                None => {
                    task.status = TaskStatus::Failed;
                    task.error = Some(match code {
                        Some(code) => format!("exited with code {code}"),
                        None => "ended by a signal".to_owned(),
                    });
                }
            }
        }
        Err(error) => {
            task.status = TaskStatus::Failed;
            task.error = Some(error);
        }
    }
    let _ = save(record, &task);
    let log = lock(&entry.log);
    let text: String = log.lines.iter().map(|line| format!("{line}\n")).collect();
    let _ = fs::write(dir.join("log.txt"), text);
}

enum Stop {
    Cancelled,
    TimedOut,
}

struct Ended {
    code: Option<i32>,
    stopped: Option<Stop>,
    /// The last JSON line of type `result` the harness printed.
    result_line: Option<String>,
    tail: VecDeque<String>,
}

fn run(entry: &Arc<Entry>, launch: &Launch, result_file: &Path) -> Result<Ended, String> {
    let workdir = launch.workdir.display().to_string();
    let args = launch.executor.command_line(
        &launch.extra,
        &result_file.display().to_string(),
        &workdir,
        &launch.instruction,
    );
    let mut command = Command::new(&launch.program);
    command
        .args(&args)
        .current_dir(&launch.workdir)
        .env("IGRIS_TASK_ID", &launch.task.id)
        .stdin(if launch.executor.input == Input::Stdin {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    tree::prepare(&mut command);
    let mut child = command
        .spawn()
        .map_err(|error| format!("cannot start {}: {error}", launch.program.display()))?;
    let group = tree::contain(&child)?;
    {
        let mut task = lock(&entry.task);
        task.status = TaskStatus::Running;
        task.started = Some(clock::now());
    }
    entry.log(&format!("igris: started {}", launch.program.display()));
    if let Some(mut stdin) = child.stdin.take() {
        let instruction = launch.instruction.clone();
        std::thread::spawn(move || {
            let _ = stdin.write_all(instruction.as_bytes());
        });
    }
    let shared = Arc::new(Mutex::new((None::<String>, VecDeque::<String>::new())));
    let readers = [
        child
            .stdout
            .take()
            .map(|out| reader(entry, out, Some(shared.clone()))),
        child.stderr.take().map(|err| reader(entry, err, None)),
    ];
    let deadline = Instant::now() + launch.time_limit;
    let mut stopped = None;
    let mut asked: Option<Instant> = None;
    let status = loop {
        if let Some(status) = child.try_wait().map_err(|error| error.to_string())? {
            break status;
        }
        if stopped.is_none() {
            if entry.cancel.load(Ordering::Relaxed) {
                stopped = Some(Stop::Cancelled);
            } else if Instant::now() >= deadline {
                entry.log("igris: time limit reached");
                stopped = Some(Stop::TimedOut);
            }
            if stopped.is_some() {
                lock(&entry.task).status = TaskStatus::Stopping;
                asked = Some(Instant::now());
                if !group.interrupt() {
                    group.terminate();
                }
            }
        } else if asked.is_some_and(|asked| asked.elapsed() >= GRACE) {
            group.terminate();
            asked = None;
        }
        std::thread::sleep(Duration::from_millis(100));
    };
    // The harness may leave children behind; they go with it.
    group.terminate();
    let collected: Vec<_> = readers.into_iter().flatten().collect();
    for handle in collected {
        let _ = handle.join();
    }
    let (result_line, tail) = std::mem::take(&mut *lock(&shared));
    Ok(Ended {
        code: status.code(),
        stopped,
        result_line,
        tail,
    })
}

type Seen = Arc<Mutex<(Option<String>, VecDeque<String>)>>;

/// Copies one output stream into the log; for standard output, also keeps
/// the last `result` event and the last lines.
fn reader(
    entry: &Arc<Entry>,
    stream: impl Read + Send + 'static,
    seen: Option<Seen>,
) -> std::thread::JoinHandle<()> {
    let entry = entry.clone();
    std::thread::spawn(move || {
        let mut lines = BufReader::new(stream);
        let mut buffer = Vec::new();
        loop {
            buffer.clear();
            match lines.read_until(b'\n', &mut buffer) {
                Ok(0) | Err(_) => break,
                Ok(_) => {}
            }
            let line = String::from_utf8_lossy(&buffer);
            let line = line.trim_end_matches(['\r', '\n']);
            entry.log(line);
            if let Some(seen) = &seen {
                let mut seen = lock(seen);
                if line.starts_with('{')
                    && serde_json::from_str::<Value>(line)
                        .is_ok_and(|value| value["type"] == "result")
                {
                    seen.0 = Some(line.to_owned());
                }
                if !line.trim().is_empty() {
                    if seen.1.len() == TAIL_LIMIT {
                        seen.1.pop_front();
                    }
                    seen.1.push_back(clip(line, LINE_LIMIT));
                }
            }
        }
    })
}

fn read_bounded(path: &Path) -> Option<String> {
    let file = fs::File::open(path).ok()?;
    let mut bytes = Vec::new();
    file.take(64 * 1024).read_to_end(&mut bytes).ok()?;
    Some(String::from_utf8_lossy(&bytes).into_owned())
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

/// The process tree of one task.
#[cfg(windows)]
mod tree {
    use std::os::windows::io::AsRawHandle;
    use std::process::{Child, Command};
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
        JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
        SetInformationJobObject, TerminateJobObject,
    };

    /// A Job Object holding the task and every process it starts. Closing
    /// it, even when the daemon dies, ends them all.
    pub struct Group(HANDLE);

    // The handle is only used through thread-safe Win32 calls.
    unsafe impl Send for Group {}
    unsafe impl Sync for Group {}

    pub fn prepare(_command: &mut Command) {}

    pub fn contain(child: &Child) -> Result<Group, String> {
        // SAFETY: plain Win32 calls on handles this function owns or that
        // `child` keeps open.
        unsafe {
            let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
            if job.is_null() {
                return Err(format!(
                    "cannot create a job object: {}",
                    std::io::Error::last_os_error()
                ));
            }
            let group = Group(job);
            let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
            limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            let set = SetInformationJobObject(
                job,
                JobObjectExtendedLimitInformation,
                (&limits as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
                std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            );
            // A process the harness starts in the instant before this call
            // escapes the job; harness CLIs start nothing that early.
            if set == 0 || AssignProcessToJobObject(job, child.as_raw_handle() as HANDLE) == 0 {
                return Err(format!(
                    "cannot contain the task's processes: {}",
                    std::io::Error::last_os_error()
                ));
            }
            Ok(group)
        }
    }

    impl Group {
        /// The daemon has no console to send Ctrl-Break through: the caller
        /// ends the tree at once.
        pub fn interrupt(&self) -> bool {
            false
        }

        pub fn terminate(&self) {
            // SAFETY: the handle is open until drop.
            unsafe {
                TerminateJobObject(self.0, 1);
            }
        }
    }

    impl Drop for Group {
        fn drop(&mut self) {
            // SAFETY: closed once, here.
            unsafe {
                CloseHandle(self.0);
            }
        }
    }
}

/// The process tree of one task.
#[cfg(unix)]
mod tree {
    use std::os::unix::process::CommandExt;
    use std::process::{Child, Command};

    /// The task's process group: the harness leads it, its children join.
    pub struct Group(i32);

    pub fn prepare(command: &mut Command) {
        command.process_group(0);
    }

    pub fn contain(child: &Child) -> Result<Group, String> {
        i32::try_from(child.id())
            .map(Group)
            .map_err(|error| error.to_string())
    }

    impl Group {
        pub fn interrupt(&self) -> bool {
            // SAFETY: signals the group this task leads.
            unsafe { libc::kill(-self.0, libc::SIGTERM) == 0 }
        }

        pub fn terminate(&self) {
            // SAFETY: as above.
            unsafe {
                libc::kill(-self.0, libc::SIGKILL);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use igris::application::registry;

    struct Scratch {
        dir: PathBuf,
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.dir);
        }
    }

    /// A Git repository registered as project `app` of organization `acme`,
    /// with owner settings for the `fake` executor.
    fn scratch(name: &str, executors: &str) -> (Scratch, Registry) {
        let dir = std::env::temp_dir().join(format!("igris-tasks-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let repo = dir.join("repo");
        fs::create_dir_all(&repo).expect("repo");
        let git = |args: &[&str]| {
            let output = Command::new("git")
                .arg("-C")
                .arg(&repo)
                .args(args)
                .output()
                .expect("git");
            assert!(output.status.success(), "git {args:?}");
        };
        git(&["init", "-q", "-b", "main"]);
        git(&[
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@t",
            "commit",
            "-q",
            "--allow-empty",
            "-m",
            "start",
        ]);
        let path = dir.join("registry.toml");
        fs::write(
            &path,
            format!(
                "schema_version = 1\n[machine]\nid = \"m\"\nos = \"test\"\n[control_plane]\nremote = \"r\"\nrevision = \"main\"\n[[projects]]\nid = \"app\"\norganization = \"acme\"\nremote = \"r\"\nrevision = \"main\"\npath = '{}'\n{executors}",
                repo.display()
            ),
        )
        .expect("registry");
        let registry = registry::load(&path).expect("valid registry");
        (Scratch { dir }, registry)
    }

    /// A fake harness: a script with an absolute path, never a real CLI.
    fn fake(dir: &Path, windows: &str, unix: &str, output: Output) -> Executor {
        let (name, body) = if cfg!(windows) {
            (
                "fake.cmd",
                format!("@echo off\r\n{}\r\n", windows.replace('\n', "\r\n")),
            )
        } else {
            ("fake.sh", format!("#!/bin/sh\n{unix}\n"))
        };
        let script = dir.join(name);
        fs::write(&script, body).expect("script");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).expect("mode");
        }
        Executor {
            harness: "fake".to_owned(),
            program: script.display().to_string(),
            args: vec![],
            input: Input::Stdin,
            output,
        }
    }

    fn request(organization: Option<&str>) -> Request {
        Request {
            harness: "fake".to_owned(),
            project: "app".to_owned(),
            title: "Try it".to_owned(),
            instruction: "say hello".to_owned(),
            base: None,
            organization: organization.map(str::to_owned),
            created_by: None,
            protected: false,
        }
    }

    fn wait(entry: &Entry, done: impl Fn(&Task) -> bool, seconds: u64) -> Task {
        let deadline = Instant::now() + Duration::from_secs(seconds);
        loop {
            let task = entry.task();
            if done(&task) {
                return task;
            }
            assert!(Instant::now() < deadline, "task stuck: {task:?}");
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    #[test]
    fn a_task_runs_in_its_worktree_with_its_id_and_reports_its_result() {
        let (scratch, registry) = scratch("run", "");
        let executor = fake(
            &scratch.dir,
            "cd > where.txt\nfindstr \"^\"\necho {\"type\":\"result\",\"result\":\"done %IGRIS_TASK_ID%\"}",
            "pwd > where.txt\ncat\necho\necho \"{\\\"type\\\":\\\"result\\\",\\\"result\\\":\\\"done $IGRIS_TASK_ID\\\"}\"",
            Output::ResultEvent,
        );
        let tasks =
            Tasks::open(scratch.dir.join("tasks"), scratch.dir.join("signals")).expect("open");
        let launch =
            prepare(&registry, tasks.dir(), &[executor], request(None), 7).expect("prepare");
        let workdir = launch.workdir.clone();
        let entry = tasks.start(launch).expect("start");
        let task = wait(&entry, |task| task.status.finished(), 30);
        assert_eq!(
            task.status,
            TaskStatus::Succeeded,
            "{:?}",
            entry.describe(true)
        );
        assert_eq!(task.result, Some(format!("done {}", task.id)));
        assert_eq!(task.branch, Some(format!("igris/task/{}", task.id)));
        assert_eq!(task.organization, "acme");
        assert!(
            workdir.join("where.txt").is_file(),
            "ran outside its worktree"
        );
        let log = entry.describe(true)["log"].to_string();
        assert!(log.contains("say hello"), "instruction not on stdin: {log}");
        let record: Task = serde_json::from_str(
            &fs::read_to_string(tasks.dir().join(&task.id).join("task.json")).expect("record"),
        )
        .expect("json");
        assert_eq!(record.status, TaskStatus::Succeeded);
        assert!(
            !fs::read_to_string(tasks.dir().join(&task.id).join("task.json"))
                .unwrap()
                .contains("say hello")
        );
    }

    fn ticking(dir: &Path) -> (Executor, PathBuf) {
        let ticks = dir.join("ticks.txt");
        let executor = fake(
            dir,
            &format!(
                "start /b cmd /c \"for /l %%i in (0,0,1) do (echo x>>\"{}\" & ping -n 2 127.0.0.1 >nul)\"\n:loop\nping -n 2 127.0.0.1 >nul\ngoto loop",
                ticks.display()
            ),
            &format!(
                "( while true; do echo x >> '{}'; sleep 0.2; done ) &\nwhile true; do sleep 0.2; done",
                ticks.display()
            ),
            Output::Text,
        );
        (executor, ticks)
    }

    fn size(path: &Path) -> u64 {
        fs::metadata(path).map(|meta| meta.len()).unwrap_or(0)
    }

    fn assert_tree_ended(ticks: &Path) {
        let before = size(ticks);
        std::thread::sleep(Duration::from_millis(2500));
        assert_eq!(size(ticks), before, "a child of the task still runs");
    }

    #[test]
    fn cancel_ends_the_whole_process_tree() {
        let (scratch, registry) = scratch("cancel", "");
        let (executor, ticks) = ticking(&scratch.dir);
        let tasks =
            Tasks::open(scratch.dir.join("tasks"), scratch.dir.join("signals")).expect("open");
        let launch =
            prepare(&registry, tasks.dir(), &[executor], request(None), 1).expect("prepare");
        let entry = tasks.start(launch).expect("start");
        let deadline = Instant::now() + Duration::from_secs(20);
        while size(&ticks) == 0 {
            assert!(Instant::now() < deadline, "the child never started");
            std::thread::sleep(Duration::from_millis(50));
        }
        let id = entry.task().id;
        assert!(
            tasks.cancel(&id, Some("other"), "t").is_none(),
            "another organization cancelled it"
        );
        tasks.cancel(&id, Some("acme"), "t").expect("cancel");
        let task = wait(&entry, |task| task.status.finished(), 20);
        assert_eq!(task.status, TaskStatus::Cancelled);
        assert_tree_ended(&ticks);
    }

    #[test]
    fn the_time_limit_ends_the_whole_process_tree() {
        let (scratch, registry) = scratch("limit", "");
        let (executor, ticks) = ticking(&scratch.dir);
        let tasks =
            Tasks::open(scratch.dir.join("tasks"), scratch.dir.join("signals")).expect("open");
        let mut launch =
            prepare(&registry, tasks.dir(), &[executor], request(None), 2).expect("prepare");
        launch.time_limit = Duration::from_millis(1500);
        let entry = tasks.start(launch).expect("start");
        let task = wait(&entry, |task| task.status.finished(), 30);
        assert_eq!(task.status, TaskStatus::Failed);
        assert_eq!(task.error.as_deref(), Some("time limit reached (1 s)"));
        assert_tree_ended(&ticks);
    }

    #[test]
    fn owner_settings_apply_and_scoped_requests_stay_in_their_organization() {
        let (scratch, registry) = scratch(
            "prepare",
            "[executors.fake]\nargs = [\"--yolo\"]\ntime_limit = 60\n",
        );
        let executor = fake(&scratch.dir, "echo", "echo", Output::Text);
        let tasks_dir = scratch.dir.join("tasks");
        let executors = [executor];
        assert!(matches!(
            prepare(&registry, &tasks_dir, &executors, request(Some("other")), 3),
            Err(Refusal::NotFound(_))
        ));
        let mut unknown = request(None);
        unknown.harness = "codex".to_owned();
        assert!(matches!(
            prepare(&registry, &tasks_dir, &executors, unknown, 3),
            Err(Refusal::Invalid(_))
        ));
        let mut empty = request(None);
        empty.instruction = " ".to_owned();
        assert!(matches!(
            prepare(&registry, &tasks_dir, &executors, empty, 3),
            Err(Refusal::Invalid(_))
        ));
        let launch =
            prepare(&registry, &tasks_dir, &executors, request(Some("acme")), 3).expect("prepare");
        assert_eq!(launch.extra, ["--yolo"]);
        assert_eq!(launch.time_limit, Duration::from_secs(60));
        assert!(launch.workdir.join(".git").exists());
    }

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
    }
}
