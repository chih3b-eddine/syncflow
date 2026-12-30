//! Mirror and backup: files go from one side only.

use std::fs;
use std::path::{Path, PathBuf};

use sync_engine::{
    add_drive, list_partners, overview, pair_partner, remove_drive, set_sync_mode, sync_folders,
    unpair, Decision, FolderSyncOptions, FolderSyncReport, Identity, LocalFolder, PeerClientConfig,
    PeerServer, PeerServerConfig, RemoteFolder, Side, SyncMode,
};

struct Device {
    _temp: tempfile::TempDir,
    root: PathBuf,
    state: PathBuf,
}

impl Device {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let (root, state) = (temp.path().join("folder"), temp.path().join("state"));
        fs::create_dir_all(&root).unwrap();
        Device {
            _temp: temp,
            root,
            state,
        }
    }

    fn id(&self) -> String {
        use sync_engine::Folder;
        self.folder().id().to_string()
    }

    fn folder(&self) -> LocalFolder {
        LocalFolder::device(&self.root, &self.state).unwrap()
    }

    fn write(&self, path: &str, text: &str) {
        fs::write(self.root.join(path), text).unwrap();
    }

    fn delete(&self, path: &str) {
        fs::remove_file(self.root.join(path)).unwrap();
    }

    /// `name=contents` of every file, sorted.
    fn files(&self) -> Vec<String> {
        files(&self.root)
    }

    fn choose(&self, other: &str, mode: SyncMode, source: Side) {
        set_sync_mode(&self.state, other, mode, source).unwrap();
    }

    fn device(&self, id: &str) -> sync_engine::DeviceSummary {
        let seen = overview(&self.root, &self.state, &[]).unwrap();
        seen.devices.into_iter().find(|d| d.id == id).unwrap()
    }
}

fn files(root: &Path) -> Vec<String> {
    let mut found: Vec<String> = fs::read_dir(root)
        .unwrap()
        .map(|child| child.unwrap().path())
        .filter(|path| path.is_file())
        .map(|path| {
            let name = path.file_name().unwrap().to_str().unwrap();
            format!("{name}={}", fs::read_to_string(&path).unwrap())
        })
        .collect();
    found.sort();
    found
}

fn sync(a: &Device, b: &Device) -> FolderSyncReport {
    sync_with(a, b, &FolderSyncOptions::default())
}

fn sync_with(a: &Device, b: &Device, options: &FolderSyncOptions<'_>) -> FolderSyncReport {
    sync_folders(&mut a.folder(), &mut b.folder(), options).unwrap()
}

fn answer(report: &FolderSyncReport, decision: Decision) -> FolderSyncOptions<'static> {
    FolderSyncOptions {
        decisions: report
            .pending_deletions
            .iter()
            .map(|file| (file.path.clone(), decision))
            .collect(),
        ..Default::default()
    }
}

fn unasked() -> FolderSyncOptions<'static> {
    FolderSyncOptions {
        mirror_deletes: true,
        ..Default::default()
    }
}

/// `a` mirrored to `b`, both holding `one` and `two`.
fn mirrored() -> (Device, Device) {
    let (a, b) = (Device::new(), Device::new());
    a.write("one", "1");
    a.write("two", "2");
    a.choose(&b.id(), SyncMode::Mirror, Side::ThisDevice);
    assert!(sync(&a, &b).complete());
    assert_eq!(a.files(), b.files());
    (a, b)
}

#[test]
fn a_mirror_becomes_the_same_as_its_source() {
    let (a, b) = mirrored();
    a.write("new", "n");
    b.write("one", "changed on the target");
    b.write("extra", "e");
    b.delete("two");

    let report = sync(&a, &b);

    assert_eq!(
        (report.mode, report.source),
        (SyncMode::Mirror, Side::ThisDevice)
    );
    assert_eq!(report.sent, ["new", "one", "two"]);
    assert_eq!(report.received, [""; 0]);
    let pending = &report.pending_deletions;
    assert_eq!((pending.len(), pending[0].path.as_str()), (1, "extra"));
    assert!(b.files().contains(&"extra=e".to_string()), "asked first");

    sync_with(&a, &b, &answer(&report, Decision::Delete));
    assert_eq!(b.files(), ["new=n", "one=1", "two=2"]);
    assert_eq!(a.files(), b.files());
}

#[test]
fn the_target_can_start_a_mirror_sync_too() {
    let (a, b) = mirrored();
    b.write("one", "changed on the target");
    b.write("extra", "e");
    a.write("two", "newer");

    let report = sync(&b, &a);

    assert_eq!(
        (report.mode, report.source),
        (SyncMode::Mirror, Side::OtherDevice)
    );
    assert_eq!(report.received, ["one", "two"]);
    assert_eq!(report.pending_deletions[0].deleted_on, Side::OtherDevice);
    let report = sync_with(&b, &a, &answer(&report, Decision::Delete));
    assert_eq!(report.deleted_here, ["extra"]);
    assert_eq!(
        a.files(),
        ["one=1", "two=newer"],
        "the source is never changed"
    );
    assert_eq!(a.files(), b.files());
}

