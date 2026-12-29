//! Watching and stopping a sync.

use std::sync::Arc;

use crate::control::{CancellationToken, SyncProgress as EngineProgress};

/// Progress of a running sync.
/// Unchanged files are not counted; `bytes_done` includes resumed bytes.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct SyncProgress {
    pub files_done: u64,
    pub files_total: u64,
    pub bytes_done: u64,
    pub bytes_total: u64,
    pub current_path: Option<String>,
}

impl From<EngineProgress> for SyncProgress {
    fn from(progress: EngineProgress) -> Self {
        SyncProgress {
            files_done: progress.files_done,
            files_total: progress.files_total,
            bytes_done: progress.bytes_done,
            bytes_total: progress.bytes_total,
            current_path: progress.current_path,
        }
    }
}

/// Progress callback, called on the sync thread.
/// It must be quick, must not throw, and may only call `cancel()`.
#[uniffi::export(callback_interface)]
pub trait SyncProgressListener: Send + Sync {
    fn on_progress(&self, progress: SyncProgress);
}

/// Cancels one sync run, from any thread. Use a new handle per run.
#[derive(Debug, Default, uniffi::Object)]
pub struct SyncCancelHandle {
    pub(crate) token: CancellationToken,
}

#[uniffi::export]
impl SyncCancelHandle {
    #[uniffi::constructor]
    pub fn new() -> Arc<Self> {
        Arc::new(SyncCancelHandle::default())
    }

    pub fn cancel(&self) {
        self.token.cancel();
    }
}
