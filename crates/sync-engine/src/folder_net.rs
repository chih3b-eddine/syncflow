//! Folder sync over the network. Pairing gives each side credentials, so either can start.

use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::sync::mpsc::RecvTimeoutError;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::folder::{self, Folder, Link, LinkBase, LocalFolder, Opened, StoredBase, Transfer};
use crate::home::{changes_for, Changes};
use crate::model::{FileEntry, Manifest};
use crate::network::{
    discover_peers, msg_str, msg_type, msg_u64, validate_peer_manifest, DeviceRegistry, FrameIo,
    PeerClient, PeerClientConfig, PeerError, PeerResult, DEFAULT_DISCOVERY_PORT,
    NETWORK_CHUNK_SIZE,
};
use crate::rules::{self, Way};
use crate::tls::{device_identity, ServerCheck};
use crate::transfer::{resume_offset, write_sidecar, CHECKPOINT_BYTES};
use crate::{usb, util};

const PARTNERS_FILE: &str = "partners.json";
/// How often a device that is still listing its folder says so.
pub(crate) const SIGN_OF_LIFE: Duration = Duration::from_secs(10);

/// A device this one is paired with.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Partner {
    /// The partner's node id.
    pub id: String,
    pub name: String,
    pub platform: String,
    /// Where it was last reachable.
    pub host: String,
    pub port: u16,
    /// Credentials the partner issued to this device.
    pub device_id: String,
    pub token: String,
    /// The registry entry this device issued to the partner.
    pub local_device_id: String,
    /// Its certificate, pinned at pairing; `None` for plaintext links.
    #[serde(default)]
    pub fingerprint: Option<String>,
}

/// How this device introduces itself when pairing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Identity {
    pub name: String,
    pub platform: String,
    /// Port this device's server listens on.
    pub port: u16,
}

pub fn list_partners(state_dir: &Path) -> PeerResult<Vec<Partner>> {
    let mut partners: Vec<Partner> = read_partners(state_dir)?.into_values().collect();
    partners.sort_by(|a, b| (&a.name, &a.id).cmp(&(&b.name, &b.id)));
    Ok(partners)
}

fn read_partners(state_dir: &Path) -> PeerResult<BTreeMap<String, Partner>> {
    let path = state_dir.join(PARTNERS_FILE);
    if !path.is_file() {
        return Ok(BTreeMap::new());
    }
    Ok(serde_json::from_str(&fs::read_to_string(path)?)?)
}

fn write_partners(state_dir: &Path, partners: &BTreeMap<String, Partner>) -> PeerResult<()> {
    fs::create_dir_all(state_dir)?;
    let path = state_dir.join(PARTNERS_FILE);
    util::write_json_atomic(&path, partners)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600))?;
    }
    Ok(())
}

/// Held while the list is changed: several devices are contacted at once.
fn changing_partners() -> MutexGuard<'static, ()> {
    static CHANGING: Mutex<()> = Mutex::new(());
    CHANGING.lock().unwrap_or_else(PoisonError::into_inner)
}

fn save_partner(state_dir: &Path, partner: Partner) -> PeerResult<()> {
    folder::validate_node_id(&partner.id)?;
    let _guard = changing_partners();
    let mut partners = read_partners(state_dir)?;
    partners.insert(partner.id.clone(), partner);
    write_partners(state_dir, &partners)
}

fn find_partner(state_dir: &Path, id: &str) -> PeerResult<Partner> {
    read_partners(state_dir)?
        .remove(id)
        .ok_or_else(|| PeerError::InvalidInput("that device is no longer paired".to_string()))
}

/// Forget a partner: revoke its access and drop its rules. No files are
/// touched.
pub fn unpair(state_dir: &Path, id: &str) -> PeerResult<()> {
    let guard = changing_partners();
    let mut partners = read_partners(state_dir)?;
    if let Some(partner) = partners.remove(id) {
        let registry = DeviceRegistry::new(state_dir.to_path_buf());
        // Already-removed registry entries are fine.
        let _ = registry.revoke(&partner.local_device_id);
        write_partners(state_dir, &partners)?;
    }
    drop(guard);
    rules::remove_rules_with(state_dir, id)
}

