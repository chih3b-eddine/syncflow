//! Integration tests for the SyncFlow engine, mirroring the behavioral
//! specification in the Python reference engine's test suite
//! (`tests/test_sync_modes.py`, `tests/test_library_and_scan.py`,
//! `tests/test_transfer_and_cli.py` in the repository root).
//!
//! No `tempfile` crate: the engine's dependency surface stays at
//! blake3 + serde + serde_json, tests included. Each test gets a unique
//! directory under `std::env::temp_dir()` that is removed on drop.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use sync_engine::{
    find_exact_duplicates, find_name_collisions, hash_bytes, init_library, library_status,
    plan_directories, recognize_library, scan_directory, staging_paths, sync_directories,
    sync_directories_with_chunk_size, ActionKind, ActionStatus, SyncMode,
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
            "syncflow-rust-test-{}-{label}-{counter}-{nanos}",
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

fn read_file(root: &Path, relative: &str) -> Vec<u8> {
    fs::read(root.join(relative)).unwrap()
}

/// Recursively find a file named `name` under `root`; return its contents.
fn find_file_contents(root: &Path, name: &str) -> Option<Vec<u8>> {
    let mut stack: Vec<PathBuf> = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let entries = match fs::read_dir(&dir) {
            Ok(entries) => entries,
            Err(_) => continue,
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else if path.file_name().is_some_and(|n| n.to_str() == Some(name)) {
                return fs::read(&path).ok();
            }
        }
    }
    None
}

#[test]
fn backup_syncs_then_plan_shows_unchanged() {
    let tmp = TempDir::new("backup-basic");
    let source = tmp.join("source");
    let dest = tmp.join("dest");
    write_file(&source, "photos/a.txt", b"alpha");
    write_file(&source, "empty.txt", b"");

    let result = sync_directories(&source, &dest, SyncMode::Backup).unwrap();
    assert!(result.success(), "results: {:?}", result.results);
    assert_eq!(read_file(&dest, "photos/a.txt"), b"alpha");
    assert_eq!(read_file(&dest, "empty.txt"), b"");
    assert!(result.checkpoint_path.is_some());
    assert!(result.journal_path.is_some());
    assert!(result.history_path.is_some());

    let plan = plan_directories(&source, &dest, SyncMode::Backup).unwrap();
    assert!(plan.changes().is_empty(), "plan: {:?}", plan.actions);
}

#[test]
fn backup_never_propagates_deletions() {
    let tmp = TempDir::new("backup-no-delete");
    let source = tmp.join("source");
    let dest = tmp.join("dest");
    write_file(&source, "keep.txt", b"keep");
    write_file(&source, "remove-from-source.txt", b"precious");
    let first = sync_directories(&source, &dest, SyncMode::Backup).unwrap();
    assert!(first.success());

    fs::remove_file(source.join("remove-from-source.txt")).unwrap();
    let plan = plan_directories(&source, &dest, SyncMode::Backup).unwrap();
    assert!(plan.deletions().is_empty());

    let second = sync_directories(&source, &dest, SyncMode::Backup).unwrap();
    assert!(second.success());
    // The destination copy survives the source deletion. This is the
    // defining backup-mode rule (plan §4).
    assert_eq!(read_file(&dest, "remove-from-source.txt"), b"precious");
}

#[test]
fn mirror_deletion_moves_to_trash_not_hard_delete() {
    let tmp = TempDir::new("mirror-trash");
    let source = tmp.join("source");
    let dest = tmp.join("dest");
    write_file(&source, "keep.txt", b"keep");
    write_file(&dest, "keep.txt", b"keep");
    write_file(&dest, "extra.txt", b"extra-content");

    let result = sync_directories(&source, &dest, SyncMode::Mirror).unwrap();
    assert!(result.success(), "results: {:?}", result.results);
    assert!(!dest.join("extra.txt").exists());
    let preserved = result
        .results
        .iter()
        .find(|r| r.action.path == "extra.txt")
        .and_then(|r| r.preserved_path.clone())
        .expect("mirror deletion records where the file was preserved");
    assert_eq!(fs::read(&preserved).unwrap(), b"extra-content");
    assert!(preserved.contains("trash"));
}

