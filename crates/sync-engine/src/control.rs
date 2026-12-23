//! Progress reporting and cooperative cancellation for sync runs.
//!
//! A sync run is one blocking call; native callers run it off the UI
//! thread and need two things from it while it runs: how far along it is
//! (for a progress bar) and a way to stop it cleanly (a cancel button).
//! [`SyncProgress`] snapshots are pushed to a caller-supplied callback
//! (see [`crate::sync::sync_directories_with_control`]), and a
//! [`CancellationToken`] the caller keeps a clone of is polled by the
//! engine between files and between transfer chunks.
//!
//! Cancellation is cooperative and safe by construction: the engine
//! stops before starting the next file/chunk, so a partially transferred
//! file stays in staging (`.part` + sidecar, resumable next run), nothing
//! is half-renamed into place, the checkpoint does not advance, and the
//! journal/history record the run as cancelled.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

/// A point-in-time progress snapshot for a running sync.
///
/// `files_total` counts the plan actions that modify something
/// (add/update/delete/conflict); unchanged paths are not work and are
/// not counted. `bytes_total` is the sum of sender sizes for add/update
/// actions (deletes and conflicts move no transfer bytes), and
/// `bytes_done` includes bytes already present in staging when a
/// transfer resumes, so it measures work remaining rather than bytes
/// written by this run. `current_path` is the relative POSIX path being
/// processed, or `None` in the initial/final snapshots.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyncProgress {
    pub files_done: u64,
    pub files_total: u64,
    pub bytes_done: u64,
    pub bytes_total: u64,
    pub current_path: Option<String>,
}

/// Cloneable handle used to request cancellation of a running sync.
///
/// Create one, keep a clone, pass the other to
/// [`crate::sync::sync_directories_with_control`], and call
/// [`CancellationToken::cancel`] from any thread (e.g. a UI cancel
/// button) to stop the run at the next file/chunk boundary. A token is
/// one-shot: once cancelled it stays cancelled, so create a fresh token
/// per run.
#[derive(Debug, Clone, Default)]
pub struct CancellationToken {
    cancelled: Arc<AtomicBool>,
    paused: Arc<AtomicBool>,
}

impl CancellationToken {
    pub fn new() -> Self {
        CancellationToken::default()
    }

    /// Request cancellation. Idempotent and safe to call from any thread.
    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::SeqCst);
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::SeqCst)
    }

    /// Pause the run at the next file/chunk boundary (queue pause,
    /// plan §3.3). The engine blocks in [`Self::wait_while_paused`]
    /// until resumed or cancelled; the destination lease keeps
    /// heartbeating while paused, so a long pause does not lose it.
    pub fn pause(&self) {
        self.paused.store(true, Ordering::SeqCst);
    }

    pub fn resume(&self) {
        self.paused.store(false, Ordering::SeqCst);
    }

    pub fn is_paused(&self) -> bool {
        self.paused.load(Ordering::SeqCst)
    }

    /// Block while paused; returns immediately when cancelled so a
    /// cancel during pause takes effect at once.
    pub fn wait_while_paused(&self) {
        while self.is_paused() && !self.is_cancelled() {
            std::thread::sleep(std::time::Duration::from_millis(25));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn token_cancels_across_clones() {
        let token = CancellationToken::new();
        let clone = token.clone();
        assert!(!token.is_cancelled());
        clone.cancel();
        assert!(token.is_cancelled());
        token.cancel();
        assert!(token.is_cancelled());
    }
}
