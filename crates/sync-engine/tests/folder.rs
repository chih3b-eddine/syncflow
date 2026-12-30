//! One-folder sync between a device, a drive and a networked peer.

use std::fs;
use std::path::{Path, PathBuf};

use sync_engine::{
    add_drive, delete_old_copies, delete_old_copy, device_identity, limit_old_copies,
    limit_would_free, link_status, list_partners, list_replaced, list_trash, load_base,
    note_auto_sync, old_copies, overview, pair_partner, remove_drive, remove_duplicates,
    resolve_two_versions, restore_replaced, restore_trashed, sync_folders, unpair,
    CancellationToken, Decision, Folder, FolderSyncOptions, FolderSyncReport, Identity,
    KeepVersion, LocalFolder, PeerClientConfig, PeerServer, PeerServerConfig, RemoteFolder, Rule,
    ServerCheck, Side, Transfer,
};

struct Device {
    _temp: tempfile::TempDir,
    root: PathBuf,
    state: PathBuf,
}

impl Device {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("folder");
        let state = temp.path().join("state");
        fs::create_dir_all(&root).unwrap();
        Device {
            _temp: temp,
            root,
            state,
        }
    }

    fn folder(&self) -> LocalFolder {
        LocalFolder::device(&self.root, &self.state).unwrap()
    }

    fn write(&self, path: &str, text: &str) {
        let target = self.root.join(path);
        fs::create_dir_all(target.parent().unwrap()).unwrap();
        fs::write(target, text).unwrap();
    }

    fn read(&self, path: &str) -> String {
        fs::read_to_string(self.root.join(path)).unwrap()
    }

    fn exists(&self, path: &str) -> bool {
        self.root.join(path).exists()
    }
}

fn sync(a: &Device, b: &Device) -> FolderSyncReport {
    sync_with(a, b, &FolderSyncOptions::default())
}

fn sync_with(a: &Device, b: &Device, options: &FolderSyncOptions<'_>) -> FolderSyncReport {
    sync_folders(&mut a.folder(), &mut b.folder(), options).unwrap()
}

fn decide(path: &str, decision: Decision) -> FolderSyncOptions<'static> {
    FolderSyncOptions {
        decisions: [(path.to_string(), decision)].into(),
        ..Default::default()
    }
}

/// Every non-metadata file below `root`, as `(path, contents)`.
fn contents(root: &Path) -> Vec<(String, String)> {
    fn walk(directory: &Path, prefix: &str, found: &mut Vec<(String, String)>) {
        for child in fs::read_dir(directory).unwrap() {
            let child = child.unwrap().path();
            let name = child.file_name().unwrap().to_str().unwrap();
            if child.is_file() {
                let text = fs::read_to_string(&child).unwrap();
                found.push((format!("{prefix}{name}"), text));
            } else if name != ".syncflow" {
                walk(&child, &format!("{prefix}{name}/"), found);
            }
        }
    }
    let mut found = Vec::new();
    walk(root, "", &mut found);
    found.sort();
    found
}

#[test]
fn folders_converge_in_both_directions() {
    let (a, b) = (Device::new(), Device::new());
    a.write("photos/2026/one.jpg", "one");
    b.write("notes.txt", "two");

    let report = sync(&a, &b);

    assert_eq!(report.sent, ["photos/2026/one.jpg"]);
    assert_eq!(report.received, ["notes.txt"]);
    assert!(report.complete());
    assert_eq!(contents(&a.root), contents(&b.root));
    assert_eq!(sync(&a, &b), FolderSyncReport::default());
}

#[test]
fn deletions_wait_for_an_answer() {
    let (a, b) = (Device::new(), Device::new());
    a.write("dir/file.txt", "keep me");
    sync(&a, &b);
    fs::remove_file(a.root.join("dir/file.txt")).unwrap();

    let report = sync(&a, &b);
    assert_eq!(report.pending_deletions.len(), 1);
    assert_eq!(report.pending_deletions[0].deleted_on, Side::ThisDevice);
    assert!(b.exists("dir/file.txt"), "nothing happens without approval");

    // Asked again until answered, from either side.
    let report = sync(&b, &a);
    assert_eq!(report.pending_deletions[0].deleted_on, Side::OtherDevice);

    let report = sync_with(&a, &b, &decide("dir/file.txt", Decision::Delete));
    assert_eq!(report.deleted_there, ["dir/file.txt"]);
    assert!(!b.exists("dir"), "emptied folders are removed");
    assert_eq!(sync(&a, &b), FolderSyncReport::default());
}

#[test]
fn keeping_a_deleted_file_brings_it_back() {
    let (a, b) = (Device::new(), Device::new());
    a.write("file.txt", "text");
    sync(&a, &b);
    fs::remove_file(b.root.join("file.txt")).unwrap();

    let report = sync_with(&a, &b, &decide("file.txt", Decision::Keep));

    assert_eq!(report.sent, ["file.txt"]);
    assert_eq!(b.read("file.txt"), "text");
}

