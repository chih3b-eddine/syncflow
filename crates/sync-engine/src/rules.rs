//! How the sync folder is kept the same with each device: both ways, or from one side only.
//! Both devices store the rule. Whoever connects sends its own, and the latest choice wins.

use std::fs;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::folder::{self, validate_node_id, Side};
use crate::folder_net::list_partners;
use crate::home::list_drives;
use crate::network::{PeerError, PeerResult};
use crate::util;

pub(crate) const RULES_FILE: &str = "rules.json";
/// The only sync folder so far. Stored so that more can be added without a migration.
const MAIN_FOLDER: &str = "main";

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

/// The rule between two devices.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Rule {
    pub mode: SyncMode,
    /// The node id of the side files come from; empty when both ways.
    #[serde(default)]
    pub source: String,
    /// When it was chosen, in milliseconds since 1970; 0 if never.
    #[serde(default)]
    pub chosen: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct StoredRule {
    folder: String,
    device: String,
    #[serde(flatten)]
    rule: Rule,
}

impl Rule {
    pub(crate) fn is_one_way(&self) -> bool {
        self.mode != SyncMode::TwoWay
    }

    /// The source, seen from the device `me`.
    pub(crate) fn source_side(&self, me: &str) -> Side {
        if self.is_one_way() && self.source != me {
            Side::OtherDevice
        } else {
            Side::ThisDevice
        }
    }

    /// Whether files can arrive at `me`.
    fn fills(&self, me: &str) -> bool {
        !self.is_one_way() || self.source != me
    }

    fn mirrors_to(&self, me: &str) -> bool {
        self.mode == SyncMode::Mirror && self.source != me
    }

    /// The rule both sides end up with, whichever of them asks.
    fn agreed(mine: Rule, theirs: Rule) -> Rule {
        // At the same moment, the one that can delete the least.
        let rank = |rule: &Rule| {
            let caution = match rule.mode {
                SyncMode::TwoWay => 2,
                SyncMode::Backup => 1,
                SyncMode::Mirror => 0,
            };
            (rule.chosen, caution, rule.source.clone())
        };
        if rank(&theirs) > rank(&mine) {
            theirs
        } else {
            mine
        }
    }
}

fn read(state_dir: &Path) -> PeerResult<Vec<StoredRule>> {
    let path = state_dir.join(RULES_FILE);
    if !path.is_file() {
        return Ok(Vec::new());
    }
    // An unreadable rule must stop the sync: guessing could delete files.
    Ok(serde_json::from_str(&fs::read_to_string(path)?)?)
}

fn is_for(stored: &StoredRule, device: &str) -> bool {
    stored.folder == MAIN_FOLDER && stored.device == device
}

pub(crate) fn load_rule(state_dir: &Path, device: &str) -> PeerResult<Rule> {
    let stored = read(state_dir)?.into_iter().find(|r| is_for(r, device));
    Ok(stored.map(|stored| stored.rule).unwrap_or_default())
}

pub(crate) fn save_rule(state_dir: &Path, device: &str, rule: &Rule) -> PeerResult<()> {
    validate_node_id(device)?;
    let mut rules = read(state_dir)?;
    rules.retain(|stored| !is_for(stored, device));
    rules.push(StoredRule {
        folder: MAIN_FOLDER.to_string(),
        device: device.to_string(),
        rule: rule.clone(),
    });
    fs::create_dir_all(state_dir)?;
    util::write_json_atomic(&state_dir.join(RULES_FILE), &rules)?;
    Ok(())
}

pub(crate) fn remove_rule(state_dir: &Path, device: &str) -> PeerResult<()> {
    let mut rules = read(state_dir)?;
    let before = rules.len();
    rules.retain(|stored| stored.device != device);
    if rules.len() != before {
        util::write_json_atomic(&state_dir.join(RULES_FILE), &rules)?;
    }
    Ok(())
}

