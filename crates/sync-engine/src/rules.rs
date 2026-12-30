//! Sync rules: which folder here is kept the same with which folder there, and how.
//! Both devices keep their own record of a rule and compare them whenever they are in touch.
//! A paired device reaches a folder only through a rule that was accepted here.

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::drives::{self, Drive};
use crate::folder::{self, validate_node_id, Side};
use crate::folder_net::list_partners;
use crate::network::{PeerError, PeerResult};
use crate::{place, util};

pub(crate) const RULES_FILE: &str = "rules.json";
const FORMAT: u32 = 2;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, uniffi::Enum)]
#[serde(rename_all = "snake_case")]
pub enum SyncMode {
    /// Every change goes to the other side.
    #[default]
    TwoWay,
    /// The target becomes an exact copy of the source.
    Mirror,
    /// The target gets what the source has, and keeps what the source deletes.
    Backup,
}

/// Which way files go.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Way {
    pub mode: SyncMode,
    /// The id of the side files come from; empty when both ways.
    #[serde(default)]
    pub source: String,
}

impl Way {
    pub fn new(mode: SyncMode, source: Side, me: &str, other: &str) -> Self {
        let source = match (mode, source) {
            (SyncMode::TwoWay, _) => "",
            (_, Side::ThisDevice) => me,
            (_, Side::OtherDevice) => other,
        };
        Way {
            mode,
            source: source.to_string(),
        }
    }

    pub(crate) fn is_mirror(&self) -> bool {
        self.mode == SyncMode::Mirror
    }

    /// The source, seen from the device `me`.
    pub fn source_side(&self, me: &str) -> Side {
        if self.mode != SyncMode::TwoWay && self.source != me {
            Side::OtherDevice
        } else {
            Side::ThisDevice
        }
    }

    /// Whether files can arrive at `side`.
    fn fills(&self, side: &str) -> bool {
        self.mode == SyncMode::TwoWay || self.source != side
    }

    fn mirrors_to(&self, side: &str) -> bool {
        self.is_mirror() && self.source != side
    }

    fn is_between(&self, one: &str, two: &str) -> bool {
        match self.mode {
            SyncMode::TwoWay => self.source.is_empty(),
            _ => self.source == one || self.source == two,
        }
    }
}

/// What both devices agree on. The latest change wins.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Terms {
    name: String,
    #[serde(flatten)]
    way: Way,
    automatic: bool,
    /// When it was changed, in milliseconds since 1970; 0 if never.
    changed: u64,
}

impl Terms {
    /// At the same moment, the one that can delete the least wins, on both devices.
    fn is_newer_than(&self, other: &Terms) -> bool {
        let rank = |terms: &Terms| {
            let caution = match terms.way.mode {
                SyncMode::TwoWay => 2,
                SyncMode::Backup => 1,
                SyncMode::Mirror => 0,
            };
            (
                terms.changed,
                caution,
                terms.way.source.clone(),
                terms.automatic,
                terms.name.clone(),
            )
        };
        rank(self) > rank(other)
    }
}

/// A new mirror, or one in the other direction. It can delete files, so the other device must
/// accept it; until then the rule goes on as before.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Proposal {
    #[serde(flatten)]
    way: Way,
    by: String,
    at: u64,
}

/// A rule, as this device knows it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Rule {
    /// The same on both devices.
    pub id: String,
    /// The id of the other device, or of the drive.
    pub device: String,
    #[serde(flatten)]
    terms: Terms,
    /// The folder here; empty until it is chosen.
    #[serde(default)]
    pub folder: String,
    /// The folder there. On a drive, counted from its top.
    #[serde(default)]
    pub other_folder: String,
    accepted: bool,
    other_accepted: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    proposed: Option<Proposal>,
    /// The time of the last proposal that was refused here.
    #[serde(default)]
    refused: u64,
    /// Removed here; kept until the other device knows.
    #[serde(default)]
    removed: bool,
    /// The other device said no.
    #[serde(default)]
    declined: bool,
}

/// What one device tells the other about a rule.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct Note {
    id: String,
    #[serde(flatten)]
    terms: Terms,
    folder: String,
    accepted: bool,
    #[serde(default)]
    proposed: Option<Proposal>,
    #[serde(default)]
    refused: u64,
    #[serde(default)]
    removed: bool,
}

