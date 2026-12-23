//! Destination lease: one sync at a time per destination (plan §6.5).
//!
//! Two devices (or two processes) syncing the same portable SSD at once
//! would interleave staging files, journals and checkpoints. The lease
//! serializes writers with two small JSON files in the destination's
//! metadata root (`SyncFlow/` for a library, `.syncflow/` otherwise):
//!
//! - `lease.json` — created with `create_new` (O_EXCL) by the holder:
//!   `{owner_id, pid, hostname, acquired_at, ttl_secs,
//!   expires_at_epoch}`. Its atomic creation is the mutual-exclusion
//!   primitive; it is never overwritten by the holder.
//! - `lease.heartbeat.json` — rewritten atomically (tmp + rename) by a
//!   heartbeat thread every `ttl/4`: `{owner_id, heartbeat_at,
//!   expires_at_epoch}`. A heartbeat only counts when its `owner_id`
//!   matches `lease.json`, so a previous holder that wakes up after a
//!   takeover cannot extend (or clobber) the new holder's lease: it
//!   notices the owner mismatch, marks its lease lost, and the sync
//!   aborts at the next file/chunk boundary.
//!
//! A contender that finds an unexpired lease is refused with
//! [`Error::LeaseHeld`]. A contender that finds an *expired* lease
//! (holder crashed, was unplugged, or stopped heartbeating) claims it by
//! atomically renaming `lease.json` aside — only one contender's rename
//! can succeed — then creates its own. Release removes both files, but
//! only while they still name this owner.
//!
//! Limits, honestly: this is a cooperative lease, not a lock. It relies
//! on wall-clock expiry, so clock skew between devices can make a live
//! lease look expired (or a dead one look alive); the TTL (default
//! [`DEFAULT_LEASE_TTL`]) trades takeover latency after a crash against
//! skew tolerance. A holder paused longer than the TTL (suspended
//! laptop, stalled filesystem) can lose the lease and, in the window
//! before its next heartbeat check, write concurrently with the new
//! holder — the engine checks for lease loss between files and chunks
//! to keep that window small, and staging/checkpoint design means the
//! worst case is a re-planned file, not silent data loss. Filesystems
//! without atomic rename or O_EXCL semantics (some network mounts)
//! weaken the primitive further; exFAT supports both rename and
//! exclusive create, but not hard links, which is why this protocol
//! avoids them. See `docs/architecture.md` ("Lease and crash
//! recovery").

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};
use crate::util;

/// Lease file name inside the destination metadata root.
pub const LEASE_FILE_NAME: &str = "lease.json";
/// Heartbeat file name inside the destination metadata root.
pub const LEASE_HEARTBEAT_FILE_NAME: &str = "lease.heartbeat.json";

/// Default lease time-to-live. The holder heartbeats every TTL/4, so a
/// live holder never expires; after a crash the destination stays
/// refused for at most this long before a contender may take over.
pub const DEFAULT_LEASE_TTL: Duration = Duration::from_secs(120);

/// How long an unparseable `lease.json` is assumed to be a holder still
/// writing it (the create-then-write window) rather than debris from a
/// crash. Older unparseable leases are treated as expired.
const CORRUPT_LEASE_GRACE: Duration = Duration::from_secs(10);