#[test]
fn a_file_kept_in_a_mirror_is_not_copied_back() {
    let (a, b) = mirrored();
    a.delete("one");
    let report = sync(&a, &b);

    let report = sync_with(&a, &b, &answer(&report, Decision::Keep));

    assert!(report.received.is_empty() && report.deleted_there.is_empty());
    assert_eq!(a.files(), ["two=2"]);
    assert_eq!(b.files(), ["one=1", "two=2"]);
    assert_eq!(sync(&a, &b).pending_deletions.len(), 1, "asked again");
}

#[test]
fn a_mirror_follows_renames_without_asking() {
    let (a, b) = mirrored();
    fs::rename(a.root.join("one"), a.root.join("uno")).unwrap();
    assert!(sync(&a, &b).complete());
    assert_eq!(b.files(), ["two=2", "uno=1"]);
}

#[test]
fn a_mirror_may_delete_without_asking_but_not_the_first_time() {
    let (a, b) = (Device::new(), Device::new());
    a.write("one", "1");
    b.write("mine", "m");
    a.choose(&b.id(), SyncMode::Mirror, Side::ThisDevice);

    let report = sync_with(&a, &b, &unasked());
    assert_eq!(report.pending_deletions.len(), 1, "the first time asks");
    // Keeping it leaves the first time unsettled.
    sync_with(&a, &b, &answer(&report, Decision::Keep));
    assert_eq!(sync_with(&a, &b, &unasked()).pending_deletions.len(), 1);

    sync_with(&a, &b, &answer(&report, Decision::Delete));
    b.write("extra", "e");
    let report = sync_with(&a, &b, &unasked());
    assert_eq!(report.deleted_there, ["extra"]);
    assert!(report.complete());
}

#[test]
fn a_mirror_asks_when_much_of_the_source_is_gone() {
    let (a, b) = (Device::new(), Device::new());
    for n in 0..20 {
        a.write(&format!("{n}"), &format!("text {n}"));
    }
    a.choose(&b.id(), SyncMode::Mirror, Side::ThisDevice);
    sync(&a, &b);
    for n in 0..20 {
        a.delete(&format!("{n}"));
    }

    let report = sync_with(&a, &b, &unasked());

    assert_eq!(report.pending_deletions.len(), 20);
    assert_eq!(b.files().len(), 20);
}

#[test]
fn a_backup_keeps_what_the_source_deletes() {
    let (a, b) = (Device::new(), Device::new());
    a.write("photo", "p");
    a.write("note", "1");
    b.write("own", "o");
    a.choose(&b.id(), SyncMode::Backup, Side::ThisDevice);
    sync(&a, &b);
    a.delete("photo");
    a.write("note", "2");
    b.write("later", "l");

    let report = sync(&a, &b);

    assert!(report.complete(), "nothing to ask");
    assert_eq!(report.sent, ["note"]);
    assert_eq!(b.files(), ["later=l", "note=2", "own=o", "photo=p"]);
    assert_eq!(a.files(), ["note=2"]);
    // The same from the other side, and nothing is left to do.
    let report = sync(&b, &a);
    assert!(report.complete() && report.sent.is_empty() && report.received.is_empty());
    assert_eq!(a.files(), ["note=2"]);
}

#[test]
fn a_backup_follows_a_rename_instead_of_keeping_two() {
    let (a, b) = (Device::new(), Device::new());
    a.write("old", "text");
    a.choose(&b.id(), SyncMode::Backup, Side::ThisDevice);
    sync(&a, &b);
    fs::rename(a.root.join("old"), a.root.join("new")).unwrap();
    sync(&a, &b);
    assert_eq!(b.files(), ["new=text"]);
}

#[test]
fn files_only_in_a_backup_come_back_when_syncing_both_ways_again() {
    let (a, b) = (Device::new(), Device::new());
    a.write("photo", "p");
    a.choose(&b.id(), SyncMode::Backup, Side::ThisDevice);
    sync(&a, &b);
    a.delete("photo");
    sync(&a, &b);

    a.choose(&b.id(), SyncMode::TwoWay, Side::ThisDevice);
    let report = sync(&a, &b);

    assert!(report.pending_deletions.is_empty());
    assert_eq!(a.files(), ["photo=p"]);
}

#[test]
fn the_latest_choice_reaches_the_other_side() {
    let (a, b) = mirrored();
    std::thread::sleep(std::time::Duration::from_millis(5));
    b.choose(&a.id(), SyncMode::Backup, Side::ThisDevice);
    // Started by the one that does not know yet.
    let report = sync(&a, &b);
    assert_eq!(
        (report.mode, report.source),
        (SyncMode::Backup, Side::OtherDevice)
    );
    let report = sync(&a, &b);
    assert_eq!(report.mode, SyncMode::Backup, "and it is remembered");
}

