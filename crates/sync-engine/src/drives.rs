//! SSDs and USB drives. A drive cannot answer, so it remembers which rules use it, for the next
//! device it is plugged into.

use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::folder::{self, Side, NODE_FILE};
use crate::network::{PeerError, PeerResult};
use crate::rules::{self, Rule, SyncMode};
use crate::{place, util};

const DRIVES_FILE: &str = "drives.json";
/// On the drive, in its data folder.
const REMEMBERED_FILE: &str = "drive-rules.json";

/// A drive this device syncs with.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Drive {
    pub id: String,
    pub name: String,
    /// Its top folder, where it was last mounted.
    pub path: String,
    /// The one folder an older version synced, which may still hold the records of the drive.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    old_folder: String,
}

/// A rule that some device has with a drive.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct DriveRule {
    pub id: String,
    pub name: String,
    /// Counted from the top of the drive.
    pub folder: String,
    pub mode: SyncMode,
    /// Seen from the device: `ThisDevice` if files go to the drive.
    pub source: Side,
    pub device: String,
    pub device_name: String,
}

pub fn list_drives(state_dir: &Path) -> PeerResult<Vec<Drive>> {
    let path = state_dir.join(DRIVES_FILE);
    if !path.is_file() {
        return Ok(Vec::new());
    }
    Ok(serde_json::from_str(&fs::read_to_string(path)?)?)
}

fn write_drives(state_dir: &Path, drives: &[Drive]) -> PeerResult<()> {
    fs::create_dir_all(state_dir)?;
    util::write_json_atomic(&state_dir.join(DRIVES_FILE), &drives)?;
    Ok(())
}

pub(crate) fn find_drive(state_dir: &Path, id: &str) -> PeerResult<Option<Drive>> {
    let mut drives = list_drives(state_dir)?.into_iter();
    Ok(drives.find(|drive| drive.id == id))
}

fn data_of(top: &Path) -> PathBuf {
    top.join(place::DATA_DIR)
}

/// Whether `drive` is what is mounted at `top`. Older versions gave each sync folder an id
/// instead of the whole drive, and that id stays.
fn is_at(drive: &Drive, top: &Path) -> bool {
    let has_id = |directory: PathBuf| {
        fs::read_to_string(directory.join(NODE_FILE)).is_ok_and(|text| text.contains(&drive.id))
    };
    let below = |directory: PathBuf| {
        let children = fs::read_dir(directory).into_iter().flatten().flatten();
        children.map(|child| child.path()).collect::<Vec<_>>()
    };
    has_id(data_of(top))
        || below(data_of(top).join("folders")).into_iter().any(has_id)
        // Not opened yet by this version.
        || has_id(data_of(&top.join(&drive.old_folder)))
}

/// Where the drive is mounted now; none if it is not plugged in.
pub fn find_mounted(drive: &Drive) -> Option<PathBuf> {
    let last = PathBuf::from(&drive.path);
    if is_at(drive, &last) {
        return Some(last);
    }
    // It can get another name when two drives are called the same.
    let mounts = last.parent()?;
    if !place::MOUNTS.iter().any(|known| mounts == Path::new(known)) {
        return None;
    }
    let mut volumes = fs::read_dir(mounts).ok()?.flatten().map(|v| v.path());
    volumes.find(|top| is_at(drive, top))
}

/// Remember a drive; `path` is its top folder. One that is known already keeps its id.
pub fn add_drive(state_dir: &Path, name: &str, path: &Path) -> PeerResult<Drive> {
    if !path.is_dir() {
        return Err(PeerError::InvalidInput(format!(
            "{} is not plugged in",
            path.display()
        )));
    }
    let mut drives = list_drives(state_dir)?;
    let known = drives.iter().find(|drive| is_at(drive, path));
    let drive = Drive {
        id: match known {
            Some(drive) => drive.id.clone(),
            None => folder::node_id(&data_of(path))?,
        },
        name: name.to_string(),
        path: util::path_string(path),
        old_folder: known.map_or_else(String::new, |drive| drive.old_folder.clone()),
    };
    drives.retain(|other| other.id != drive.id);
    drives.push(drive.clone());
    drives.sort_by(|a, b| (&a.name, &a.id).cmp(&(&b.name, &b.id)));
    write_drives(state_dir, &drives)?;
    Ok(drive)
}