/// What a rule is waiting for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum RuleState {
    Ready,
    /// The other device added it; choose a folder here, or decline.
    Asked,
    /// The other device has not accepted it yet.
    Waiting,
    /// The other device declined it.
    Declined,
}

/// A change that waits for a yes on one of the devices.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct RuleChange {
    pub mode: SyncMode,
    pub source: Side,
    /// Whether this device is the one to answer.
    pub ask_here: bool,
}

/// What the user chooses for a rule.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct RuleChoices {
    /// The paired device or drive.
    pub device: String,
    /// The folder here.
    pub folder: String,
    /// The folder on a drive, as it is mounted now. A paired device chooses its own.
    pub other_folder: String,
    pub mode: SyncMode,
    /// Where files come from, if one way.
    pub source: Side,
    pub automatic: bool,
}

impl Rule {
    pub fn name(&self) -> &str {
        &self.terms.name
    }

    pub fn way(&self) -> &Way {
        &self.terms.way
    }

    pub fn automatic(&self) -> bool {
        self.terms.automatic
    }

    pub fn state(&self) -> RuleState {
        if self.declined {
            RuleState::Declined
        } else if !self.accepted {
            RuleState::Asked
        } else if !self.other_accepted {
            RuleState::Waiting
        } else {
            RuleState::Ready
        }
    }

    pub fn change(&self, me: &str) -> Option<RuleChange> {
        let proposed = self.proposed.as_ref()?;
        Some(RuleChange {
            mode: proposed.way.mode,
            source: proposed.way.source_side(me),
            ask_here: proposed.by != me,
        })
    }

    fn note(&self) -> Note {
        Note {
            id: self.id.clone(),
            terms: self.terms.clone(),
            folder: self.folder.clone(),
            accepted: self.accepted,
            proposed: self.proposed.clone(),
            refused: self.refused,
            removed: self.removed,
        }
    }

    /// Fails with the reason, if this rule cannot be synced now.
    pub(crate) fn ensure_ready(&self) -> PeerResult<()> {
        let reason = match self.state() {
            RuleState::Ready => return Ok(()),
            RuleState::Asked => "accept this rule first, and choose its folder",
            RuleState::Waiting => "the other device has not accepted this rule yet",
            RuleState::Declined => "the other device declined this rule",
        };
        Err(PeerError::InvalidInput(reason.to_string()))
    }
}

#[derive(Serialize, Deserialize)]
struct Stored {
    version: u32,
    rules: Vec<Rule>,
}

/// The server, the screens and a sync all change the rules.
fn lock() -> MutexGuard<'static, ()> {
    static CHANGING: Mutex<()> = Mutex::new(());
    CHANGING.lock().unwrap_or_else(PoisonError::into_inner)
}

fn read(state_dir: &Path) -> PeerResult<Vec<Rule>> {
    let path = state_dir.join(RULES_FILE);
    if !path.is_file() {
        return Ok(Vec::new());
    }
    // An unreadable rule must stop the sync: guessing could delete files.
    let stored: Stored = serde_json::from_str(&fs::read_to_string(path)?)?;
    Ok(stored.rules)
}

fn write(state_dir: &Path, rules: &[Rule]) -> PeerResult<()> {
    fs::create_dir_all(state_dir)?;
    let stored = Stored {
        version: FORMAT,
        rules: rules.to_vec(),
    };
    util::write_json_atomic(&state_dir.join(RULES_FILE), &stored)?;
    Ok(())
}

/// Every rule of this device, in the order they were added.
pub fn list_rules(state_dir: &Path) -> PeerResult<Vec<Rule>> {
    let mut rules = read(state_dir)?;
    rules.retain(|rule| !rule.removed);
    Ok(rules)
}

fn gone() -> PeerError {
    PeerError::InvalidInput("that rule was removed".to_string())
}

pub(crate) fn find_rule(state_dir: &Path, id: &str) -> PeerResult<Rule> {
    let mut rules = list_rules(state_dir)?.into_iter();
    rules.find(|rule| rule.id == id).ok_or_else(gone)
}

