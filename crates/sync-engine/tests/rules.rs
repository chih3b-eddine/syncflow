//! Several rules at once: who accepts them, how changes travel, and which are refused.

mod common;

use std::fs;
use std::net::TcpListener;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use common::{choices, client, files, Device, Paired, Ssd};
use sync_engine::{
    accept_rule, add_rule, answer_change, contact, drive_rules, edit_rule, list_rules, meet,
    note_auto_sync, overview, overview_after, remove_drive, remove_duplicates, remove_rule,
    rule_places, rule_problem, unpair, Decision, FolderSyncOptions, PeerClientConfig, RemoteFolder,
    RuleChoices, RuleState, Side, SyncMode,
};

#[test]
fn nothing_is_copied_before_the_other_device_accepts() {
    let pair = Paired::new();
    pair.phone.write("photo", "p");
    let id = add_rule(
        &pair.phone.state,
        &RuleChoices {
            mode: SyncMode::Backup,
            automatic: true,
            ..choices(&pair.mac_id, &pair.phone.root)
        },
    )
    .unwrap();
    assert!(pair.phone.sync(&id).is_err());

    let asked = pair.mac.card(&id);
    assert_eq!(
        (asked.state, asked.mode, asked.source, asked.automatic),
        (RuleState::Asked, SyncMode::Backup, Side::OtherDevice, true)
    );
    assert_eq!(asked.other_folder, pair.phone.root.to_str().unwrap());
    assert_eq!(pair.phone.card(&id).state, RuleState::Waiting);
    assert!(!pair.phone.card(&id).sync_due);
    assert!(pair.mac.files().is_empty());

    accept_rule(&pair.mac.state, &id, pair.mac.root.to_str().unwrap()).unwrap();
    // The phone learns of the yes when it syncs.
    pair.phone.sync(&id).unwrap();
    assert_eq!(pair.mac.files(), ["photo=p"]);
    let card = pair.phone.card(&id);
    assert_eq!(card.state, RuleState::Ready);
    assert_eq!(card.other_folder, pair.mac.root.to_str().unwrap());
}

#[test]
fn each_rule_reaches_its_own_folder_only() {
    let pair = Paired::new();
    let first = pair.share(|_| {});
    let (here, there) = (pair.phone.make("notes"), pair.mac.make("texts"));
    let second = add_rule(&pair.phone.state, &choices(&pair.mac_id, &here)).unwrap();
    pair.meet();
    accept_rule(&pair.mac.state, &second, there.to_str().unwrap()).unwrap();
    pair.phone.write("photo", "p");
    fs::write(there.join("note"), "n").unwrap();

    // From either device.
    pair.phone.sync(&first).unwrap();
    pair.mac.sync(&second).unwrap();

    assert_eq!(pair.mac.files(), ["photo=p"]);
    assert_eq!(files(&here), ["note=n"]);
    assert_eq!(files(&there), ["note=n"]);
    assert_eq!(pair.phone.files(), ["photo=p"]);
    let seen = overview(&pair.phone.state, &[]).unwrap();
    assert_eq!((seen.rules.len(), seen.usage.files), (2, 2));
    assert_eq!(seen.devices[0].usage.files, 2);
}

#[test]
fn a_declined_rule_says_so_and_does_not_come_back() {
    let pair = Paired::new();
    let id = add_rule(&pair.phone.state, &choices(&pair.mac_id, &pair.phone.root)).unwrap();
    pair.meet();
    remove_rule(&pair.mac.state, &id).unwrap();
    assert!(pair.mac.rule(&id).is_none());
    pair.meet();
    pair.meet();
    pair.meet();
    assert_eq!(pair.phone.card(&id).state, RuleState::Declined);
    assert!(pair.mac.rule(&id).is_none());
    remove_rule(&pair.phone.state, &id).unwrap();
    pair.meet();
    assert!(pair.phone.rule(&id).is_none() && pair.mac.rule(&id).is_none());
}

