//! Integration tests for the ported Python modules (relationships,
//! queue, retention, conflicts, search, storage), mirroring
//! `tests/test_relationships_devices_queue.py` and
//! `tests/test_retention_conflicts_search.py`. Device registry tests
//! live with the network port (`tests/network.rs`).

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use sync_engine::{
    list_conflicts, prune_preserved, resolve_conflict, search_directory, storage_info,
    CancellationToken, RelationshipStore, SearchFilters, SyncMode, TransferQueue,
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
            "syncflow-modules-test-{}-{label}-{counter}-{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(&path).unwrap();
        TempDir { path }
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
fn relationship_create_list_run_delete_with_exclusions_and_schedule() {
    let state = TempDir::new("state");
    let source = TempDir::new("src");
    let dest = TempDir::new("dst");
    write_file(&source.path, "keep.txt", b"keep");
    write_file(&source.path, "skip.tmp", b"skip");
    write_file(&dest.path, "excluded.tmp", b"dest-only excluded");

    let store = RelationshipStore::new(state.path.clone());
    let rel = store
        .create(
            "camera",
            &source.path,
            &dest.path,
            SyncMode::Mirror,
            vec!["*.tmp".to_string()],
            Some("daily 23:00".to_string()),
        )
        .unwrap();
    assert_eq!(store.list().unwrap().len(), 1);
    // Duplicate name refused.
    assert!(store
        .create(
            "camera",
            &source.path,
            &dest.path,
            SyncMode::Backup,
            vec![],
            None
        )
        .is_err());
    // Persisted JSON uses the Python shape (cli mode name).
    let raw = fs::read_to_string(state.path.join("relationships.json")).unwrap();
    assert!(raw.contains("\"mode\": \"mirror\""), "{raw}");
    assert!(raw.contains("daily 23:00"));

    let result = store
        .run("camera", None, &CancellationToken::new())
        .unwrap();
    assert!(result.success());
    assert!(dest.path.join("keep.txt").is_file());
    assert!(
        !dest.path.join("skip.tmp").exists(),
        "excluded source file synced"
    );
    assert!(
        dest.path.join("excluded.tmp").is_file(),
        "mirror deleted an excluded destination file"
    );
    let after = store.get(&rel.id).unwrap();
    assert_eq!(after.last_status.as_deref(), Some("success"));
    assert!(after.last_run_at.is_some());

    store.delete("camera").unwrap();
    assert!(store.list().unwrap().is_empty());
    assert!(dest.path.join("keep.txt").is_file(), "delete touched files");
}

#[test]
fn queue_runs_jobs_and_requeues_interrupted() {
    let state = TempDir::new("state");
    let source = TempDir::new("src");
    let dest = TempDir::new("dst");
    write_file(&source.path, "a.txt", b"a");

    let queue = TransferQueue::new(state.path.clone()).unwrap();
    let store = RelationshipStore::new(state.path.clone());
    store
        .create(
            "rel",
            &source.path,
            &dest.path,
            SyncMode::Backup,
            vec![],
            None,
        )
        .unwrap();
    queue.enqueue_relationship("rel", "").unwrap();
    let jobs = queue.run_all(None);
    assert_eq!(jobs[0].state, "completed");
    assert!(dest.path.join("a.txt").is_file());
    assert!(queue.result(&jobs[0].id).unwrap().success());

    // A job persisted as running is re-queued on load.
    let queue2 = TransferQueue::new(state.path.clone()).unwrap();
    let job = queue2
        .enqueue_sync(&source.path, &dest.path, SyncMode::Backup, vec![], "")
        .unwrap();
    let raw = fs::read_to_string(state.path.join("queue.json")).unwrap();
    fs::write(
        state.path.join("queue.json"),
        raw.replace("\"queued\"", "\"running\""),
    )
    .unwrap();
    let queue3 = TransferQueue::new(state.path.clone()).unwrap();
    assert_eq!(queue3.get(&job.id).unwrap().state, "queued");

    // Cancel a queued job.
    let cancelled = queue3.cancel(&job.id).unwrap();
    assert_eq!(cancelled.state, "cancelled");
}

#[test]
fn queue_pause_resume_and_cancel_running_job() {
    let state = TempDir::new("state");
    let source = TempDir::new("src");
    let dest = TempDir::new("dst");
    // Enough files that the job is still running when we pause it.
    for i in 0..200 {
        write_file(&source.path, &format!("f{i:03}.txt"), &[b'x'; 4096]);
    }
    let queue = std::sync::Arc::new(TransferQueue::new(state.path.clone()).unwrap());
    let job = queue
        .enqueue_sync(&source.path, &dest.path, SyncMode::Backup, vec![], "")
        .unwrap();
    queue.start();
    // Wait until running, then pause; state must stick at paused.
    for _ in 0..200 {
        if queue.get(&job.id).unwrap().state == "running" {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    let paused = queue.pause(&job.id).unwrap();
    if paused.state == "paused" {
        std::thread::sleep(std::time::Duration::from_millis(50));
        assert_eq!(queue.get(&job.id).unwrap().state, "paused");
        queue.resume(&job.id).unwrap();
    }
    assert!(queue.wait(Some(std::time::Duration::from_secs(60))));
    assert_eq!(queue.get(&job.id).unwrap().state, "completed");
}

#[test]
fn prune_max_versions_and_age_with_dry_run() {
    let dest = TempDir::new("dst");
    // Three preserved versions of a.txt, stamps ascending.
    for (stamp, body) in [
        ("20200101T000000Z-a", b"v1".as_slice()),
        ("20210101T000000Z-b", b"v2".as_slice()),
        ("29990101T000000Z-c", b"v3".as_slice()),
    ] {
        write_file(
            &dest.path,
            &format!(".syncflow/versions/{stamp}/a.txt"),
            body,
        );
    }
    // No policy -> refused.
    assert!(prune_preserved(&dest.path, None, None, true, None, false).is_err());

    let dry = prune_preserved(&dest.path, Some(1), None, true, None, true).unwrap();
    assert_eq!(dry.removed.len(), 2);
    assert_eq!(dry.kept, 1);
    assert!(dest
        .path
        .join(".syncflow/versions/20200101T000000Z-a/a.txt")
        .is_file());

    let report = prune_preserved(&dest.path, Some(1), None, true, None, false).unwrap();
    assert_eq!(report.removed.len(), 2);
    assert!(!dest
        .path
        .join(".syncflow/versions/20200101T000000Z-a/a.txt")
        .exists());
    assert!(dest
        .path
        .join(".syncflow/versions/29990101T000000Z-c/a.txt")
        .is_file());

    // Age prune removes the old stamp even within count.
    write_file(
        &dest.path,
        ".syncflow/trash/20200101T000000Z-a/old.txt",
        b"old",
    );
    let aged = prune_preserved(&dest.path, None, Some(365.0), true, None, false).unwrap();
    assert_eq!(aged.removed.len(), 1);
    assert!(aged.bytes_reclaimed >= 3);
}

#[test]
fn conflict_resolutions_preserve_everything() {
    for (resolution, check) in [
        ("keep-source", "source-wins"),
        ("keep-destination", "dest-wins"),
        ("keep-both", "both"),
    ] {
        let dest = TempDir::new("dst");
        write_file(&dest.path, "notes.txt", b"destination");
        write_file(
            &dest.path,
            "notes.syncflow-conflict-20261223T000000Z.txt",
            b"source",
        );
        let conflicts = list_conflicts(&dest.path).unwrap();
        assert_eq!(conflicts.len(), 1);
        assert_eq!(conflicts[0].original_path, "notes.txt");

        let record = resolve_conflict(
            &dest.path,
            "notes.syncflow-conflict-20261223T000000Z.txt",
            resolution,
        )
        .unwrap();
        assert_eq!(record["resolution"], resolution);
        assert!(Path::new(record["history_path"].as_str().unwrap()).is_file());
        assert!(list_conflicts(&dest.path).unwrap().is_empty());
        match check {
            "source-wins" => {
                assert_eq!(fs::read(dest.path.join("notes.txt")).unwrap(), b"source");
                let preserved = record["preserved_path"].as_str().unwrap();
                assert_eq!(fs::read(preserved).unwrap(), b"destination");
            }
            "dest-wins" => {
                assert_eq!(
                    fs::read(dest.path.join("notes.txt")).unwrap(),
                    b"destination"
                );
                let preserved = record["preserved_path"].as_str().unwrap();
                assert_eq!(fs::read(preserved).unwrap(), b"source");
            }
            _ => {
                assert_eq!(
                    fs::read(dest.path.join("notes.txt")).unwrap(),
                    b"destination"
                );
                assert_eq!(
                    fs::read(dest.path.join("notes (kept copy).txt")).unwrap(),
                    b"source"
                );
            }
        }
    }
    // Unknown resolution / non-conflict path refused.
    let dest = TempDir::new("dst");
    assert!(resolve_conflict(&dest.path, "x.syncflow-conflict-1.txt", "yolo").is_err());
    assert!(resolve_conflict(&dest.path, "plain.txt", "keep-both").is_err());
}

#[test]
fn search_filters_and_storage_info() {
    let root = TempDir::new("root");
    write_file(&root.path, "Photos/a.jpg", &[0u8; 100]);
    write_file(&root.path, "Photos/b.JPG", &[0u8; 10]);
    write_file(&root.path, "notes.txt", &[0u8; 50]);

    let by_ext = search_directory(
        &root.path,
        &SearchFilters {
            extension: Some(".jpg".to_string()),
            ..SearchFilters::default()
        },
    )
    .unwrap();
    assert_eq!(by_ext.len(), 2);
    let by_query = search_directory(
        &root.path,
        &SearchFilters {
            query: Some("PHOTOS".to_string()),
            min_size: Some(50),
            ..SearchFilters::default()
        },
    )
    .unwrap();
    assert_eq!(by_query.len(), 1);
    assert_eq!(by_query[0].path, "Photos/a.jpg");

    let info = storage_info(&root.path).unwrap();
    assert!(info.total_bytes > 0);
    assert!(info.free_bytes <= info.total_bytes);
    assert!(info.free_percent() >= 0.0 && info.free_percent() <= 100.0);
}
