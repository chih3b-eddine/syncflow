//! Smoke tests for the UniFFI surface in `sync_engine::ffi` — the exact
//! types and methods the generated Swift/Kotlin bindings call. These run
//! the adapter in-process; the generated bindings themselves are verified
//! by generating them (CI) and by calling through the Python bindings
//! against the compiled cdylib during development.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use sync_engine::ffi::{
    ActionKind, ActionStatus, SyncCancelHandle, SyncEngine, SyncError, SyncMode, SyncProgress,
    SyncProgressListener,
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
            "syncflow-ffi-test-{}-{label}-{counter}-{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(&path).unwrap();
        TempDir { path }
    }

    fn string(&self) -> String {
        self.path.to_string_lossy().into_owned()
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn write_file(root: &Path, relative: &str, contents: &[u8]) {
    let path = root.join(relative);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(&path, contents).unwrap();
}

#[test]
fn ffi_plan_sync_and_rescan_round_trip() {
    let source = TempDir::new("src");
    let dest = TempDir::new("dst");
    write_file(&source.path, "notes.txt", b"hello syncflow");
    write_file(&source.path, "Photos/img.jpg", b"fake-jpeg");

    let engine = SyncEngine::new();
    let plan = engine
        .plan_directories(source.string(), dest.string(), SyncMode::Backup)
        .unwrap();
    assert_eq!(plan.mode, SyncMode::Backup);
    assert_eq!(plan.actions.len(), 2);
    assert!(plan.actions.iter().all(|a| a.kind == ActionKind::Add));

    let result = engine
        .sync_directories(source.string(), dest.string(), SyncMode::Backup)
        .unwrap();
    assert!(result.success);
    assert!(result.checkpoint_path.is_some());
    assert!(result
        .results
        .iter()
        .all(|r| r.status == ActionStatus::Applied));
    assert_eq!(
        fs::read(dest.path.join("notes.txt")).unwrap(),
        b"hello syncflow"
    );

    // Second plan is all unchanged, and the manifest crosses as a map.
    let plan = engine
        .plan_directories(source.string(), dest.string(), SyncMode::Backup)
        .unwrap();
    assert!(plan.actions.iter().all(|a| a.kind == ActionKind::Unchanged));
    let manifest = engine.scan_directory(dest.string()).unwrap();
    assert_eq!(manifest.hash_algorithm, "blake3");
    assert_eq!(manifest.entries.len(), 2);
    assert_eq!(manifest.entries["notes.txt"].size, 14);
}

#[test]
fn ffi_library_lifecycle_and_duplicates() {
    let root = TempDir::new("library");
    let engine = SyncEngine::new();

    assert!(engine.recognize_library(root.string()).unwrap().is_none());
    let created = engine
        .init_library(root.string(), Some("My SSD".to_string()))
        .unwrap();
    assert!(created.created);
    assert_eq!(created.name, "My SSD");

    let recognized = engine.recognize_library(root.string()).unwrap().unwrap();
    assert_eq!(recognized.library_id, created.library_id);
    assert!(!recognized.created);

    let status = engine.library_status(root.string()).unwrap();
    assert_eq!(status.library_id, created.library_id);
    assert_eq!(status.history_runs, 0);

    write_file(&root.path, "a.txt", b"same");
    write_file(&root.path, "b.txt", b"same");
    write_file(&root.path, "sub/a.txt", b"different");
    let manifest = engine.scan_directory(root.string()).unwrap();
    let duplicates = engine.find_exact_duplicates(manifest.clone());
    assert_eq!(duplicates.len(), 1);
    assert_eq!(duplicates[0].paths, vec!["a.txt", "b.txt"]);
    let collisions = engine.find_name_collisions(manifest);
    assert_eq!(collisions.len(), 1);
    assert_eq!(collisions[0].name, "a.txt");
}

#[test]
fn ffi_parse_mode_hash_and_error_mapping() {
    let engine = SyncEngine::new();
    assert_eq!(
        engine.parse_sync_mode("two-way".to_string()).unwrap(),
        SyncMode::TwoWay
    );
    assert!(matches!(
        engine.parse_sync_mode("sideways".to_string()),
        Err(SyncError::InvalidInput { .. })
    ));

    let dir = TempDir::new("hash");
    write_file(&dir.path, "x.bin", b"abc");
    let hash = engine
        .hash_file(dir.path.join("x.bin").to_string_lossy().into_owned())
        .unwrap();
    // BLAKE3 of "abc", known vector.
    assert_eq!(
        hash,
        "6437b3ac38465133ffb63b75273a8db548c558465d79db03fd359c6cd5bd9d85"
    );
    assert!(matches!(
        engine.hash_file(dir.path.join("missing").to_string_lossy().into_owned()),
        Err(SyncError::Io { .. })
    ));
}

/// Listener that records every snapshot and cancels the run once
/// `cancel_after_files` files are done, like a UI cancel button wired
/// to a progress threshold.
struct RecordingListener {
    events: Arc<Mutex<Vec<SyncProgress>>>,
    handle: Arc<SyncCancelHandle>,
    cancel_after_files: u64,
}

impl SyncProgressListener for RecordingListener {
    fn on_progress(&self, progress: SyncProgress) {
        if progress.files_done >= self.cancel_after_files {
            self.handle.cancel();
        }
        self.events.lock().unwrap().push(progress);
    }
}

#[test]
fn ffi_progress_listener_and_cancel_handle() {
    let source = TempDir::new("progress-src");
    let dest = TempDir::new("progress-dst");
    write_file(&source.path, "a.txt", b"first file");
    write_file(&source.path, "b.txt", b"second file");
    write_file(&source.path, "c.txt", b"third file");

    let engine = SyncEngine::new();
    let handle = SyncCancelHandle::new();
    assert!(!handle.is_cancelled());
    let events = Arc::new(Mutex::new(Vec::new()));
    let listener = RecordingListener {
        events: Arc::clone(&events),
        handle: Arc::clone(&handle),
        cancel_after_files: 1,
    };
    let result = engine
        .sync_directories_with_progress(
            source.string(),
            dest.string(),
            SyncMode::Backup,
            Some(Box::new(listener)),
            Some(handle.clone()),
        )
        .unwrap();

    assert!(handle.is_cancelled());
    assert!(result.cancelled);
    assert!(!result.success);
    assert!(result.checkpoint_path.is_none());
    assert!(result
        .results
        .iter()
        .any(|r| r.status == ActionStatus::Cancelled));
    let events = events.lock().unwrap();
    assert!(!events.is_empty());
    assert_eq!(events[0].files_total, 3);
    assert_eq!(events[0].files_done, 0);
    assert!(events.iter().any(|e| e.current_path.is_some()));
    drop(events);

    // A fresh handle/listener-less run completes and advances.
    let result = engine
        .sync_directories_with_progress(
            source.string(),
            dest.string(),
            SyncMode::Backup,
            None,
            Some(SyncCancelHandle::new()),
        )
        .unwrap();
    assert!(result.success);
    assert!(!result.cancelled);
    assert!(result.checkpoint_path.is_some());
}

#[test]
fn ffi_recover_destination_and_lease_error() {
    let source = TempDir::new("recover-src");
    let dest = TempDir::new("recover-dst");
    write_file(&source.path, "a.txt", b"hello");
    let metadata = dest.path.join(".syncflow");
    fs::create_dir_all(metadata.join("journal")).unwrap();
    fs::write(
        metadata.join("journal/crashed.json"),
        "{\"transaction_id\": \"tx-crashed\", \"status\": \"in_progress\"}",
    )
    .unwrap();

    let engine = SyncEngine::new();
    let report = engine.recover_destination(dest.string()).unwrap();
    assert_eq!(report.recovered_journals.len(), 1);
    assert_eq!(report.recovered_transaction_ids, vec!["tx-crashed"]);
    assert!(report.checkpoint_untouched);
    let journal = fs::read_to_string(metadata.join("journal/crashed.json")).unwrap();
    assert!(journal.contains("\"recovered\""), "journal: {journal}");
    // Idempotent: nothing left to recover.
    assert!(engine
        .recover_destination(dest.string())
        .unwrap()
        .recovered_journals
        .is_empty());

    // An unexpired lease held by someone else refuses the sync with a
    // distinguishable error kind.
    let expires = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs_f64()
        + 3600.0;
    fs::write(
        metadata.join("lease.json"),
        format!(
            "{{\"owner_id\": \"other-device\", \"pid\": 4242, \"hostname\": \"laptop\", \
             \"acquired_at\": \"2026-12-23T00:00:00+00:00\", \"ttl_secs\": 120, \
             \"expires_at_epoch\": {expires}}}"
        ),
    )
    .unwrap();
    let refused = engine.sync_directories(source.string(), dest.string(), SyncMode::Backup);
    match refused {
        Err(SyncError::LeaseHeld { message }) => {
            assert!(message.contains("other-device"), "message: {message}");
        }
        other => panic!("expected LeaseHeld, got {other:?}"),
    }
    fs::remove_file(metadata.join("lease.json")).unwrap();
    let result = engine
        .sync_directories(source.string(), dest.string(), SyncMode::Backup)
        .unwrap();
    assert!(result.success);
}