#[test]
fn a_file_changed_on_both_sides_is_kept_twice() {
    let (a, b) = (Device::new(), Device::new());
    a.write("plan.txt", "start");
    sync(&a, &b);
    a.write("plan.txt", "from a");
    b.write("plan.txt", "from b, longer");

    let report = sync(&a, &b);

    assert_eq!(report.conflicts, ["plan.txt"]);
    assert_eq!(contents(&a.root), contents(&b.root));
    let mut texts: Vec<String> = contents(&a.root).into_iter().map(|(_, t)| t).collect();
    texts.sort();
    assert_eq!(texts, ["from a", "from b, longer"]);
    assert_eq!(sync(&a, &b), FolderSyncReport::default());
}

#[test]
fn an_edit_beats_a_deletion() {
    let (a, b) = (Device::new(), Device::new());
    a.write("file.txt", "v1");
    sync(&a, &b);
    fs::remove_file(a.root.join("file.txt")).unwrap();
    b.write("file.txt", "v2");

    sync(&a, &b);

    assert_eq!(a.read("file.txt"), "v2");
}

#[test]
fn renames_move_without_asking() {
    let (a, b) = (Device::new(), Device::new());
    a.write("old/file.txt", "same content");
    sync(&a, &b);
    fs::create_dir_all(a.root.join("new")).unwrap();
    fs::rename(a.root.join("old/file.txt"), a.root.join("new/file.txt")).unwrap();

    let report = sync(&a, &b);

    assert!(report.pending_deletions.is_empty());
    assert_eq!(contents(&a.root), contents(&b.root));
}

#[test]
fn changing_the_sync_folder_deletes_nothing() {
    let (mut a, b) = (Device::new(), Device::new());
    a.write("file.txt", "text");
    sync(&a, &b);
    a.root = a.root.with_file_name("another");
    fs::create_dir_all(&a.root).unwrap();

    let report = sync(&a, &b);

    assert!(report.pending_deletions.is_empty());
    assert_eq!(report.received, ["file.txt"]);
}

#[test]
fn a_missing_folder_is_an_error_not_an_empty_one() {
    let a = Device::new();
    fs::remove_dir(&a.root).unwrap();
    assert!(LocalFolder::device(&a.root, &a.state).is_err());
}

#[test]
fn ignored_files_are_left_alone() {
    let (a, b) = (Device::new(), Device::new());
    a.write("keep.txt", "x");
    a.write("skip.tmp", "y");
    let options = FolderSyncOptions {
        exclusions: vec!["*.tmp".to_string()],
        ..Default::default()
    };

    assert_eq!(sync_with(&a, &b, &options).sent, ["keep.txt"]);
    assert!(!b.exists("skip.tmp"));
}

#[test]
fn a_dry_run_changes_nothing_and_status_tracks_the_last_sync() {
    let (a, b) = (Device::new(), Device::new());
    a.write("one.txt", "1");
    let options = FolderSyncOptions {
        dry_run: true,
        ..Default::default()
    };
    assert_eq!(sync_with(&a, &b, &options).sent, ["one.txt"]);
    assert!(!b.exists("one.txt"));

    sync(&a, &b);
    a.write("two.txt", "2");
    let other = b.folder().id().to_string();
    let base = load_base(&a.state, &other, a.folder().root()).unwrap();
    let status = link_status(&a.folder().scan().unwrap(), &base);
    assert_eq!(status.waiting, ["two.txt"]);
    assert!(!status.synced_at.is_empty());
}

#[test]
fn a_drive_carries_changes_between_two_computers() {
    let (phone, mac) = (Device::new(), Device::new());
    let drive_dir = tempfile::tempdir().unwrap();
    let through_drive = |device: &Device, options: &FolderSyncOptions<'_>| {
        let mut drive = LocalFolder::drive(drive_dir.path()).unwrap();
        sync_folders(&mut device.folder(), &mut drive, options).unwrap()
    };
    let nothing = FolderSyncOptions::default();

    phone.write("song.mp3", "music");
    through_drive(&phone, &nothing);
    through_drive(&mac, &nothing);
    assert_eq!(mac.read("song.mp3"), "music");

    fs::remove_file(phone.root.join("song.mp3")).unwrap();
    through_drive(&phone, &decide("song.mp3", Decision::Delete));
    let report = through_drive(&mac, &nothing);
    assert_eq!(report.pending_deletions[0].deleted_on, Side::OtherDevice);
    assert!(mac.exists("song.mp3"));
}

fn serve(device: &Device) -> PeerServer {
    PeerServer::start(PeerServerConfig {
        host: "127.0.0.1".to_string(),
        port: 0,
        name: "Test Mac".to_string(),
        pairing_code: Some("123456".to_string()),
        ..PeerServerConfig::new(&device.root, &device.state)
    })
    .unwrap()
}

fn client_config(port: u16) -> PeerClientConfig {
    PeerClientConfig::new("127.0.0.1", port, "Test Phone")
}