/// The rules that keep `folder` in sync.
pub(crate) fn rules_at(state_dir: &Path, folder: &Path) -> PeerResult<Vec<Rule>> {
    let folder = comparable(folder);
    let mut rules = list_rules(state_dir)?;
    rules.retain(|rule| !rule.folder.is_empty() && comparable(Path::new(&rule.folder)) == folder);
    Ok(rules)
}

/// Change one rule, unless that would clash with another.
fn change_rule(
    state_dir: &Path,
    id: &str,
    change: impl FnOnce(&mut Rule, &str) -> PeerResult<()>,
) -> PeerResult<()> {
    let _changing = lock();
    let me = folder::node_id(state_dir)?;
    let mut rules = read(state_dir)?;
    let index = rules
        .iter()
        .position(|rule| rule.id == id && !rule.removed)
        .ok_or_else(gone)?;
    let mut rule = rules[index].clone();
    change(&mut rule, &me)?;
    ensure_no_clash(state_dir, &me, &rule, &rules)?;
    rules[index] = rule;
    write(state_dir, &rules)
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_millis() as u64)
}

fn name_of(folder: &str) -> String {
    Path::new(folder)
        .file_name()
        .map_or_else(|| folder.to_string(), |name| name.to_string_lossy().into())
}

fn ensure_folder(state_dir: &Path, folder: &str) -> PeerResult<()> {
    if !Path::new(folder).is_dir() {
        return Err(PeerError::InvalidInput(format!(
            "the folder {folder} is not there"
        )));
    }
    place::ensure_syncable(Path::new(folder), state_dir)
}

/// The path of a chosen folder on a drive, counted from the drive's top.
fn on_drive(drive: &Drive, folder: &str) -> PeerResult<String> {
    let outside = || {
        PeerError::InvalidInput(format!(
            "choose a folder on {}, not the whole drive",
            drive.name
        ))
    };
    let top = drives::find_mounted(drive).ok_or_else(|| {
        PeerError::InvalidInput(format!("plug in {} to choose its folder", drive.name))
    })?;
    let folder = place::resolved(Path::new(folder));
    let path = folder
        .strip_prefix(place::resolved(&top))
        .map_err(|_| outside())?;
    if path.as_os_str().is_empty() {
        return Err(outside());
    }
    Ok(util::path_string(path))
}

fn build(state_dir: &Path, me: &str, choices: &RuleChoices) -> PeerResult<Rule> {
    ensure_folder(state_dir, &choices.folder)?;
    let drive = drives::find_drive(state_dir, &choices.device)?;
    if drive.is_none() {
        let known = list_partners(state_dir)?;
        if !known.iter().any(|partner| partner.id == choices.device) {
            return Err(PeerError::InvalidInput(
                "that device is no longer paired".to_string(),
            ));
        }
    }
    let other_folder = match &drive {
        Some(drive) => on_drive(drive, &choices.other_folder)?,
        None => String::new(),
    };
    Ok(Rule {
        id: util::generate_uuid_v4(),
        device: choices.device.clone(),
        terms: Terms {
            name: name_of(&choices.folder),
            way: Way::new(choices.mode, choices.source, me, &choices.device),
            automatic: choices.automatic,
            changed: now(),
        },
        folder: choices.folder.clone(),
        other_folder,
        accepted: true,
        other_accepted: drive.is_some(),
        proposed: None,
        refused: 0,
        removed: false,
        declined: false,
    })
}

/// Add a rule and return its id. A paired device must accept it before anything is copied.
pub fn add_rule(state_dir: &Path, choices: &RuleChoices) -> PeerResult<String> {
    let _changing = lock();
    let me = folder::node_id(state_dir)?;
    let mut rules = read(state_dir)?;
    let rule = build(state_dir, &me, choices)?;
    ensure_no_clash(state_dir, &me, &rule, &rules)?;
    let id = rule.id.clone();
    rules.push(rule);
    write(state_dir, &rules)?;
    Ok(id)
}