#[derive(Debug, Clone, Serialize, Deserialize)]
struct LeaseFile {
    owner_id: String,
    #[serde(default)]
    pid: u32,
    #[serde(default)]
    hostname: String,
    #[serde(default)]
    acquired_at: String,
    #[serde(default)]
    ttl_secs: f64,
    expires_at_epoch: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct HeartbeatFile {
    owner_id: String,
    #[serde(default)]
    heartbeat_at: String,
    expires_at_epoch: f64,
}

fn lease_path(metadata_root: &Path) -> PathBuf {
    metadata_root.join(LEASE_FILE_NAME)
}

fn heartbeat_path(metadata_root: &Path) -> PathBuf {
    metadata_root.join(LEASE_HEARTBEAT_FILE_NAME)
}

fn hostname_best_effort() -> String {
    std::env::var("HOSTNAME")
        .or_else(|_| std::env::var("COMPUTERNAME"))
        .unwrap_or_default()
}

/// Effective expiry of the lease in `metadata_root`, or `None` when no
/// (parseable) lease file exists. A heartbeat naming the same owner
/// extends the expiry recorded at acquisition.
fn effective_expiry(metadata_root: &Path, lease: &LeaseFile) -> f64 {
    if let Ok(text) = fs::read_to_string(heartbeat_path(metadata_root)) {
        if let Ok(heartbeat) = serde_json::from_str::<HeartbeatFile>(&text) {
            if heartbeat.owner_id == lease.owner_id {
                return heartbeat.expires_at_epoch.max(lease.expires_at_epoch);
            }
        }
    }
    lease.expires_at_epoch
}

fn read_lease(metadata_root: &Path) -> Option<LeaseFile> {
    let text = fs::read_to_string(lease_path(metadata_root)).ok()?;
    serde_json::from_str(&text).ok()
}

/// A held destination lease. Dropping it stops the heartbeat thread and
/// releases the lease files (only if they still name this owner), so
/// completion, cancellation and error paths all release it.
#[derive(Debug)]
pub struct DestinationLease {
    metadata_root: PathBuf,
    owner_id: String,
    lost: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
    heartbeat_thread: Option<JoinHandle<()>>,
}

impl DestinationLease {
    pub fn owner_id(&self) -> &str {
        &self.owner_id
    }

    /// True once a heartbeat discovered the lease now names another
    /// owner (taken over after expiry) or vanished. The sync engine
    /// checks this between files and chunks and aborts if set.
    pub fn is_lost(&self) -> bool {
        self.lost.load(Ordering::SeqCst)
    }

    /// Error if the lease has been lost; used by the sync loop between
    /// files and chunks.
    pub(crate) fn ensure_held(&self) -> Result<()> {
        if self.is_lost() {
            return Err(Error::LeaseHeld(format!(
                "lease for {} was taken over by another sync after expiry; \
                 aborting before further writes",
                self.metadata_root.display()
            )));
        }
        Ok(())
    }
}

impl Drop for DestinationLease {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(handle) = self.heartbeat_thread.take() {
            let _ = handle.join();
        }
        // Release only what is still ours: if we were taken over, the
        // files belong to the new holder.
        if let Some(current) = read_lease(&self.metadata_root) {
            if current.owner_id == self.owner_id {
                let _ = fs::remove_file(lease_path(&self.metadata_root));
                if let Ok(text) = fs::read_to_string(heartbeat_path(&self.metadata_root)) {
                    if let Ok(heartbeat) = serde_json::from_str::<HeartbeatFile>(&text) {
                        if heartbeat.owner_id == self.owner_id {
                            let _ = fs::remove_file(heartbeat_path(&self.metadata_root));
                        }
                    }
                }
            }
        }
    }
}

