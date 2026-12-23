//! Integration tests for progress + cancellation, crash-recovery replay
//! and the destination lease. Same std-only temp-dir approach as
//! `sync_engine.rs`.

use std::cell::RefCell;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use sync_engine::{
    acquire_lease, hash_bytes, metadata_root_for, recover_destination, staging_paths,
    sync_directories, sync_directories_with_control, ActionStatus, CancellationToken, Error,
    SyncMode, SyncOptions, SyncProgress,
};

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(label: &str) -> Self {
        let counter = TEMP_COUNTER.fetch_add(1, Ordering::SeqCst);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let path = std::env::temp_dir().join(format!(
            "syncflow-progress-test-{}-{label}-{counter}-{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(&path).unwrap();
        TempDir { path }
    }

    fn join(&self, relative: &str) -> PathBuf {
        self.path.join(relative)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn write_file(root: &Path, relative: &str, contents: &[u8]) -> PathBuf {
    let path = root.join(relative);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(&path, contents).unwrap();
    path
}

fn epoch_now() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs_f64()
}

fn checkpoint_files(dest: &Path) -> Vec<(PathBuf, String)> {
    let dir = dest.join(".syncflow/manifests/checkpoints");
    let mut files: Vec<(PathBuf, String)> = Vec::new();
    if let Ok(entries) = fs::read_dir(&dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().is_some_and(|ext| ext == "json") {
                files.push((path.clone(), fs::read_to_string(&path).unwrap()));
            }
        }
    }
    files.sort();
    files
}

#[test]
fn progress_reports_files_bytes_and_current_path() {
    let tmp = TempDir::new("progress");
    let source = tmp.join("source");
    let dest = tmp.join("dest");
    write_file(&source, "a.txt", b"12345");
    write_file(&source, "sub/b.txt", b"1234567");
    fs::create_dir_all(&dest).unwrap();

    let events: RefCell<Vec<SyncProgress>> = RefCell::new(Vec::new());
    let options = SyncOptions {
        chunk_size: 2,
        ..SyncOptions::default()
    };
    let result = sync_directories_with_control(
        &source,
        &dest,
        SyncMode::Backup,
        &options,
        Some(&|progress: &SyncProgress| events.borrow_mut().push(progress.clone())),
        &CancellationToken::new(),
    )
    .unwrap();
    assert!(result.success(), "results: {:?}", result.results);
    assert!(!result.cancelled);

    let events = events.borrow();
    assert!(events.len() > 4, "chunk events expected: {events:?}");
    let first = &events[0];
    assert_eq!(first.files_done, 0);
    assert_eq!(first.files_total, 2);
    assert_eq!(first.bytes_done, 0);
    assert_eq!(first.bytes_total, 12);
    assert_eq!(first.current_path, None);
    assert!(events
        .iter()
        .any(|e| e.current_path.as_deref() == Some("a.txt")));
    assert!(events
        .iter()
        .any(|e| e.current_path.as_deref() == Some("sub/b.txt")));
    // Monotonic in both dimensions, ending exactly at the totals.
    for pair in events.windows(2) {
        assert!(pair[1].files_done >= pair[0].files_done);
        assert!(pair[1].bytes_done >= pair[0].bytes_done);
    }
    let last = events.last().unwrap();
    assert_eq!(last.files_done, 2);
    assert_eq!(last.bytes_done, 12);
    assert_eq!(last.current_path, None);
    // Lease released on completion.
    assert!(!dest.join(".syncflow/lease.json").exists());
}

#[test]
fn cancel_between_files_records_cancelled_and_keeps_checkpoint() {
    let tmp = TempDir::new("cancel-files");
    let source = tmp.join("source");
    let dest = tmp.join("dest");
    for name in ["a.txt", "b.txt", "c.txt"] {
        write_file(&source, name, b"version one");
    }
    fs::create_dir_all(&dest).unwrap();
    let first = sync_directories(&source, &dest, SyncMode::Backup).unwrap();
    assert!(first.success());
    let checkpoints_before = checkpoint_files(&dest);
    assert_eq!(checkpoints_before.len(), 1);

    for name in ["a.txt", "b.txt", "c.txt"] {
        write_file(&source, name, b"version two, longer");
    }
    let token = CancellationToken::new();
    let callback_token = token.clone();
    let result = sync_directories_with_control(
        &source,
        &dest,
        SyncMode::Backup,
        &SyncOptions::default(),
        Some(&|progress: &SyncProgress| {
            if progress.files_done >= 1 {
                callback_token.cancel();
            }
        }),
        &token,
    )
    .unwrap();

    assert!(result.cancelled);
    assert!(!result.success());
    assert!(result.checkpoint_path.is_none());
    assert_eq!(checkpoint_files(&dest), checkpoints_before);
    let applied = result
        .results
        .iter()
        .filter(|r| r.status == ActionStatus::Applied)
        .count();
    let cancelled = result
        .results
        .iter()
        .filter(|r| r.status == ActionStatus::Cancelled)
        .count();
    assert_eq!(applied, 1, "results: {:?}", result.results);
    assert_eq!(cancelled, 2, "results: {:?}", result.results);
    let journal = fs::read_to_string(result.journal_path.clone().unwrap()).unwrap();
    assert!(journal.contains("\"cancelled\""), "journal: {journal}");
    let history = fs::read_to_string(result.history_path.clone().unwrap()).unwrap();
    assert!(
        history.contains("\"cancelled\": true"),
        "history: {history}"
    );
    // Lease released on cancel, so the next run can proceed immediately.
    assert!(!dest.join(".syncflow/lease.json").exists());

    let retry = sync_directories(&source, &dest, SyncMode::Backup).unwrap();
    assert!(retry.success(), "results: {:?}", retry.results);
    for name in ["a.txt", "b.txt", "c.txt"] {
        assert_eq!(fs::read(dest.join(name)).unwrap(), b"version two, longer");
    }
}

#[test]
fn cancel_mid_transfer_leaves_resumable_partial_and_no_rename() {
    let tmp = TempDir::new("cancel-chunks");
    let source = tmp.join("source");
    let dest = tmp.join("dest");
    let contents: Vec<u8> = (0..10_000u32).map(|i| (i % 251) as u8).collect();
    write_file(&source, "big.bin", &contents);
    write_file(&dest, "big.bin", b"previous destination contents");

    let token = CancellationToken::new();
    let callback_token = token.clone();
    let options = SyncOptions {
        chunk_size: 1024,
        ..SyncOptions::default()
    };
    let result = sync_directories_with_control(
        &source,
        &dest,
        SyncMode::Backup,
        &options,
        Some(&|progress: &SyncProgress| {
            if progress.bytes_done >= 3072 {
                callback_token.cancel();
            }
        }),
        &token,
    )
    .unwrap();

    assert!(result.cancelled);
    assert!(!result.success());
    assert!(result.checkpoint_path.is_none());
    assert!(checkpoint_files(&dest).is_empty());
    // Nothing half-renamed: the old destination copy is intact.
    assert_eq!(
        fs::read(dest.join("big.bin")).unwrap(),
        b"previous destination contents"
    );
    // Partial .part + sidecar remain, checkpointed at the cancel point.
    let staging = dest.join(".syncflow/staging");
    let (part_path, sidecar_path) = staging_paths(&staging, "big.bin");
    assert_eq!(fs::metadata(&part_path).unwrap().len(), 3072);
    let sidecar = fs::read_to_string(&sidecar_path).unwrap();
    assert!(sidecar.contains("\"bytes_written\": 3072"), "{sidecar}");
    assert!(!dest.join(".syncflow/lease.json").exists());

    // Next run resumes from the partial instead of restarting.
    let retry = sync_directories_with_control(
        &source,
        &dest,
        SyncMode::Backup,
        &options,
        None,
        &CancellationToken::new(),
    )
    .unwrap();
    assert!(retry.success(), "results: {:?}", retry.results);
    assert_eq!(fs::read(dest.join("big.bin")).unwrap(), contents);
    let transfer = retry
        .results
        .iter()
        .find(|r| r.action.path == "big.bin")
        .unwrap();
    assert_eq!(transfer.resumed_from_bytes, 3072);
    assert!(!part_path.exists());
    assert!(!sidecar_path.exists());
}

/// Seed a destination as a crashed run would leave it: in_progress
/// journal, staging partial with a torn tail beyond the sidecar's
/// durable offset, and a pre-existing checkpoint that must not change.
fn seed_crashed_run(source: &Path, dest: &Path) -> (Vec<u8>, PathBuf, PathBuf, PathBuf) {
    let contents: Vec<u8> = (0..10_000u32).map(|i| (i % 251) as u8).collect();
    write_file(source, "big.bin", &contents);
    let metadata = dest.join(".syncflow");
    for subdir in ["journal", "staging", "manifests/checkpoints", "history"] {
        fs::create_dir_all(metadata.join(subdir)).unwrap();
    }
    let journal_path = metadata.join("journal/20261223T000000Z-deadbeef.json");
    fs::write(
        &journal_path,
        format!(
            "{{\n  \"transaction_id\": \"deadbeef-0000-4000-8000-000000000000\",\n  \
             \"status\": \"in_progress\",\n  \"mode\": \"backup\",\n  \
             \"source\": {:?},\n  \"destination\": {:?},\n  \
             \"started_at\": \"2026-12-23T00:00:00+00:00\",\n  \
             \"planned_actions\": [{{\"kind\": \"add\", \"path\": \"big.bin\", \
             \"direction\": \"source_to_destination\", \"reason\": \"new\"}}]\n}}\n",
            source.to_string_lossy(),
            dest.to_string_lossy(),
        ),
    )
    .unwrap();
    let (part_path, sidecar_path) = staging_paths(&metadata.join("staging"), "big.bin");
    // 6,000 bytes on disk, but only 4,000 checkpointed durable: the
    // tail is torn and must be truncated by recovery.
    fs::write(&part_path, &contents[..6_000]).unwrap();
    fs::write(
        &sidecar_path,
        format!(
            "{{\"relative_path\": \"big.bin\", \"source_size\": {}, \
             \"source_hash\": \"{}\", \"bytes_written\": 4000, \
             \"updated_at\": \"2026-12-23T00:00:00+00:00\"}}",
            contents.len(),
            hash_bytes(&contents)
        ),
    )
    .unwrap();
    let checkpoint_path = metadata.join("manifests/checkpoints/existing.json");
    fs::write(&checkpoint_path, "{\"sentinel\": true}\n").unwrap();
    (contents, journal_path, part_path, checkpoint_path)
}

#[test]
fn recovery_replays_in_progress_journal_and_validates_staging() {
    let tmp = TempDir::new("recovery");
    let source = tmp.join("source");
    let dest = tmp.join("dest");
    let (contents, journal_path, part_path, checkpoint_path) = seed_crashed_run(&source, &dest);

    let report = recover_destination(&dest).unwrap();
    assert!(report.recovered_anything());
    assert_eq!(report.recovered_journals.len(), 1);
    assert_eq!(
        report.recovered_transaction_ids,
        vec!["deadbeef-0000-4000-8000-000000000000"]
    );
    assert!(report.checkpoint_untouched);
    assert_eq!(report.staging.len(), 1);
    let staging = &report.staging[0];
    assert_eq!(staging.relative_path.as_deref(), Some("big.bin"));
    assert_eq!(staging.part_bytes, 6_000);
    assert_eq!(staging.sidecar_bytes, Some(4_000));
    assert!(staging.resumable);
    assert_eq!(staging.action, "truncated_to_sidecar");
    // Torn tail truncated to the durable offset; checkpoint untouched;
    // journal marked recovered; lease released.
    assert_eq!(fs::metadata(&part_path).unwrap().len(), 4_000);
    assert_eq!(
        fs::read_to_string(&checkpoint_path).unwrap(),
        "{\"sentinel\": true}\n"
    );
    let journal = fs::read_to_string(&journal_path).unwrap();
    assert!(journal.contains("\"recovered\""), "journal: {journal}");
    assert!(!dest.join(".syncflow/lease.json").exists());

    // Recovery is idempotent, and the next sync resumes the partial.
    assert!(!recover_destination(&dest).unwrap().recovered_anything());
    let options = SyncOptions {
        chunk_size: 1024,
        ..SyncOptions::default()
    };
    let result = sync_directories_with_control(
        &source,
        &dest,
        SyncMode::Backup,
        &options,
        None,
        &CancellationToken::new(),
    )
    .unwrap();
    assert!(result.success(), "results: {:?}", result.results);
    assert_eq!(fs::read(dest.join("big.bin")).unwrap(), contents);
    let transfer = result
        .results
        .iter()
        .find(|r| r.action.path == "big.bin")
        .unwrap();
    assert_eq!(transfer.resumed_from_bytes, 4_000);
}

#[test]
fn sync_start_recovers_crashed_run_automatically() {
    let tmp = TempDir::new("recovery-sync");
    let source = tmp.join("source");
    let dest = tmp.join("dest");
    let (contents, journal_path, _part, checkpoint_path) = seed_crashed_run(&source, &dest);

    let result = sync_directories(&source, &dest, SyncMode::Backup).unwrap();
    assert!(result.success(), "results: {:?}", result.results);
    let recovery = result.recovery.expect("recovery reported in result");
    assert_eq!(recovery.recovered_journals.len(), 1);
    assert!(recovery.checkpoint_untouched);
    assert_eq!(fs::read(dest.join("big.bin")).unwrap(), contents);
    let journal = fs::read_to_string(&journal_path).unwrap();
    assert!(journal.contains("\"recovered\""), "journal: {journal}");
    // The seeded sentinel checkpoint was not rewritten by recovery
    // (the successful sync wrote its own checkpoint beside it).
    assert_eq!(
        fs::read_to_string(&checkpoint_path).unwrap(),
        "{\"sentinel\": true}\n"
    );
}

#[test]
fn lease_contention_refuses_concurrent_sync() {
    let tmp = TempDir::new("lease-held");
    let source = tmp.join("source");
    let dest = tmp.join("dest");
    write_file(&source, "a.txt", b"hello");
    fs::create_dir_all(&dest).unwrap();

    let metadata = metadata_root_for(&dest).unwrap();
    let lease = acquire_lease(&metadata, Some("other-device"), Duration::from_secs(60)).unwrap();
    let refused = sync_directories(&source, &dest, SyncMode::Backup);
    match refused {
        Err(Error::LeaseHeld(message)) => {
            assert!(message.contains("other-device"), "message: {message}");
        }
        other => panic!("expected LeaseHeld, got {other:?}"),
    }
    // Refused before writing anything.
    assert!(!dest.join("a.txt").exists());
    // Explicit recovery is refused too while a sync holds the lease.
    assert!(matches!(
        recover_destination(&dest),
        Err(Error::LeaseHeld(_))
    ));
    drop(lease);

    let result = sync_directories(&source, &dest, SyncMode::Backup).unwrap();
    assert!(result.success());
    assert_eq!(fs::read(dest.join("a.txt")).unwrap(), b"hello");
    assert!(!dest.join(".syncflow/lease.json").exists());
    assert!(!dest.join(".syncflow/lease.heartbeat.json").exists());
}

#[test]
fn stale_lease_takeover_allows_sync() {
    let tmp = TempDir::new("lease-stale");
    let source = tmp.join("source");
    let dest = tmp.join("dest");
    write_file(&source, "a.txt", b"hello");
    let metadata = dest.join(".syncflow");
    fs::create_dir_all(&metadata).unwrap();
    // Crashed holder: lease and heartbeat both long expired.
    let expired = epoch_now() - 3600.0;
    fs::write(
        metadata.join("lease.json"),
        format!(
            "{{\"owner_id\": \"crashed-device\", \"pid\": 999999, \
             \"hostname\": \"gone\", \"acquired_at\": \"2026-12-23T00:00:00+00:00\", \
             \"ttl_secs\": 120, \"expires_at_epoch\": {expired}}}"
        ),
    )
    .unwrap();
    fs::write(
        metadata.join("lease.heartbeat.json"),
        format!(
            "{{\"owner_id\": \"crashed-device\", \
             \"heartbeat_at\": \"2026-12-23T00:00:00+00:00\", \
             \"expires_at_epoch\": {expired}}}"
        ),
    )
    .unwrap();

    let result = sync_directories(&source, &dest, SyncMode::Backup).unwrap();
    assert!(result.success(), "results: {:?}", result.results);
    assert_eq!(fs::read(dest.join("a.txt")).unwrap(), b"hello");
    // Taken-over lease released at the end like any other.
    assert!(!metadata.join("lease.json").exists());
    assert!(!metadata.join("lease.heartbeat.json").exists());
}