fn edited(state_dir: &Path, rule: &mut Rule, me: &str, choices: &RuleChoices) -> PeerResult<()> {
    if choices.folder != rule.folder {
        ensure_folder(state_dir, &choices.folder)?;
        rule.folder = choices.folder.clone();
    }
    let drive = drives::find_drive(state_dir, &rule.device)?;
    if let Some(drive) = &drive {
        if !choices.other_folder.is_empty() {
            rule.other_folder = on_drive(drive, &choices.other_folder)?;
        }
    }
    let way = Way::new(choices.mode, choices.source, me, &rule.device);
    // A clock set back must not make this choice lose to an older one.
    let at = now().max(rule.terms.changed + 1);
    if way != rule.terms.way || choices.automatic != rule.terms.automatic {
        rule.terms.changed = at;
    }
    rule.terms.automatic = choices.automatic;
    rule.proposed = None;
    if way.is_mirror() && way != rule.terms.way && drive.is_none() && rule.other_accepted {
        rule.proposed = Some(Proposal {
            way,
            by: me.to_string(),
            at,
        });
    } else {
        rule.terms.way = way;
    }
    Ok(())
}

/// Change a rule. The other device learns it at the next contact; if it becomes a mirror, or
/// one in the other direction, it must accept that first.
/// An empty `other_folder` keeps the one on the drive.
pub fn edit_rule(state_dir: &Path, id: &str, choices: &RuleChoices) -> PeerResult<()> {
    change_rule(state_dir, id, |rule, me| {
        edited(state_dir, rule, me, choices)
    })
}

/// Why a rule cannot be added (without `id`) or changed like this; empty if it can.
pub fn rule_problem(
    state_dir: &Path,
    id: Option<&str>,
    choices: &RuleChoices,
) -> PeerResult<String> {
    let _changing = lock();
    let me = folder::node_id(state_dir)?;
    let rules = read(state_dir)?;
    let checked = match id {
        None => build(state_dir, &me, choices),
        Some(id) => {
            let mut rule = find_rule(state_dir, id)?;
            if rule.state() == RuleState::Asked {
                rule.folder = choices.folder.clone();
                ensure_folder(state_dir, &rule.folder).map(|()| rule)
            } else {
                edited(state_dir, &mut rule, &me, choices).map(|()| rule)
            }
        }
    };
    let outcome = checked.and_then(|mut rule| {
        // What waits for the other device's yes must be possible too.
        if let Some(proposed) = rule.proposed.take() {
            rule.terms.way = proposed.way;
        }
        ensure_no_clash(state_dir, &me, &rule, &rules)
    });
    match outcome {
        Ok(()) => Ok(String::new()),
        Err(PeerError::InvalidInput(reason)) => Ok(reason),
        Err(err) => Err(err),
    }
}

/// Accept a rule the other device added, with `folder` here.
pub fn accept_rule(state_dir: &Path, id: &str, folder: &str) -> PeerResult<()> {
    ensure_folder(state_dir, folder)?;
    change_rule(state_dir, id, |rule, _| {
        rule.folder = folder.to_string();
        rule.accepted = true;
        // Records of an earlier life of this rule must not count: a file missing from this
        // folder was never deleted from it.
        folder::save_base(state_dir, id, &folder::LinkBase::default())
    })
}

/// Say yes or no to a new mirror, or to one in the other direction.
pub fn answer_change(state_dir: &Path, id: &str, accept: bool) -> PeerResult<()> {
    change_rule(state_dir, id, |rule, me| {
        let Some(proposed) = rule.proposed.take_if(|proposed| proposed.by != me) else {
            return Err(PeerError::InvalidInput(
                "that change was withdrawn".to_string(),
            ));
        };
        if accept {
            rule.terms.way = proposed.way;
            rule.terms.changed = now().max(rule.terms.changed.max(proposed.at) + 1);
        } else {
            rule.refused = proposed.at;
        }
        Ok(())
    })
}

/// Remove or decline a rule, on both devices. No files are touched.
pub fn remove_rule(state_dir: &Path, id: &str) -> PeerResult<()> {
    let _changing = lock();
    let mut rules = read(state_dir)?;
    let Some(index) = rules.iter().position(|rule| rule.id == id) else {
        return Ok(());
    };
    let drive = drives::find_drive(state_dir, &rules[index].device)?;
    if let Some(drive) = &drive {
        drives::forget_on_drive(drive, id);
    }
    if drive.is_some() || rules[index].declined {
        rules.remove(index);
    } else {
        rules[index].removed = true;
    }
    write(state_dir, &rules)?;
    forget_history(state_dir, id)
}

