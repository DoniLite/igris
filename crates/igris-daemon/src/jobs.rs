//! Background jobs: one worker thread each, a bounded log, cooperative
//! cancellation. Jobs do not survive a daemon restart.

use igris_core::adapters::clock;
use serde::Serialize;
use serde_json::{Value, json};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

/// Log lines kept per job; older ones are dropped.
pub const LOG_LIMIT: usize = 500;
/// Finished jobs kept for inspection.
const FINISHED_LIMIT: usize = 50;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    Queued,
    Running,
    Succeeded,
    Failed,
    Cancelled,
}

impl Status {
    fn finished(self) -> bool {
        matches!(self, Status::Succeeded | Status::Failed | Status::Cancelled)
    }
}

struct Progress {
    status: Status,
    started: Option<String>,
    ended: Option<String>,
    log: VecDeque<String>,
    dropped: usize,
    result: Option<Value>,
    error: Option<String>,
}

pub struct Job {
    pub id: String,
    pub kind: String,
    created: String,
    cancel: AtomicBool,
    progress: Mutex<Progress>,
}

impl Job {
    fn progress(&self) -> MutexGuard<'_, Progress> {
        self.progress
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    pub fn status(&self) -> Status {
        self.progress().status
    }

    /// Appends a line to the bounded log.
    pub fn log(&self, line: &str) {
        let mut progress = self.progress();
        if progress.log.len() == LOG_LIMIT {
            progress.log.pop_front();
            progress.dropped += 1;
        }
        progress.log.push_back(line.to_owned());
    }

    /// Whether the job was asked to stop; work checks it between steps.
    pub fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }

    /// The job as JSON, with its log when `with_log`.
    pub fn describe(&self, with_log: bool) -> Value {
        let progress = self.progress();
        let mut value = json!({
            "id": self.id,
            "kind": self.kind,
            "status": progress.status,
            "created": self.created,
            "started": progress.started,
            "ended": progress.ended,
            "result": progress.result,
            "error": progress.error,
        });
        if with_log {
            value["log"] = json!(progress.log);
            value["log_dropped"] = json!(progress.dropped);
        }
        value
    }
}

/// The work of one job: runs on its own thread, logs and checks
/// cancellation through the job.
pub type Work = Box<dyn FnOnce(&Job) -> Result<Value, String> + Send>;

#[derive(Default)]
pub struct Jobs {
    next: AtomicU64,
    jobs: Mutex<Vec<Arc<Job>>>,
}

pub enum Started {
    New(Arc<Job>),
    /// A job of that kind is already queued or running.
    Existing(Arc<Job>),
}

impl Jobs {
    fn jobs(&self) -> MutexGuard<'_, Vec<Arc<Job>>> {
        self.jobs
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Starts `work` as a job of `kind`, unless one of that kind is still
    /// queued or running.
    pub fn start(&self, kind: &str, work: Work) -> Result<Started, String> {
        let job = {
            let mut jobs = self.jobs();
            if let Some(job) = jobs
                .iter()
                .find(|job| job.kind == kind && !job.status().finished())
            {
                return Ok(Started::Existing(job.clone()));
            }
            let id = format!("job-{}", self.next.fetch_add(1, Ordering::Relaxed) + 1);
            let job = Arc::new(Job {
                id,
                kind: kind.to_owned(),
                created: clock::now(),
                cancel: AtomicBool::new(false),
                progress: Mutex::new(Progress {
                    status: Status::Queued,
                    started: None,
                    ended: None,
                    log: VecDeque::new(),
                    dropped: 0,
                    result: None,
                    error: None,
                }),
            });
            jobs.push(job.clone());
            let finished: Vec<usize> = jobs
                .iter()
                .enumerate()
                .filter(|(_, job)| job.status().finished())
                .map(|(index, _)| index)
                .collect();
            for index in finished
                .iter()
                .take(finished.len().saturating_sub(FINISHED_LIMIT))
                .rev()
            {
                jobs.remove(*index);
            }
            job
        };
        let worker = job.clone();
        std::thread::Builder::new()
            .name(format!("igris-{}", job.id))
            .spawn(move || run(&worker, work))
            .map_err(|error| format!("cannot start job: {error}"))?;
        Ok(Started::New(job))
    }