#[test]
fn overwritten_file_is_preserved_in_versions() {
    let tmp = TempDir::new("versions");
    let source = tmp.join("source");
    let dest = tmp.join("dest");
    write_file(&source, "doc.txt", b"version one");
    assert!(sync_directories(&source, &dest, SyncMode::Backup)
        .unwrap()
        .success());

    write_file(&source, "doc.txt", b"version two, longer");
    let result = sync_directories(&source, &dest, SyncMode::Backup).unwrap();
    assert!(result.success());
    assert_eq!(read_file(&dest, "doc.txt"), b"version two, longer");
    let preserved = find_file_contents(&dest.join(".syncflow").join("versions"), "doc.txt")
        .expect("overwritten copy preserved under versions/");
    assert_eq!(preserved, b"version one");
}

#[test]
fn two_way_propagates_both_directions_and_deletions() {
    let tmp = TempDir::new("two-way-flow");
    let source = tmp.join("source");
    let dest = tmp.join("dest");
    write_file(&source, "from-source.txt", b"source");
    write_file(&source, "shared.txt", b"shared");
    write_file(&dest, "from-dest.txt", b"dest");

    let first = sync_directories(&source, &dest, SyncMode::TwoWay).unwrap();
    assert!(first.success(), "results: {:?}", first.results);
    assert_eq!(read_file(&dest, "from-source.txt"), b"source");
    assert_eq!(read_file(&source, "from-dest.txt"), b"dest");
    assert_eq!(read_file(&dest, "shared.txt"), b"shared");

    // Delete on the destination; the deletion propagates to the source
    // (into trash), because the source copy is unchanged since checkpoint.
    fs::remove_file(dest.join("shared.txt")).unwrap();
    let second = sync_directories(&source, &dest, SyncMode::TwoWay).unwrap();
    assert!(second.success(), "results: {:?}", second.results);
    assert!(!source.join("shared.txt").exists());
    let trashed = find_file_contents(&dest.join(".syncflow").join("trash"), "shared.txt")
        .expect("propagated deletion preserved in trash");
    assert_eq!(trashed, b"shared");
}

#[test]
fn two_way_conflict_preserves_both_versions() {
    let tmp = TempDir::new("two-way-conflict");
    let source = tmp.join("source");
    let dest = tmp.join("dest");
    write_file(&source, "doc.txt", b"original");
    assert!(sync_directories(&source, &dest, SyncMode::TwoWay)
        .unwrap()
        .success());

    write_file(&source, "doc.txt", b"source edit");
    write_file(&dest, "doc.txt", b"destination edit");
    let result = sync_directories(&source, &dest, SyncMode::TwoWay).unwrap();

    assert!(!result.success());
    assert_eq!(result.conflicts().len(), 1);
    // Neither version is silently overwritten.
    assert_eq!(read_file(&dest, "doc.txt"), b"destination edit");
    assert_eq!(read_file(&source, "doc.txt"), b"source edit");
    let conflict_copy = result.conflicts()[0]
        .conflict_copy
        .clone()
        .expect("conflict copy recorded");
    assert_eq!(fs::read(&conflict_copy).unwrap(), b"source edit");
    assert!(conflict_copy.contains("syncflow-conflict"));
    // An unresolved conflict must not advance the checkpoint.
    assert!(result.checkpoint_path.is_none());
}

#[test]
fn two_way_delete_vs_modify_is_a_conflict() {
    let tmp = TempDir::new("two-way-delete-modify");
    let source = tmp.join("source");
    let dest = tmp.join("dest");
    write_file(&source, "doc.txt", b"original");
    assert!(sync_directories(&source, &dest, SyncMode::TwoWay)
        .unwrap()
        .success());

    fs::remove_file(source.join("doc.txt")).unwrap();
    write_file(&dest, "doc.txt", b"modified after delete");
    let result = sync_directories(&source, &dest, SyncMode::TwoWay).unwrap();

    assert!(!result.success());
    assert_eq!(result.conflicts().len(), 1);
    // The surviving (only) copy is kept untouched.
    assert_eq!(read_file(&dest, "doc.txt"), b"modified after delete");
    assert!(result.checkpoint_path.is_none());
}

