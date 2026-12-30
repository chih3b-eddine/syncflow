//! Sync folders hold only the user's files; SyncFlow's own are kept elsewhere.

use std::fs;
use std::path::{Path, PathBuf};

use sync_engine::{
    list_trash, load_base, prepare_storage, restore_trashed, sync_folders, Decision,
    FolderSyncOptions, LocalFolder, StoredBase,
};

struct Device {
    _temp: tempfile::TempDir,
    home: PathBuf,
}

impl Device {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let home = fs::canonicalize(temp.path()).unwrap();
        fs::create_dir(home.join("Photos")).unwrap();
        Device { _temp: temp, home }
    }

    fn photos(&self) -> PathBuf {
        self.home.join("Photos")
    }

    fn data(&self) -> PathBuf {
        self.home.join(".syncflow")
    }

    fn state(&self) -> PathBuf {
        self.data().join("state")
    }

    fn old_state(&self) -> PathBuf {
        self.home.join("Library/state")
    }

    fn prepare(&self) {
        let old = self.old_state();
        prepare_storage(&self.photos(), &self.state(), &self.data(), Some(&old)).unwrap();
    }

    fn names(&self) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(self.photos())
            .unwrap()
            .map(|child| child.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }
}

/// Sync `root` with `other`, deleting what was deleted.
fn sync(root: &Path, state: &Path, other: &Path) {
    let mut mine = LocalFolder::device(root, state).unwrap();
    let mut drive = LocalFolder::drive(other).unwrap();
    let mut options = FolderSyncOptions::default();
    let report = sync_folders(&mut mine, &mut drive, &options).unwrap();
    if !report.pending_deletions.is_empty() {
        for pending in report.pending_deletions {
            options.decisions.insert(pending.path, Decision::Delete);
        }
        drop((mine, drive));
        let mut mine = LocalFolder::device(root, state).unwrap();
        let mut drive = LocalFolder::drive(other).unwrap();
        sync_folders(&mut mine, &mut drive, &options).unwrap();
    }
}

#[test]
fn a_new_sync_folder_gets_no_files_of_ours() {
    let device = Device::new();
    let ssd = tempfile::tempdir().unwrap();
    device.prepare();
    fs::write(device.photos().join("a.txt"), "a").unwrap();
    sync(&device.photos(), &device.state(), ssd.path());
    fs::remove_file(ssd.path().join("a.txt")).unwrap();
    sync(&device.photos(), &device.state(), ssd.path());
    assert!(device.names().is_empty());
    let trash = list_trash(&device.photos(), &device.state()).unwrap();
    assert!(Path::new(&trash[0].location).starts_with(device.data()));
}

#[test]
fn an_update_brings_everything_over() {
    let device = Device::new();
    let ssd = tempfile::tempdir().unwrap();
    let (photos, old) = (device.photos(), device.old_state());
    fs::write(photos.join("a.txt"), "a").unwrap();
    fs::write(photos.join("b.txt"), "b").unwrap();
    sync(&photos, &old, ssd.path());
    fs::remove_file(ssd.path().join("a.txt")).unwrap();
    sync(&photos, &old, ssd.path());
    assert_eq!(device.names(), [".syncflow", "b.txt"]);
    let drive = LocalFolder::drive(ssd.path()).unwrap();
    let drive_id = sync_engine::Folder::id(&drive).to_string();

    device.prepare();
    // Starting again changes nothing.
    device.prepare();
    assert_eq!(device.names(), ["b.txt"]);
    assert!(!old.exists());
    // Still known to the drive, and deleted files can still be restored.
    let base = load_base(&device.state(), &drive_id, &photos).unwrap();
    assert!(matches!(base, StoredBase::Current(_)));
    let trash = list_trash(&photos, &device.state()).unwrap();
    assert_eq!(trash.len(), 1);
    restore_trashed(&photos, &device.state(), &trash[0].id).unwrap();
    assert_eq!(fs::read_to_string(photos.join("a.txt")).unwrap(), "a");
}

#[test]
fn a_move_that_was_cut_short_is_finished() {
    let device = Device::new();
    device.prepare();
    let id = "20261230T100000Z-abc";
    for (place, text) in [("trash", "old"), ("versions", "older")] {
        let old = device.photos().join(".syncflow").join(place).join(id);
        fs::create_dir_all(&old).unwrap();
        fs::write(old.join("a.txt"), text).unwrap();
    }
    // One of the same name is already there.
    let folder = fs::read_dir(device.data().join("folders")).unwrap().next();
    let there = folder.unwrap().unwrap().path().join("trash").join(id);
    fs::create_dir_all(&there).unwrap();
    fs::write(there.join("a.txt"), "new").unwrap();
    device.prepare();
    assert!(device.names().is_empty());
    assert_eq!(fs::read_dir(&there).unwrap().count(), 2);
    assert_eq!(fs::read_to_string(there.join("a.txt")).unwrap(), "new");
}

#[test]
fn what_is_not_ours_stays() {
    let device = Device::new();
    let old = device.photos().join(".syncflow");
    fs::create_dir_all(old.join("trash")).unwrap();
    fs::write(old.join("mine.txt"), "mine").unwrap();
    device.prepare();
    assert_eq!(fs::read_to_string(old.join("mine.txt")).unwrap(), "mine");
    assert!(!old.join("trash").exists());
}

#[test]
fn two_folders_with_one_name_keep_their_own_data() {
    let device = Device::new();
    let other = device.home.join("Work/Photos");
    fs::create_dir_all(&other).unwrap();
    device.prepare();
    LocalFolder::device(&other, &device.state()).unwrap();
    let folders = fs::read_dir(device.data().join("folders")).unwrap();
    assert_eq!(folders.count(), 2);
}

#[test]
fn our_own_folder_cannot_be_synced() {
    let device = Device::new();
    device.prepare();
    let data = device.data();
    assert!(prepare_storage(&data, &device.state(), &data, None).is_err());
    assert!(LocalFolder::device(&device.state(), &device.state()).is_err());
}
