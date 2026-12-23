//! Smoke tests for the UniFFI surface in `sync_engine::ffi` — the exact
//! types and methods the generated Swift/Kotlin bindings call. These run
//! the adapter in-process; the generated bindings themselves are verified
//! by generating them (CI) and by calling through the Python bindings
//! against the compiled cdylib during development.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use sync_engine::ffi::{ActionKind, ActionStatus, SyncEngine, SyncError, SyncMode};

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
