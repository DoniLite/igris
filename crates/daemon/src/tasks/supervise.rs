//! Running a launched task: the harness process, its output copied into
//! the bounded log, cancellation and the time limit, and the outcome.

use super::*;
use igris::adapters::clock;
use igris::domain::task::{self, Input, Output, TaskStatus};
use serde_json::Value;
use std::collections::VecDeque;
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Runs the process, watches for cancellation and the time limit, and
/// records the outcome.
pub(super) fn supervise(entry: Arc<Entry>, launch: Launch, record: &Path) {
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
}