#[test]
fn removing_a_rule_removes_it_on_both_devices_but_no_files() {
    let pair = Paired::new();
    let id = pair.share(|_| {});
    pair.phone.write("photo", "p");
    pair.phone.sync(&id).unwrap();
    remove_rule(&pair.mac.state, &id).unwrap();
    assert!(pair.phone.sync(&id).is_err());
    assert!(pair.phone.rule(&id).is_none());
    pair.meet();
    assert_eq!(pair.phone.files(), pair.mac.files());
    // Nothing is left of it anywhere.
    for side in [&pair.phone, &pair.mac] {
        let text = fs::read_to_string(side.state.join("rules.json")).unwrap();
        assert!(!text.contains(&id), "{text}");
        assert!(!side.state.join("links").join(format!("{id}.json")).exists());
    }
}

#[test]
fn a_new_mirror_waits_for_the_other_device() {
    let pair = Paired::new();
    let id = pair.share(|_| {});
    pair.mac.write("own", "o");
    pair.phone.sync(&id).unwrap();
    pair.phone.delete("own");
    let mirror = RuleChoices {
        mode: SyncMode::Mirror,
        automatic: true,
        ..choices(&pair.mac_id, &pair.phone.root)
    };

    edit_rule(&pair.phone.state, &id, &mirror).unwrap();
    pair.meet();
    let (there, here) = (pair.mac.card(&id), pair.phone.card(&id));
    assert!(there.automatic, "other changes need no yes");
    assert_eq!(
        (there.mode, here.mode),
        (SyncMode::TwoWay, SyncMode::TwoWay)
    );
    let change = there.change.unwrap();
    assert!(change.ask_here && !here.change.unwrap().ask_here);
    assert_eq!(
        (change.mode, change.source),
        (SyncMode::Mirror, Side::OtherDevice)
    );
    // It goes on as before meanwhile.
    assert_eq!(pair.phone.sync(&id).unwrap().mode, SyncMode::TwoWay);

    answer_change(&pair.mac.state, &id, false).unwrap();
    pair.meet();
    assert_eq!(pair.phone.card(&id).change, None);
    assert_eq!(pair.phone.card(&id).mode, SyncMode::TwoWay);

    std::thread::sleep(std::time::Duration::from_millis(5));
    edit_rule(&pair.phone.state, &id, &mirror).unwrap();
    pair.meet();
    answer_change(&pair.mac.state, &id, true).unwrap();
    let report = pair.phone.sync(&id).unwrap();
    assert_eq!(
        (report.mode, report.source),
        (SyncMode::Mirror, Side::ThisDevice)
    );
    assert_eq!(report.pending_deletions.len(), 1);

    // Turning the direction asks too; going back to a backup does not.
    std::thread::sleep(std::time::Duration::from_millis(5));
    edit_rule(
        &pair.mac.state,
        &id,
        &RuleChoices {
            mode: SyncMode::Mirror,
            ..choices(&pair.phone_id, &pair.mac.root)
        },
    )
    .unwrap();
    pair.meet();
    assert!(pair.phone.card(&id).change.unwrap().ask_here);
    edit_rule(
        &pair.mac.state,
        &id,
        &RuleChoices {
            mode: SyncMode::Backup,
            ..choices(&pair.phone_id, &pair.mac.root)
        },
    )
    .unwrap();
    pair.meet();
    let card = pair.phone.card(&id);
    assert_eq!(
        (card.mode, card.source, card.change),
        (SyncMode::Backup, Side::OtherDevice, None)
    );
}