fn forget_history(state_dir: &Path, id: &str) -> PeerResult<()> {
    folder::remove_approvals(state_dir, id)?;
    folder::remove_base(state_dir, id)
}

/// Remove every rule with a device that is no longer paired, or a drive.
pub(crate) fn remove_rules_with(state_dir: &Path, device: &str) -> PeerResult<()> {
    let _changing = lock();
    let (gone, left): (Vec<Rule>, Vec<Rule>) = read(state_dir)?
        .into_iter()
        .partition(|rule| rule.device == device);
    if gone.is_empty() {
        return Ok(());
    }
    write(state_dir, &left)?;
    for rule in gone {
        forget_history(state_dir, &rule.id)?;
    }
    Ok(())
}

// --- Comparing rules with the other device ---

/// What to tell `device`.
pub(crate) fn notes_for(state_dir: &Path, device: &str) -> PeerResult<Vec<Note>> {
    let _changing = lock();
    Ok(read(state_dir)?
        .iter()
        .filter(|rule| rule.device == device && !rule.declined)
        .map(Rule::note)
        .collect())
}

/// Take in what `device` told. Returns whether anything changed here.
pub(crate) fn merge_notes(state_dir: &Path, device: &str, notes: Vec<Note>) -> PeerResult<bool> {
    let _changing = lock();
    let me = folder::node_id(state_dir)?;
    let before = read(state_dir)?;
    let known: HashSet<String> = notes
        .iter()
        .filter(|note| !note.removed)
        .map(|note| note.id.clone())
        .collect();
    let mut rules = before.clone();
    // The other device knows of these removals now.
    rules.retain(|rule| rule.device != device || !rule.removed || known.contains(&rule.id));
    for note in notes {
        validate_node_id(&note.id)?;
        let ways = [
            Some(&note.terms.way),
            note.proposed.as_ref().map(|p| &p.way),
        ];
        if ways
            .iter()
            .flatten()
            .any(|way| !way.is_between(&me, device))
        {
            return Err(PeerError::InvalidInput(
                "the other device sent a rule for different devices".to_string(),
            ));
        }
        match rules.iter().position(|rule| rule.id == note.id) {
            // A device cannot touch rules with another one.
            Some(index) if rules[index].device != device => {}
            Some(index) => match merged(rules[index].clone(), note, &me) {
                Some(rule) => rules[index] = rule,
                None => {
                    rules.remove(index);
                }
            },
            None if note.accepted && !note.removed && !was_removed(&before, &note.id) => {
                rules.push(asked(note, device));
            }
            None => {}
        }
    }
    if rules == before {
        return Ok(false);
    }
    write(state_dir, &rules)?;
    for old in &before {
        if !rules.iter().any(|rule| rule.id == old.id) {
            forget_history(state_dir, &old.id)?;
        }
    }
    Ok(true)
}

fn was_removed(rules: &[Rule], id: &str) -> bool {
    rules.iter().any(|rule| rule.id == id && rule.removed)
}

/// A rule the other device added.
fn asked(note: Note, device: &str) -> Rule {
    Rule {
        id: note.id,
        device: device.to_string(),
        terms: note.terms,
        folder: String::new(),
        other_folder: note.folder,
        accepted: false,
        other_accepted: true,
        proposed: None,
        refused: 0,
        removed: false,
        declined: false,
    }
}