#[test]
fn checkpoint_only_advances_after_verified_success() {
    let tmp = TempDir::new("checkpoint-gating");
    let source = tmp.join("source");
    let dest = tmp.join("dest");
    write_file(&source, "doc.txt", b"original");
    let first = sync_directories(&source, &dest, SyncMode::TwoWay).unwrap();
    assert!(first.success());
    let checkpoint_path = first.checkpoint_path.clone().unwrap();
    let checkpoint_before = fs::read(&checkpoint_path).unwrap();

    // Force an unsuccessful run (conflict): checkpoint file is untouched.
    write_file(&source, "doc.txt", b"source edit");
    write_file(&dest, "doc.txt", b"destination edit");
    let second = sync_directories(&source, &dest, SyncMode::TwoWay).unwrap();
    assert!(!second.success());
    assert!(second.checkpoint_path.is_none());
    assert_eq!(fs::read(&checkpoint_path).unwrap(), checkpoint_before);

    // Journal and history still record the unsuccessful run (visible,
    // never hidden), with a completed_with_issues journal status.
    let journal = fs::read_to_string(second.journal_path.clone().unwrap()).unwrap();
    assert!(
        journal.contains("completed_with_issues"),
        "journal: {journal}"
    );
    assert!(second.history_path.is_some());
}

#[test]
fn resumable_transfer_from_preseeded_partial() {
    let tmp = TempDir::new("resume");
    let source = tmp.join("source");
    let dest = tmp.join("dest");
    let contents: Vec<u8> = (0..10_000u32).map(|i| (i % 251) as u8).collect();
    write_file(&source, "big.bin", &contents);
    fs::create_dir_all(&dest).unwrap();

    // Pre-seed staging as if a previous run died after 4,000 bytes.
    let staging = dest.join(".syncflow").join("staging");
    fs::create_dir_all(&staging).unwrap();
    let (part_path, sidecar_path) = staging_paths(&staging, "big.bin");
    fs::write(&part_path, &contents[..4_000]).unwrap();
    let sidecar = format!(
        "{{\n  \"relative_path\": \"big.bin\",\n  \"source_size\": {},\n  \"source_hash\": \"{}\",\n  \"bytes_written\": 4000,\n  \"updated_at\": \"2026-12-22T00:00:00+00:00\"\n}}\n",
        contents.len(),
        hash_bytes(&contents)
    );
    fs::write(&sidecar_path, sidecar).unwrap();

    let result = sync_directories_with_chunk_size(&source, &dest, SyncMode::Backup, 1024).unwrap();
    assert!(result.success(), "results: {:?}", result.results);
    assert_eq!(read_file(&dest, "big.bin"), contents);
    let transfer = result
        .results
        .iter()
        .find(|r| r.action.path == "big.bin")
        .unwrap();
    assert_eq!(transfer.status, ActionStatus::Applied);
    assert_eq!(transfer.resumed_from_bytes, 4_000);
    // Staging is cleaned up after a verified transfer.
    assert!(!part_path.exists());
    assert!(!sidecar_path.exists());
}

#[test]
fn corrupt_partial_is_discarded_and_destination_untouched() {
    let tmp = TempDir::new("corrupt-partial");
    let source = tmp.join("source");
    let dest = tmp.join("dest");
    let contents = b"the real contents of the file".to_vec();
    write_file(&source, "doc.txt", &contents);
    write_file(&dest, "doc.txt", b"previous destination contents!!");
    // Destination differs from source, so an update is planned; staging
    // holds same-length garbage whose sidecar claims to belong to the
    // source content. Resume trusts the offset, verification must fail,
    // and the destination keeps its previous content.
    let staging = dest.join(".syncflow").join("staging");
    fs::create_dir_all(&staging).unwrap();
    let (part_path, sidecar_path) = staging_paths(&staging, "doc.txt");
    fs::write(&part_path, vec![b'X'; contents.len()]).unwrap();
    let sidecar = format!(
        "{{\"relative_path\": \"doc.txt\", \"source_size\": {}, \
         \"source_hash\": \"{}\", \"bytes_written\": {}, \
         \"updated_at\": \"2026-12-22T00:00:00+00:00\"}}",
        contents.len(),
        hash_bytes(&contents),
        contents.len()
    );
    fs::write(&sidecar_path, sidecar).unwrap();

    let result = sync_directories(&source, &dest, SyncMode::Backup).unwrap();
    assert!(!result.success());
    assert_eq!(result.failures().len(), 1);
    assert_eq!(
        read_file(&dest, "doc.txt"),
        b"previous destination contents!!"
    );
    assert!(!part_path.exists(), "corrupt partial discarded");
    assert!(result.checkpoint_path.is_none());

    // The next run re-plans the file and succeeds from scratch: a failed
    // file is never marked synced.
    let retry = sync_directories(&source, &dest, SyncMode::Backup).unwrap();
    assert!(retry.success(), "results: {:?}", retry.results);
    assert_eq!(read_file(&dest, "doc.txt"), contents);
}

