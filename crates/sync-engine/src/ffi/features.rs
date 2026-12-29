//! Command line features: relationships, queue, conflicts, retention, search, storage.

use super::*;
use crate::network;

use crate::conflicts;
use crate::queue::{self, TransferQueue};
use crate::relationships::RelationshipStore;
use crate::retention;
use crate::search::{self, SearchFilters};
use crate::storage;
use std::path::Path;

/// A persistent sync relationship (see `relationships.rs`).
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct Relationship {
    pub id: String,
    pub name: String,
    pub source: String,
    pub destination: String,
    pub mode: SyncMode,
    pub exclusions: Vec<String>,
    pub schedule: Option<String>,
    pub enabled: bool,
    pub created_at: String,
    pub last_run_at: Option<String>,
    pub last_status: Option<String>,
}

impl From<crate::relationships::Relationship> for Relationship {
    fn from(rel: crate::relationships::Relationship) -> Self {
        Relationship {
            id: rel.id,
            name: rel.name,
            source: rel.source,
            destination: rel.destination,
            mode: rel.mode.into(),
            exclusions: rel.exclusions,
            schedule: rel.schedule,
            enabled: rel.enabled,
            created_at: rel.created_at,
            last_run_at: rel.last_run_at,
            last_status: rel.last_status,
        }
    }
}

/// One queued sync job (see `queue.rs`).
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct QueueJob {
    pub id: String,
    pub label: String,
    pub state: String,
    pub relationship_id: Option<String>,
    pub source: Option<String>,
    pub destination: Option<String>,
    pub mode: String,
    pub exclusions: Vec<String>,
    pub created_at: String,
    pub started_at: Option<String>,
    pub finished_at: Option<String>,
    pub detail: String,
    /// Result counts per status name once the job has run; `None`
    /// while queued/running/cancelled before execution.
    pub counts: Option<HashMap<String, u64>>,
}

impl From<queue::QueueJob> for QueueJob {
    fn from(job: queue::QueueJob) -> Self {
        QueueJob {
            id: job.id,
            label: job.label,
            state: job.state,
            relationship_id: job.relationship_id,
            source: job.source,
            destination: job.destination,
            mode: job.mode,
            exclusions: job.exclusions,
            created_at: job.created_at,
            started_at: job.started_at,
            finished_at: job.finished_at,
            detail: job.detail,
            counts: job.counts.map(counts_map),
        }
    }
}

/// An unresolved conflict copy (see `conflicts.rs`).
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ConflictInfo {
    pub original_path: String,
    pub conflict_copy: String,
    pub stamp: String,
}

/// What a retention prune removed (or would remove).
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct PruneReport {
    pub dry_run: bool,
    pub removed: Vec<String>,
    pub kept: u64,
    pub bytes_reclaimed: u64,
}

/// Capacity of the volume holding a path.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct StorageInfo {
    pub path: String,
    pub total_bytes: u64,
    pub used_bytes: u64,
    pub free_bytes: u64,
    pub free_percent: f64,
    pub low_space: bool,
}

/// A known device. `trust` is `"trusted"`, `"pending"` or `"revoked"`.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct Device {
    pub id: String,
    pub name: String,
    pub platform: String,
    pub trust: String,
    pub created_at: String,
    pub last_seen_at: Option<String>,
}

impl From<network::Device> for Device {
    fn from(device: network::Device) -> Self {
        Device {
            id: device.id,
            name: device.name,
            platform: device.platform,
            trust: device.trust,
            created_at: device.created_at,
            last_seen_at: device.last_seen_at,
            // token_salt / token_hash deliberately dropped.
        }
    }
}

/// One recorded sync run. `counts` is keyed by result status.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct HistoryRecord {
    pub transaction_id: String,
    pub mode: String,
    pub source: String,
    pub destination: String,
    pub started_at: String,
    pub finished_at: String,
    pub success: bool,
    pub cancelled: bool,
    pub counts: HashMap<String, u64>,
    pub checkpoint_updated: bool,
    pub recovered_journals: Vec<String>,
}

