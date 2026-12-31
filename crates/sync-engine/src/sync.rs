//! Runs one rule: finds both folders, brings the rule up to date and syncs.

use std::path::Path;
use std::time::Duration;

use crate::drives;
use crate::folder::{self, FolderSyncOptions, FolderSyncReport, Link, LocalFolder};
use crate::folder_net::RemoteFolder;
use crate::network::{PeerClientConfig, PeerError, PeerResult};
use crate::rules;

/// How long a device may take to say that it is there.
const ANSWER_TIMEOUT: Duration = Duration::from_secs(5);

/// Reach a paired device and compare rules with it. Returns whether any changed here.
pub fn contact(state_dir: &Path, device: &str, template: &PeerClientConfig) -> PeerResult<bool> {
    let mut template = template.clone();
    template.timeout = template.timeout.min(ANSWER_TIMEOUT);
    RemoteFolder::connect(state_dir, device, &template)?.compare_rules(state_dir)
}

/// Sync the two folders of a rule. `template` names this device and says how to connect.
pub fn sync_rule(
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