/// Pair with a device showing `code`. Both sides end up able to start a
/// sync with the other.
pub fn pair_partner(
    config: PeerClientConfig,
    code: &str,
    identity: &Identity,
    state_dir: &Path,
) -> PeerResult<Partner> {
    let (host, port) = (config.host.clone(), config.port);
    let encrypted = config.tls.is_some();
    let client = PeerClient::new(config);
    let mut io = client.open()?;
    let server_id = client.server_node_id().ok_or_else(|| {
        PeerError::Pairing("the other device needs a newer version of SyncFlow".to_string())
    })?;
    folder::validate_node_id(&server_id)?;
    let server_name = client.server_name().unwrap_or_else(|| host.clone());

    let registry = DeviceRegistry::new(state_dir.to_path_buf());
    let registered = registry.register(&server_name, "partner")?;
    let token = registry.issue_token(&registered.id)?;
    let fingerprint = if encrypted {
        Some(device_identity(state_dir)?.fingerprint()?)
    } else {
        None
    };
    let request = json!({
        "type": "pair",
        "device_name": identity.name,
        "platform": identity.platform,
        "partner": {
            "node_id": folder::node_id(state_dir)?,
            "device_id": registered.id,
            "token": token,
            "port": identity.port,
            "fingerprint": fingerprint,
        },
    });
    let reply = match client.prove_code(&mut io, code, request) {
        Ok(reply) => reply,
        Err(err) => {
            let _ = registry.revoke(&registered.id);
            return Err(err);
        }
    };
    let partner = Partner {
        id: server_id,
        name: server_name,
        platform: msg_str(&reply, "platform").to_string(),
        host,
        port,
        device_id: msg_str(&reply, "device_id").to_string(),
        token: msg_str(&reply, "token").to_string(),
        local_device_id: registered.id,
        fingerprint: client.server_fingerprint(),
    };
    save_partner(state_dir, partner.clone())?;
    Ok(partner)
}

/// Server side of two-way pairing: remember how to reach the client.
pub(crate) fn accept_partner(
    state_dir: &Path,
    request: &Value,
    name: &str,
    platform: &str,
    host: IpAddr,
    local_device_id: &str,
) -> PeerResult<()> {
    let Some(partner) = request.get("partner") else {
        return Ok(()); // An old client that is never synced with from here.
    };
    let port = msg_u64(partner, "port")
        .and_then(|port| u16::try_from(port).ok())
        .ok_or_else(|| PeerError::Protocol("pairing without a port".to_string()))?;
    save_partner(
        state_dir,
        Partner {
            id: msg_str(partner, "node_id").to_string(),
            name: name.to_string(),
            platform: platform.to_string(),
            host: host.to_string(),
            port,
            device_id: msg_str(partner, "device_id").to_string(),
            token: msg_str(partner, "token").to_string(),
            local_device_id: local_device_id.to_string(),
            fingerprint: partner["fingerprint"].as_str().map(str::to_string),
        },
    )
}

/// Keep a partner's address current: it connected from `host`. Returns the partner's id.
pub(crate) fn note_address(
    state_dir: &Path,
    local_device_id: &str,
    host: IpAddr,
) -> Option<String> {
    let _guard = changing_partners();
    let mut partners = read_partners(state_dir).ok()?;
    let loopback = host.is_loopback();
    let host = host.to_string();
    let partner = partners
        .values_mut()
        .find(|partner| partner.local_device_id == local_device_id)?;
    let id = partner.id.clone();
    // A loopback address is a cable's end, gone once it is unplugged.
    if partner.host != host && !loopback {
        partner.host = host;
        // Only a convenience; discovery finds the partner otherwise.
        let _ = write_partners(state_dir, &partners);
    }
    Some(id)
}

/// Record where a partner is reached over the network.
pub(crate) fn set_address(state_dir: &Path, id: &str, host: &str, port: u16) -> PeerResult<()> {
    let mut partner = find_partner(state_dir, id)?;
    partner.host = host.to_string();
    partner.port = port;
    save_partner(state_dir, partner)
}