/// Acquire the lease for a destination metadata root, refusing with
/// [`Error::LeaseHeld`] while another holder's lease is unexpired and
/// taking over an expired (or long-corrupt) lease. `owner_id` identifies
/// the holder in the lease file and in contention errors; pass a stable
/// device/app identity if you have one, or `None` to mint a UUID.
pub fn acquire_lease(
    metadata_root: &Path,
    owner_id: Option<&str>,
    ttl: Duration,
) -> Result<DestinationLease> {
    if ttl.is_zero() {
        return Err(Error::InvalidInput(
            "lease ttl must be greater than zero".to_string(),
        ));
    }
    fs::create_dir_all(metadata_root)?;
    let owner_id = owner_id
        .map(str::to_string)
        .unwrap_or_else(util::generate_uuid_v4);
    let now = util::epoch_now_secs();

    // Fast path + takeover loop: create_new is the atomic claim. If a
    // lease already exists, decide whether it is live (refuse) or stale
    // (claim it by renaming it aside, then retry the create).
    for _attempt in 0..4 {
        let lease = LeaseFile {
            owner_id: owner_id.clone(),
            pid: std::process::id(),
            hostname: hostname_best_effort(),
            acquired_at: util::utc_now_iso(),
            ttl_secs: ttl.as_secs_f64(),
            expires_at_epoch: now + ttl.as_secs_f64(),
        };
        match create_lease_file(metadata_root, &lease) {
            Ok(()) => return Ok(start_heartbeat(metadata_root, owner_id, ttl)),
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(err) => return Err(Error::Io(err)),
        }

        match read_lease(metadata_root) {
            Some(existing) => {
                let expiry = effective_expiry(metadata_root, &existing);
                if util::epoch_now_secs() < expiry {
                    return Err(Error::LeaseHeld(format!(
                        "destination {} is being synced by owner {} (pid {}, host {:?}); \
                         lease expires in {:.0}s — wait for that sync to finish or \
                         for the lease to expire",
                        metadata_root.display(),
                        existing.owner_id,
                        existing.pid,
                        existing.hostname,
                        (expiry - util::epoch_now_secs()).max(0.0),
                    )));
                }
                // Expired: claim by renaming aside. Exactly one
                // contender's rename succeeds; the loser's source is
                // gone and it loops to re-read the winner's lease.
                claim_stale_lease(metadata_root)?;
            }
            None => {
                // Unparseable or just-vanished lease file. A fresh one
                // is probably a holder mid-write; an old one is debris.
                let age = lease_file_age(metadata_root);
                match age {
                    None => continue, // vanished; retry the create
                    Some(age) if age < CORRUPT_LEASE_GRACE => {
                        return Err(Error::LeaseHeld(format!(
                            "destination {} has a lease file that is being written \
                             or is corrupt; refusing to sync until it is readable \
                             or older than {}s",
                            metadata_root.display(),
                            CORRUPT_LEASE_GRACE.as_secs(),
                        )));
                    }
                    Some(_) => claim_stale_lease(metadata_root)?,
                }
            }
        }
    }
    Err(Error::LeaseHeld(format!(
        "could not acquire destination lease for {} after repeated contention",
        metadata_root.display()
    )))
}

/// Atomically create `lease.json` with its full contents visible as
/// soon as possible. (A hard-link of a pre-written temp file would make
/// contents appear atomically too, but exFAT has no hard links; the
/// corrupt-lease grace period covers the create-then-write window.)
fn create_lease_file(metadata_root: &Path, lease: &LeaseFile) -> std::io::Result<()> {
    let mut text = serde_json::to_string_pretty(lease)
        .map_err(|err| std::io::Error::new(std::io::ErrorKind::InvalidData, err))?;
    text.push('\n');
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(lease_path(metadata_root))?;
    file.write_all(text.as_bytes())?;
    file.sync_all()
}

fn lease_file_age(metadata_root: &Path) -> Option<Duration> {
    let modified = fs::metadata(lease_path(metadata_root))
        .ok()?
        .modified()
        .ok()?;
    modified.elapsed().ok()
}

/// Rename a stale `lease.json` aside (the atomic takeover claim) and
/// remove the stale heartbeat if it named the same owner. The renamed
/// file is deleted best-effort; a leftover `lease.json.stale-*` is
/// harmless debris a human can inspect.
fn claim_stale_lease(metadata_root: &Path) -> Result<()> {
    let stale_owner = read_lease(metadata_root).map(|lease| lease.owner_id);
    let aside = metadata_root.join(format!("{LEASE_FILE_NAME}.stale-{}", util::unique_suffix()));
    match fs::rename(lease_path(metadata_root), &aside) {
        Ok(()) => {
            let _ = fs::remove_file(&aside);
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            // Another contender claimed it first; the acquire loop
            // re-reads and refuses against the winner's fresh lease.
            return Ok(());
        }
        Err(err) => return Err(Error::Io(err)),
    }
    if let (Some(owner), Ok(text)) = (
        stale_owner,
        fs::read_to_string(heartbeat_path(metadata_root)),
    ) {
        if let Ok(heartbeat) = serde_json::from_str::<HeartbeatFile>(&text) {
            if heartbeat.owner_id == owner {
                let _ = fs::remove_file(heartbeat_path(metadata_root));
            }
        }
    }
    Ok(())
}

fn write_heartbeat(metadata_root: &Path, owner_id: &str, ttl: Duration) -> Result<()> {
    let heartbeat = HeartbeatFile {
        owner_id: owner_id.to_string(),
        heartbeat_at: util::utc_now_iso(),
        expires_at_epoch: util::epoch_now_secs() + ttl.as_secs_f64(),
    };
    util::write_json_atomic(&heartbeat_path(metadata_root), &heartbeat)
}