#[test]
fn a_device_without_a_rule_gets_no_folder() {
    let pair = Paired::new();
    pair.mac.write("private", "p");
    let mine = Ssd::new().share(&pair.mac);
    let mut remote = RemoteFolder::connect(&pair.phone.state, &pair.mac_id, &client(0)).unwrap();
    let link = |id: &str| sync_engine::Link {
        id: id.to_string(),
        ..Default::default()
    };
    // Neither one that does not exist, nor one with someone else.
    for id in ["unknown", &mine] {
        let refused = sync_engine::sync_folders(
            &mut pair.phone.folder(),
            &mut remote,
            &link(id),
            &FolderSyncOptions::default(),
        );
        assert!(refused.is_err());
        remote = RemoteFolder::connect(&pair.phone.state, &pair.mac_id, &client(0)).unwrap();
    }
    assert!(pair.phone.files().is_empty());
}

#[test]
fn folders_inside_each_other_are_refused() {
    let device = Device::new();
    let ssd = Ssd::new();
    let id = ssd.share(&device);
    let drive = device.rule(&id).unwrap().device;
    fs::create_dir_all(device.root.join("inside")).unwrap();
    let other = ssd.make("Other");
    let problem = |here: &std::path::Path, there: &std::path::Path, change: Option<&str>| {
        let chosen = RuleChoices {
            other_folder: there.to_str().unwrap().to_string(),
            ..choices(&drive, here)
        };
        rule_problem(&device.state, change, &chosen).unwrap()
    };
    let own = device.make("own");

    assert!(problem(&device.root.join("inside"), &other, None).contains("is inside"));
    assert!(problem(device.root.parent().unwrap(), &other, None).contains("contains"));
    assert!(problem(&own, &ssd.make("Copy/inside"), None).contains("is inside"));
    assert!(problem(&own, ssd.top.path(), None).contains("whole drive"));
    assert!(problem(&own, &device.make("elsewhere"), None).contains("choose a folder on"));
    assert!(problem(&device.root, &ssd.folder(), None).contains("already syncs"));
    assert_eq!(problem(&own, &other, None), "");
    assert_eq!(problem(&device.root, &other, None), "", "one to many");
    // A rule does not clash with itself.
    assert_eq!(problem(&device.root.join("inside"), &other, Some(&id)), "");
    // Names that only differ in case are the same folder on these disks.
    #[cfg(target_os = "macos")]
    {
        let shouted = device.root.with_file_name("FOLDER").join("inside");
        assert!(problem(&shouted, &other, None).contains("is inside"));
    }
}

#[test]
fn a_mirror_takes_files_from_one_rule_only() {
    let device = Device::new();
    let (one, two) = (Ssd::new(), Ssd::new());
    let first = one.share(&device);
    let from_drive = |ssd: &Ssd, mode| RuleChoices {
        mode,
        source: Side::OtherDevice,
        ..ssd.choices(&device)
    };
    let refused = add_rule(&device.state, &from_drive(&two, SyncMode::Mirror)).unwrap_err();
    assert!(refused.to_string().contains("undo the other"), "{refused}");
    add_rule(&device.state, &from_drive(&two, SyncMode::Backup)).unwrap();

    // Passing a mirror on is fine.
    let passing = RuleChoices {
        mode: SyncMode::Backup,
        ..two.choices(&device)
    };
    let second = list_rules(&device.state).unwrap()[1].id.clone();
    edit_rule(&device.state, &second, &passing).unwrap();
    edit_rule(&device.state, &first, &from_drive(&one, SyncMode::Mirror)).unwrap();
}

#[test]
fn a_clash_on_the_other_device_is_found_there() {
    let pair = Paired::new();
    let id = pair.share(|_| {});
    let more = pair.phone.make("more");
    let mirror = RuleChoices {
        mode: SyncMode::Mirror,
        ..choices(&pair.mac_id, &more)
    };
    let second = add_rule(&pair.phone.state, &mirror).unwrap();
    pair.meet();
    let refused = accept_rule(&pair.mac.state, &second, pair.mac.root.to_str().unwrap());
    assert!(refused.unwrap_err().to_string().contains("undo the other"));
    assert_eq!(pair.mac.card(&second).state, RuleState::Asked);
    assert_eq!(pair.mac.card(&id).state, RuleState::Ready);
}