#[test]
fn either_paired_device_can_start_a_sync() {
    let (phone, mac) = (Device::new(), Device::new());
    let mac_server = serve(&mac);
    let phone_server = serve(&phone);
    let identity = Identity {
        name: "Test Phone".to_string(),
        platform: "android".to_string(),
        port: phone_server.port(),
    };
    let partner = pair_partner(
        client_config(mac_server.port()),
        "123456",
        &identity,
        &phone.state,
    )
    .unwrap();
    assert_eq!(partner.name, "Test Mac");
    let back = list_partners(&mac.state).unwrap().remove(0);
    assert_eq!(
        (back.name.as_str(), back.port),
        ("Test Phone", phone_server.port())
    );

    let large = "0123456789".repeat(100_000);
    phone.write("big.bin", &large);
    mac.write("sub/from-mac.txt", "hello");

    let run = |from: &Device, to: &str, options: &FolderSyncOptions<'_>| {
        let mut remote = RemoteFolder::connect(&from.state, to, &client_config(0)).unwrap();
        sync_folders(&mut from.folder(), &mut remote, options).unwrap()
    };
    let report = run(&phone, &partner.id, &FolderSyncOptions::default());
    assert!(report.complete(), "{report:?}");
    assert_eq!(mac.read("big.bin"), large);
    assert_eq!(phone.read("sub/from-mac.txt"), "hello");

    // Now the other way round, with a deletion, an edit and a conflict.
    mac.write("big.bin", "short now");
    fs::remove_file(mac.root.join("sub/from-mac.txt")).unwrap();
    let report = run(&mac, &back.id, &FolderSyncOptions::default());
    assert_eq!(report.sent, ["big.bin"]);
    assert_eq!(report.pending_deletions.len(), 1);
    assert_eq!(phone.read("big.bin"), "short now");

    let report = run(
        &mac,
        &back.id,
        &decide("sub/from-mac.txt", Decision::Delete),
    );
    assert!(report.complete(), "{report:?}");
    assert!(!phone.exists("sub/from-mac.txt"));

    mac.write("big.bin", "mac edit");
    phone.write("big.bin", "phone edit!");
    let report = run(&mac, &back.id, &FolderSyncOptions::default());
    assert_eq!(report.conflicts, ["big.bin"]);
    assert!(report.complete(), "{report:?}");
    assert_eq!(contents(&mac.root), contents(&phone.root));

    unpair(&mac.state, &back.id).unwrap();
    assert!(RemoteFolder::connect(&phone.state, &partner.id, &client_config(0)).is_err());
    assert!(list_partners(&mac.state).unwrap().is_empty());
}

#[test]
fn overview_duplicates_and_trash() {
    let (a, b) = (Device::new(), Device::new());
    let drive = tempfile::tempdir().unwrap();
    a.write("docs/report.pdf", "same bytes");
    a.write("copies/report.pdf", "same bytes");
    let added = add_drive(&a.state, "SSD", drive.path()).unwrap();
    let mut ssd = LocalFolder::drive(drive.path()).unwrap();
    sync_folders(&mut a.folder(), &mut ssd, &FolderSyncOptions::default()).unwrap();
    drop(ssd);
    sync(&a, &b);

    let seen = overview(&a.root, &a.state, &[]).unwrap();
    assert_eq!((seen.usage.files, seen.usage.folders), (2, 2));
    assert_eq!(seen.devices.len(), 1);
    assert_eq!(
        seen.files.files[0].synced_to,
        std::slice::from_ref(&added.id)
    );
    // What the drive held, for its dashboard card.
    let held = &seen.devices[0].usage;
    assert_eq!((held.files, held.folders, held.bytes), (2, 2, 20));

    let both = ["docs/report.pdf", "copies/report.pdf"].map(String::from);
    assert!(remove_duplicates(&a.root, &a.state, &both, &[]).is_err());
    let removed = remove_duplicates(
        &a.root,
        &a.state,
        &both[1..],
        std::slice::from_ref(&added.id),
    )
    .unwrap();
    assert_eq!(removed, 1);

    // The drive follows without asking again; an unapproved device asks.
    let mut ssd = LocalFolder::drive(drive.path()).unwrap();
    let report = sync_folders(&mut a.folder(), &mut ssd, &FolderSyncOptions::default()).unwrap();
    assert_eq!(report.deleted_there, ["copies/report.pdf"]);
    assert_eq!(sync(&a, &b).pending_deletions.len(), 1);

    let trash = list_trash(&a.root, &a.state).unwrap();
    assert_eq!(trash[0].path, "copies/report.pdf");
    // The apps preview the deleted copy from where it sits.
    assert_eq!(
        std::fs::read_to_string(&trash[0].location).unwrap(),
        "same bytes"
    );
    restore_trashed(&a.root, &a.state, &trash[0].id).unwrap();
    assert_eq!(a.read("copies/report.pdf"), "same bytes");

    remove_drive(&a.state, &added.id).unwrap();
    assert!(overview(&a.root, &a.state, &[]).unwrap().devices.is_empty());
}