/// This device's record after the other one told its own; none once it is gone.
fn merged(mut mine: Rule, note: Note, me: &str) -> Option<Rule> {
    if mine.removed || mine.declined {
        return Some(mine);
    }
    if note.removed {
        // A rule that was never accepted stays, to say it was declined.
        mine.declined = mine.state() == RuleState::Waiting;
        return mine.declined.then_some(mine);
    }
    mine.other_folder = note.folder;
    mine.other_accepted = note.accepted;
    if !mine.accepted {
        mine.terms = note.terms;
        return Some(mine);
    }
    if !note.accepted {
        return Some(mine);
    }

    let mut offered = note.proposed.filter(|proposed| proposed.by != me);
    let agreed = mine.proposed.as_ref().is_some_and(|proposed| {
        proposed.by == me && proposed.way == note.terms.way && note.terms.changed > proposed.at
    });
    let same_way = mine.terms.way == note.terms.way;
    if note.terms.is_newer_than(&mine.terms) {
        if same_way || agreed || !note.terms.way.is_mirror() {
            mine.terms = note.terms;
        } else {
            // A mirror nobody accepted here.
            offered = Some(Proposal {
                at: note.terms.changed,
                by: mine.device.clone(),
                way: note.terms.way,
            });
        }
    } else if !same_way && mine.terms.way.is_mirror() {
        let theirs = offered.as_ref().is_some_and(|p| p.way == mine.terms.way);
        if !theirs {
            // It was made a mirror while the other device accepted how it was before.
            mine.proposed = Some(Proposal {
                at: mine.terms.changed,
                by: me.to_string(),
                way: std::mem::replace(&mut mine.terms, note.terms).way,
            });
        }
    }
    let answered = |proposed: &Proposal| {
        proposed.by == me && (proposed.way == mine.terms.way || note.refused >= proposed.at)
    };
    if mine.proposed.as_ref().is_some_and(answered) {
        mine.proposed = None;
    }
    let offered = offered.filter(|p| p.at > mine.refused && p.way != mine.terms.way);
    match (&mine.proposed, offered) {
        // Both proposed something: the latest counts.
        (Some(own), Some(theirs)) if own.by == me && own.at >= theirs.at => {}
        (_, Some(theirs)) => mine.proposed = Some(theirs),
        (Some(old), None) if old.by != me => mine.proposed = None,
        _ => {}
    }
    Some(mine)
}

// --- Rules that would undo each other ---

/// These disks ignore case, and systems differ in how they spell an accent.
fn folded(path: &Path) -> PathBuf {
    use unicode_normalization::UnicodeNormalization;
    PathBuf::from(
        path.to_string_lossy()
            .to_lowercase()
            .nfc()
            .collect::<String>(),
    )
}

fn comparable(path: &Path) -> PathBuf {
    folded(&place::resolved(path))
}

/// One end of a rule, for comparing.
struct End<'a> {
    rule: &'a str,
    path: PathBuf,
    shown: String,
    way: &'a Way,
    side: &'a str,
}

fn clash_of(new: &End<'_>, old: &End<'_>) -> Option<String> {
    let (path, other, name) = (&new.shown, &old.shown, old.rule);
    if new.path == old.path {
        let undone = (new.way.mirrors_to(new.side) && old.way.fills(old.side))
            || (old.way.mirrors_to(old.side) && new.way.fills(new.side));
        return undone.then(|| {
            format!(
                "{path} would be a mirror and also get files from another rule, “{name}”. Each \
                 sync would undo the other. Choose Backup, or another folder."
            )
        });
    }
    if new.path.starts_with(&old.path) {
        return Some(format!(
            "{path} is inside {other}, which “{name}” already syncs. Choose that folder, or one \
             outside it."
        ));
    }
    old.path.starts_with(&new.path).then(|| {
        format!(
            "{path} contains {other}, which “{name}” already syncs. Choose a folder outside it."
        )
    })
}