/// Settle on one rule with `other`, which sent `theirs`, and remember it.
pub(crate) fn agree(state_dir: &Path, me: &str, other: &str, theirs: &Rule) -> PeerResult<Rule> {
    if theirs.is_one_way() && theirs.source != me && theirs.source != other {
        return Err(PeerError::InvalidInput(
            "the other device sent a sync mode for different devices".to_string(),
        ));
    }
    let mine = load_rule(state_dir, other)?;
    let rule = Rule::agreed(mine.clone(), theirs.clone());
    if rule != mine {
        save_rule(state_dir, other, &rule)?;
    }
    Ok(rule)
}

/// Choose how this device syncs with `device`. The other side learns it at the next sync.
pub fn set_sync_mode(
    state_dir: &Path,
    device: &str,
    mode: SyncMode,
    source: Side,
) -> PeerResult<()> {
    validate_node_id(device)?;
    let me = folder::node_id(state_dir)?;
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_millis() as u64);
    let rule = Rule {
        mode,
        source: match (mode, source) {
            (SyncMode::TwoWay, _) => String::new(),
            (_, Side::ThisDevice) => me.clone(),
            (_, Side::OtherDevice) => device.to_string(),
        },
        // A clock set back must not make this choice lose to an older one.
        chosen: now.max(load_rule(state_dir, device)?.chosen + 1),
    };
    ensure_no_clash(state_dir, &me, device, &rule)?;
    save_rule(state_dir, device, &rule)
}

/// Refuse a mirror into a folder that also gets files from elsewhere: each sync would undo
/// the other. Devices that were never synced do not count.
pub(crate) fn ensure_no_clash(
    state_dir: &Path,
    me: &str,
    device: &str,
    rule: &Rule,
) -> PeerResult<()> {
    if !rule.fills(me) {
        return Ok(());
    }
    let mut others: Vec<(String, String)> = list_partners(state_dir)?
        .into_iter()
        .map(|partner| (partner.id, partner.name))
        .collect();
    let drives = list_drives(state_dir)?;
    others.extend(drives.into_iter().map(|drive| (drive.id, drive.name)));
    let name_of = |id: &str| {
        let found = others.iter().find(|(other, _)| other == id);
        found
            .map_or("the other device", |(_, name)| name)
            .to_string()
    };
    for (id, name) in &others {
        if id == device || !folder::has_base(state_dir, id)? {
            continue;
        }
        let other = load_rule(state_dir, id)?;
        let (mirror, extra) = if rule.mirrors_to(me) && other.fills(me) {
            (name_of(device), name.clone())
        } else if other.mirrors_to(me) {
            (name.clone(), name_of(device))
        } else {
            continue;
        };
        return Err(PeerError::InvalidInput(format!(
            "this folder is a mirror of {mirror}, so it cannot also get files from {extra}: \
             each sync would undo the other. Choose Backup for {mirror}, or make {extra} only \
             receive files"
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rule(mode: SyncMode, source: &str, chosen: u64) -> Rule {
        Rule {
            mode,
            source: source.to_string(),
            chosen,
        }
    }

    #[test]
    fn both_sides_agree_on_the_latest_choice() {
        let mirror = rule(SyncMode::Mirror, "a", 2);
        let backup = rule(SyncMode::Backup, "b", 1);
        assert_eq!(Rule::agreed(mirror.clone(), backup.clone()), mirror);
        assert_eq!(Rule::agreed(backup, mirror.clone()), mirror);
        assert_eq!(Rule::agreed(Rule::default(), mirror.clone()), mirror);
    }

    #[test]
    fn a_tie_deletes_the_least() {
        let mirror = rule(SyncMode::Mirror, "z", 5);
        let backup = rule(SyncMode::Backup, "a", 5);
        assert_eq!(Rule::agreed(mirror.clone(), backup.clone()), backup);
        assert_eq!(Rule::agreed(backup.clone(), mirror), backup);
    }
}
