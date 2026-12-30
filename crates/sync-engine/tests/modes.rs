//! Mirror and backup: files go from one side only.

mod common;

use std::fs;

use common::{Device, Ssd};
use sync_engine::{
    add_rule, sync_folders, Decision, FolderSyncOptions, FolderSyncReport, Link, RuleChoices, Side,
    SyncMode, Way,
};

/// Files go from `a` to `b`.
struct Pair {
    a: Device,
    b: Device,
    link: Link,
}

impl Pair {
    fn new(mode: SyncMode) -> Self {
        let (a, b) = (Device::new(), Device::new());
        let link = Link {
            id: "rule".to_string(),
            way: Way::new(mode, Side::ThisDevice, &a.id(), &b.id()),
        };
        Pair { a, b, link }
    }

    /// A mirror, both holding `one` and `two`.
    fn mirrored() -> Self {
        let pair = Pair::new(SyncMode::Mirror);
        pair.a.write("one", "1");
        pair.a.write("two", "2");
        assert!(pair.sync().complete());
        assert_eq!(pair.a.files(), pair.b.files());
        pair
    }

    fn sync(&self) -> FolderSyncReport {
        self.sync_with(&FolderSyncOptions::default())
    }

    fn sync_with(&self, options: &FolderSyncOptions<'_>) -> FolderSyncReport {
        let (mut a, mut b) = (self.a.folder(), self.b.folder());
        sync_folders(&mut a, &mut b, &self.link, options).unwrap()
    }

