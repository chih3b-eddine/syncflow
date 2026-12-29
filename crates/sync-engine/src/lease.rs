//! Destination lease: one sync at a time per folder.
//! `lease.json` names the holder and `lease.heartbeat.json` keeps it alive; an expired lease can
//! be taken over.
//! It relies on wall clocks, so it is cooperative, not a real lock. exFAT has no hard links, so
//! none are used.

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

/// A crashed sync blocks the folder for at most this long.
pub const DEFAULT_LEASE_TTL: Duration = Duration::from_secs(120);

/// How long an unreadable lease may still be one that is being written.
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

/// When the lease expires, extended by its owner's heartbeat.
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

/// A held lease, released when dropped.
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

    /// True once another owner has taken the lease; the sync must then stop.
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

/// Acquire the lease, or fail with [`Error::LeaseHeld`] if another holder is alive.
/// `owner_id` defaults to a new UUID.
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

    // Creating the file is the claim. If it exists, refuse when live, or move it aside and retry.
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
                // Expired: only one contender's rename can succeed; the loser retries.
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

/// Create `lease.json`, failing if it exists.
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

/// Move a stale lease aside, which claims it, and remove its heartbeat.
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

/// Write a heartbeat now and then regularly, checking ownership each time.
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
                        // Without a heartbeat the lease expires, so stop the sync.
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