#[test]
fn scan_ignores_os_noise_and_metadata_dirs() {
    let tmp = TempDir::new("scan-noise");
    let root = tmp.join("root");
    write_file(&root, "real.txt", b"real");
    write_file(&root, "nested/also-real.txt", b"also real");
    write_file(&root, ".DS_Store", b"noise");
    write_file(&root, "nested/.DS_Store", b"noise");
    write_file(&root, "._real.txt", b"appledouble");
    write_file(&root, ".Spotlight-V100/index.db", b"noise");
    write_file(&root, ".Trashes/501/junk.txt", b"noise");
    write_file(&root, ".fseventsd/log", b"noise");
    write_file(&root, "SyncFlow/library.json", b"{}");
    write_file(&root, ".syncflow/history/run.json", b"{}");
    // A nested folder that merely shares the metadata name is user data.
    write_file(&root, "nested/SyncFlow/kept.txt", b"kept");

    let manifest = scan_directory(&root).unwrap();
    let paths: Vec<&str> = manifest.entries.keys().map(String::as_str).collect();
    assert_eq!(
        paths,
        vec![
            "nested/SyncFlow/kept.txt",
            "nested/also-real.txt",
            "real.txt"
        ]
    );
    assert_eq!(manifest.hash_algorithm, "blake3");
    assert_eq!(manifest.schema_version, 1);
}

#[test]
fn duplicate_detection_distinguishes_name_collisions() {
    let tmp = TempDir::new("duplicates");
    let root = tmp.join("root");
    write_file(&root, "Photos/img.jpg", b"same-image-bytes");
    write_file(&root, "Backup/img.jpg", b"same-image-bytes");
    write_file(&root, "Other/img.jpg", b"different-image!");
    write_file(&root, "unique.txt", b"unique");

    let manifest = scan_directory(&root).unwrap();
    let duplicates = find_exact_duplicates(&manifest);
    assert_eq!(duplicates.len(), 1);
    assert_eq!(
        duplicates[0].paths,
        vec!["Backup/img.jpg".to_string(), "Photos/img.jpg".to_string()]
    );

    let collisions = find_name_collisions(&manifest);
    assert_eq!(collisions.len(), 1);
    assert_eq!(collisions[0].name, "img.jpg");
    assert_eq!(collisions[0].paths.len(), 3);
    assert_eq!(collisions[0].hashes.len(), 2);
}

#[test]
fn library_init_is_idempotent_and_preserves_identity() {
    let tmp = TempDir::new("library");
    let root = tmp.join("ssd");

    assert!(recognize_library(&root).unwrap().is_none());
    let created = init_library(&root, Some("My SSD")).unwrap();
    assert!(created.created);
    assert_eq!(created.name, "My SSD");
    assert_eq!(created.library_id.len(), 36);
    for category in ["Photos", "Videos", "Documents", "Music", "Other"] {
        assert!(root.join("SyncFlow/data").join(category).is_dir());
    }
    for subdir in [
        "manifests",
        "history",
        "versions",
        "trash",
        "staging",
        "journal",
    ] {
        assert!(root.join("SyncFlow").join(subdir).is_dir());
    }
    assert!(root.join("SyncFlow/library.json").is_file());

    // Re-initializing recognizes the library; identity is preserved even
    // if a different name is supplied.
    let recognized = init_library(&root, Some("Renamed?")).unwrap();
    assert!(!recognized.created);
    assert_eq!(recognized.library_id, created.library_id);
    assert_eq!(recognized.name, "My SSD");
    assert_eq!(recognized.created_at, created.created_at);

    let status = library_status(&root).unwrap();
    assert_eq!(status.library_id, created.library_id);
    assert_eq!(status.data_files, 0);
    assert_eq!(status.user_files, 0);
}