    fn sync_from_target(&self, options: &FolderSyncOptions<'_>) -> FolderSyncReport {
        let (mut a, mut b) = (self.a.folder(), self.b.folder());
        sync_folders(&mut b, &mut a, &self.link, options).unwrap()
    }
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

#[test]
fn a_mirror_becomes_the_same_as_its_source() {
    let pair = Pair::mirrored();
    let (a, b) = (&pair.a, &pair.b);
    a.write("new", "n");
    b.write("one", "changed on the target");
    b.write("extra", "e");
    b.delete("two");

    let report = pair.sync();

    assert_eq!(
        (report.mode, report.source),
        (SyncMode::Mirror, Side::ThisDevice)
    );
    assert_eq!(report.sent, ["new", "one", "two"]);
    assert_eq!(report.received, [""; 0]);
    let pending = &report.pending_deletions;
    assert_eq!((pending.len(), pending[0].path.as_str()), (1, "extra"));
    assert!(b.files().contains(&"extra=e".to_string()), "asked first");

    pair.sync_with(&answer(&report, Decision::Delete));
    assert_eq!(b.files(), ["new=n", "one=1", "two=2"]);
    assert_eq!(a.files(), b.files());
}

#[test]
fn the_target_can_start_a_mirror_sync_too() {
    let pair = Pair::mirrored();
    let (a, b) = (&pair.a, &pair.b);
    b.write("one", "changed on the target");
    b.write("extra", "e");
    a.write("two", "newer");

    let report = pair.sync_from_target(&FolderSyncOptions::default());

    assert_eq!(
        (report.mode, report.source),
        (SyncMode::Mirror, Side::OtherDevice)
    );
    assert_eq!(report.received, ["one", "two"]);
    assert_eq!(report.pending_deletions[0].deleted_on, Side::OtherDevice);
    let report = pair.sync_from_target(&answer(&report, Decision::Delete));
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
    let pair = Pair::mirrored();
    pair.a.delete("one");
    let report = pair.sync();

    let report = pair.sync_with(&answer(&report, Decision::Keep));

    assert!(report.received.is_empty() && report.deleted_there.is_empty());
    assert_eq!(pair.a.files(), ["two=2"]);
    assert_eq!(pair.b.files(), ["one=1", "two=2"]);
    assert_eq!(pair.sync().pending_deletions.len(), 1, "asked again");
}

#[test]
fn a_mirror_follows_renames_without_asking() {
    let pair = Pair::mirrored();
    fs::rename(pair.a.root.join("one"), pair.a.root.join("uno")).unwrap();
    assert!(pair.sync().complete());
    assert_eq!(pair.b.files(), ["two=2", "uno=1"]);
}

#[test]
fn a_mirror_may_delete_without_asking_but_not_the_first_time() {
    let pair = Pair::new(SyncMode::Mirror);
    pair.a.write("one", "1");
    pair.b.write("mine", "m");

    let report = pair.sync_with(&unasked());
    assert_eq!(report.pending_deletions.len(), 1, "the first time asks");
    // Keeping it leaves the first time unsettled.
    pair.sync_with(&answer(&report, Decision::Keep));
    assert_eq!(pair.sync_with(&unasked()).pending_deletions.len(), 1);

    pair.sync_with(&answer(&report, Decision::Delete));
    pair.b.write("extra", "e");
    let report = pair.sync_with(&unasked());
    assert_eq!(report.deleted_there, ["extra"]);
    assert!(report.complete());
}

#[test]
fn a_mirror_that_was_both_ways_asks_the_first_time_too() {
    let mut pair = Pair::new(SyncMode::TwoWay);
    pair.a.write("one", "1");
    pair.sync();
    pair.link.way = Way::new(
        SyncMode::Mirror,
        Side::ThisDevice,
        &pair.a.id(),
        &pair.b.id(),
    );
    pair.b.write("extra", "e");
    assert_eq!(pair.sync_with(&unasked()).pending_deletions.len(), 1);
}

#[test]
fn a_mirror_asks_when_much_of_the_source_is_gone() {
    let pair = Pair::new(SyncMode::Mirror);
    for n in 0..20 {
        pair.a.write(&format!("{n}"), &format!("text {n}"));
    }
    pair.sync();
    for n in 0..20 {
        pair.a.delete(&format!("{n}"));
    }

    let report = pair.sync_with(&unasked());

    assert_eq!(report.pending_deletions.len(), 20);
    assert_eq!(pair.b.files().len(), 20);
}

#[test]
fn a_backup_keeps_what_the_source_deletes() {
    let pair = Pair::new(SyncMode::Backup);
    let (a, b) = (&pair.a, &pair.b);
    a.write("photo", "p");
    a.write("note", "1");
    b.write("own", "o");
    pair.sync();
    a.delete("photo");
    a.write("note", "2");
    b.write("later", "l");

    let report = pair.sync();

    assert!(report.complete(), "nothing to ask");
    assert_eq!(report.sent, ["note"]);
    assert_eq!(b.files(), ["later=l", "note=2", "own=o", "photo=p"]);
    assert_eq!(a.files(), ["note=2"]);
    // The same from the other side, and nothing is left to do.
    let report = pair.sync_from_target(&FolderSyncOptions::default());
    assert!(report.complete() && report.sent.is_empty() && report.received.is_empty());
    assert_eq!(a.files(), ["note=2"]);
}

#[test]
fn a_backup_follows_a_rename_instead_of_keeping_two() {
    let pair = Pair::new(SyncMode::Backup);
    pair.a.write("old", "text");
    pair.sync();
    fs::rename(pair.a.root.join("old"), pair.a.root.join("new")).unwrap();
    pair.sync();
    assert_eq!(pair.b.files(), ["new=text"]);
}

#[test]
fn files_only_in_a_backup_come_back_when_syncing_both_ways_again() {
    let mut pair = Pair::new(SyncMode::Backup);
    pair.a.write("photo", "p");
    pair.sync();
    pair.a.delete("photo");
    pair.sync();

    pair.link.way = Way::default();
    let report = pair.sync();

    assert!(report.pending_deletions.is_empty());
    assert_eq!(pair.a.files(), ["photo=p"]);
}

#[test]
fn a_deletion_is_nothing_to_back_up() {
    let (a, ssd) = (Device::new(), Ssd::new());
    a.write("photo", "p");
    let id = add_rule(
        &a.state,
        &RuleChoices {
            mode: SyncMode::Backup,
            ..ssd.choices(&a)
        },
    )
    .unwrap();
    a.sync(&id).unwrap();
    a.delete("photo");
    let card = a.card(&id);
    assert_eq!(
        (card.mode, card.source),
        (SyncMode::Backup, Side::ThisDevice)
    );
    assert_eq!(card.waiting, 0);
}
