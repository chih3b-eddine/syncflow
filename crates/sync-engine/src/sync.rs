//! Runs one rule: finds both folders, brings the rule up to date and syncs.

use std::path::Path;
use std::time::Duration;

use crate::auto;
use crate::drives;
use crate::folder::{self, FolderSyncOptions, FolderSyncReport, Link, LocalFolder};
use crate::folder_net::RemoteFolder;
use crate::home::{changes_for, Changes};
use crate::network::{PeerClientConfig, PeerError, PeerResult};
use crate::rules::{self, RuleState};

/// How long a device may take to say that it is there.
const ANSWER_TIMEOUT: Duration = Duration::from_secs(5);

/// Reach a paired device and compare rules with it. Returns whether any changed here.
pub fn contact(state_dir: &Path, device: &str, template: &PeerClientConfig) -> PeerResult<bool> {
    let mut template = template.clone();
    template.timeout = template.timeout.min(ANSWER_TIMEOUT);
    RemoteFolder::connect(state_dir, device, &template)?.compare_rules(state_dir)
}

/// Changes that a paired device made to the folder of a rule.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct OtherChanges {
    pub rule: String,
    pub count: u64,
    /// Identifies them, for [`crate::note_auto_sync`].
    pub change_id: String,
    /// Whether an automatic sync should run now because of them.
    pub sync_due: bool,
}

/// What a paired device said has changed in its folders.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct DeviceChanges {
    pub device: String,
    /// One for each rule with it that is ready.
    pub rules: Vec<OtherChanges>,
}

/// What came of reaching a paired device.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct Meeting {
    /// Whether any rule changed here.
    pub rules_changed: bool,
    /// What changed there; empty if its version cannot say.
    pub changes: Vec<OtherChanges>,
}

/// Reach a paired device: compare rules with it, tell it what changed here and learn what
/// changed there. Done when files change, and when a device is back.
pub fn meet(
    state_dir: &Path,
    device: &str,
    template: &PeerClientConfig,
    exclusions: &[String],
) -> PeerResult<Meeting> {
    // Listed before connecting: the other device does not wait long.
    let mine = changes_for(state_dir, device, exclusions).unwrap_or_default();
    let mut quick = template.clone();
    quick.timeout = quick.timeout.min(ANSWER_TIMEOUT);
    let mut remote = RemoteFolder::connect(state_dir, device, &quick)?;
    let rules_changed = remote.compare_rules(state_dir)?;
    let told = remote
        .exchange_changes(exclusions, &mine, template.timeout)
        .unwrap_or_default();
    Ok(Meeting {
        rules_changed,
        changes: seen_from(state_dir, device, told),
    })
}

/// What `device` told, with whether it is a reason to sync.
pub(crate) fn seen_from(state_dir: &Path, device: &str, told: Vec<Changes>) -> Vec<OtherChanges> {
    let rules = rules::list_rules(state_dir).unwrap_or_default();
    told.into_iter()
        .filter_map(|changes| {
            let rule = rules
                .iter()
                .find(|rule| rule.id == changes.rule && rule.device == device)?;
            let change_id = auto::id_from_there(&changes.id);
            Some(OtherChanges {
                rule: changes.rule,
                count: changes.files + changes.deleted,
                sync_due: rule.automatic()
                    && rule.state() == RuleState::Ready
                    && auto::is_due(state_dir, &rule.id, &change_id, changes.files > 0),
                change_id,
            })
        })
        .collect()
}

/// Sync the two folders of a rule. `template` names this device and says how to connect.
pub fn sync_rule(
    state_dir: &Path,
    id: &str,
    template: &PeerClientConfig,
    options: &FolderSyncOptions<'_>,
) -> PeerResult<FolderSyncReport> {
    let report = run_rule(state_dir, id, template, options);
    crate::home::forget_listed(state_dir);
    report
}

fn run_rule(
    state_dir: &Path,
    id: &str,
    template: &PeerClientConfig,
    options: &FolderSyncOptions<'_>,
) -> PeerResult<FolderSyncReport> {
    let rule = rules::find_rule(state_dir, id)?;
    if let Some(drive) = drives::find_drive(state_dir, &rule.device)? {
        rules::ensure_fits(state_dir, &rule)?;
        let top = drives::find_mounted(&drive)
            .ok_or_else(|| PeerError::InvalidInput(format!("{} is not plugged in", drive.name)))?;
        let folder = if rule.other_folder.is_empty() {
            top.clone()
        } else {
            top.join(&rule.other_folder)
        };
        let mut other = LocalFolder::drive(&folder)?.limit_copies_as(state_dir);
        let mut mine = LocalFolder::device(Path::new(&rule.folder), state_dir)?;
        let me = folder::node_id(state_dir)?;
        drives::remember_on_drive(&top, &rule, &me, &template.device_name);
        let link = Link {
            id: rule.id.clone(),
            way: rule.way().clone(),
        };
        return folder::sync_folders(&mut mine, &mut other, &link, options);
    }

    if !rule.folder.is_empty() {
        // Hash new files before connecting: the other device does not wait long.
        LocalFolder::device(Path::new(&rule.folder), state_dir)?.scan()?;
    }
    let mut remote = RemoteFolder::connect(state_dir, &rule.device, template)?;
    remote.compare_rules(state_dir)?;
    // It may have been accepted, changed or removed there.
    let rule = rules::find_rule(state_dir, id)?;
    rule.ensure_ready()?;
    rules::ensure_fits(state_dir, &rule)?;
    let mut mine = LocalFolder::device(Path::new(&rule.folder), state_dir)?;
    let link = Link {
        id: rule.id.clone(),
        way: rule.way().clone(),
    };
    folder::sync_folders(&mut mine, &mut remote, &link, options)
}