#[cfg(unix)]
#[test]
fn a_failed_file_names_the_side_that_refused_it() {
    use std::os::unix::fs::PermissionsExt;
    let a = Device::new();
    let drive = tempfile::tempdir().unwrap();
    let locked = drive.path().join("docs");
    std::fs::create_dir(&locked).unwrap();
    a.write("docs/a.txt", "text");
    a.write("b.txt", "text too");
    let allow = |mode| {
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(mode)).unwrap();
    };

    allow(0o555);
    let report = sync_drive(&a, drive.path());
    allow(0o755);
    assert_eq!(report.sent, ["b.txt"]);
    assert_eq!(report.failed.len(), 1);
    assert_eq!(report.failed[0].path, "docs/a.txt");
    assert_eq!(report.failed[0].side, Some(Side::OtherDevice));
}

#[test]
fn restoring_a_file_that_is_already_back_adds_no_copy() {
    let a = Device::new();
    let trash = |stamp: &str, content: &str| {
        let folder = a.root.join(".syncflow/trash").join(stamp);
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("song.mp3"), content).unwrap();
        format!("{stamp}/song.mp3")
    };
    let stamps = ["20991229T190020.000Z-a", "20991229T190021.000Z-b"];
    let [first, second] = stamps.map(|stamp| trash(stamp, "same"));
    let other = trash("20991229T190022.000Z-c", "another");

    for id in [&first, &second] {
        assert_eq!(restore_trashed(&a.root, &a.state, id).unwrap(), "song.mp3");
    }
    let seen = overview(&a.root, &a.state, &[]).unwrap();
    assert_eq!(seen.usage.files, 1);
    assert_eq!(list_trash(&a.root, &a.state).unwrap().len(), 1);

    // Other content is still restored beside it.
    let beside = restore_trashed(&a.root, &a.state, &other).unwrap();
    assert_ne!(beside, "song.mp3");
    assert_eq!(a.read(&beside), "another");
    assert_eq!(a.read("song.mp3"), "same");
}

#[test]
fn paired_apps_talk_encrypted_and_pin_each_other() {
    let (phone, mac) = (Device::new(), Device::new());
    let serve_tls = |device: &Device| {
        PeerServer::start(PeerServerConfig {
            host: "127.0.0.1".to_string(),
            port: 0,
            pairing_code: Some("123456".to_string()),
            tls: Some(device_identity(&device.state).unwrap()),
            ..PeerServerConfig::new(&device.root, &device.state)
        })
        .unwrap()
    };
    let mac_server = serve_tls(&mac);
    let phone_server = serve_tls(&phone);
    let identity = Identity {
        name: "Phone".to_string(),
        platform: "android".to_string(),
        port: phone_server.port(),
    };
    let pinned = |fingerprint: String| {
        let mut config = client_config(mac_server.port());
        config.tls = Some(ServerCheck::Fingerprint(fingerprint));
        config
    };
    // Neither without encryption nor with another certificate.
    let plain = client_config(mac_server.port());
    assert!(pair_partner(plain, "123456", &identity, &phone.state).is_err());
    let wrong = pinned(
        device_identity(&phone.state)
            .unwrap()
            .fingerprint()
            .unwrap(),
    );
    assert!(pair_partner(wrong, "123456", &identity, &phone.state).is_err());

    let right = pinned(device_identity(&mac.state).unwrap().fingerprint().unwrap());
    let partner = pair_partner(right, "123456", &identity, &phone.state).unwrap();
    let back = list_partners(&mac.state).unwrap().remove(0);
    assert_eq!(
        back.fingerprint,
        Some(
            device_identity(&phone.state)
                .unwrap()
                .fingerprint()
                .unwrap()
        )
    );

    mac.write("a.txt", "secret");
    for (from, to) in [(&phone, &partner.id), (&mac, &back.id)] {
        let mut remote = RemoteFolder::connect(&from.state, to, &client_config(0)).unwrap();
        sync_folders(
            &mut from.folder(),
            &mut remote,
            &FolderSyncOptions::default(),
        )
        .unwrap();
    }
    assert_eq!(phone.read("a.txt"), "secret");
}

#[test]
fn a_folder_takes_one_sync_at_a_time() {
    let (a, b, c) = (Device::new(), Device::new(), Device::new());
    let mut busy = a.folder();
    busy.open(b.folder().id(), &Rule::default()).unwrap();

    let second = sync_folders(
        &mut c.folder(),
        &mut a.folder(),
        &FolderSyncOptions::default(),
    );

    assert!(second.is_err());
    drop(busy);
    sync(&c, &a);
}

#[test]
fn a_sync_stops_changing_a_folder_that_another_one_took_over() {
    let (a, b) = (Device::new(), Device::new());
    a.write("notes.txt", "one");
    sync(&a, &b);
    let mut slept = b.folder();
    let files = slept.open(a.folder().id(), &Rule::default()).unwrap().files;
    // As after a long sleep: the lock ran out and someone else holds it now.
    let lock = b.root.join(".syncflow/lease.json");
    let text = fs::read_to_string(&lock).unwrap();
    let mut other: serde_json::Value = serde_json::from_str(&text).unwrap();
    other["owner_id"] = "someone-else".into();
    fs::write(&lock, other.to_string()).unwrap();

    let entry = &files.entries["notes.txt"];
    assert!(slept.remove(entry).is_err());
    assert!(slept.rename("notes.txt", "b.txt", &entry.hash).is_err());
    assert!(slept.save(a.folder().id(), &Default::default()).is_err());
    assert_eq!(b.read("notes.txt"), "one");
}