/// Refuse a folder inside another rule's folder, or around it, and a mirror into a folder that
/// also gets files from elsewhere.
fn ensure_no_clash(state_dir: &Path, me: &str, rule: &Rule, rules: &[Rule]) -> PeerResult<()> {
    if rule.folder.is_empty() {
        return Ok(());
    }
    fn here<'a>(rule: &'a Rule, me: &'a str) -> End<'a> {
        End {
            rule: rule.name(),
            path: comparable(Path::new(&rule.folder)),
            shown: rule.folder.clone(),
            way: rule.way(),
            side: me,
        }
    }
    let refuse = |reason: String| Err(PeerError::InvalidInput(reason));
    let own = here(rule, me);
    let others: Vec<&Rule> = rules
        .iter()
        .filter(|other| other.id != rule.id && !other.removed && !other.declined)
        .filter(|other| !other.folder.is_empty())
        .collect();
    for other in &others {
        let end = here(other, me);
        if let Some(reason) = clash_of(&own, &end) {
            return refuse(reason);
        }
        let same_there = !rule.other_folder.is_empty() && rule.other_folder == other.other_folder;
        if other.device == rule.device && end.path == own.path && same_there {
            return refuse(format!(
                "“{}” already syncs these two folders.",
                other.name()
            ));
        }
    }

    let Some(drive) = drives::find_drive(state_dir, &rule.device)? else {
        return Ok(());
    };
    // Paths on a drive count from its top, so they compare while it is unplugged.
    fn there<'a>(name: &'a str, path: &str, way: &'a Way, side: &'a str) -> End<'a> {
        End {
            rule: name,
            path: folded(Path::new(path)),
            shown: path.to_string(),
            way,
            side,
        }
    }
    let on_it = there(rule.name(), &rule.other_folder, rule.way(), &drive.id);
    for other in others.iter().filter(|other| other.device == drive.id) {
        let end = there(other.name(), &other.other_folder, other.way(), &drive.id);
        if let Some(reason) = clash_of(&on_it, &end) {
            return refuse(reason);
        }
    }
    let Some(top) = drives::find_mounted(&drive) else {
        return Ok(());
    };
    // Other devices use this drive too.
    for known in drives::remembered(&top) {
        if known.device == me {
            continue;
        }
        let way = Way::new(known.mode, known.source, &known.device, &drive.id);
        let end = there(&known.name, &known.folder, &way, &drive.id);
        if let Some(reason) = clash_of(&on_it, &end) {
            return refuse(reason);
        }
    }
    let (one, two) = (&own.path, comparable(&top.join(&rule.other_folder)));
    if one.starts_with(&two) || two.starts_with(one) {
        return refuse("Choose two different folders, one outside the other.".to_string());
    }
    Ok(())
}

/// The other device may have changed a rule in a way that does not fit here.
pub(crate) fn ensure_fits(state_dir: &Path, rule: &Rule) -> PeerResult<()> {
    let me = folder::node_id(state_dir)?;
    ensure_no_clash(state_dir, &me, rule, &read(state_dir)?)
}

// --- Coming from a version with one sync folder ---

/// The mode of the only folder, before there were rules.
#[derive(Deserialize)]
struct OldMode {
    device: String,
    #[serde(flatten)]
    way: Way,
}

fn old_modes(state_dir: &Path) -> PeerResult<Option<Vec<OldMode>>> {
    let path = state_dir.join(RULES_FILE);
    if !path.is_file() {
        return Ok(Some(Vec::new()));
    }
    let value: Value = serde_json::from_str(&fs::read_to_string(path)?)?;
    if value.is_array() {
        return Ok(Some(serde_json::from_value(value)?));
    }
    Ok(None)
}

/// Both devices make the same id, each on its own.
fn old_rule_id(one: &str, two: &str) -> String {
    let (first, second) = if one < two { (one, two) } else { (two, one) };
    let hash = blake3::hash(format!("{first}\0{second}").as_bytes()).to_hex();
    hash[..32].to_string()
}

