//! Transfer queue with pause/resume/cancel (plan §3.3, §3.4). Port of
//! `syncflow_engine/queue.py`, including the `queue.json` shape.
//!
//! Jobs run one at a time (serialized writes, plan §6.5), either on the
//! calling thread ([`TransferQueue::run_all`]) or a background worker
//! ([`TransferQueue::start`]). Each running job carries a
//! [`CancellationToken`], so pause blocks between files/chunks, resume
//! continues, and cancel marks remaining files cancelled without
//! tearing the file in flight. A job found `running`/`paused` after a
//! restart is reset to `queued`: its sync is safely re-plannable.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

use serde::{Deserialize, Serialize};

use crate::control::{CancellationToken, SyncProgress};
use crate::error::{Error, Result};
use crate::model::{SyncMode, SyncResult};
use crate::relationships::{resolve_state_dir, RelationshipStore};
use crate::sync::{sync_directories_with_control, SyncOptions};
use crate::util;

pub const QUEUED: &str = "queued";
pub const RUNNING: &str = "running";
pub const PAUSED: &str = "paused";
pub const CANCELLED: &str = "cancelled";
pub const COMPLETED: &str = "completed";
pub const FAILED: &str = "failed";

/// One queued sync: either a relationship or an ad-hoc folder pair.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct QueueJob {
    pub id: String,
    pub label: String,
    #[serde(default = "default_state")]
    pub state: String,
    #[serde(default)]
    pub relationship_id: Option<String>,
    #[serde(default)]
    pub source: Option<String>,
    #[serde(default)]
    pub destination: Option<String>,
    #[serde(default = "default_mode")]
    pub mode: String,
    #[serde(default)]
    pub exclusions: Vec<String>,
    #[serde(default)]
    pub created_at: String,
    #[serde(default)]
    pub started_at: Option<String>,
    #[serde(default)]
    pub finished_at: Option<String>,
    #[serde(default)]
    pub detail: String,
    #[serde(default)]
    pub counts: Option<std::collections::BTreeMap<String, usize>>,
}

fn default_state() -> String {
    QUEUED.to_string()
}

fn default_mode() -> String {
    "backup".to_string()
}

struct Inner {
    jobs: Vec<QueueJob>,
    controls: HashMap<String, CancellationToken>,
    results: HashMap<String, SyncResult>,
}

/// Progress callback for queue jobs: (job, sync progress snapshot).
pub type QueueProgressCallback<'a> = &'a (dyn Fn(&QueueJob, &SyncProgress) + Sync);

/// Serialized job queue executing syncs with pause/resume/cancel.
pub struct TransferQueue {
    state_dir: PathBuf,
    inner: Arc<Mutex<Inner>>,
    worker: Mutex<Option<JoinHandle<()>>>,
}

impl TransferQueue {
    pub fn new(state_dir: impl Into<PathBuf>) -> Result<Self> {
        let state_dir = state_dir.into();
        let path = state_dir.join("queue.json");
        let mut jobs: Vec<QueueJob> = if path.is_file() {
            serde_json::from_str(&fs::read_to_string(&path)?)?
        } else {
            Vec::new()
        };
        // A job left running/paused by a dead process is re-queued.
        let mut changed = false;
        for job in &mut jobs {
            if job.state == RUNNING || job.state == PAUSED {
                job.state = QUEUED.to_string();
                changed = true;
            }
        }
        let queue = TransferQueue {
            state_dir,
            inner: Arc::new(Mutex::new(Inner {
                jobs,
                controls: HashMap::new(),
                results: HashMap::new(),
            })),
            worker: Mutex::new(None),
        };
        if changed {
            queue.save_locked(&queue.inner.lock().unwrap().jobs)?;
        }
        Ok(queue)
    }

    pub fn with_default_state_dir(override_dir: Option<&Path>) -> Result<Self> {
        TransferQueue::new(resolve_state_dir(override_dir)?)
    }

    pub fn state_dir(&self) -> &Path {
        &self.state_dir
    }

    fn save_locked(&self, jobs: &[QueueJob]) -> Result<()> {
        fs::create_dir_all(&self.state_dir)?;
        util::write_json_atomic(&self.state_dir.join("queue.json"), &jobs)
    }

    fn save(&self) -> Result<()> {
        let jobs = self.inner.lock().unwrap().jobs.clone();
        self.save_locked(&jobs)
    }