#[test]
fn a_drive_remembers_rules_for_the_next_device() {
    let (mac, phone, ssd) = (Device::new(), Device::new(), Ssd::new());
    mac.write("photo", "p");
    let id = add_rule(
        &mac.state,
        &RuleChoices {
            mode: SyncMode::Mirror,
            ..ssd.choices(&mac)
        },
    )
    .unwrap();
    mac.sync(&id).unwrap();

    let drive = ssd.known_to(&phone);
    assert_eq!(drive, mac.rule(&id).unwrap().device, "the same drive");
    let known = drive_rules(&phone.state, &drive).unwrap();
    assert_eq!(known.len(), 1);
    assert_eq!(
        (known[0].folder.as_str(), known[0].source),
        ("Copy", Side::ThisDevice)
    );
    assert!(drive_rules(&mac.state, &drive).unwrap().is_empty());

    // The Mac's mirror would delete what the phone adds.
    let refused = add_rule(&phone.state, &ssd.choices(&phone)).unwrap_err();
    assert!(refused.to_string().contains("undo the other"), "{refused}");
    let reading = RuleChoices {
        mode: SyncMode::Backup,
        source: Side::OtherDevice,
        ..ssd.choices(&phone)
    };
    let second = add_rule(&phone.state, &reading).unwrap();
    phone.sync(&second).unwrap();
    assert_eq!(phone.files(), ["photo=p"]);

    remove_drive(&mac.state, &drive).unwrap();
    assert!(mac.rule(&id).is_none());
    assert_eq!(files(&ssd.folder()), ["photo=p"]);
    let left = fs::read_to_string(ssd.top.path().join(".syncflow/drive-rules.json")).unwrap();
    assert!(!left.contains(&id) && left.contains(&second));
}

#[test]
fn another_drive_in_the_same_place_is_not_touched() {
    let (device, ssd) = (Device::new(), Ssd::new());
    device.write("photo", "p");
    let id = ssd.share(&device);
    device.sync(&id).unwrap();
    // Unplugged, and another one mounted there, with a folder of the same name.
    fs::remove_dir_all(ssd.top.path().join(".syncflow")).unwrap();
    fs::remove_dir_all(ssd.folder()).unwrap();
    ssd.folder();
    let refused = device.sync(&id).unwrap_err().to_string();
    assert!(refused.contains("not plugged in"), "{refused}");
    assert!(files(&ssd.folder()).is_empty());
    assert_eq!(device.files(), ["photo=p"]);
}

#[test]
fn a_folder_that_is_gone_only_stops_its_own_rule() {
    let (device, ssd) = (Device::new(), Ssd::new());
    let id = ssd.share(&device);
    let other = device.make("other");
    let second = add_rule(
        &device.state,
        &RuleChoices {
            other_folder: ssd.make("Other").to_str().unwrap().to_string(),
            ..choices(&ssd.known_to(&device), &other)
        },
    )
    .unwrap();
    fs::remove_dir_all(&other).unwrap();
    assert!(!device.card(&second).problem.is_empty());
    assert!(device.card(&id).problem.is_empty());
    assert!(device.sync(&second).is_err());
    device.sync(&id).unwrap();
}

#[test]
fn a_moved_folder_starts_afresh_and_deletes_nothing() {
    let pair = Paired::new();
    let id = pair.share(|_| {});
    pair.phone.write("photo", "p");
    pair.phone.sync(&id).unwrap();
    let moved = pair.phone.make("moved");
    edit_rule(&pair.phone.state, &id, &choices(&pair.mac_id, &moved)).unwrap();
    let report = pair.phone.sync(&id).unwrap();
    assert_eq!(report.received, ["photo"]);
    assert_eq!(pair.mac.card(&id).other_folder, moved.to_str().unwrap());
}