/// Write the first heartbeat immediately, then keep beating from a
/// background thread so long scans/transfers never expire. The thread
/// verifies ownership before each beat and flags the lease lost instead
/// of writing if another owner has taken over.
fn start_heartbeat(metadata_root: &Path, owner_id: String, ttl: Duration) -> DestinationLease {
    let _ = write_heartbeat(metadata_root, &owner_id, ttl);
    let lost = Arc::new(AtomicBool::new(false));
    let stop = Arc::new(AtomicBool::new(false));
    let thread_lost = Arc::clone(&lost);
    let thread_stop = Arc::clone(&stop);
    let thread_root = metadata_root.to_path_buf();
    let thread_owner = owner_id.clone();
    let interval = (ttl / 4).clamp(Duration::from_millis(10), Duration::from_secs(30));
    let handle = std::thread::spawn(move || {
        let mut waited = Duration::ZERO;
        loop {
            // Sleep in slices so release (join) is prompt even with a
            // long heartbeat interval.
            let slice = Duration::from_millis(25).min(interval - waited);
            std::thread::sleep(slice);
            if thread_stop.load(Ordering::SeqCst) {
                return;
            }
            waited += slice;
            if waited < interval {
                continue;
            }
            waited = Duration::ZERO;
            match read_lease(&thread_root) {
                Some(current) if current.owner_id == thread_owner => {
                    if write_heartbeat(&thread_root, &thread_owner, ttl).is_err() {
                        // A failed heartbeat (disk full, unplugged) will
                        // expire the lease; flagging lost makes the sync
                        // abort instead of writing unleased.
                        thread_lost.store(true, Ordering::SeqCst);
                        return;
                    }
                }
                _ => {
                    thread_lost.store(true, Ordering::SeqCst);
                    return;
                }
            }
        }
    });
    DestinationLease {
        metadata_root: metadata_root.to_path_buf(),
        owner_id,
        lost,
        stop,
        heartbeat_thread: Some(handle),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicU64;

    static COUNTER: AtomicU64 = AtomicU64::new(0);

    fn temp_metadata(label: &str) -> PathBuf {
        let counter = COUNTER.fetch_add(1, Ordering::SeqCst);
        let path = std::env::temp_dir().join(format!(
            "syncflow-lease-test-{}-{label}-{counter}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        path
    }

    #[test]
    fn contention_refused_and_release_frees() {
        let root = temp_metadata("contention");
        let lease = acquire_lease(&root, Some("owner-a"), Duration::from_secs(60)).unwrap();
        assert!(lease_path(&root).is_file());
        assert!(heartbeat_path(&root).is_file());
        let refused = acquire_lease(&root, Some("owner-b"), Duration::from_secs(60));
        match refused {
            Err(Error::LeaseHeld(message)) => {
                assert!(message.contains("owner-a"), "message: {message}");
            }
            other => panic!("expected LeaseHeld, got {other:?}"),
        }
        drop(lease);
        assert!(!lease_path(&root).exists());
        assert!(!heartbeat_path(&root).exists());
        let lease = acquire_lease(&root, Some("owner-b"), Duration::from_secs(60)).unwrap();
        assert_eq!(lease.owner_id(), "owner-b");
        drop(lease);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn expired_lease_is_taken_over() {
        let root = temp_metadata("stale");
        let stale = LeaseFile {
            owner_id: "crashed-owner".to_string(),
            pid: 999_999,
            hostname: "gone".to_string(),
            acquired_at: "2020-01-01T00:00:00+00:00".to_string(),
            ttl_secs: 60.0,
            expires_at_epoch: util::epoch_now_secs() - 3600.0,
        };
        create_lease_file(&root, &stale).unwrap();
        let lease = acquire_lease(&root, Some("new-owner"), Duration::from_secs(60)).unwrap();
        assert_eq!(read_lease(&root).unwrap().owner_id, "new-owner");
        drop(lease);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn fresh_corrupt_lease_refuses() {
        let root = temp_metadata("corrupt");
        fs::write(lease_path(&root), b"{\"owner_id\":").unwrap();
        let refused = acquire_lease(&root, Some("owner-b"), Duration::from_secs(60));
        assert!(matches!(refused, Err(Error::LeaseHeld(_))));
        let _ = fs::remove_dir_all(&root);
    }
}