#[test]
fn sync_into_library_uses_syncflow_metadata_root() {
    let tmp = TempDir::new("library-sync");
    let source = tmp.join("phone");
    let library_root = tmp.join("ssd");
    write_file(&source, "photo.jpg", b"jpeg-bytes");
    init_library(&library_root, Some("SSD")).unwrap();

    let result = sync_directories(&source, &library_root, SyncMode::Backup).unwrap();
    assert!(result.success(), "results: {:?}", result.results);
    assert_eq!(read_file(&library_root, "photo.jpg"), b"jpeg-bytes");
    // State lives in the portable SyncFlow/ metadata, not .syncflow/.
    assert!(!library_root.join(".syncflow").exists());
    let checkpoint = result.checkpoint_path.clone().unwrap();
    assert!(checkpoint.contains("SyncFlow"), "checkpoint: {checkpoint}");

    // Scanning the library root does not index its own metadata.
    let manifest = scan_directory(&library_root).unwrap();
    assert_eq!(manifest.entries.len(), 1);
    assert!(manifest.entries.contains_key("photo.jpg"));
}

#[test]
fn nested_source_and_destination_rejected() {
    let tmp = TempDir::new("nested");
    let outer = tmp.join("outer");
    let inner = outer.join("inner");
    fs::create_dir_all(&inner).unwrap();
    assert!(sync_directories(&outer, &inner, SyncMode::Backup).is_err());
    assert!(sync_directories(&inner, &outer, SyncMode::Backup).is_err());
    assert!(sync_directories(&outer, &outer, SyncMode::Backup).is_err());
    assert!(plan_directories(&outer, &inner, SyncMode::Mirror).is_err());
}

#[test]
fn plan_is_a_dry_run() {
    let tmp = TempDir::new("dry-run");
    let source = tmp.join("source");
    let dest = tmp.join("dest");
    write_file(&source, "new.txt", b"new");
    write_file(&dest, "extra.txt", b"extra");

    let plan = plan_directories(&source, &dest, SyncMode::Mirror).unwrap();
    assert_eq!(plan.by_kind(ActionKind::Add).len(), 1);
    assert_eq!(plan.by_kind(ActionKind::Delete).len(), 1);
    // Nothing was modified: no transfer, no deletion, no metadata.
    assert!(!dest.join("new.txt").exists());
    assert!(dest.join("extra.txt").exists());
    assert!(!dest.join(".syncflow").exists());
}

#[test]
fn mirror_rename_moves_instead_of_copying() {
    let root = std::env::temp_dir().join(format!("sf-rename-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let (src, dst) = (root.join("src"), root.join("dst"));
    std::fs::create_dir_all(&src).unwrap();
    for (old, new) in [("a.txt", "z/a.txt"), ("y.txt", "b.txt")] {
        std::fs::write(src.join(old), old).unwrap();
        sync_directories(&src, &dst, SyncMode::Mirror).unwrap();
        std::fs::create_dir_all(src.join("z")).unwrap();
        std::fs::rename(src.join(old), src.join(new)).unwrap();
        let result = sync_directories(&src, &dst, SyncMode::Mirror).unwrap();
        assert!(result.success());
        assert!(result
            .results
            .iter()
            .any(|r| r.detail.starts_with("moved ")));
        assert!(!dst.join(old).exists());
        assert_eq!(std::fs::read_to_string(dst.join(new)).unwrap(), old);
    }
    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn selection_limits_a_mirror_and_keeps_other_history() {
    let root = std::env::temp_dir().join(format!("sf-select-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let (src, dst) = (root.join("src"), root.join("dst"));
    std::fs::create_dir_all(src.join("keep")).unwrap();
    std::fs::write(src.join("keep/a.txt"), "a").unwrap();
    std::fs::write(src.join("other.txt"), "other").unwrap();
    sync_directories(&src, &dst, SyncMode::TwoWay).unwrap();
    std::fs::remove_file(src.join("other.txt")).unwrap();
    std::fs::write(src.join("keep/b.txt"), "b").unwrap();

    let options = sync_engine::sync::SyncOptions {
        selection: vec!["keep".to_string()],
        ..Default::default()
    };
    let cancel = sync_engine::control::CancellationToken::new();
    let result = sync_engine::sync::sync_directories_with_control(
        &src,
        &dst,
        SyncMode::TwoWay,
        &options,
        None,
        &cancel,
    )
    .unwrap();
    assert!(result.success());
    assert!(dst.join("keep/b.txt").is_file());
    assert!(dst.join("other.txt").is_file(), "outside the selection");

    // The unselected deletion is still remembered, not resurrected.
    let result = sync_directories(&src, &dst, SyncMode::TwoWay).unwrap();
    assert!(result.success());
    assert!(!src.join("other.txt").exists() && !dst.join("other.txt").exists());
    std::fs::remove_dir_all(&root).unwrap();
}