/// Turn the one sync folder of an older version into a rule with each device and drive, with
/// its mode and history, so nothing is copied again. Does nothing when there are rules.
pub(crate) fn adopt_old_folder(
    state_dir: &Path,
    folder: &str,
    automatic: bool,
    automatic_drives: bool,
) -> PeerResult<()> {
    let _changing = lock();
    let Some(modes) = old_modes(state_dir)? else {
        // Again, in case it was cut short.
        return drives::save_split_drives(state_dir);
    };
    let me = folder::node_id(state_dir)?;
    let mut ends: Vec<(String, String, bool)> = list_partners(state_dir)?
        .into_iter()
        .map(|partner| (partner.id, String::new(), automatic))
        .collect();
    for (drive, path) in drives::split_drives(state_dir)? {
        ends.push((drive.id, path, automatic || automatic_drives));
    }
    let mut rules = Vec::new();
    for (device, other_folder, automatic) in ends {
        let id = old_rule_id(&me, &device);
        folder::rename_link(state_dir, &device, &id)?;
        let mode = modes.iter().find(|mode| mode.device == device);
        rules.push(Rule {
            terms: Terms {
                name: name_of(folder),
                way: mode.map(|mode| mode.way.clone()).unwrap_or_default(),
                // The first sync was always started by hand.
                automatic: automatic && folder::has_base(state_dir, &id)?,
                changed: 0,
            },
            id,
            device,
            folder: folder.to_string(),
            other_folder,
            accepted: true,
            other_accepted: true,
            proposed: None,
            refused: 0,
            removed: false,
            declined: false,
        });
    }
    write(state_dir, &rules)?;
    drives::save_split_drives(state_dir)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rule(way: Way, changed: u64) -> Rule {
        Rule {
            id: "r".to_string(),
            device: "b".to_string(),
            terms: Terms {
                name: "Photos".to_string(),
                way,
                automatic: false,
                changed,
            },
            folder: "/here".to_string(),
            other_folder: "/there".to_string(),
            accepted: true,
            other_accepted: true,
            proposed: None,
            refused: 0,
            removed: false,
            declined: false,
        }
    }

    fn way(mode: SyncMode, source: &str) -> Way {
        Way {
            mode,
            source: source.to_string(),
        }
    }

    /// `b`'s record of the same rule.
    fn seen_by_b(rule: &Rule) -> Rule {
        Rule {
            device: "a".to_string(),
            ..rule.clone()
        }
    }

    /// One contact, started by `a`.
    fn contact(a: &mut Rule, b: &mut Rule) {
        *b = merged(b.clone(), a.note(), "b").unwrap();
        *a = merged(a.clone(), b.note(), "a").unwrap();
    }

    #[test]
    fn the_latest_change_wins_and_a_tie_deletes_the_least() {
        let mut a = rule(way(SyncMode::Backup, "a"), 2);
        let mut b = seen_by_b(&rule(Way::default(), 1));
        contact(&mut a, &mut b);
        assert_eq!((a.way(), b.way()), (&a.terms.way, &a.terms.way));
        assert_eq!(b.way().mode, SyncMode::Backup);

        b.terms = rule(Way::default(), 2).terms;
        contact(&mut a, &mut b);
        assert_eq!(a.way().mode, SyncMode::TwoWay);
        assert_eq!(b.way().mode, SyncMode::TwoWay);
    }

    #[test]
    fn a_new_mirror_waits_for_a_yes() {
        let mirror = way(SyncMode::Mirror, "a");
        let mut a = rule(Way::default(), 1);
        let mut b = seen_by_b(&a);
        a.proposed = Some(Proposal {
            way: mirror.clone(),
            by: "a".to_string(),
            at: 5,
        });
        contact(&mut a, &mut b);
        contact(&mut a, &mut b);
        assert_eq!(a.way().mode, SyncMode::TwoWay);
        assert!(!a.change("a").unwrap().ask_here && b.change("b").unwrap().ask_here);

        let (mut refusing, mut told) = (b.clone(), a.clone());
        refusing.proposed = None;
        refusing.refused = 5;
        contact(&mut told, &mut refusing);
        assert_eq!((&told.proposed, &refusing.proposed), (&None, &None));
        assert_eq!(told.way().mode, SyncMode::TwoWay);

        b.proposed = None;
        b.terms.way = mirror.clone();
        b.terms.changed = 6;
        contact(&mut a, &mut b);
        assert_eq!((a.way(), b.way()), (&mirror, &mirror));
        assert_eq!((&a.proposed, &b.proposed), (&None, &None));
    }

    #[test]
    fn a_mirror_nobody_accepted_only_becomes_a_question() {
        // Chosen on `a` while `b` accepted the rule as it was before.
        let mirror = way(SyncMode::Mirror, "a");
        for a_starts in [true, false] {
            let mut a = rule(mirror.clone(), 9);
            let mut b = seen_by_b(&rule(Way::default(), 1));
            if a_starts {
                contact(&mut a, &mut b);
            } else {
                a = merged(a.clone(), b.note(), "a").unwrap();
                b = merged(b.clone(), a.note(), "b").unwrap();
            }
            assert_eq!(a.way().mode, SyncMode::TwoWay);
            assert_eq!(b.way().mode, SyncMode::TwoWay);
            assert!(b.change("b").unwrap().ask_here);
            assert!(!a.change("a").unwrap().ask_here);
        }
    }

    #[test]
    fn both_devices_name_an_old_folder_alike() {
        assert_eq!(old_rule_id("a", "b"), old_rule_id("b", "a"));
        assert_ne!(old_rule_id("a", "b"), old_rule_id("a", "c"));
    }
}