#[test]
fn a_sync_can_be_stopped_inside_a_file_and_continues_later() {
    let (a, b) = (Device::new(), Device::new());
    // Larger than one chunk, so there is a "middle" to stop in.
    let big = "x".repeat(3 * 1024 * 1024);
    a.write("big.bin", &big);
    let cancel = CancellationToken::new();
    let seen = std::cell::RefCell::new(Vec::new());
    let progress = |progress: &sync_engine::SyncProgress| {
        seen.borrow_mut().push(progress.bytes_done);
        if progress.bytes_done > 0 {
            cancel.cancel();
        }
    };
    let options = FolderSyncOptions {
        cancel: cancel.clone(),
        progress: Some(&progress),
        ..Default::default()
    };
    let report = sync_folders(&mut a.folder(), &mut SlowFolder(b.folder()), &options).unwrap();

    assert!(report.cancelled);
    assert!(
        report.sent.is_empty() && report.failed.is_empty(),
        "{report:?}"
    );
    assert!(!b.exists("big.bin"));
    let done = *seen.borrow().last().unwrap();
    assert!(done > 0 && done < big.len() as u64, "{done}");

    let report = sync(&a, &b);
    assert_eq!(report.sent, ["big.bin"]);
    assert_eq!(b.read("big.bin"), big);
}

/// A folder whose copies take long enough for progress to be reported.
struct SlowFolder(LocalFolder);

impl Folder for SlowFolder {
    fn id(&self) -> &str {
        self.0.id()
    }
    fn open(
        &mut self,
        other_id: &str,
        rule: &Rule,
    ) -> sync_engine::PeerResult<sync_engine::Opened> {
        self.0.open(other_id, rule)
    }
    fn fetch(
        &mut self,
        entry: &sync_engine::FileEntry,
        destination: &Path,
        transfer: &mut Transfer<'_>,
    ) -> sync_engine::PeerResult<()> {
        self.0.fetch(entry, destination, transfer)
    }
    fn put(
        &mut self,
        entry: &sync_engine::FileEntry,
        source: &Path,
        transfer: &mut Transfer<'_>,
    ) -> sync_engine::PeerResult<()> {
        let mut moved = |bytes: u64| {
            std::thread::sleep(std::time::Duration::from_millis(120));
            (transfer.moved)(bytes);
        };
        let mut slow = Transfer {
            cancel: transfer.cancel,
            moved: &mut moved,
        };
        self.0.put(entry, source, &mut slow)
    }
    fn remove(&mut self, entry: &sync_engine::FileEntry) -> sync_engine::PeerResult<()> {
        self.0.remove(entry)
    }
    fn rename(&mut self, from: &str, to: &str, hash: &str) -> sync_engine::PeerResult<()> {
        self.0.rename(from, to, hash)
    }
    fn save(
        &mut self,
        other_id: &str,
        base: &sync_engine::LinkBase,
    ) -> sync_engine::PeerResult<()> {
        self.0.save(other_id, base)
    }
}

#[test]
fn a_rename_that_only_changes_case_is_followed() {
    let (a, b) = (Device::new(), Device::new());
    a.write("photo.jpg", "picture");
    sync(&a, &b);
    // Through another name, so it also works where the disk ignores case.
    fs::rename(a.root.join("photo.jpg"), a.root.join("tmp")).unwrap();
    fs::rename(a.root.join("tmp"), a.root.join("Photo.jpg")).unwrap();

    let report = sync(&a, &b);

    assert!(report.complete(), "{report:?}");
    let names: Vec<String> = fs::read_dir(&b.root)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|name| !name.starts_with('.'))
        .collect();
    assert_eq!(names, ["Photo.jpg"]);
    assert_eq!(sync(&a, &b), FolderSyncReport::default());
}

#[cfg(unix)]
#[test]
fn a_name_that_cannot_be_sent_is_skipped() {
    use std::os::unix::ffi::OsStrExt;
    let (a, b) = (Device::new(), Device::new());
    a.write("fine.txt", "ok");
    let odd = a.root.join(std::ffi::OsStr::from_bytes(b"bad-\xff.txt"));
    // Some disks refuse such a name; then there is nothing to test.
    if fs::write(&odd, "odd").is_err() {
        return;
    }
    let report = sync(&a, &b);
    assert_eq!(report.sent, ["fine.txt"]);
    assert!(report.complete());
}