/// Forget a drive and its rules. Nothing on it is touched.
pub fn remove_drive(state_dir: &Path, id: &str) -> PeerResult<()> {
    let mut drives = list_drives(state_dir)?;
    if let Some(drive) = drives.iter().find(|drive| drive.id == id) {
        for rule in rules::list_rules(state_dir)? {
            if rule.device == id {
                forget_on_drive(drive, &rule.id);
            }
        }
    }
    drives.retain(|drive| drive.id != id);
    write_drives(state_dir, &drives)?;
    rules::remove_rules_with(state_dir, id)
}

/// The rules known to the drive mounted at `top`. Losing them only loses a suggestion.
pub(crate) fn remembered(top: &Path) -> Vec<DriveRule> {
    fs::read_to_string(data_of(top).join(REMEMBERED_FILE))
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

/// Rules that other devices have with a plugged-in drive, for folders not used here yet.
pub fn drive_rules(state_dir: &Path, id: &str) -> PeerResult<Vec<DriveRule>> {
    let me = folder::node_id(state_dir)?;
    let own = rules::list_rules(state_dir)?;
    let top = find_drive(state_dir, id)?.and_then(|drive| find_mounted(&drive));
    let mut known = top.map(|top| remembered(&top)).unwrap_or_default();
    known.retain(|rule| {
        let used = |mine: &Rule| mine.device == id && mine.other_folder == rule.folder;
        rule.device != me && !own.iter().any(used)
    });
    Ok(known)
}

/// Write a rule down on its drive.
pub(crate) fn remember_on_drive(top: &Path, rule: &Rule, me: &str, my_name: &str) {
    let mut known = remembered(top);
    known.retain(|other| other.id != rule.id);
    known.push(DriveRule {
        id: rule.id.clone(),
        name: rule.name().to_string(),
        folder: rule.other_folder.clone(),
        mode: rule.way().mode,
        source: rule.way().source_side(me),
        device: me.to_string(),
        device_name: my_name.to_string(),
    });
    let _ = util::write_json_atomic(&data_of(top).join(REMEMBERED_FILE), &known);
}

pub(crate) fn forget_on_drive(drive: &Drive, rule: &str) {
    let Some(top) = find_mounted(drive) else {
        return;
    };
    let mut known = remembered(&top);
    let before = known.len();
    known.retain(|other| other.id != rule);
    if known.len() != before {
        let _ = util::write_json_atomic(&data_of(&top).join(REMEMBERED_FILE), &known);
    }
}

/// Older versions stored the sync folder of each drive instead of the drive's top.
/// Returns each drive with its top, and the folder counted from there.
pub(crate) fn split_drives(state_dir: &Path) -> PeerResult<Vec<(Drive, String)>> {
    let split = |mut drive: Drive| {
        let (top, folder) = place::split_volume(Path::new(&drive.path));
        drive.path = util::path_string(&top);
        if !folder.is_empty() {
            drive.old_folder = folder.clone();
        }
        (drive, folder)
    };
    Ok(list_drives(state_dir)?.into_iter().map(split).collect())
}

pub(crate) fn save_split_drives(state_dir: &Path) -> PeerResult<()> {
    let drives: Vec<Drive> = split_drives(state_dir)?
        .into_iter()
        .map(|(drive, _)| drive)
        .collect();
    if drives == list_drives(state_dir)? {
        return Ok(());
    }
    write_drives(state_dir, &drives)
}
