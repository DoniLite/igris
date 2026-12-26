//! Running a launched task: the harness process, its output copied into
//! the bounded log, cancellation and the time limit, and the outcome.

use super::*;
use igris::adapters::clock;
use igris::domain::task::{self, Input, Output, TaskStatus};
use std::collections::VecDeque;
use std::fs;
use std::io::{Read, Write};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Runs the process, watches for cancellation and the time limit, and
/// records the outcome.
pub(super) fn supervise(entry: Arc<Entry>, launch: Launch, record: &Path, health: &Path) {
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
            // A harness writes its result file itself: redacted like its
            // output, whole and on disk, before any part of it is read.
            if !launch.secrets.is_empty()
                && let Err(error) = redact_file(&result_file, &redactor(&launch))
            {
                let _ = fs::remove_file(&result_file);
                entry.log(&format!("igris: removed the result file: {error}"));
            }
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
    keep_health(health, &task, &entry);
    let _ = save(record, &task);
    let log = lock(&entry.log);
    let text: String = log.lines.iter().map(|line| format!("{line}\n")).collect();
    let _ = fs::write(dir.join("log.txt"), text);
}

/// Records how the harness did (spec 0026 F2): a success clears its
/// failures; a failure is classified from its result, error, and last log
/// lines, all already redacted. A cancel or a time limit says nothing
/// about the harness.
fn keep_health(health: &Path, task: &igris::domain::task::Task, entry: &Entry) {
    use igris::domain::harness_health;
    let outcome = match task.status {
        TaskStatus::Succeeded => None,
        TaskStatus::Failed
            if !task
                .error
                .as_deref()
                .is_some_and(|error| error.starts_with("time limit")) =>
        {
            let tail: Vec<String> = {
                let log = lock(&entry.log);
                log.lines.iter().rev().take(40).rev().cloned().collect()
            };
            let mut texts: Vec<&str> = vec![
                task.result.as_deref().unwrap_or_default(),
                task.error.as_deref().unwrap_or_default(),
            ];
            texts.extend(tail.iter().map(String::as_str));
            let failure = harness_health::classify(task.exit_code, &texts);
            Some((failure, harness_health::summary(failure, &texts)))
        }
        _ => return,
    };
    let _ = igris::application::harness_health::record(
        health,
        &task.harness,
        task.model.as_deref(),
        outcome,
        &clock::now(),
    );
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
        .stdin(if launch.executor.input == Input::Stdin {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for secret in &launch.secrets {
        command.env(&secret.env, &secret.value);
    }
    // Last, so no secret's variable can stand in for them.
    command
        .env("IGRIS_TASK_ID", &launch.task.id)
        .env("IGRIS_PROJECT", &launch.task.project);
    // A context task (spec 0027 C3) names its context beside the reserved
    // project id, for `igris mcp serve`, `secret run`, and `mcp run`.
    if launch.task.project == igris::domain::context::CONTEXT_PLACE {
        command.env("IGRIS_CONTEXT", &launch.task.organization);
    }
    if let Some(group) = &launch.task.group {
        command.env("IGRIS_GROUP", group);
    }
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
    if !launch.secrets.is_empty() {
        let given: Vec<String> = launch
            .secrets
            .iter()
            .map(|secret| format!("{} as {}", secret.id, secret.env))
            .collect();
        entry.log(&format!("igris: gave the secrets {}", given.join(", ")));
    }
    if let Some(note) = &launch.secrets_note {
        entry.log(&format!("igris: no secret given: {note}"));
    }
    for gap in &launch.policy_gaps {
        entry.log(&format!(
            "igris: policy rule not given to the harness: {gap}"
        ));
    }
    let redactor = Arc::new(redactor(launch));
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
            .map(|out| reader(entry, out, Some(shared.clone()), redactor.clone())),
        child
            .stderr
            .take()
            .map(|err| reader(entry, err, None, redactor.clone())),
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

/// The redactor of the values given to the task.
fn redactor(launch: &Launch) -> igris::domain::redact::Redactor {
    let pairs: Vec<(String, String)> = launch
        .secrets
        .iter()
        .map(|secret| (secret.id.clone(), secret.value.clone()))
        .collect();
    igris::domain::redact::Redactor::new(&pairs)
}

/// Copies one output stream into the log, every given value replaced
/// before anything is kept, even when it is split across reads; for
/// standard output, also keeps the last `result` event and the last lines.
fn reader(
    entry: &Arc<Entry>,
    mut stream: impl Read + Send + 'static,
    seen: Option<Seen>,
    redactor: Arc<igris::domain::redact::Redactor>,
) -> std::thread::JoinHandle<()> {
    let entry = entry.clone();
    std::thread::spawn(move || {
        let mut redacting = redactor.stream();
        let mut pending: Vec<u8> = Vec::new();
        let mut text = String::new();
        let mut buffer = [0u8; 8192];
        loop {
            let read = match stream.read(&mut buffer) {
                Ok(0) => break,
                Ok(read) => read,
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(_) => break,
            };
            pending.extend_from_slice(&buffer[..read]);
            let chunk = igris::domain::redact::take_utf8(&mut pending);
            text.push_str(&redacting.push(&chunk));
            while let Some(end) = text.find('\n') {
                let line: String = text.drain(..=end).collect();
                keep(&entry, seen.as_ref(), line.trim_end_matches(['\r', '\n']));
            }
            // A line without an end is kept in parts, never held whole.
            if text.len() > LONG_LINE {
                let cut = (0..=LONG_LINE)
                    .rev()
                    .find(|&at| text.is_char_boundary(at))
                    .unwrap_or(0);
                let part: String = text.drain(..cut).collect();
                keep(&entry, seen.as_ref(), &part);
            }
        }
        let rest = String::from_utf8_lossy(&pending).into_owned();
        text.push_str(&redacting.push(&rest));
        text.push_str(&redacting.finish());
        for line in text.lines() {
            keep(&entry, seen.as_ref(), line.trim_end_matches('\r'));
        }
    })
}

/// Logs one redacted line; for standard output, also notes a `result`
/// event and keeps the last lines.
fn keep(entry: &Entry, seen: Option<&Seen>, line: &str) {
    entry.log(line);
    if let Some(seen) = seen {
        let mut seen = lock(seen);
        if task::is_result_line(line) {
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

/// The longest part of a line kept before its end arrives.
const LONG_LINE: usize = 64 * 1024;

/// Rewrites the file at `path` with every given value replaced, reading it
/// in chunks; a file that is not there is left so.
fn redact_file(path: &Path, redactor: &igris::domain::redact::Redactor) -> std::io::Result<()> {
    use std::io::Write;
    let mut input = match fs::File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error),
    };
    let redacted = path.with_extension("redacting");
    let mut output = std::io::BufWriter::new(fs::File::create(&redacted)?);
    let mut stream = redactor.stream();
    let mut pending = Vec::new();
    let mut buffer = [0u8; 8192];
    loop {
        let read = match input.read(&mut buffer) {
            Ok(0) => break,
            Ok(read) => read,
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
        };
        pending.extend_from_slice(&buffer[..read]);
        let chunk = igris::domain::redact::take_utf8(&mut pending);
        output.write_all(stream.push(&chunk).as_bytes())?;
    }
    output.write_all(stream.push(&String::from_utf8_lossy(&pending)).as_bytes())?;
    output.write_all(stream.finish().as_bytes())?;
    output
        .into_inner()
        .map_err(|error| error.into_error())?
        .sync_all()?;
    drop(input);
    fs::rename(&redacted, path)
}

fn read_bounded(path: &Path) -> Option<String> {
    let file = fs::File::open(path).ok()?;
    let mut bytes = Vec::new();
    file.take(64 * 1024).read_to_end(&mut bytes).ok()?;
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tasks::testing::*;
    use crate::tasks::{Tasks, prepare};
    use igris::domain::task::Executor;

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
        let launch = prepare(
            &registry,
            tasks.dir(),
            std::path::Path::new("no-policies"),
            &[executor],
            request(None),
            7,
        )
        .expect("prepare");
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

    #[test]
    fn a_task_receives_its_secrets_and_never_returns_their_values() {
        let (scratch, registry) = scratch("secrets", "");
        let mut executor = fake(
            &scratch.dir,
            "echo token=%COOLIFY_TOKEN%\n>\"%~1\" echo %COOLIFY_TOKEN%\necho {\"type\":\"result\",\"result\":\"used %COOLIFY_TOKEN%\"}",
            "echo \"token=$COOLIFY_TOKEN\"\necho \"$COOLIFY_TOKEN\" > \"$1\"\necho \"{\\\"type\\\":\\\"result\\\",\\\"result\\\":\\\"used $COOLIFY_TOKEN\\\"}\"",
            Output::ResultEvent,
        );
        executor.args = vec!["{result_file}".to_owned()];
        let tasks =
            Tasks::open(scratch.dir.join("tasks"), scratch.dir.join("signals")).expect("open");
        let mut launch = prepare(
            &registry,
            tasks.dir(),
            std::path::Path::new("no-policies"),
            &[executor],
            request(None),
            9,
        )
        .expect("prepare");
        let value = "c00l1fy-t4sk-v4lue";
        launch.secrets = vec![igris::application::secrets::Given {
            id: "acme.coolify".to_owned(),
            env: "COOLIFY_TOKEN".to_owned(),
            value: value.to_owned(),
        }];
        let entry = tasks.start(launch).expect("start");
        let task = wait(&entry, |task| task.status.finished(), 30);
        let described = entry.describe(true).to_string();
        assert!(!described.contains(value), "{described}");
        assert!(
            described.contains("token=[secret acme.coolify]"),
            "{described}"
        );
        assert_eq!(task.result.as_deref(), Some("used [secret acme.coolify]"));
        let dir = tasks.dir().join(&task.id);
        for file in ["task.json", "log.txt"] {
            let text = fs::read_to_string(dir.join(file)).unwrap_or_default();
            assert!(!text.contains(value), "{file}: {text}");
        }
    }

    #[test]
    fn a_result_file_is_redacted_too() {
        let (scratch, registry) = scratch("secret-file", "");
        let mut executor = fake(
            &scratch.dir,
            ">\"%~1\" echo deployed with %COOLIFY_TOKEN%",
            "echo \"deployed with $COOLIFY_TOKEN\" > \"$1\"",
            Output::ResultFile,
        );
        executor.args = vec!["{result_file}".to_owned()];
        let tasks =
            Tasks::open(scratch.dir.join("tasks"), scratch.dir.join("signals")).expect("open");
        let mut launch = prepare(
            &registry,
            tasks.dir(),
            std::path::Path::new("no-policies"),
            &[executor],
            request(None),
            11,
        )
        .expect("prepare");
        launch.secrets = vec![igris::application::secrets::Given {
            id: "acme.coolify".to_owned(),
            env: "COOLIFY_TOKEN".to_owned(),
            value: "c00l1fy-f1le-v4lue".to_owned(),
        }];
        let entry = tasks.start(launch).expect("start");
        let task = wait(&entry, |task| task.status.finished(), 30);
        assert_eq!(
            task.result.as_deref().map(str::trim),
            Some("deployed with [secret acme.coolify]")
        );
        let on_disk =
            fs::read_to_string(tasks.dir().join(&task.id).join("result.txt")).expect("result file");
        assert!(!on_disk.contains("c00l1fy-f1le-v4lue"), "{on_disk}");
        assert!(on_disk.contains("[secret acme.coolify]"), "{on_disk}");
    }

    #[test]
    fn an_antigravity_stream_gives_its_result_with_secrets_redacted() {
        let (scratch, registry) = scratch("agy-stream", "");
        let executor = fake(
            &scratch.dir,
            "echo {\"event\":\"init\",\"init\":{\"cwd\":\"x\"}}\necho {\"event\":\"result\",\"result\":{\"status\":\"SUCCESS\",\"response\":\"deployed with %COOLIFY_TOKEN%\"}}",
            "echo '{\"event\":\"init\",\"init\":{\"cwd\":\"x\"}}'\necho \"{\\\"event\\\":\\\"result\\\",\\\"result\\\":{\\\"status\\\":\\\"SUCCESS\\\",\\\"response\\\":\\\"deployed with $COOLIFY_TOKEN\\\"}}\"",
            Output::ResultEvent,
        );
        let tasks =
            Tasks::open(scratch.dir.join("tasks"), scratch.dir.join("signals")).expect("open");
        let mut launch = prepare(
            &registry,
            tasks.dir(),
            std::path::Path::new("no-policies"),
            &[executor],
            request(None),
            12,
        )
        .expect("prepare");
        launch.secrets = vec![igris::application::secrets::Given {
            id: "acme.coolify".to_owned(),
            env: "COOLIFY_TOKEN".to_owned(),
            value: "c00l1fy-agy-v4lue".to_owned(),
        }];
        let entry = tasks.start(launch).expect("start");
        let task = wait(&entry, |task| task.status.finished(), 30);
        assert_eq!(
            task.result.as_deref(),
            Some("deployed with [secret acme.coolify]"),
            "{task:?}"
        );
    }

    #[test]
    fn a_failed_login_keeps_the_harness_out_until_a_run_succeeds() {
        use igris::application::harness_health;
        use igris::domain::harness_health::Failure;
        let (scratch, registry) = scratch("health", "");
        let tasks =
            Tasks::open(scratch.dir.join("tasks"), scratch.dir.join("signals")).expect("open");
        let run = |executor: Executor, sequence: u16| {
            let launch = prepare(
                &registry,
                tasks.dir(),
                std::path::Path::new("no-policies"),
                &[executor],
                request(None),
                sequence,
            )
            .expect("prepare");
            let entry = tasks.start(launch).expect("start");
            wait(&entry, |task| task.status.finished(), 30)
        };
        let failed = run(
            fake(
                &scratch.dir,
                "echo Failed to authenticate: run claude auth login\nexit /b 1",
                "echo 'Failed to authenticate: run claude auth login'\nexit 1",
                Output::Text,
            ),
            1,
        );
        assert_eq!(failed.status, TaskStatus::Failed);
        let records = harness_health::load(&tasks.health_file());
        assert_eq!(records.len(), 1, "{records:?}");
        assert_eq!(records[0].harness, "fake");
        assert_eq!(records[0].failure, Failure::Auth);
        assert!(
            records[0].message.contains("Failed to authenticate"),
            "{records:?}"
        );
        let offered: std::collections::BTreeMap<String, Vec<String>> =
            [("fake".to_owned(), Vec::new())].into_iter().collect();
        assert!(harness_health::usable(offered, &records).is_empty());

        let done = run(
            fake(&scratch.dir, "echo done", "echo done", Output::Text),
            2,
        );
        assert_eq!(done.status, TaskStatus::Succeeded);
        assert!(harness_health::load(&tasks.health_file()).is_empty());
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
        let launch = prepare(
            &registry,
            tasks.dir(),
            std::path::Path::new("no-policies"),
            &[executor],
            request(None),
            1,
        )
        .expect("prepare");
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
        let mut launch = prepare(
            &registry,
            tasks.dir(),
            std::path::Path::new("no-policies"),
            &[executor],
            request(None),
            2,
        )
        .expect("prepare");
        launch.time_limit = Duration::from_millis(1500);
        let entry = tasks.start(launch).expect("start");
        let task = wait(&entry, |task| task.status.finished(), 30);
        assert_eq!(task.status, TaskStatus::Failed);
        assert_eq!(task.error.as_deref(), Some("time limit reached (1 s)"));
        assert_tree_ended(&ticks);
    }
}