    pub fn list(&self) -> Vec<Arc<Job>> {
        self.jobs().clone()
    }

    pub fn get(&self, id: &str) -> Option<Arc<Job>> {
        self.jobs().iter().find(|job| job.id == id).cloned()
    }

    /// Asks a job to stop; finished jobs are left as they are.
    pub fn cancel(&self, id: &str) -> Option<Arc<Job>> {
        let job = self.get(id)?;
        if !job.status().finished() {
            job.cancel.store(true, Ordering::Relaxed);
            job.log("cancellation requested");
        }
        Some(job)
    }
}

fn run(job: &Job, work: Work) {
    {
        let mut progress = job.progress();
        progress.status = Status::Running;
        progress.started = Some(clock::now());
    }
    let outcome = work(job);
    let mut progress = job.progress();
    progress.ended = Some(clock::now());
    match outcome {
        Ok(result) => {
            progress.status = if job.cancelled() {
                Status::Cancelled
            } else {
                Status::Succeeded
            };
            progress.result = Some(result);
        }
        Err(error) => {
            progress.status = Status::Failed;
            progress.error = Some(error);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    fn wait_until(job: &Job, done: impl Fn(Status) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while !done(job.status()) {
            assert!(Instant::now() < deadline, "job stuck in {:?}", job.status());
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn started(outcome: Started) -> Arc<Job> {
        match outcome {
            Started::New(job) => job,
            Started::Existing(_) => panic!("expected a new job"),
        }
    }

    #[test]
    fn a_job_runs_logs_and_succeeds() {
        let jobs = Jobs::default();
        let job = started(
            jobs.start(
                "demo",
                Box::new(|job| {
                    job.log("working");
                    Ok(json!({"done": 1}))
                }),
            )
            .expect("start"),
        );
        wait_until(&job, Status::finished);
        let value = job.describe(true);
        assert_eq!(value["status"], "succeeded");
        assert_eq!(value["result"]["done"], 1);
        assert_eq!(value["log"][0], "working");
        assert!(value["ended"].is_string());
    }

    #[test]
    fn a_failure_is_reported() {
        let jobs = Jobs::default();
        let job = started(
            jobs.start("demo", Box::new(|_| Err("broken".to_owned())))
                .expect("start"),
        );
        wait_until(&job, Status::finished);
        assert_eq!(job.describe(false)["status"], "failed");
        assert_eq!(job.describe(false)["error"], "broken");
    }

    #[test]
    fn one_job_per_kind_runs_at_a_time_and_cancellation_is_cooperative() {
        let jobs = Jobs::default();
        let job = started(
            jobs.start(
                "slow",
                Box::new(|job| {
                    while !job.cancelled() {
                        std::thread::sleep(Duration::from_millis(5));
                    }
                    Ok(json!({}))
                }),
            )
            .expect("start"),
        );
        wait_until(&job, |status| status == Status::Running);
        match jobs
            .start("slow", Box::new(|_| Ok(json!({}))))
            .expect("start")
        {
            Started::Existing(existing) => assert_eq!(existing.id, job.id),
            Started::New(_) => panic!("a second job of the same kind started"),
        }
        jobs.cancel(&job.id).expect("known job");
        wait_until(&job, Status::finished);
        assert_eq!(job.status(), Status::Cancelled);
    }

    #[test]
    fn the_log_keeps_the_last_lines() {
        let jobs = Jobs::default();
        let job = started(
            jobs.start(
                "chatty",
                Box::new(|job| {
                    for line in 0..LOG_LIMIT + 7 {
                        job.log(&line.to_string());
                    }
                    Ok(json!({}))
                }),
            )
            .expect("start"),
        );
        wait_until(&job, Status::finished);
        let value = job.describe(true);
        assert_eq!(value["log"].as_array().map(Vec::len), Some(LOG_LIMIT));
        assert_eq!(value["log"][0], "7");
        assert_eq!(value["log_dropped"], 7);
    }
}