impl From<serde_json::Value> for HistoryRecord {
    fn from(record: serde_json::Value) -> Self {
        let text = |key: &str| {
            record
                .get(key)
                .and_then(serde_json::Value::as_str)
                .unwrap_or_default()
                .to_string()
        };
        let flag = |key: &str| {
            record
                .get(key)
                .and_then(serde_json::Value::as_bool)
                .unwrap_or(false)
        };
        let counts = record
            .get("counts")
            .and_then(serde_json::Value::as_object)
            .map(|counts| {
                counts
                    .iter()
                    .map(|(name, count)| (name.clone(), count.as_u64().unwrap_or(0)))
                    .collect()
            })
            .unwrap_or_default();
        let recovered_journals = record
            .get("recovered_journals")
            .and_then(serde_json::Value::as_array)
            .map(|journals| {
                journals
                    .iter()
                    .filter_map(|journal| journal.as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default();
        HistoryRecord {
            transaction_id: text("transaction_id"),
            mode: text("mode"),
            source: text("source"),
            destination: text("destination"),
            started_at: text("started_at"),
            finished_at: text("finished_at"),
            success: flag("success"),
            cancelled: flag("cancelled"),
            counts,
            checkpoint_updated: flag("checkpoint_updated"),
            recovered_journals,
        }
    }
}

/// Convert a peer error to [`SyncError`], keeping the message.
pub(super) fn sync_error_from_peer(error: network::PeerError) -> SyncError {
    match error {
        network::PeerError::Io(err) => SyncError::Io {
            detail: err.to_string(),
        },
        network::PeerError::Json(err) => SyncError::Json {
            detail: err.to_string(),
        },
        network::PeerError::Integrity(message) => SyncError::Integrity { detail: message },
        network::PeerError::Cancelled(message) => SyncError::Cancelled { detail: message },
        network::PeerError::LeaseHeld(message) => SyncError::LeaseHeld { detail: message },
        other => SyncError::InvalidInput {
            detail: other.to_string(),
        },
    }
}

#[uniffi::export]
impl SyncEngine {
    #[allow(clippy::too_many_arguments)] // FFI surface mirrors the record fields
    pub fn create_relationship(
        &self,
        state_dir: String,
        name: String,
        source: String,
        destination: String,
        mode: SyncMode,
        exclusions: Vec<String>,
        schedule: Option<String>,
    ) -> FfiResult<Relationship> {
        let store = RelationshipStore::new(state_dir);
        Ok(store
            .create(
                &name,
                Path::new(&source),
                Path::new(&destination),
                mode.into(),
                exclusions,
                schedule,
            )?
            .into())
    }

    pub fn list_relationships(&self, state_dir: String) -> FfiResult<Vec<Relationship>> {
        Ok(RelationshipStore::new(state_dir)
            .list()?
            .into_iter()
            .map(Relationship::from)
            .collect())
    }

    /// Find a relationship by id, unique id prefix or name.
    pub fn get_relationship(
        &self,
        state_dir: String,
        id_or_name: String,
    ) -> FfiResult<Relationship> {
        Ok(RelationshipStore::new(state_dir).get(&id_or_name)?.into())
    }

    pub fn delete_relationship(
        &self,
        state_dir: String,
        id_or_name: String,
    ) -> FfiResult<Relationship> {
        Ok(RelationshipStore::new(state_dir)
            .delete(&id_or_name)?
            .into())
    }

    pub fn run_relationship(&self, state_dir: String, id_or_name: String) -> FfiResult<SyncResult> {
        let result = RelationshipStore::new(state_dir).run(
            &id_or_name,
            None,
            &crate::control::CancellationToken::new(),
        )?;
        Ok(result.into())
    }

    pub fn enqueue_relationship(
        &self,
        state_dir: String,
        relationship_id: String,
        label: String,
    ) -> FfiResult<QueueJob> {
        Ok(TransferQueue::new(state_dir)?
            .enqueue_relationship(&relationship_id, &label)?
            .into())
    }

    pub fn enqueue_sync(
        &self,
        state_dir: String,
        source: String,
        destination: String,
        mode: SyncMode,
        exclusions: Vec<String>,
        label: String,
    ) -> FfiResult<QueueJob> {
        Ok(TransferQueue::new(state_dir)?
            .enqueue_sync(
                Path::new(&source),
                Path::new(&destination),
                mode.into(),
                exclusions,
                &label,
            )?
            .into())
    }

    /// Run every queued job sequentially on the calling thread
    /// (native callers run this off the UI thread).
    pub fn run_queue(&self, state_dir: String) -> FfiResult<Vec<QueueJob>> {
        Ok(TransferQueue::new(state_dir)?
            .run_all(None)
            .into_iter()
            .map(QueueJob::from)
            .collect())
    }

    pub fn list_queue_jobs(&self, state_dir: String) -> FfiResult<Vec<QueueJob>> {
        Ok(TransferQueue::new(state_dir)?
            .jobs()
            .into_iter()
            .map(QueueJob::from)
            .collect())
    }

    pub fn cancel_queue_job(&self, state_dir: String, job_id: String) -> FfiResult<QueueJob> {
        Ok(TransferQueue::new(state_dir)?.cancel(&job_id)?.into())
    }

    /// Reports the job unchanged: only a queue running in this process can be paused.
    /// To pause a running sync, use [`SyncCancelHandle::pause`].
    pub fn pause_queue_job(&self, state_dir: String, job_id: String) -> FfiResult<QueueJob> {
        Ok(TransferQueue::new(state_dir)?.pause(&job_id)?.into())
    }

    /// Resume a queue job; see [`SyncEngine::pause_queue_job`] for
    /// the in-process-only semantics this mirrors.
    pub fn resume_queue_job(&self, state_dir: String, job_id: String) -> FfiResult<QueueJob> {
        Ok(TransferQueue::new(state_dir)?.resume(&job_id)?.into())
    }

    pub fn list_conflicts(&self, directory: String) -> FfiResult<Vec<ConflictInfo>> {
        Ok(conflicts::list_conflicts(Path::new(&directory))?
            .into_iter()
            .map(|c| ConflictInfo {
                original_path: c.original_path,
                conflict_copy: c.conflict_copy,
                stamp: c.stamp,
            })
            .collect())
    }

    /// Resolve a conflict copy: `keep-both`, `keep-source` or `keep-destination`.
    /// Returns the resulting path.
    pub fn resolve_conflict(
        &self,
        directory: String,
        conflict_copy: String,
        resolution: String,
    ) -> FfiResult<String> {
        let record =
            conflicts::resolve_conflict(Path::new(&directory), &conflict_copy, &resolution)?;
        Ok(record["resulting_path"]
            .as_str()
            .unwrap_or_default()
            .to_string())
    }

    pub fn prune_preserved(
        &self,
        directory: String,
        max_versions_per_file: Option<u64>,
        max_age_days: Option<f64>,
        include_trash: bool,
        max_total_bytes: Option<u64>,
        dry_run: bool,
    ) -> FfiResult<PruneReport> {
        let report = retention::prune_preserved(
            Path::new(&directory),
            max_versions_per_file.map(|n| n as usize),
            max_age_days,
            include_trash,
            max_total_bytes,
            dry_run,
        )?;
        Ok(PruneReport {
            dry_run: report.dry_run,
            removed: report.removed,
            kept: report.kept,
            bytes_reclaimed: report.bytes_reclaimed,
        })
    }

    pub fn search_directory(
        &self,
        directory: String,
        query: Option<String>,
        extension: Option<String>,
        min_size: Option<u64>,
        max_size: Option<u64>,
    ) -> FfiResult<Vec<FileEntry>> {
        let filters = SearchFilters {
            query,
            extension,
            min_size,
            max_size,
            modified_after: None,
            modified_before: None,
        };
        Ok(search::search_directory(Path::new(&directory), &filters)?
            .into_iter()
            .map(FileEntry::from)
            .collect())
    }

    pub fn storage_info(&self, path: String) -> FfiResult<StorageInfo> {
        let info = storage::storage_info(Path::new(&path))?;
        Ok(StorageInfo {
            free_percent: info.free_percent(),
            low_space: info.low_space(),
            path: info.path,
            total_bytes: info.total_bytes,
            used_bytes: info.used_bytes,
            free_bytes: info.free_bytes,
        })
    }

    /// The state directory: `$SYNCFLOW_HOME`, else `~/.syncflow`. Created if needed.
    pub fn default_state_dir(&self) -> FfiResult<String> {
        let path = network::default_state_dir(None).map_err(sync_error_from_peer)?;
        Ok(path.to_string_lossy().into_owned())
    }

    /// All registered devices in the state directory's registry.
    /// Token hashes/salts are never exposed (see [`Device`]).
    pub fn list_devices(&self, state_dir: String) -> FfiResult<Vec<Device>> {
        let devices = network::DeviceRegistry::new(state_dir)
            .list()
            .map_err(sync_error_from_peer)?;
        Ok(devices.into_iter().map(Device::from).collect())
    }

    /// Register a device; trust starts `pending` until it pairs.
    pub fn register_device(
        &self,
        state_dir: String,
        name: String,
        platform: String,
    ) -> FfiResult<Device> {
        let device = network::DeviceRegistry::new(state_dir)
            .register(&name, &platform)
            .map_err(sync_error_from_peer)?;
        Ok(device.into())
    }

    /// Rename a device looked up by exact id, exact name, or unique
    /// id prefix.
    pub fn rename_device(
        &self,
        state_dir: String,
        target: String,
        name: String,
    ) -> FfiResult<Device> {
        let device = network::DeviceRegistry::new(state_dir)
            .rename(&target, &name)
            .map_err(sync_error_from_peer)?;
        Ok(device.into())
    }

    /// Revoke a device's trust and invalidate its pairing token.
    /// The registry record is kept, marked `revoked`.
    pub fn revoke_device(&self, state_dir: String, target: String) -> FfiResult<Device> {
        let device = network::DeviceRegistry::new(state_dir)
            .revoke(&target)
            .map_err(sync_error_from_peer)?;
        Ok(device.into())
    }

    /// Recorded sync runs, newest first. Unreadable records are skipped.
    pub fn sync_history(&self, destination: String) -> FfiResult<Vec<HistoryRecord>> {
        let records = crate::sync::load_history(Path::new(&destination))?;
        Ok(records.into_iter().map(HistoryRecord::from).collect())
    }
}