    pub fn enqueue_relationship(&self, relationship_id: &str, label: &str) -> Result<QueueJob> {
        let job = QueueJob {
            id: util::generate_uuid_v4(),
            label: if label.is_empty() {
                format!(
                    "relationship {}",
                    &relationship_id[..relationship_id.len().min(8)]
                )
            } else {
                label.to_string()
            },
            state: QUEUED.to_string(),
            relationship_id: Some(relationship_id.to_string()),
            source: None,
            destination: None,
            mode: "backup".to_string(),
            exclusions: Vec::new(),
            created_at: util::utc_now_iso(),
            started_at: None,
            finished_at: None,
            detail: String::new(),
            counts: None,
        };
        self.inner.lock().unwrap().jobs.push(job.clone());
        self.save()?;
        Ok(job)
    }

    pub fn enqueue_sync(
        &self,
        source: &Path,
        destination: &Path,
        mode: SyncMode,
        exclusions: Vec<String>,
        label: &str,
    ) -> Result<QueueJob> {
        let job = QueueJob {
            id: util::generate_uuid_v4(),
            label: if label.is_empty() {
                format!(
                    "{} -> {} ({})",
                    source.display(),
                    destination.display(),
                    mode.cli_name()
                )
            } else {
                label.to_string()
            },
            state: QUEUED.to_string(),
            relationship_id: None,
            source: Some(util::path_string(source)),
            destination: Some(util::path_string(destination)),
            mode: mode.cli_name().to_string(),
            exclusions,
            created_at: util::utc_now_iso(),
            started_at: None,
            finished_at: None,
            detail: String::new(),
            counts: None,
        };
        self.inner.lock().unwrap().jobs.push(job.clone());
        self.save()?;
        Ok(job)
    }

    pub fn jobs(&self) -> Vec<QueueJob> {
        self.inner.lock().unwrap().jobs.clone()
    }

    pub fn get(&self, job_id: &str) -> Result<QueueJob> {
        self.inner
            .lock()
            .unwrap()
            .jobs
            .iter()
            .find(|j| j.id == job_id || j.id.starts_with(job_id))
            .cloned()
            .ok_or_else(|| Error::InvalidInput(format!("no queue job matching {job_id:?}")))
    }

    pub fn result(&self, job_id: &str) -> Option<SyncResult> {
        let id = self.get(job_id).ok()?.id;
        self.inner.lock().unwrap().results.get(&id).cloned()
    }

    fn set_state(&self, job_id: &str, state: &str) -> Result<QueueJob> {
        {
            let mut inner = self.inner.lock().unwrap();
            if let Some(job) = inner.jobs.iter_mut().find(|j| j.id == job_id) {
                job.state = state.to_string();
            }
        }
        self.save()?;
        self.get(job_id)
    }

    pub fn pause(&self, job_id: &str) -> Result<QueueJob> {
        let job = self.get(job_id)?;
        let control = self.inner.lock().unwrap().controls.get(&job.id).cloned();
        if let Some(control) = control {
            if job.state == RUNNING {
                control.pause();
                return self.set_state(&job.id, PAUSED);
            }
        }
        Ok(job)
    }

    pub fn resume(&self, job_id: &str) -> Result<QueueJob> {
        let job = self.get(job_id)?;
        let control = self.inner.lock().unwrap().controls.get(&job.id).cloned();
        if let Some(control) = control {
            if job.state == PAUSED {
                control.resume();
                return self.set_state(&job.id, RUNNING);
            }
        }
        Ok(job)
    }

    pub fn cancel(&self, job_id: &str) -> Result<QueueJob> {
        let job = self.get(job_id)?;
        let control = self.inner.lock().unwrap().controls.get(&job.id).cloned();
        if let Some(control) = control {
            if job.state == RUNNING || job.state == PAUSED {
                control.cancel();
                control.resume(); // unblock a paused run so it can stop
                return Ok(job); // worker finalizes state
            }
        }
        if job.state == QUEUED {
            {
                let mut inner = self.inner.lock().unwrap();
                if let Some(stored) = inner.jobs.iter_mut().find(|j| j.id == job.id) {
                    stored.state = CANCELLED.to_string();
                    stored.finished_at = Some(util::utc_now_iso());
                }
            }
            self.save()?;
            return self.get(&job.id);
        }
        Ok(job)
    }