#[test]
fn stopping_a_network_copy_leaves_both_devices_able_to_sync_again() {
    let (phone, mac) = (Device::new(), Device::new());
    let mac_server = serve(&mac);
    let phone_server = serve(&phone);
    let identity = Identity {
        name: "Test Phone".to_string(),
        platform: "android".to_string(),
        port: phone_server.port(),
    };
    let partner = pair_partner(
        client_config(mac_server.port()),
        "123456",
        &identity,
        &phone.state,
    )
    .unwrap();
    let big = "0123456789".repeat(200_000);
    let run = |stop_at: Option<&str>| {
        let cancel = CancellationToken::new();
        let progress = |progress: &sync_engine::SyncProgress| {
            if stop_at.is_some() && progress.current_path.as_deref() == stop_at {
                cancel.cancel();
            }
        };
        let options = FolderSyncOptions {
            cancel: cancel.clone(),
            progress: Some(&progress),
            ..Default::default()
        };
        let mut remote =
            RemoteFolder::connect(&phone.state, &partner.id, &client_config(0)).unwrap();
        sync_folders(&mut phone.folder(), &mut remote, &options).unwrap()
    };

    // Stopped while sending.
    phone.write("up.bin", &big);
    let report = run(Some("up.bin"));
    assert!(report.cancelled && report.failed.is_empty(), "{report:?}");
    assert!(!mac.exists("up.bin"));
    let report = run(None);
    assert_eq!(report.sent, ["up.bin"]);
    assert_eq!(mac.read("up.bin"), big);

    // Stopped while receiving.
    mac.write("down.bin", &big);
    let report = run(Some("down.bin"));
    assert!(report.cancelled && report.failed.is_empty(), "{report:?}");
    assert!(!phone.exists("down.bin"));
    let report = run(None);
    assert_eq!(report.received, ["down.bin"]);
    assert_eq!(phone.read("down.bin"), big);
}

#[test]
fn an_empty_file_can_change_case_too() {
    let (a, b) = (Device::new(), Device::new());
    a.write("Notes.txt", "");
    a.write("other.txt", "");
    sync(&a, &b);
    fs::rename(a.root.join("Notes.txt"), a.root.join("tmp")).unwrap();
    fs::rename(a.root.join("tmp"), a.root.join("notes.txt")).unwrap();

    let report = sync(&a, &b);
    assert!(report.complete(), "{report:?}");
    assert_eq!(contents(&a.root), contents(&b.root));
}

#[test]
fn a_conflict_says_where_each_version_went() {
    let (a, b) = (Device::new(), Device::new());
    a.write("notes.txt", "old");
    sync(&a, &b);
    a.write("notes.txt", "from a");
    std::thread::sleep(std::time::Duration::from_millis(50));
    b.write("notes.txt", "from b");

    let report = sync(&a, &b);
    let conflict = &report.conflict_copies[0];
    assert_eq!(conflict.path, "notes.txt");
    assert_eq!(conflict.kept_from, Side::OtherDevice);
    assert_eq!(a.read("notes.txt"), "from b");
    assert_eq!(a.read(&conflict.copy), "from a");
}

#[test]
fn a_sync_removes_copies_kept_for_over_a_month() {
    let (a, b) = (Device::new(), Device::new());
    for side in [&a, &b] {
        side.write(".syncflow/trash/20200101T000000.000Z/old.txt", "old");
        side.write(".syncflow/versions/20200101T000000.000Z/old.txt", "old");
    }
    a.write("notes.txt", "one");
    sync(&a, &b);
    // Replaced now, so kept, however old the file itself is.
    a.write("notes.txt", "two");
    sync(&a, &b);

    for side in [&a, &b] {
        assert!(!side.exists(".syncflow/trash/20200101T000000.000Z"));
        assert!(!side.exists(".syncflow/versions/20200101T000000.000Z"));
    }
    let versions: Vec<_> = fs::read_dir(b.root.join(".syncflow/versions"))
        .unwrap()
        .collect();
    assert_eq!(versions.len(), 1);
}

/// `a` with a drive it has synced once.
fn with_drive(a: &Device) -> (tempfile::TempDir, String) {
    let drive = tempfile::tempdir().unwrap();
    let id = add_drive(&a.state, "SSD", drive.path()).unwrap().id;
    sync_drive(a, drive.path());
    (drive, id)
}

fn sync_drive(a: &Device, drive: &Path) -> FolderSyncReport {
    let mut ssd = LocalFolder::drive(drive).unwrap();
    sync_folders(&mut a.folder(), &mut ssd, &FolderSyncOptions::default()).unwrap()
}