// --- Client side ---

/// A paired device, and its folder once a sync has opened it.
pub struct RemoteFolder {
    io: FrameIo,
    id: String,
    /// Set when a copy was stopped halfway, which leaves the conversation out of step.
    broken: bool,
}

impl RemoteFolder {
    /// Connect to a partner at its last address, or wherever discovery
    /// finds it now.
    pub fn connect(
        state_dir: &Path,
        partner_id: &str,
        template: &PeerClientConfig,
    ) -> PeerResult<Self> {
        let partner = find_partner(state_dir, partner_id)?;
        let attempt = |host: &str, port: u16| -> PeerResult<Self> {
            let mut config = template.clone();
            config.host = host.to_string();
            config.port = port;
            if let Some(fingerprint) = &partner.fingerprint {
                config.tls = Some(ServerCheck::Fingerprint(fingerprint.clone()));
            }
            Self::authenticate(config, &partner)
        };
        // A cable is faster than the network, so it is tried first.
        for port in usb::ports() {
            if let Ok(remote) = attempt("127.0.0.1", port) {
                usb::note_route(partner_id, true);
                return Ok(remote);
            }
        }
        usb::note_route(partner_id, false);
        let first_error = match attempt(&partner.host, partner.port) {
            Ok(remote) => return Ok(remote),
            Err(err) => err,
        };
        let found = discover_peers(
            Duration::from_secs(2),
            DEFAULT_DISCOVERY_PORT,
            "255.255.255.255",
        )
        .unwrap_or_default();
        for peer in found {
            if let Ok(remote) = attempt(&peer.host, peer.tcp_port) {
                let mut moved = partner.clone();
                moved.host = peer.host;
                moved.port = peer.tcp_port;
                save_partner(state_dir, moved)?;
                return Ok(remote);
            }
        }
        Err(first_error)
    }

    fn authenticate(config: PeerClientConfig, partner: &Partner) -> PeerResult<Self> {
        let client = PeerClient::new(config);
        let mut io = client.open()?;
        // Check identity before handing over the token.
        if client.server_node_id().as_deref() != Some(partner.id.as_str()) {
            return Err(PeerError::Authentication(format!(
                "{} is not at that address",
                partner.name
            )));
        }
        io.send_msg(&json!({
            "type": "auth",
            "device_id": partner.device_id,
            "token": partner.token,
        }))?;
        if msg_type(&io.recv_msg()?) != "auth_ok" {
            return Err(PeerError::Authentication(format!(
                "{} no longer accepts this device; pair again",
                partner.name
            )));
        }
        Ok(RemoteFolder {
            io,
            id: partner.id.clone(),
            broken: false,
        })
    }

    /// Tell the other device the rules it has with this one, and take in its own. Returns
    /// whether anything changed here.
    pub fn compare_rules(&mut self, state_dir: &Path) -> PeerResult<bool> {
        let notes = rules::notes_for(state_dir, &self.id)?;
        self.io
            .send_msg(&json!({"type": "rules", "rules": notes}))?;
        let reply = self.io.recv_msg()?;
        if msg_type(&reply) != "rules" {
            return Err(PeerError::Protocol(msg_str(&reply, "reason").to_string()));
        }
        let notes = serde_json::from_value(reply["rules"].clone())?;
        rules::merge_notes(state_dir, &self.id, notes)
    }

    /// Tell the other device what changed here (`mine`), and learn what changed there, by
    /// rule. A version that cannot say refuses. Listing its folders can take it up to
    /// `patience` between signs of life.
    pub(crate) fn exchange_changes(
        &mut self,
        exclusions: &[String],
        mine: &[Changes],
        patience: Duration,
    ) -> PeerResult<Vec<Changes>> {
        self.io.set_read_timeout(patience.max(SIGN_OF_LIFE * 3));
        self.io
            .send_msg(&json!({"type": "changes", "ignored": exclusions, "mine": mine}))?;
        let reply = self.recv_when_done()?;
        if msg_type(&reply) != "changes" {
            return Err(PeerError::Protocol(msg_str(&reply, "reason").to_string()));
        }
        Ok(serde_json::from_value(reply["rules"].clone())?)
    }