#[test]
fn a_mirror_chosen_elsewhere_is_shown_before_it_deletes() {
    let (a, b) = mirrored();
    // `b` settled as a mirror, then `a` forgets how, as after reinstalling.
    fs::remove_file(a.state.join("rules.json")).unwrap();
    b.write("extra", "e");
    let report = sync_with(&a, &b, &unasked());
    assert_eq!(report.pending_deletions.len(), 1);
}

#[test]
fn a_drive_remembers_its_mode_and_the_card_shows_it() {
    let a = Device::new();
    a.write("photo", "p");
    let disk = tempfile::tempdir().unwrap();
    let id = add_drive(&a.state, "SSD", disk.path()).unwrap().id;
    assert_eq!(a.device(&id).mode, SyncMode::TwoWay);
    a.choose(&id, SyncMode::Backup, Side::ThisDevice);
    let sync_drive = || {
        let mut drive = LocalFolder::drive(disk.path()).unwrap();
        sync_folders(&mut a.folder(), &mut drive, &FolderSyncOptions::default()).unwrap()
    };
    sync_drive();

    a.write("new", "n");
    assert!(a.device(&id).sync_due);
    sync_drive();
    a.delete("photo");
    let card = a.device(&id);
    assert_eq!(
        (card.mode, card.source),
        (SyncMode::Backup, Side::ThisDevice)
    );
    assert_eq!(card.waiting, 0, "a deletion is nothing to back up");
    assert!(!card.sync_due);

    remove_drive(&a.state, &id).unwrap();
    add_drive(&a.state, "SSD", disk.path()).unwrap();
    assert_eq!(a.device(&id).mode, SyncMode::Backup);
}

#[test]
fn a_mirror_takes_files_from_one_place_only() {
    let mac = Device::new();
    let (first, second) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let one = add_drive(&mac.state, "One", first.path()).unwrap().id;
    let two = add_drive(&mac.state, "Two", second.path()).unwrap().id;
    let sync_drive = |path: &Path| {
        let mut drive = LocalFolder::drive(path).unwrap();
        sync_folders(&mut mac.folder(), &mut drive, &FolderSyncOptions::default())
    };
    let mirror_of_one = || set_sync_mode(&mac.state, &one, SyncMode::Mirror, Side::OtherDevice);

    sync_drive(second.path()).unwrap();
    let refused = mirror_of_one().unwrap_err().to_string();
    assert!(
        refused.contains("One") && refused.contains("Two"),
        "{refused}"
    );

    // Passing the mirror on is fine.
    mac.choose(&two, SyncMode::Backup, Side::ThisDevice);
    mirror_of_one().unwrap();
    sync_drive(first.path()).unwrap();
    sync_drive(second.path()).unwrap();
    assert!(set_sync_mode(&mac.state, &two, SyncMode::TwoWay, Side::ThisDevice).is_err());
}

fn serve(device: &Device) -> PeerServer {
    PeerServer::start(PeerServerConfig {
        host: "127.0.0.1".to_string(),
        port: 0,
        name: "Mac".to_string(),
        pairing_code: Some("123456".to_string()),
        ..PeerServerConfig::new(&device.root, &device.state)
    })
    .unwrap()
}

#[test]
fn modes_work_over_the_network() {
    let (phone, mac) = (Device::new(), Device::new());
    let server = serve(&mac);
    let config = PeerClientConfig::new("127.0.0.1", server.port(), "Phone");
    let identity = Identity {
        name: "Phone".to_string(),
        platform: "android".to_string(),
        port: 1,
    };
    pair_partner(config.clone(), "123456", &identity, &phone.state).unwrap();
    let sync_mac = |options: &FolderSyncOptions<'_>| {
        let mut remote = RemoteFolder::connect(&phone.state, &mac.id(), &config).unwrap();
        sync_folders(&mut phone.folder(), &mut remote, options).unwrap()
    };
    phone.write("photo", "p");
    phone.choose(&mac.id(), SyncMode::Backup, Side::ThisDevice);
    sync_mac(&FolderSyncOptions::default());
    phone.delete("photo");
    assert!(sync_mac(&FolderSyncOptions::default()).complete());
    assert_eq!(mac.files(), ["photo=p"]);
    let card = mac.device(&phone.id());
    assert_eq!(
        (card.mode, card.source),
        (SyncMode::Backup, Side::OtherDevice)
    );

    std::thread::sleep(std::time::Duration::from_millis(5));
    mac.choose(&phone.id(), SyncMode::Mirror, Side::OtherDevice);
    let report = sync_mac(&FolderSyncOptions::default());
    assert_eq!(report.pending_deletions.len(), 1);
    sync_mac(&answer(&report, Decision::Delete));
    assert!(mac.files().is_empty());

    assert_eq!(list_partners(&phone.state).unwrap().len(), 1);
    unpair(&phone.state, &mac.id()).unwrap();
    let rules = fs::read_to_string(phone.state.join("rules.json")).unwrap();
    assert_eq!(rules.trim(), "[]");
}