#[test]
fn a_sync_is_due_after_a_change_and_only_once() {
    let a = Device::new();
    a.write("notes.txt", "one");
    let unsynced = tempfile::tempdir().unwrap();
    add_drive(&a.state, "New", unsynced.path()).unwrap();
    let (drive, id) = with_drive(&a);
    let ignore = ["*.tmp".to_string()];
    let device = |which: &str| {
        let seen = overview(&a.root, &a.state, &ignore).unwrap();
        seen.devices.into_iter().find(|d| d.name == which).unwrap()
    };

    // The first sync is never automatic, and ignored files do not count.
    assert!(!device("New").sync_due);
    assert!(!device("SSD").sync_due);
    a.write("draft.tmp", "x");
    assert_eq!((device("SSD").waiting, device("SSD").sync_due), (0, false));

    a.write("notes.txt", "two");
    let changed = device("SSD");
    assert_eq!((changed.waiting, changed.sync_due), (1, true));
    // Tried and failed: not again at once.
    note_auto_sync(&a.state, &id, &changed.change_id, false).unwrap();
    assert!(!device("SSD").sync_due);
    // Finished, but this file could not be copied: not again until it changes.
    note_auto_sync(&a.state, &id, &changed.change_id, true).unwrap();
    assert!(!device("SSD").sync_due);
    a.write("notes.txt", "three");
    assert!(device("SSD").sync_due);

    sync_drive(&a, drive.path());
    assert!(!device("SSD").sync_due);
    // A deletion is worth one sync, which asks about it.
    fs::remove_file(a.root.join("notes.txt")).unwrap();
    let deleted = device("SSD");
    assert!(deleted.sync_due);
    note_auto_sync(&a.state, &id, &deleted.change_id, true).unwrap();
    assert!(!device("SSD").sync_due);
}

#[test]
fn a_replaced_version_comes_back_and_spreads() {
    let (a, b) = (Device::new(), Device::new());
    a.write("docs/notes.txt", "one");
    sync(&a, &b);
    a.write("docs/notes.txt", "two!");
    sync(&a, &b);

    let kept = list_replaced(&b.root, &b.state).unwrap();
    assert_eq!(kept.len(), 1);
    assert_eq!((kept[0].path.as_str(), kept[0].size), ("docs/notes.txt", 3));
    assert!(kept[0].since > 1_700_000_000.0);
    // Not while a sync uses the folder.
    let mut busy = b.folder();
    busy.open("other", &Rule::default()).unwrap();
    assert!(restore_replaced(&b.root, &b.state, &kept[0].id).is_err());
    drop(busy);
    assert_eq!(
        restore_replaced(&b.root, &b.state, &kept[0].id).unwrap(),
        "docs/notes.txt"
    );
    assert_eq!(b.read("docs/notes.txt"), "one");
    // The version it replaced can be brought back too.
    let kept = list_replaced(&b.root, &b.state).unwrap();
    assert_eq!((kept.len(), kept[0].size), (1, 4));

    let report = sync(&b, &a);
    assert_eq!(report.sent, ["docs/notes.txt"]);
    assert!(report.conflicts.is_empty());
    assert_eq!(a.read("docs/notes.txt"), "one");
    assert!(restore_replaced(&b.root, &b.state, "../x").is_err());
    assert!(restore_replaced(&b.root, &b.state, "20200101T000000.000Z/no.txt").is_err());
}

/// A drive and a device that both changed `notes.txt`; returns the copy's path.
fn in_conflict(a: &Device) -> (tempfile::TempDir, String) {
    a.write("notes.txt", "one");
    let (drive, _) = with_drive(a);
    fs::write(drive.path().join("notes.txt"), "from the drive").unwrap();
    a.write("notes.txt", "from here");
    sync_drive(a, drive.path());
    let seen = overview(&a.root, &a.state, &[]).unwrap();
    assert_eq!(seen.conflicts.len(), 1);
    assert_eq!(seen.conflicts[0].file.path, "notes.txt");
    (drive, seen.conflicts[0].copy.path.clone())
}

#[test]
fn settling_two_versions_spreads_without_asking() {
    for keep in [KeepVersion::File, KeepVersion::Copy, KeepVersion::Both] {
        let a = Device::new();
        let (drive, copy) = in_conflict(&a);
        let (file, other) = (a.read("notes.txt"), a.read(&copy));
        let kept = resolve_two_versions(&a.root, &a.state, &copy, keep).unwrap();

        let report = sync_drive(&a, drive.path());
        assert!(report.complete(), "{keep:?}: {report:?}");
        assert_eq!(contents(&a.root), contents(drive.path()));
        assert!(!a.exists(&copy));
        let seen = overview(&a.root, &a.state, &[]).unwrap();
        assert!(seen.conflicts.is_empty());
        match keep {
            KeepVersion::File => assert_eq!(a.read("notes.txt"), file),
            KeepVersion::Copy => assert_eq!(a.read("notes.txt"), other),
            KeepVersion::Both => {
                assert_eq!(kept, "notes 2.txt");
                assert_eq!(a.read("notes.txt"), file);
                assert_eq!(a.read("notes 2.txt"), other);
            }
        }
        // Whatever was dropped can still be found.
        let dropped = list_trash(&a.root, &a.state).unwrap().len()
            + list_replaced(&a.root, &a.state).unwrap().len();
        assert!(keep == KeepVersion::Both || dropped > 0);
        assert!(resolve_two_versions(&a.root, &a.state, &copy, keep).is_err());
    }
}