    /// The answer to something that can take the other device a while.
    fn recv_when_done(&mut self) -> PeerResult<Value> {
        loop {
            let reply = self.io.recv_msg()?;
            if msg_type(&reply) != "working" {
                return Ok(reply);
            }
        }
    }

    fn expect_ok(&mut self) -> PeerResult<()> {
        let reply = self.io.recv_msg()?;
        check_result(&reply)
    }
}

fn check_result(reply: &Value) -> PeerResult<()> {
    match msg_type(reply) {
        "file_result" if reply.get("ok").and_then(Value::as_bool) == Some(true) => Ok(()),
        "file_result" => Err(PeerError::Integrity(msg_str(reply, "detail").to_string())),
        "error" => Err(PeerError::Protocol(msg_str(reply, "reason").to_string())),
        other => Err(PeerError::Protocol(format!("unexpected reply {other:?}"))),
    }
}

impl Folder for RemoteFolder {
    fn id(&self) -> &str {
        &self.id
    }

    fn open(&mut self, link: &Link) -> PeerResult<Opened> {
        self.io.send_msg(&json!({
            "type": "folder_open",
            "rule": link.id,
            "way": link.way,
        }))?;
        let reply = self.recv_when_done()?;
        if msg_type(&reply) != "folder_opened" {
            return Err(PeerError::Protocol(msg_str(&reply, "reason").to_string()));
        }
        let manifest: Manifest = serde_json::from_value(reply["manifest"].clone())?;
        validate_peer_manifest(&manifest)?;
        let base: StoredBase = serde_json::from_value(reply["base"].clone())?;
        Ok(Opened {
            files: manifest,
            base,
        })
    }

    fn fetch(
        &mut self,
        entry: &FileEntry,
        destination: &Path,
        transfer: &mut Transfer<'_>,
    ) -> PeerResult<()> {
        let sidecar = sidecar_for(destination);
        let offset = resume_offset(destination, &sidecar, &entry.path, entry.size, &entry.hash);
        write_sidecar(&sidecar, &entry.path, entry.size, &entry.hash, offset)?;
        self.io
            .send_msg(&json!({"type": "folder_get", "entry": entry, "offset": offset}))?;
        let received = receive_chunks(&mut self.io, entry, destination, offset, Some(transfer));
        if matches!(received, Err(PeerError::Cancelled(_))) {
            // The other device is still sending the rest of the file.
            self.broken = true;
        }
        received?;
        let _ = fs::remove_file(sidecar);
        Ok(())
    }

    fn put(
        &mut self,
        entry: &FileEntry,
        source: &Path,
        transfer: &mut Transfer<'_>,
    ) -> PeerResult<()> {
        // Open before announcing, so a local read error leaves the
        // conversation in step.
        let mut file = File::open(source)?;
        self.io
            .send_msg(&json!({"type": "folder_put", "entry": entry}))?;
        let reply = self.io.recv_msg()?;
        if msg_type(&reply) != "ready" {
            return check_result(&reply);
        }
        let offset = msg_u64(&reply, "offset").unwrap_or(0);
        let sent = send_chunks(&mut self.io, &mut file, entry, offset, Some(transfer));
        if matches!(sent, Err(PeerError::Cancelled(_))) {
            // The other device answers that it did not get the whole file.
            let _ = self.io.recv_msg()?;
        }
        sent?;
        self.expect_ok()
    }

    fn remove(&mut self, entry: &FileEntry) -> PeerResult<()> {
        self.io
            .send_msg(&json!({"type": "folder_remove", "entry": entry}))?;
        self.expect_ok()
    }

    fn rename(&mut self, from: &str, to: &str, hash: &str) -> PeerResult<()> {
        self.io.send_msg(&json!({
            "type": "folder_rename",
            "path": from,
            "to": to,
            "hash": hash,
        }))?;
        self.expect_ok()
    }