#[test]
fn an_automatic_rule_is_due_after_a_change_and_only_once() {
    let pair = Paired::new();
    let id = pair.share(|chosen| chosen.automatic = true);
    let ignore = ["*.tmp".to_string()];
    let card = || {
        let seen = overview(&pair.phone.state, &ignore).unwrap();
        seen.rules.into_iter().next().unwrap()
    };
    assert!(!card().sync_due, "nothing to send");
    pair.phone.write("draft.tmp", "x");
    assert_eq!((card().waiting, card().sync_due), (0, false));

    pair.phone.write("notes", "one");
    let changed = card();
    assert_eq!((changed.waiting, changed.sync_due), (1, true));
    // Tried and failed: not again at once.
    note_auto_sync(&pair.phone.state, &id, &changed.change_id, false).unwrap();
    assert!(!card().sync_due);
    // Finished, but this file could not be copied: not again until it changes.
    note_auto_sync(&pair.phone.state, &id, &changed.change_id, true).unwrap();
    assert!(!card().sync_due);
    pair.phone.write("notes", "two");
    assert!(card().sync_due);

    pair.phone.sync(&id).unwrap();
    assert!(!card().sync_due);
    // A deletion is worth one sync, which asks about it.
    pair.phone.delete("notes");
    let deleted = card();
    assert!(deleted.sync_due);
    note_auto_sync(&pair.phone.state, &id, &deleted.change_id, true).unwrap();
    assert!(!card().sync_due);

    pair.phone.write("notes", "three");
    let manual = choices(&pair.mac_id, &pair.phone.root);
    edit_rule(&pair.phone.state, &id, &manual).unwrap();
    assert!(!card().sync_due);
}

#[test]
fn an_automatic_drive_is_due_once_a_day() {
    let (device, ssd) = (Device::new(), Ssd::new());
    let id = add_rule(
        &device.state,
        &RuleChoices {
            automatic: true,
            ..ssd.choices(&device)
        },
    )
    .unwrap();
    assert!(device.card(&id).sync_due);
    note_auto_sync(&device.state, &id, "", false).unwrap();
    assert!(!device.card(&id).sync_due);
    device.sync(&id).unwrap();
    fs::remove_file(device.state.join("auto-sync.json")).unwrap();
    device.write("new", "n");
    assert!(!device.card(&id).sync_due, "synced just now");

    let base = device.state.join("links").join(format!("{id}.json"));
    let mut old: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&base).unwrap()).unwrap();
    old["synced_at"] = "2026-01-01T10:00:00+00:00".into();
    fs::write(&base, old.to_string()).unwrap();
    assert!(device.card(&id).sync_due);
}

#[test]
fn removed_duplicates_leave_the_chosen_rules_without_asking() {
    let device = Device::new();
    let (one, two) = (Ssd::new(), Ssd::new());
    device.write("a", "same");
    device.write("b", "same");
    let rules = [one.share(&device), two.share(&device)];
    for id in &rules {
        device.sync(id).unwrap();
    }
    let gone = ["b".to_string()];
    remove_duplicates(&device.root, &device.state, &gone, &rules[..1]).unwrap();
    assert_eq!(device.sync(&rules[0]).unwrap().deleted_there, ["b"]);
    let report = device.sync(&rules[1]).unwrap();
    assert_eq!(report.pending_deletions.len(), 1);
    let yes = FolderSyncOptions {
        decisions: [("b".to_string(), Decision::Delete)].into(),
        ..Default::default()
    };
    device.sync_with(&rules[1], &yes).unwrap();
    assert_eq!(files(&two.folder()), ["a=same"]);
}