#[test]
fn old_copies_stay_within_each_devices_limit() {
    let (a, b) = (Device::new(), Device::new());
    let edit = |text: &str| {
        a.write("notes.txt", text);
        sync(&a, &b);
    };
    let replaced = |side: &Device| -> Vec<String> {
        let copies = list_replaced(&side.root, &side.state).unwrap();
        let texts = copies
            .iter()
            .map(|copy| std::fs::read_to_string(&copy.location).unwrap());
        texts.collect()
    };
    for text in ["one..", "two..", "three", "four."] {
        edit(text);
    }
    assert_eq!(replaced(&b), ["three", "two..", "one.."]);
    let seen = old_copies(&b.root, &b.state).unwrap();
    assert_eq!((seen.deleted, seen.replaced, seen.limit), (0, 15, None));

    // Setting it says first how much goes, then removes the oldest.
    assert_eq!(limit_would_free(&b.root, &b.state, Some(10)).unwrap(), 5);
    assert_eq!(replaced(&b).len(), 3);
    limit_old_copies(&b.root, &b.state, Some(10)).unwrap();
    assert_eq!(replaced(&b), ["three", "two.."]);
    assert_eq!(old_copies(&b.root, &b.state).unwrap().limit, Some(10));

    // It holds after a sync, and does not change the files themselves.
    edit("five.");
    assert_eq!(replaced(&b), ["four.", "three"]);
    assert_eq!(b.read("notes.txt"), "five.");

    // During a sync the setting is kept, and applied when the sync ends.
    let mut busy = b.folder();
    busy.open(a.folder().id(), &Rule::default()).unwrap();
    limit_old_copies(&b.root, &b.state, Some(5)).unwrap();
    assert_eq!(replaced(&b).len(), 2);
    drop(busy);
    edit("six..");
    assert_eq!(replaced(&b), ["five."]);

    limit_old_copies(&b.root, &b.state, None).unwrap();
    edit("seven");
    assert_eq!(replaced(&b), ["six..", "five."]);
}

#[test]
fn old_copies_can_be_deleted_for_good() {
    let (a, b) = (Device::new(), Device::new());
    for text in ["one..", "two..", "three"] {
        a.write("notes.txt", text);
        sync(&a, &b);
    }
    for name in ["x.txt", "y.txt", "z.txt"] {
        b.write(name, "same.");
    }
    remove_duplicates(
        &b.root,
        &b.state,
        &["x.txt".to_string(), "y.txt".to_string()],
        &[],
    )
    .unwrap();
    let kept = || {
        (
            list_trash(&b.root, &b.state).unwrap(),
            list_replaced(&b.root, &b.state).unwrap(),
        )
    };

    // One at a time.
    let (trash, replaced) = kept();
    assert_eq!((trash.len(), replaced.len()), (2, 2));
    delete_old_copy(&b.root, &b.state, &trash[0].id, false).unwrap();
    delete_old_copy(&b.root, &b.state, &replaced[0].id, true).unwrap();
    let left = kept();
    assert_eq!(left, (trash[1..].to_vec(), replaced[1..].to_vec()));
    assert!(delete_old_copy(&b.root, &b.state, &trash[0].id, false).is_err());
    assert!(delete_old_copy(&b.root, &b.state, "../../notes.txt", false).is_err());

    // Not during a sync, which may be adding some.
    let mut busy = b.folder();
    busy.open(a.folder().id(), &Rule::default()).unwrap();
    assert!(delete_old_copies(&b.root, &b.state, true, true).is_err());
    drop(busy);
    assert_eq!(kept(), left);

    // All of one kind, then the other. The files themselves stay.
    assert_eq!(
        delete_old_copies(&b.root, &b.state, true, false).unwrap(),
        5
    );
    assert_eq!(kept(), (vec![], left.1));
    assert_eq!(delete_old_copies(&b.root, &b.state, true, true).unwrap(), 5);
    assert_eq!(kept(), (vec![], vec![]));
    assert_eq!(b.read("notes.txt"), "three");
}

#[test]
fn a_drive_follows_the_limit_of_the_device_syncing_it() {
    let a = Device::new();
    let drive = tempfile::tempdir().unwrap();
    limit_old_copies(&a.root, &a.state, Some(5)).unwrap();
    for text in ["one..", "two..", "three"] {
        a.write("notes.txt", text);
        let mut ssd = LocalFolder::drive(drive.path())
            .unwrap()
            .limit_copies_as(&a.state);
        sync_folders(&mut a.folder(), &mut ssd, &FolderSyncOptions::default()).unwrap();
    }
    let kept: Vec<String> = std::fs::read_dir(drive.path().join(".syncflow/versions"))
        .unwrap()
        .map(|stamp| stamp.unwrap().path().join("notes.txt"))
        .map(|copy| std::fs::read_to_string(copy).unwrap())
        .collect();
    assert_eq!(kept, ["two.."]);

    // Nothing is kept on the device itself; the question counts the drive too.
    add_drive(&a.state, "SSD", drive.path()).unwrap();
    assert_eq!(limit_would_free(&a.root, &a.state, Some(1)).unwrap(), 5);
}