    fn save(&mut self, _link: &Link, base: &LinkBase) -> PeerResult<()> {
        if self.broken {
            // This side's record is enough; the newer of the two is used next time.
            return Ok(());
        }
        self.io
            .send_msg(&json!({"type": "folder_save", "base": base}))?;
        self.expect_ok()?;
        self.io.send_msg(&json!({"type": "folder_close"}))
    }
}

fn sidecar_for(part: &Path) -> PathBuf {
    let mut name = part.as_os_str().to_owned();
    name.push(".json");
    PathBuf::from(name)
}

fn send_chunks(
    io: &mut FrameIo,
    file: &mut File,
    entry: &FileEntry,
    offset: u64,
    mut transfer: Option<&mut Transfer<'_>>,
) -> PeerResult<()> {
    file.seek(SeekFrom::Start(offset))?;
    let mut sent = offset;
    let mut buffer = vec![0u8; NETWORK_CHUNK_SIZE];
    if let Some(transfer) = transfer.as_deref_mut() {
        (transfer.moved)(offset);
    }
    while sent < entry.size {
        if transfer.as_deref().is_some_and(|t| t.cancel.is_cancelled()) {
            io.send_msg(&json!({"type": "file_result", "ok": false, "detail": "stopped"}))?;
            return Err(stopped(entry));
        }
        let wanted = (entry.size - sent).min(NETWORK_CHUNK_SIZE as u64) as usize;
        let read = file.read(&mut buffer[..wanted])?;
        if read == 0 {
            break; // Shrank while sending; verification will fail.
        }
        io.send_chunk(&entry.path, sent, &buffer[..read])?;
        sent += read as u64;
        if let Some(transfer) = transfer.as_deref_mut() {
            (transfer.moved)(read as u64);
        }
    }
    io.send_msg(&json!({"type": "file_end"}))
}

fn stopped(entry: &FileEntry) -> PeerError {
    PeerError::Cancelled(format!("stopped while copying {}", entry.path))
}

/// Append chunks to `part` until `file_end`, then verify it.
fn receive_chunks(
    io: &mut FrameIo,
    entry: &FileEntry,
    part: &Path,
    offset: u64,
    transfer: Option<&mut Transfer<'_>>,
) -> PeerResult<()> {
    if let Some(parent) = part.parent() {
        fs::create_dir_all(parent)?;
    }
    let mut file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(part)?;
    file.set_len(offset)?;
    // Hashed while it arrives, so the file is not read again at the end.
    let mut hasher = blake3::Hasher::new();
    let mut kept = (&file).take(offset);
    std::io::copy(&mut kept, &mut hasher)?;
    file.seek(SeekFrom::Start(offset))?;
    let mut received = offset;
    let outcome = write_chunks(io, entry, &mut file, &mut hasher, &mut received, transfer);
    // Whatever arrived is recorded, so the next try continues from here.
    let recorded = file.sync_all().map_err(PeerError::from).and_then(|()| {
        write_sidecar(
            &sidecar_for(part),
            &entry.path,
            entry.size,
            &entry.hash,
            received,
        )
        .map_err(PeerError::from)
    });
    drop(file);
    outcome?;
    recorded?;
    if received != entry.size || hasher.finalize().to_hex().as_str() != entry.hash {
        let _ = fs::remove_file(part);
        let _ = fs::remove_file(sidecar_for(part));
        return Err(PeerError::Integrity(format!(
            "{} changed or was damaged in transit",
            entry.path
        )));
    }
    Ok(())
}

