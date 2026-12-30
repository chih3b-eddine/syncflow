//! Sync folders hold only the user's files; SyncFlow's own are kept elsewhere. What a version
//! with one sync folder left becomes rules.

mod common;

use std::fs;
use std::path::{Path, PathBuf};

use sync_engine::{
    add_rule, list_rules, list_trash, old_copies, overview, prepare_storage, remove_rule,
    restore_trashed, retired_folders, sync_folders, sync_rule, Decision, Folder, FolderSyncOptions,
    Link, LocalFolder, OldSetup, RuleState, SyncMode,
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
        let old = OldSetup {
            state_dir: Some(self.old_state().to_str().unwrap().to_string()),
            folder: self.photos().to_str().unwrap().to_string(),
            automatic: true,
            automatic_drives: false,
        };
        prepare_storage(&self.state(), &self.data(), &old).unwrap();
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

/// Sync `root` with `other`, deleting what was deleted. As older versions did, the records go
/// by the other side's id.
fn sync(root: &Path, state: &Path, other: &Path) {
    let mut mine = LocalFolder::device(root, state).unwrap();
    let mut drive = LocalFolder::drive(other).unwrap();
    let link = Link {
        id: drive.id().to_string(),
        ..Default::default()
    };
    let mut options = FolderSyncOptions::default();
    let report = sync_folders(&mut mine, &mut drive, &link, &options).unwrap();
    if !report.pending_deletions.is_empty() {
        for pending in report.pending_deletions {
            options.decisions.insert(pending.path, Decision::Delete);
        }
        drop((mine, drive));
        let mut mine = LocalFolder::device(root, state).unwrap();
        let mut drive = LocalFolder::drive(other).unwrap();
        sync_folders(&mut mine, &mut drive, &link, &options).unwrap();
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
    let id = LocalFolder::drive(ssd.path()).unwrap().id().to_string();
    // Its list of drives held the sync folder of each.
    let drives = serde_json::json!([{"id": id, "name": "SSD", "path": ssd.path()}]);
    fs::write(old.join("drives.json"), drives.to_string()).unwrap();

    device.prepare();
    // Starting again changes nothing.
    device.prepare();
    assert_eq!(device.names(), ["b.txt"]);
    assert!(!old.exists());
    // One rule, already accepted, that still knows what both had.
    let seen = overview(&device.state(), &[]).unwrap();
    let rule = &seen.rules[0];
    assert_eq!(seen.rules.len(), 1);
    assert_eq!(
        (rule.name.as_str(), rule.state, rule.mode, rule.automatic),
        ("Photos", RuleState::Ready, SyncMode::TwoWay, true)
    );
    assert!(!rule.synced_at.is_empty() && rule.waiting == 0);
    fs::remove_file(photos.join("b.txt")).unwrap();
    let report = sync_rule(
        &device.state(),
        &rule.id,
        &common::client(0),
        &FolderSyncOptions::default(),
    )
    .unwrap();
    assert_eq!(report.pending_deletions.len(), 1, "not copied back");
    // Deleted files can still be restored.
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
    let ssd = common::Ssd::new();
    let mut choices = common::choices("x", &data);
    choices.other_folder = ssd.folder().to_str().unwrap().to_string();
    choices.device = sync_engine::add_drive(&device.state(), "SSD", ssd.top.path())
        .unwrap()
        .id;
    let refused = add_rule(&device.state(), &choices).unwrap_err();
    assert!(refused.to_string().contains("its own data"), "{refused}");
    choices.folder = device.home.to_str().unwrap().to_string();
    let refused = add_rule(&device.state(), &choices).unwrap_err();
    assert!(refused.to_string().contains("not all of it"), "{refused}");
    assert!(LocalFolder::device(&device.state(), &device.state()).is_err());
}

#[test]
fn two_updated_devices_go_on_where_they_were() {
    let pair = common::Paired::new();
    let (phone, mac) = (&pair.phone, &pair.mac);
    phone.write("photo", "p");
    // Synced by an older version, which kept the records by device.
    for (one, two, name) in [(phone, mac, &pair.mac_id), (mac, phone, &pair.phone_id)] {
        let link = Link {
            id: name.clone(),
            ..Default::default()
        };
        let options = FolderSyncOptions::default();
        sync_folders(&mut one.folder(), &mut two.folder(), &link, &options).unwrap();
    }
    // One of them had already chosen a mode.
    let modes = serde_json::json!([{"folder": "main", "device": pair.mac_id, "mode": "backup",
        "source": phone.id(), "chosen": 5}]);
    fs::write(phone.state.join("rules.json"), modes.to_string()).unwrap();
    for device in [phone, mac] {
        let old = OldSetup {
            folder: device.root.to_str().unwrap().to_string(),
            ..Default::default()
        };
        let data = device.make(".syncflow");
        prepare_storage(&device.state, &data, &old).unwrap();
    }
    let ids = [phone, mac].map(|device| list_rules(&device.state).unwrap().remove(0).id);
    assert_eq!(ids[0], ids[1]);
    phone.delete("photo");
    let report = phone.sync(&ids[0]).unwrap();
    assert_eq!(
        report.mode,
        SyncMode::TwoWay,
        "no answer for both means both ways"
    );
    assert_eq!(report.pending_deletions.len(), 1, "both know it was there");
}

#[test]
fn a_new_user_starts_without_rules() {
    let device = Device::new();
    prepare_storage(&device.state(), &device.data(), &OldSetup::default()).unwrap();
    let seen = overview(&device.state(), &[]).unwrap();
    assert!(seen.rules.is_empty() && seen.devices.is_empty());
    assert_eq!(device.names(), [""; 0]);
}

#[test]
fn old_copies_of_a_removed_rule_stay_until_they_expire() {
    let device = Device::new();
    prepare_storage(&device.state(), &device.data(), &OldSetup::default()).unwrap();
    let ssd = common::Ssd::new();
    let photos = device.photos();
    fs::write(photos.join("a.txt"), "text").unwrap();
    let drive = sync_engine::add_drive(&device.state(), "SSD", ssd.top.path()).unwrap();
    let mut choices = common::choices(&drive.id, &photos);
    choices.other_folder = ssd.folder().to_str().unwrap().to_string();
    let rule = add_rule(&device.state(), &choices).unwrap();
    let mut options = FolderSyncOptions::default();
    let run = |options: &FolderSyncOptions<'_>| {
        sync_rule(&device.state(), &rule, &common::client(0), options).unwrap()
    };
    run(&options);
    fs::remove_file(ssd.folder().join("a.txt")).unwrap();
    options.decisions.insert("a.txt".into(), Decision::Delete);
    run(&options);
    assert!(retired_folders(&device.state()).unwrap().is_empty());

    remove_rule(&device.state(), &rule).unwrap();
    let left = retired_folders(&device.state()).unwrap();
    assert_eq!((left.len(), left[0].deleted), (1, 4));
    assert_eq!(old_copies(&device.state()).unwrap().deleted, 4);
    let folder = PathBuf::from(&left[0].folder);
    let trash = list_trash(&folder, &device.state()).unwrap();
    restore_trashed(&folder, &device.state(), &trash[0].id).unwrap();
    assert_eq!(device.names(), ["a.txt"]);
    assert!(retired_folders(&device.state()).unwrap().is_empty());
}
