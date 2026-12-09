//! Running tasks as child processes, with a limit on how many at once.
//!
//! A task is accepted if there is room to run it or to queue it, and refused
//! otherwise: under load the caller is told to come back, instead of the
//! server piling up work it can't hold. Jobs are kept in memory only.

use relay_compute::ipc::{IpcCallback, IpcRequest};
use serde::Serialize;
use serde_json::Value;
use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::AsyncWriteExt;
use tokio::sync::Semaphore;

/// Finished jobs kept for reading back; older ones are forgotten.
const KEEP_FINISHED: usize = 100;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    Queued,
    Running,
    Done,
    Failed,
}

#[derive(Debug, Clone, Serialize)]
pub struct Job {
    pub job_id: String,
    pub task: String,
    pub status: Status,
    pub result: Value,
    pub error: Option<String>,
}

#[derive(Default)]
struct Table {
    jobs: HashMap<String, Job>,
    finished: VecDeque<String>,
    /// Accepted and not finished yet: running plus queued.
    open: usize,
    last_id: u64,
}

#[derive(Clone)]
pub struct Jobs {
    table: Arc<Mutex<Table>>,
    slots: Arc<Semaphore>,
    capacity: usize,
    timeout: Duration,
    child: PathBuf,
    callback_port: u16,
}

impl Jobs {
    pub fn new(tasks: &crate::config::Tasks, child: PathBuf, callback_port: u16) -> Self {
        Self {
            table: Arc::default(),
            slots: Arc::new(Semaphore::new(tasks.max_running)),
            capacity: tasks.max_running + tasks.max_queued,
            timeout: Duration::from_secs(tasks.timeout_seconds),
            child,
            callback_port,
        }
    }

    /// Accepts a task and returns its job id, or `None` when full.
    pub fn submit(&self, task: &str, payload: Value) -> Option<String> {
        let job_id = {
            let mut table = self.table.lock().unwrap();
            if table.open >= self.capacity {
                return None;
            }
            table.open += 1;
            table.last_id += 1;
            let job_id = format!("job-{}", table.last_id);
            let job = Job {
                job_id: job_id.clone(),
                task: task.to_string(),
                status: Status::Queued,
                result: Value::Null,
                error: None,
            };
            table.jobs.insert(job_id.clone(), job);
            job_id
        };

        let jobs = self.clone();
        let request = IpcRequest {
            job_id: job_id.clone(),
            task: task.to_string(),
            payload,
            callback_port: self.callback_port,
        };
        tokio::spawn(async move { jobs.run(request).await });
        Some(job_id)
    }

    async fn run(&self, request: IpcRequest) {
        let job_id = request.job_id.clone();
        // The semaphore is never closed, so this only waits for a free slot.
        let _slot = self.slots.acquire().await;
        if let Some(job) = self.table.lock().unwrap().jobs.get_mut(&job_id) {
            job.status = Status::Running;
        }

        let ended = match tokio::time::timeout(self.timeout, self.run_child(&request)).await {
            Ok(Ok(())) => "the task process ended without reporting a result".to_string(),
            Ok(Err(e)) => e,
            Err(_) => "the task took too long and was stopped".to_string(),
        };
        // Does nothing if the child already reported.
        self.finish(&job_id, Status::Failed, Value::Null, Some(ended));
        self.table.lock().unwrap().open -= 1;
    }

    async fn run_child(&self, request: &IpcRequest) -> Result<(), String> {
        let mut child = tokio::process::Command::new(&self.child)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::inherit())
            // a timed-out task must not keep running
            .kill_on_drop(true)
            .spawn()
            .map_err(|e| format!("could not start {}: {e}", self.child.display()))?;

        let body = serde_json::to_vec(request).map_err(|e| e.to_string())?;
        let mut stdin = child.stdin.take().ok_or("the child has no stdin")?;
        stdin.write_all(&body).await.map_err(|e| e.to_string())?;
        drop(stdin);

        let status = child.wait().await.map_err(|e| e.to_string())?;
        if status.success() {
            Ok(())
        } else {
            Err(format!("the task process failed ({status})"))
        }
    }

    /// Records the child's own report. `false` for a job that isn't running.
    pub fn report(&self, callback: IpcCallback) -> bool {
        let status = if callback.success { Status::Done } else { Status::Failed };
        self.finish(&callback.job_id, status, callback.result, callback.error)
    }

    fn finish(&self, job_id: &str, status: Status, result: Value, error: Option<String>) -> bool {
        let mut table = self.table.lock().unwrap();
        let Some(job) = table.jobs.get_mut(job_id) else { return false };
        if job.status != Status::Running {
            return false;
        }
        job.status = status;
        job.result = result;
        job.error = error;
        table.finished.push_back(job_id.to_string());
        while table.finished.len() > KEEP_FINISHED {
            if let Some(old) = table.finished.pop_front() {
                table.jobs.remove(&old);
            }
        }
        true
    }

    pub fn get(&self, job_id: &str) -> Option<Job> {
        self.table.lock().unwrap().jobs.get(job_id).cloned()
    }

    /// `(running, queued)`.
    pub fn load(&self) -> (usize, usize) {
        let table = self.table.lock().unwrap();
        let count = |s| table.jobs.values().filter(|j| j.status == s).count();
        (count(Status::Running), count(Status::Queued))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Tasks;
    use serde_json::json;

    fn jobs(max_running: usize, max_queued: usize) -> Jobs {
        let tasks = Tasks { max_running, max_queued, timeout_seconds: 5 };
        Jobs::new(&tasks, PathBuf::from("no-such-child"), 0)
    }

    async fn settled(jobs: &Jobs, id: &str) -> Job {
        for _ in 0..200 {
            let job = jobs.get(id).unwrap();
            if matches!(job.status, Status::Done | Status::Failed) && jobs.table.lock().unwrap().open == 0 {
                return job;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("{id} never finished");
    }

    #[tokio::test]
    async fn work_beyond_running_and_queued_is_refused() {
        let jobs = jobs(1, 1);
        // Nothing runs until this test yields, so both stay open.
        assert!(jobs.submit("ping", json!({})).is_some());
        assert!(jobs.submit("ping", json!({})).is_some());
        assert!(jobs.submit("ping", json!({})).is_none());
    }

    #[tokio::test]
    async fn a_child_that_cannot_start_fails_the_job_and_frees_its_place() {
        let jobs = jobs(1, 0);
        let id = jobs.submit("ping", json!({})).unwrap();
        let job = settled(&jobs, &id).await;
        assert_eq!(job.status, Status::Failed);
        assert!(job.error.unwrap().contains("could not start"));
        assert!(jobs.submit("ping", json!({})).is_some());
    }

    #[tokio::test]
    async fn a_report_for_an_unknown_job_is_ignored() {
        let report = IpcCallback { job_id: "job-9".into(), success: true, result: Value::Null, error: None };
        assert!(!jobs(1, 0).report(report));
    }
}