/// Write the chunks that arrive until `file_end`.
fn write_chunks(
    io: &mut FrameIo,
    entry: &FileEntry,
    file: &mut File,
    hasher: &mut blake3::Hasher,
    received: &mut u64,
    mut transfer: Option<&mut Transfer<'_>>,
) -> PeerResult<()> {
    let mut saved = *received;
    if let Some(transfer) = transfer.as_deref_mut() {
        (transfer.moved)(*received);
    }
    loop {
        if transfer.as_deref().is_some_and(|t| t.cancel.is_cancelled()) {
            return Err(stopped(entry));
        }
        let message = io.recv_msg()?;
        match msg_type(&message) {
            "chunk" => {
                let length = msg_u64(&message, "length")
                    .ok_or_else(|| PeerError::Protocol("chunk without a length".to_string()))?;
                let data = io.recv_chunk_data(length)?;
                if msg_u64(&message, "offset") != Some(*received)
                    || *received + data.len() as u64 > entry.size
                {
                    return Err(PeerError::Protocol(format!(
                        "unexpected data while receiving {}",
                        entry.path
                    )));
                }
                file.write_all(&data)?;
                hasher.update(&data);
                *received += data.len() as u64;
                if let Some(transfer) = transfer.as_deref_mut() {
                    (transfer.moved)(data.len() as u64);
                }
                // Syncing to disk is slow, so it is only done now and then.
                if *received - saved >= CHECKPOINT_BYTES {
                    file.sync_all()?;
                    saved = *received;
                }
            }
            "file_end" => return Ok(()),
            // The sender could not provide the file.
            "file_result" => return check_result(&message),
            other => {
                return Err(PeerError::Protocol(format!(
                    "unexpected {other} mid-transfer"
                )))
            }
        }
    }
}

// --- Server side ---

/// The paired device behind an entry of the registry.
fn partner_of(state_dir: &Path, local_device_id: &str) -> PeerResult<Partner> {
    read_partners(state_dir)?
        .into_values()
        .find(|partner| partner.local_device_id == local_device_id)
        .ok_or_else(|| PeerError::Authentication("this device is no longer paired".to_string()))
}

/// Compare rules with the device that asks. Returns whether anything changed here.
pub(crate) fn serve_rules(
    state_dir: &Path,
    io: &mut FrameIo,
    local_device_id: &str,
    request: &Value,
) -> PeerResult<bool> {
    let partner = partner_of(state_dir, local_device_id)?;
    let notes = serde_json::from_value(request["rules"].clone())?;
    let changed = rules::merge_notes(state_dir, &partner.id, notes)?;
    let notes = rules::notes_for(state_dir, &partner.id)?;
    io.send_msg(&json!({"type": "rules", "rules": notes}))?;
    Ok(changed)
}

/// Tell the device that asks what changed here in the rules with it. Returns its id, and
/// what it said has changed there.
pub(crate) fn serve_changes(
    state_dir: &Path,
    io: &mut FrameIo,
    local_device_id: &str,
    request: &Value,
) -> PeerResult<(String, Option<Vec<Changes>>)> {
    let partner = partner_of(state_dir, local_device_id)?;
    let told = match request.get("mine") {
        Some(told) if !told.is_null() => Some(serde_json::from_value(told.clone())?),
        _ => None,
    };
    let ignored: Vec<String> = serde_json::from_value(request["ignored"].clone())?;
    let changes = with_signs_of_life(io, SIGN_OF_LIFE, || {
        changes_for(state_dir, &partner.id, &ignored)
    })?;
    io.send_msg(&json!({"type": "changes", "rules": changes}))?;
    Ok((partner.id, told))
}