#[test]
fn unpairing_ends_every_rule_with_that_device() {
    let pair = Paired::new();
    let id = pair.share(|_| {});
    unpair(&pair.mac.state, &pair.phone_id).unwrap();
    assert!(list_rules(&pair.mac.state).unwrap().is_empty());
    let config = PeerClientConfig::new("127.0.0.1", 0, "Phone");
    assert!(contact(&pair.phone.state, &pair.mac_id, &config).is_err());
    assert!(pair.phone.sync(&id).is_err());
}

#[test]
fn a_device_is_heard_from_when_it_gets_in_touch() {
    let pair = Paired::new();
    let [phone, mac] = &pair.servers;
    mac.heard_from();
    pair.meet();
    assert_eq!(mac.heard_from(), std::slice::from_ref(&pair.phone_id));
    assert!(mac.heard_from().is_empty() && phone.heard_from().is_empty());
    // One that is no longer paired is not.
    unpair(&pair.mac.state, &pair.phone_id).unwrap();
    assert!(contact(&pair.phone.state, &pair.mac_id, &client(0)).is_err());
    assert!(mac.heard_from().is_empty());
}

#[test]
fn a_device_that_does_not_answer_is_given_up_on_soon() {
    let pair = Paired::new();
    // Picks up, but says nothing: like an app that Android has frozen.
    let silent = TcpListener::bind("127.0.0.1:0").unwrap();
    let file = pair.phone.state.join("partners.json");
    let port = pair.servers[1].port().to_string();
    let moved = silent.local_addr().unwrap().port().to_string();
    let partners = fs::read_to_string(&file).unwrap().replace(&port, &moved);
    fs::write(&file, partners).unwrap();
    let start = Instant::now();
    assert!(contact(&pair.phone.state, &pair.mac_id, &client(0)).is_err());
    assert!(start.elapsed() < Duration::from_secs(20));
}

#[test]
fn what_is_deleted_or_edited_in_a_copy_comes_back_by_itself() {
    for mode in [SyncMode::Mirror, SyncMode::Backup] {
        let pair = Paired::new();
        // The Mac's folder is the copy.
        let id = pair.share(|chosen| {
            chosen.mode = mode;
            chosen.automatic = true;
        });
        let ask = || {
            let met = meet(&pair.phone.state, &pair.mac_id, &client(0), &[]).unwrap();
            met.changes.into_iter().next().unwrap()
        };
        for name in ["a", "b", "c"] {
            pair.phone.write(name, name);
        }
        pair.phone.sync(&id).unwrap();
        assert_eq!((pair.mac.card(&id).waiting, ask().count), (0, 0));
        assert!(!ask().sync_due);

        pair.mac.delete("a");
        pair.mac.write("b", "edited");
        // Left for the next sync.
        pair.mac.write("own", "x");
        let card = pair.mac.card(&id);
        assert_eq!((card.waiting, card.sync_due), (2, true));
        let told = ask();
        assert_eq!((told.count, told.sync_due), (2, true));
        assert_eq!(pair.phone.card(&id).waiting, 0);

        // Remembered apart from the changes made here.
        note_auto_sync(&pair.phone.state, &id, &told.change_id, false).unwrap();
        assert!(!ask().sync_due);
        pair.phone.write("d", "d");
        assert!(pair.phone.card(&id).sync_due);

        pair.phone.sync(&id).unwrap();
        assert_eq!(pair.mac.files(), ["a=a", "b=b", "c=c", "d=d", "own=x"]);
        assert_eq!((pair.mac.card(&id).waiting, ask().count), (0, 0));
    }
}