    /// Run every queued job sequentially on the calling thread.
    pub fn run_all(&self, progress: Option<QueueProgressCallback<'_>>) -> Vec<QueueJob> {
        loop {
            let pending = self
                .inner
                .lock()
                .unwrap()
                .jobs
                .iter()
                .find(|j| j.state == QUEUED)
                .cloned();
            match pending {
                None => return self.jobs(),
                Some(job) => self.run_job(&job, progress),
            }
        }
    }

    /// Run the queue on a background thread. A second call while the
    /// worker is alive is a no-op (the worker drains newly queued jobs
    /// only if they arrive before it observes an empty queue; call
    /// `start` again after `wait` for later jobs).
    pub fn start(self: &Arc<Self>) {
        let mut worker = self.worker.lock().unwrap();
        if worker.as_ref().map(|h| !h.is_finished()).unwrap_or(false) {
            return;
        }
        let queue = Arc::clone(self);
        *worker = Some(std::thread::spawn(move || {
            queue.run_all(None);
        }));
    }

    /// Wait for the background worker; true if it finished.
    pub fn wait(&self, timeout: Option<std::time::Duration>) -> bool {
        let deadline = timeout.map(|t| std::time::Instant::now() + t);
        loop {
            let finished = self
                .worker
                .lock()
                .unwrap()
                .as_ref()
                .map(|h| h.is_finished())
                .unwrap_or(true);
            if finished {
                if let Some(handle) = self.worker.lock().unwrap().take() {
                    let _ = handle.join();
                }
                return true;
            }
            if deadline
                .map(|d| std::time::Instant::now() >= d)
                .unwrap_or(false)
            {
                return false;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }

    fn run_job(&self, job: &QueueJob, progress: Option<QueueProgressCallback<'_>>) {
        let control = CancellationToken::new();
        {
            let mut inner = self.inner.lock().unwrap();
            inner.controls.insert(job.id.clone(), control.clone());
            if let Some(stored) = inner.jobs.iter_mut().find(|j| j.id == job.id) {
                stored.state = RUNNING.to_string();
                stored.started_at = Some(util::utc_now_iso());
            }
        }
        let _ = self.save();

        let job_for_progress = job.clone();
        let callback = |snapshot: &SyncProgress| {
            if let Some(progress) = progress {
                progress(&job_for_progress, snapshot);
            }
        };
        let outcome: Result<SyncResult> = if let Some(relationship_id) = &job.relationship_id {
            RelationshipStore::new(self.state_dir.clone()).run(
                relationship_id,
                Some(&callback),
                &control,
            )
        } else {
            match (&job.source, &job.destination) {
                (Some(source), Some(destination)) => SyncMode::parse(&job.mode).and_then(|mode| {
                    let options = SyncOptions {
                        exclusions: job.exclusions.clone(),
                        ..SyncOptions::default()
                    };
                    sync_directories_with_control(
                        Path::new(source),
                        Path::new(destination),
                        mode,
                        &options,
                        Some(&callback),
                        &control,
                    )
                }),
                _ => Err(Error::InvalidInput(
                    "queue job has neither relationship nor source/destination".to_string(),
                )),
            }
        };

        {
            let mut inner = self.inner.lock().unwrap();
            inner.controls.remove(&job.id);
            if let Some(stored) = inner.jobs.iter_mut().find(|j| j.id == job.id) {
                stored.finished_at = Some(util::utc_now_iso());
                match &outcome {
                    Ok(result) => {
                        stored.counts = Some(result.counts());
                        if result.cancelled {
                            stored.state = CANCELLED.to_string();
                            stored.detail = "cancelled by user".to_string();
                        } else if result.success() {
                            stored.state = COMPLETED.to_string();
                            stored.detail = "success".to_string();
                        } else {
                            stored.state = FAILED.to_string();
                            stored.detail = format!(
                                "conflicts={} failures={}",
                                result.conflicts().len(),
                                result.failures().len()
                            );
                        }
                    }
                    Err(err) => {
                        // Job failure must not kill the queue.
                        stored.state = FAILED.to_string();
                        stored.detail = err.to_string();
                    }
                }
            }
            if let Ok(result) = outcome {
                inner.results.insert(job.id.clone(), result);
            }
        }
        let _ = self.save();
    }
}