/// Serve the folder of one rule, from `folder_open` to `folder_close`.
pub(crate) fn serve_folder(
    state_dir: &Path,
    io: &mut FrameIo,
    local_device_id: &str,
    request: &Value,
) -> PeerResult<()> {
    let partner = partner_of(state_dir, local_device_id)?;
    // Only a folder that was accepted for this very device.
    let rule = rules::find_rule(state_dir, msg_str(request, "rule"))
        .ok()
        .filter(|rule| rule.device == partner.id)
        .ok_or_else(|| PeerError::InvalidInput("this rule was removed".to_string()))?;
    rule.ensure_ready()?;
    let way: Way = serde_json::from_value(request["way"].clone())?;
    if way != *rule.way() {
        return Err(PeerError::InvalidInput(
            "this rule was changed just now; try again".to_string(),
        ));
    }
    rules::ensure_fits(state_dir, &rule)?;
    let link = Link { id: rule.id, way };
    let mut local = LocalFolder::device(Path::new(&rule.folder), state_dir)?;
    let opened = with_signs_of_life(io, SIGN_OF_LIFE, || local.open(&link))?;
    io.send_msg(&json!({
        "type": "folder_opened",
        "manifest": opened.files,
        "base": opened.base,
    }))?;
    loop {
        let message = io.recv_msg()?;
        let outcome = match msg_type(&message) {
            "folder_close" => return Ok(()),
            "folder_get" => {
                serve_get(&local, io, &message)?;
                continue;
            }
            "folder_put" => serve_put(&local, io, &message),
            "folder_remove" => entry_of(&message).and_then(|entry| local.remove(&entry)),
            "folder_rename" => local.rename(
                msg_str(&message, "path"),
                msg_str(&message, "to"),
                msg_str(&message, "hash"),
            ),
            "folder_save" => serde_json::from_value::<LinkBase>(message["base"].clone())
                .map_err(PeerError::from)
                .and_then(|base| local.save(&link, &base)),
            other => {
                return Err(PeerError::Protocol(format!("unexpected {other}")));
            }
        };
        match outcome {
            Ok(()) => io.send_msg(&json!({"type": "file_result", "ok": true}))?,
            Err(err @ PeerError::Protocol(_)) => return Err(err),
            Err(err) => send_failure(io, &err)?,
        }
    }
}

/// List the folder, telling the other device now and then that it is not forgotten.
fn with_signs_of_life<T: Send>(
    io: &mut FrameIo,
    every: Duration,
    work: impl FnOnce() -> PeerResult<T> + Send,
) -> PeerResult<T> {
    std::thread::scope(|scope| {
        let (done, listed) = std::sync::mpsc::channel();
        scope.spawn(move || {
            let _ = done.send(work());
        });
        loop {
            match listed.recv_timeout(every) {
                Ok(result) => return result,
                Err(RecvTimeoutError::Timeout) => io.send_msg(&json!({"type": "working"}))?,
                Err(RecvTimeoutError::Disconnected) => {
                    return Err(PeerError::Protocol("listing the folder failed".to_string()))
                }
            }
        }
    })
}

fn send_failure(io: &mut FrameIo, err: &PeerError) -> PeerResult<()> {
    io.send_msg(&json!({
        "type": "file_result",
        "ok": false,
        "detail": err.to_string(),
    }))
}

fn entry_of(message: &Value) -> PeerResult<FileEntry> {
    Ok(serde_json::from_value(message["entry"].clone())?)
}

fn serve_get(local: &LocalFolder, io: &mut FrameIo, message: &Value) -> PeerResult<()> {
    let opened = entry_of(message).and_then(|entry| {
        let file = File::open(local.path_of(&entry.path)?)?;
        Ok((entry, file))
    });
    match opened {
        Ok((entry, mut file)) => {
            let offset = msg_u64(message, "offset").unwrap_or(0).min(entry.size);
            send_chunks(io, &mut file, &entry, offset, None)
        }
        Err(err) => send_failure(io, &err),
    }
}

fn serve_put(local: &LocalFolder, io: &mut FrameIo, message: &Value) -> PeerResult<()> {
    let entry = entry_of(message)?;
    local.path_of(&entry.path)?;
    crate::storage::ensure_free_space(local.root(), entry.size)?;
    let (part, _) = local.staging(&entry.path);
    let sidecar = sidecar_for(&part);
    if let Some(parent) = part.parent() {
        fs::create_dir_all(parent)?;
    }
    let offset = resume_offset(&part, &sidecar, &entry.path, entry.size, &entry.hash);
    write_sidecar(&sidecar, &entry.path, entry.size, &entry.hash, offset)?;
    io.send_msg(&json!({"type": "ready", "offset": offset}))?;
    receive_chunks(io, &entry, &part, offset, None)?;
    local.install(&entry, &part)?;
    let _ = fs::remove_file(sidecar);
    Ok(())
}