#[test]
fn changes_on_the_other_device_are_known_when_it_cannot_start_a_sync() {
    let pair = Paired::new();
    let id = pair.share(|chosen| chosen.automatic = true);
    let ask = |ignored: &[String]| {
        let met = meet(&pair.phone.state, &pair.mac_id, &client(0), ignored).unwrap();
        met.changes.into_iter().next().unwrap()
    };
    pair.mac.write("a", "a");
    pair.mac.write("b.tmp", "b");
    assert_eq!(ask(&[]).count, 2);
    let told = ask(&["*.tmp".to_string()]);
    assert_eq!(
        (told.rule.as_str(), told.count, told.sync_due),
        (&*id, 1, true)
    );
    pair.phone.sync(&id).unwrap();
    assert_eq!(ask(&[]).count, 0);

    // A deletion is worth one sync, which asks about it.
    pair.mac.delete("a");
    let deleted = ask(&[]);
    assert!(deleted.sync_due);
    note_auto_sync(&pair.phone.state, &id, &deleted.change_id, true).unwrap();
    assert!(!ask(&[]).sync_due);

    let manual = choices(&pair.mac_id, &pair.phone.root);
    edit_rule(&pair.phone.state, &id, &manual).unwrap();
    pair.mac.write("c", "c");
    let told = ask(&[]);
    assert_eq!((told.count, told.sync_due), (2, false));
}

#[test]
fn a_device_tells_the_other_what_changed_when_they_meet() {
    let pair = Paired::new();
    let id = pair.share(|chosen| chosen.automatic = true);
    let [_, mac] = &pair.servers;
    let calls = Arc::new(AtomicUsize::new(0));
    let counted = Arc::clone(&calls);
    mac.set_listener(Some(Arc::new(move || {
        counted.fetch_add(1, Ordering::SeqCst);
    })));
    assert!(mac.told_changes().is_empty());

    pair.phone.write("a", "a");
    pair.phone.write("b", "b");
    pair.mac.write("c", "c");
    let met = meet(&pair.phone.state, &pair.mac_id, &client(0), &[]).unwrap();
    assert_eq!((met.rules_changed, met.changes[0].count), (false, 1));
    // The Mac's app was told at once, and of all of it.
    assert!(calls.load(Ordering::SeqCst) > 0);
    let told = mac.told_changes();
    assert_eq!(told.len(), 1);
    assert_eq!(told[0].device, pair.phone_id);
    let rule = &told[0].rules[0];
    assert_eq!(
        (rule.rule.as_str(), rule.count, rule.sync_due),
        (&*id, 2, true)
    );
    assert!(mac.told_changes().is_empty());

    // A device with nothing new still says that it is there.
    pair.phone.sync(&id).unwrap();
    meet(&pair.phone.state, &pair.mac_id, &client(0), &[]).unwrap();
    let told = mac.told_changes();
    assert_eq!((told.len(), told[0].rules[0].count), (1, 0));
}

#[test]
fn only_the_folders_that_changed_are_listed_again() {
    let pair = Paired::new();
    pair.share(|_| {});
    let folder = pair.phone.root.to_str().unwrap().to_string();
    let files = |changed: Option<&[String]>| {
        let seen = overview_after(&pair.phone.state, &[], changed).unwrap();
        seen.rules[0].usage.files
    };
    pair.phone.write("a", "a");
    assert_eq!(files(Some(&[])), 1);
    pair.phone.write("b", "b");
    assert_eq!(files(Some(&[])), 1, "not said to have changed");
    assert_eq!(files(Some(std::slice::from_ref(&folder))), 2);
    pair.phone.write("c", "c");
    assert_eq!(files(Some(&[])), 2);
    assert_eq!(files(None), 3, "all are listed again");
    pair.phone.write("d", "d");
    assert_eq!(files(Some(&[])), 3);
    // A look that is not told of changes forgets what was listed, and so does a sync.
    let plain = overview(&pair.phone.state, &[]).unwrap();
    assert_eq!(plain.rules[0].usage.files, 4);
    pair.phone.write("e", "e");
    assert_eq!(files(Some(&[])), 5);
    pair.phone.write("f", "f");
    pair.phone.sync(&plain.rules[0].id).unwrap();
    assert_eq!(files(Some(&[])), 6);
    assert_eq!(rule_places(&pair.phone.state).unwrap()[0].folder, folder);
}
