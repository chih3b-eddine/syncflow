//! Network peer sync: discovery, pairing, authenticated transfer.
//!
//! Rust port of `syncflow_engine/network.py` (+ the device registry from
//! `devices.py`), implementing plan Scenario D's local-Wi-Fi path (§2,
//! §8): two SyncFlow endpoints discover each other by UDP broadcast, pair
//! with a short code (exchanged out of band, like the QR flow in §8.3),
//! then run the same backup/mirror/two-way semantics as local sync over a
//! TCP protocol. Planning is shared with local sync ([`crate::plan`]);
//! the server holds the checkpoint/journal/history for the relationship,
//! exactly as in the Python reference:
//!
//! 1. `hello` / `hello_ack` — protocol version and server identity.
//! 2. `auth` with a pairing token (verified against the salted hash in the
//!    device registry) or `pair` with the short code, which registers the
//!    device and returns a token exactly once.
//! 3. `sync_request` with the client's manifest; the server scans its
//!    root, diffs against the last verified checkpoint for that device,
//!    and returns the plan. Files then flow in whichever direction the
//!    plan requires, in chunks, resuming from staging `.part` offsets,
//!    hash-verified before atomic rename — the same rules as
//!    [`crate::sync`].
//! 4. `sync_complete` with per-file results. The server advances the
//!    checkpoint and writes journal/history only on a fully successful
//!    run.
//!
//! Discovery is never authentication (§8.3): an unauthenticated peer can
//! learn that a SyncFlow device exists, nothing more.
//!
//! # Wire compatibility with the Python reference
//!
//! Framing (4-byte big-endian length + JSON header, chunk payloads as raw
//! bytes after their header) and every message shape are identical to
//! `network.py`, so discovery, pairing and token authentication
//! interoperate with a Python peer. File sync does **not** interoperate
//! today, for the pre-existing reason documented in `crates/README.md`:
//! the Python prototype hashes content with BLAKE2b-256 while this engine
//! uses BLAKE3, and hashes are never compared across algorithms. A Rust
//! server therefore rejects a `sync_request` whose manifest declares a
//! different `hash_algorithm` with a clear protocol error (the Python
//! server does not check, so a Rust client syncing to Python gets
//! per-file integrity failures and an untouched destination instead —
//! never silent corruption). The `hash_algorithm` field this module adds
//! to `hello`/`hello_ack`/`announce` is ignored by Python peers and lets
//! Rust peers fail fast, before a pairing code or token is sent.
//!
//! Token storage also differs deliberately: Python stores
//! `SHA-256(salt:token)`; this module stores a BLAKE3 key-derivation
//! hash (see [`hash_token`]). Tokens themselves are opaque on the wire,
//! so pairing/auth inter operate, but a `devices.json` registry written
//! by one implementation cannot verify tokens issued by the other.
//!
//! # TLS
//!
//! Optional, via rustls; see [`crate::tls`].

use crate::storage::ensure_free_space;
use crate::tls::{self, Stream};
use crate::{folder, folder_net};
use std::collections::BTreeMap;
use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::net::{IpAddr, TcpListener, TcpStream, ToSocketAddrs, UdpSocket};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::error::Error as EngineError;
use crate::hash::{hash_file, HASH_ALGORITHM};
use crate::model::{
    ActionKind, ActionResult, ActionStatus, Direction, Manifest, PlanAction, SyncMode, SyncPlan,
};
use crate::plan::{build_plan, detect_renames};
use crate::scan::ROOT_METADATA_DIRS;
use crate::sync::{self, LocalEndpoint};
use crate::transfer::{
    move_into_place, preserve_file, resume_offset, staging_paths, write_sidecar,
};
use crate::util;

/// Wire protocol version, identical to the Python reference.
pub const PROTOCOL_VERSION: u32 = 1;
/// Default TCP port for peer sync.
pub const DEFAULT_PEER_PORT: u16 = 49320;
/// Default UDP port for discovery probes/announcements.
pub const DEFAULT_DISCOVERY_PORT: u16 = 49321;
/// Chunk payload size for file transfer, identical to the Python
/// reference (256 KiB; local transfers use 1 MiB staging chunks).
pub const NETWORK_CHUNK_SIZE: usize = 256 * 1024;

/// Upper bound on a JSON protocol header (a manifest can be large).
const MAX_HEADER_BYTES: u32 = 64 * 1024 * 1024;
/// Upper bound on one chunk payload. The reference sender uses
/// [`NETWORK_CHUNK_SIZE`]; this cap only stops a peer from making us
/// allocate unbounded memory for a single chunk.
const MAX_CHUNK_BYTES: u64 = 8 * 1024 * 1024;

/// Everything that can go wrong in peer sync. Mirrors the Python
/// `PeerError` / `AuthenticationError` / `PairingError` split, plus the
/// engine's own error kinds so callers can react differently to e.g.
/// integrity failures.
#[derive(Debug)]
pub enum PeerError {
    /// Filesystem failure (open/read/write/rename/...).
    Io(std::io::Error),
    /// Portable metadata could not be parsed or serialized as JSON.
    Json(serde_json::Error),
    /// Transferred content did not match its expected hash; the
    /// destination is left untouched.
    Integrity(String),
    /// Caller (or peer) supplied something invalid: unknown mode, a path
    /// escaping its endpoint root, ...
    InvalidInput(String),
    /// The peer rejected our credentials (or we rejected theirs).
    Authentication(String),
    /// Pairing failed, e.g. wrong code or pairing not offered.
    Pairing(String),
    /// Wire-protocol failure: closed connection, unexpected message,
    /// unsupported protocol/hash algorithm, oversized header, ...
    Protocol(String),
    /// TLS setup failed (bad certificate or key). Never a silent
    /// plaintext fallback.
    Tls(String),
    /// The local sync was cancelled (see `crate::control`).
    Cancelled(String),
    /// Another writer holds the destination lease (see `crate::lease`).
    LeaseHeld(String),
}

/// Convenience result alias for peer operations.
pub type PeerResult<T> = Result<T, PeerError>;

impl fmt::Display for PeerError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            PeerError::Io(err) => write!(f, "io error: {err}"),
            PeerError::Json(err) => write!(f, "json error: {err}"),
            PeerError::Integrity(message) => write!(f, "integrity error: {message}"),
            PeerError::InvalidInput(message) => write!(f, "invalid input: {message}"),
            PeerError::Authentication(message) => {
                write!(f, "authentication error: {message}")
            }
            PeerError::Pairing(message) => write!(f, "pairing error: {message}"),
            PeerError::Protocol(message) => write!(f, "peer protocol error: {message}"),
            PeerError::Tls(message) => write!(f, "TLS error: {message}"),
            PeerError::Cancelled(message) => write!(f, "cancelled: {message}"),
            PeerError::LeaseHeld(message) => write!(f, "lease held: {message}"),
        }
    }
}

impl std::error::Error for PeerError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            PeerError::Io(err) => Some(err),
            PeerError::Json(err) => Some(err),
            _ => None,
        }
    }
}

impl From<std::io::Error> for PeerError {
    fn from(err: std::io::Error) -> Self {
        PeerError::Io(err)
    }
}

impl From<serde_json::Error> for PeerError {
    fn from(err: serde_json::Error) -> Self {
        PeerError::Json(err)
    }
}

impl From<EngineError> for PeerError {
    fn from(err: EngineError) -> Self {
        match err {
            EngineError::Io(err) => PeerError::Io(err),
            EngineError::Json(err) => PeerError::Json(err),
            EngineError::Integrity(message) => PeerError::Integrity(message),
            EngineError::InvalidInput(message) => PeerError::InvalidInput(message),
            EngineError::Cancelled(message) => PeerError::Cancelled(message),
            EngineError::LeaseHeld(message) => PeerError::LeaseHeld(message),
        }
    }
}

/// TLS settings for a peer connection; see [`crate::tls`]. Supplying this
/// requires encryption: there is never a plaintext fallback.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PeerTlsConfig {
    /// PEM certificate file (server side).
    pub cert_file: Option<PathBuf>,
    /// PEM private-key file (server side).
    pub key_file: Option<PathBuf>,
    /// PEM CA file to verify the server against (client side), e.g. a
    /// self-signed certificate pinned at pairing time.
    pub ca_file: Option<PathBuf>,
    /// Disable certificate verification (encryption without
    /// authentication). Only ever for testing, never a default;
    pub insecure: bool,
    /// Accept only the certificate with this fingerprint.
    pub fingerprint: Option<String>,
}

/// A progress event, mirroring the Python progress dicts
/// (`{"event": "sending", "path": ..., "sent": ..., "size": ...}` etc.).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PeerEvent {
    /// `paired` | `plan` | `action` | `sending` | `receiving`.
    pub event: String,
    pub path: Option<String>,
    pub status: Option<String>,
    pub device: Option<String>,
    pub received: Option<u64>,
    pub sent: Option<u64>,
    pub size: Option<u64>,
}

impl PeerEvent {
    fn new(event: &str) -> Self {
        PeerEvent {
            event: event.to_string(),
            ..PeerEvent::default()
        }
    }
}

/// Progress callback for server/client operations.
pub type ProgressCallback = Arc<dyn Fn(PeerEvent) + Send + Sync>;

fn emit(progress: &Option<ProgressCallback>, event: PeerEvent) {
    if let Some(callback) = progress {
        callback(event);
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    // A poisoned lock means another thread panicked while holding it; the
    // guarded state (registry handle, pairing code, sync serialization)
    // is still usable, and wedging peer sync forever would be worse.
    mutex.lock().unwrap_or_else(|err| err.into_inner())
}

// ---------------------------------------------------------------------------
// Randomness, pairing codes, token hashing
// ---------------------------------------------------------------------------

/// Bytes from the operating system's CSPRNG. Tokens, salts and pairing
/// codes must come from here — never from `util::generate_uuid_v4`,
/// which is an identifier generator, not a cryptographic source.
fn secure_random_bytes(count: usize) -> PeerResult<Vec<u8>> {
    #[cfg(unix)]
    {
        let mut file = File::open("/dev/urandom")?;
        let mut bytes = vec![0u8; count];
        file.read_exact(&mut bytes)?;
        Ok(bytes)
    }
    #[cfg(not(unix))]
    {
        let _ = count;
        Err(PeerError::InvalidInput(
            "secure randomness is not available on this platform in the \
             std-only engine; pairing/token generation needs the platform \
             key store or a getrandom-backed adapter"
                .to_string(),
        ))
    }
}

fn hex_encode(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// A short human-typable pairing code, e.g. `483-920` (Python
/// `generate_pairing_code`). Rejection sampling avoids modulo bias.
pub fn generate_pairing_code() -> PeerResult<String> {
    let threshold = (u32::MAX / 1_000_000) * 1_000_000;
    loop {
        let bytes = secure_random_bytes(4)?;
        let value = u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
        if value < threshold {
            let digits = format!("{:06}", value % 1_000_000);
            return Ok(format!("{}-{}", &digits[..3], &digits[3..]));
        }
    }
}

/// Constant-time equality for secrets of (public) fixed length. Length
/// itself is not secret here, matching `hmac.compare_digest` semantics.
fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

/// Compare pairing codes ignoring formatting, in constant time (Python
/// `pairing_codes_match`). An empty code never matches — a small
/// hardening over the reference, where two empty codes would compare
/// equal.
pub fn pairing_codes_match(expected: &str, presented: &str) -> bool {
    let normalize =
        |code: &str| -> String { code.chars().filter(|ch| ch.is_ascii_digit()).collect() };
    let expected = normalize(expected);
    let presented = normalize(presented);
    if expected.is_empty() || presented.is_empty() {
        return false;
    }
    constant_time_eq(expected.as_bytes(), presented.as_bytes())
}

/// Salted token hash stored in the device registry; the plaintext token
/// is never stored server-side. This is BLAKE3 in key-derivation mode
/// with a SyncFlow-specific context string (domain separation), where
/// the Python reference uses `SHA-256("{salt}:{token}")`. The two
/// registries are therefore not interchangeable, even though tokens on
/// the wire are opaque and pairing/auth interoperate.
fn hash_token(salt: &str, token: &str) -> String {
    let material = format!("{salt}:{token}");
    hex_encode(&blake3::derive_key(
        "syncflow 2026 pairing token v1",
        material.as_bytes(),
    ))
}

// ---------------------------------------------------------------------------
// Device registry (devices.py) and client-side peer credentials
// ---------------------------------------------------------------------------

/// Trust status of a known device (plan §3.1, §8.3, §14).
pub const TRUST_TRUSTED: &str = "trusted";
pub const TRUST_PENDING: &str = "pending";
pub const TRUST_REVOKED: &str = "revoked";

/// A known peer device and its trust status. JSON shape matches the
/// Python registry exactly; `token_salt`/`token_hash` hold only the
/// salted hash, never the token.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Device {
    pub id: String,
    pub name: String,
    #[serde(default = "default_platform")]
    pub platform: String,
    #[serde(default = "default_trust")]
    pub trust: String,
    #[serde(default)]
    pub created_at: String,
    #[serde(default)]
    pub last_seen_at: Option<String>,
    #[serde(default)]
    pub token_salt: Option<String>,
    #[serde(default)]
    pub token_hash: Option<String>,
}

fn default_platform() -> String {
    "unknown".to_string()
}

fn default_trust() -> String {
    TRUST_PENDING.to_string()
}

/// Resolve the per-device state directory, creating it if needed:
/// `override_dir`, else `$SYNCFLOW_HOME`, else `~/.syncflow` (Python
/// `default_state_dir`). Device-local state lives here; secrets are
/// never written into library metadata on the SSD (plan §6.4).
pub fn default_state_dir(override_dir: Option<&Path>) -> PeerResult<PathBuf> {
    let path = if let Some(dir) = override_dir {
        expand_tilde(dir)?
    } else if let Ok(home) = std::env::var("SYNCFLOW_HOME") {
        if home.is_empty() {
            home_dir()?.join(".syncflow")
        } else {
            expand_tilde(Path::new(&home))?
        }
    } else {
        home_dir()?.join(".syncflow")
    };
    fs::create_dir_all(&path)?;
    Ok(path)
}

/// Expand a leading `~` / `~/` against `$HOME`, like the Python
/// reference's `Path.expanduser()` on the override and on
/// `$SYNCFLOW_HOME`. `~user` forms are left untouched.
fn expand_tilde(path: &Path) -> PeerResult<PathBuf> {
    let text = path.to_string_lossy();
    if text == "~" {
        return home_dir();
    }
    if let Some(rest) = text.strip_prefix("~/") {
        return Ok(home_dir()?.join(rest));
    }
    Ok(path.to_path_buf())
}

fn home_dir() -> PeerResult<PathBuf> {
    std::env::var_os("HOME")
        .filter(|home| !home.is_empty())
        .map(PathBuf::from)
        .ok_or_else(|| {
            PeerError::InvalidInput(
                "cannot resolve state directory: pass one explicitly or set \
                 SYNCFLOW_HOME/HOME"
                    .to_string(),
            )
        })
}

/// JSON-backed device registry in the state directory (`devices.json`).
/// Like the Python registry it loads/saves the file on every operation,
/// so a second handle (or process) revoking a device takes effect for a
/// running server on the next authentication.
#[derive(Debug, Clone)]
pub struct DeviceRegistry {
    state_dir: PathBuf,
}

impl DeviceRegistry {
    pub fn new(state_dir: impl Into<PathBuf>) -> Self {
        DeviceRegistry {
            state_dir: state_dir.into(),
        }
    }

    pub fn state_dir(&self) -> &Path {
        &self.state_dir
    }

    fn path(&self) -> PathBuf {
        self.state_dir.join("devices.json")
    }

    fn load(&self) -> PeerResult<Vec<Device>> {
        let path = self.path();
        if !path.is_file() {
            return Ok(Vec::new());
        }
        let text = fs::read_to_string(&path)?;
        Ok(serde_json::from_str(&text)?)
    }

    fn save(&self, devices: &[Device]) -> PeerResult<()> {
        fs::create_dir_all(&self.state_dir)?;
        util::write_json_atomic(&self.path(), &devices)?;
        Ok(())
    }

    fn replace(&self, device: &Device) -> PeerResult<()> {
        let devices: Vec<Device> = self
            .load()?
            .into_iter()
            .map(|existing| {
                if existing.id == device.id {
                    device.clone()
                } else {
                    existing
                }
            })
            .collect();
        self.save(&devices)
    }

    /// Register a device (default trust: pending until paired).
    pub fn register(&self, name: &str, platform: &str) -> PeerResult<Device> {
        self.register_with_trust(name, platform, TRUST_PENDING)
    }

    pub fn register_with_trust(
        &self,
        name: &str,
        platform: &str,
        trust: &str,
    ) -> PeerResult<Device> {
        let mut devices = self.load()?;
        let device = Device {
            id: util::generate_uuid_v4(),
            name: name.to_string(),
            platform: platform.to_string(),
            trust: trust.to_string(),
            created_at: util::utc_now_iso(),
            last_seen_at: None,
            token_salt: None,
            token_hash: None,
        };
        devices.push(device.clone());
        self.save(&devices)?;
        Ok(device)
    }

    pub fn list(&self) -> PeerResult<Vec<Device>> {
        self.load()
    }

    /// Look up by exact id, exact name, or unique id prefix.
    pub fn get(&self, id_or_name: &str) -> PeerResult<Device> {
        let devices = self.load()?;
        for device in &devices {
            if device.id == id_or_name || device.name == id_or_name {
                return Ok(device.clone());
            }
        }
        let matches: Vec<&Device> = devices
            .iter()
            .filter(|device| device.id.starts_with(id_or_name))
            .collect();
        if matches.len() == 1 {
            return Ok(matches[0].clone());
        }
        Err(PeerError::InvalidInput(format!(
            "no device matching {id_or_name:?}"
        )))
    }

    pub fn rename(&self, id_or_name: &str, new_name: &str) -> PeerResult<Device> {
        let mut device = self.get(id_or_name)?;
        device.name = new_name.to_string();
        self.replace(&device)?;
        Ok(device)
    }

    /// Revoke trust and invalidate the device's pairing token.
    pub fn revoke(&self, id_or_name: &str) -> PeerResult<Device> {
        let mut device = self.get(id_or_name)?;
        device.trust = TRUST_REVOKED.to_string();
        device.token_salt = None;
        device.token_hash = None;
        self.replace(&device)?;
        Ok(device)
    }

    /// Issue a fresh pairing token; only its salted hash is stored.
    /// Returns the plaintext token exactly once, for delivery to the
    /// paired device over the pairing channel.
    pub fn issue_token(&self, device_id: &str) -> PeerResult<String> {
        let mut device = self.get(device_id)?;
        let token = hex_encode(&secure_random_bytes(32)?);
        let salt = hex_encode(&secure_random_bytes(16)?);
        device.token_hash = Some(hash_token(&salt, &token));
        device.token_salt = Some(salt);
        device.trust = TRUST_TRUSTED.to_string();
        device.last_seen_at = Some(util::utc_now_iso());
        self.replace(&device)?;
        Ok(token)
    }

    /// Constant-time check of a presented token for a trusted device.
    /// Updates `last_seen_at` on success, like the Python registry.
    pub fn verify_token(&self, device_id: &str, token: &str) -> PeerResult<bool> {
        let mut device = match self.get(device_id) {
            Ok(device) => device,
            Err(_) => return Ok(false),
        };
        if device.trust != TRUST_TRUSTED {
            return Ok(false);
        }
        let (salt, stored_hash) = match (&device.token_salt, &device.token_hash) {
            (Some(salt), Some(hash)) => (salt.clone(), hash.clone()),
            _ => return Ok(false),
        };
        let candidate = hash_token(&salt, token);
        if !constant_time_eq(candidate.as_bytes(), stored_hash.as_bytes()) {
            return Ok(false);
        }
        device.last_seen_at = Some(util::utc_now_iso());
        self.replace(&device)?;
        Ok(true)
    }
}

/// Client-side credentials issued at pairing. In the native apps the
/// token belongs in Android Keystore / macOS Keychain; headlessly it is
/// kept in the state directory with `0600` permissions (Python
/// `save_peer_credentials`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PeerCredentials {
    pub host: String,
    pub port: u16,
    pub device_id: String,
    pub token: String,
    #[serde(default)]
    pub server_name: String,
    #[serde(default)]
    pub paired_at: String,
}

/// Store credentials issued at pairing in `peers.json` (mode `0600` on
/// Unix). Returns the file path.
pub fn save_peer_credentials(
    host: &str,
    port: u16,
    device_id: &str,
    token: &str,
    server_name: &str,
    state_dir: Option<&Path>,
) -> PeerResult<PathBuf> {
    let path = default_state_dir(state_dir)?.join("peers.json");
    let mut peers: BTreeMap<String, PeerCredentials> = if path.is_file() {
        serde_json::from_str(&fs::read_to_string(&path)?)?
    } else {
        BTreeMap::new()
    };
    peers.insert(
        format!("{host}:{port}"),
        PeerCredentials {
            host: host.to_string(),
            port,
            device_id: device_id.to_string(),
            token: token.to_string(),
            server_name: server_name.to_string(),
            paired_at: util::utc_now_iso(),
        },
    );
    util::write_json_atomic(&path, &peers)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600))?;
    }
    Ok(path)
}

/// Load previously saved credentials for `host:port`, if any.
pub fn load_peer_credentials(
    host: &str,
    port: u16,
    state_dir: Option<&Path>,
) -> PeerResult<Option<PeerCredentials>> {
    let path = default_state_dir(state_dir)?.join("peers.json");
    if !path.is_file() {
        return Ok(None);
    }
    let peers: BTreeMap<String, PeerCredentials> =
        serde_json::from_str(&fs::read_to_string(&path)?)?;
    Ok(peers.get(&format!("{host}:{port}")).cloned())
}

// ---------------------------------------------------------------------------
// Framing: 4-byte big-endian length + JSON header; chunk payloads follow
// their header as raw bytes. Identical to the Python `_FrameIO`.
// ---------------------------------------------------------------------------

pub(crate) struct FrameIo {
    stream: Box<dyn Stream>,
}

impl FrameIo {
    fn new(stream: Box<dyn Stream>) -> Self {
        FrameIo { stream }
    }

    pub(crate) fn send_msg(&mut self, message: &Value) -> PeerResult<()> {
        let payload = serde_json::to_vec(message)?;
        let length = u32::try_from(payload.len())
            .map_err(|_| PeerError::Protocol("protocol header too large to send".to_string()))?;
        self.stream
            .write_all(&length.to_be_bytes())
            .and_then(|()| self.stream.write_all(&payload))
            .and_then(|()| self.stream.flush())
            .map_err(|err| PeerError::Protocol(format!("connection closed by peer: {err}")))
    }

    pub(crate) fn send_chunk(&mut self, path: &str, offset: u64, data: &[u8]) -> PeerResult<()> {
        self.send_msg(&json!({
            "type": "chunk",
            "path": path,
            "offset": offset,
            "length": data.len(),
        }))?;
        self.stream
            .write_all(data)
            .and_then(|()| self.stream.flush())
            .map_err(|err| PeerError::Protocol(format!("connection closed by peer: {err}")))
    }

    fn recv_exact(&mut self, count: usize) -> PeerResult<Vec<u8>> {
        let mut buffer = vec![0u8; count];
        self.stream
            .read_exact(&mut buffer)
            .map_err(|err| PeerError::Protocol(format!("connection closed by peer: {err}")))?;
        Ok(buffer)
    }

    pub(crate) fn recv_msg(&mut self) -> PeerResult<Value> {
        let header = self.recv_exact(4)?;
        let length = u32::from_be_bytes([header[0], header[1], header[2], header[3]]);
        if length > MAX_HEADER_BYTES {
            return Err(PeerError::Protocol(format!(
                "oversized protocol header: {length} bytes"
            )));
        }
        let payload = self.recv_exact(length as usize)?;
        let message: Value = serde_json::from_slice(&payload)
            .map_err(|err| PeerError::Protocol(format!("invalid protocol header JSON: {err}")))?;
        if !message.is_object() {
            return Err(PeerError::Protocol(
                "protocol header is not a JSON object".to_string(),
            ));
        }
        Ok(message)
    }

    pub(crate) fn recv_chunk_data(&mut self, length: u64) -> PeerResult<Vec<u8>> {
        if length > MAX_CHUNK_BYTES {
            return Err(PeerError::Protocol(format!(
                "oversized chunk payload: {length} bytes"
            )));
        }
        self.recv_exact(length as usize)
    }
}

pub(crate) fn msg_type(message: &Value) -> &str {
    message.get("type").and_then(Value::as_str).unwrap_or("")
}

pub(crate) fn msg_str<'a>(message: &'a Value, key: &str) -> &'a str {
    message.get(key).and_then(Value::as_str).unwrap_or("")
}

pub(crate) fn msg_u64(message: &Value, key: &str) -> Option<u64> {
    message.get(key).and_then(Value::as_u64)
}

// ---------------------------------------------------------------------------
// Discovery (UDP broadcast; discovery is not authentication)
// ---------------------------------------------------------------------------

/// A peer found by discovery. This is a hint that a SyncFlow device
/// exists at `host:tcp_port` — it authenticates nothing (§8.3).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiscoveredPeer {
    pub name: String,
    pub host: String,
    pub tcp_port: u16,
    pub protocol: Option<u32>,
    /// Content hash algorithm the peer announced, when it announces one
    /// (Rust peers do; the Python reference does not).
    pub hash_algorithm: Option<String>,
}

fn parse_announce(data: &[u8], host: &str) -> Option<DiscoveredPeer> {
    let message: Value = serde_json::from_slice(data).ok()?;
    if msg_type(&message) != "announce" {
        return None;
    }
    let tcp_port = message
        .get("tcp_port")
        .and_then(Value::as_u64)
        .and_then(|port| u16::try_from(port).ok())
        .unwrap_or(DEFAULT_PEER_PORT);
    Some(DiscoveredPeer {
        name: message
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or("unknown")
            .to_string(),
        host: host.to_string(),
        tcp_port,
        protocol: message
            .get("protocol")
            .and_then(Value::as_u64)
            .and_then(|protocol| u32::try_from(protocol).ok()),
        hash_algorithm: message
            .get("hash_algorithm")
            .and_then(Value::as_str)
            .map(str::to_string),
    })
}

fn collect_peers(found: Vec<DiscoveredPeer>) -> Vec<DiscoveredPeer> {
    let mut peers: BTreeMap<(String, u16), DiscoveredPeer> = BTreeMap::new();
    for peer in found {
        peers.insert((peer.host.clone(), peer.tcp_port), peer);
    }
    let mut peers: Vec<DiscoveredPeer> = peers.into_values().collect();
    peers.sort_by(|a, b| {
        (a.name.as_str(), a.host.as_str()).cmp(&(b.name.as_str(), b.host.as_str()))
    });
    peers
}

/// Broadcast a discovery probe and collect announcements for `timeout`.
/// `target` can be a broadcast address (`255.255.255.255`), a specific
/// host (loopback in tests, a Tailscale IP remotely), matching the
/// Python `discover_peers`.
pub fn discover_peers(
    timeout: Duration,
    port: u16,
    target: &str,
) -> PeerResult<Vec<DiscoveredPeer>> {
    let socket = UdpSocket::bind("0.0.0.0:0")?;
    if target.ends_with(".255") {
        socket.set_broadcast(true)?;
    }
    let probe = serde_json::to_vec(&json!({
        "type": "discover",
        "protocol": PROTOCOL_VERSION,
    }))?;
    socket.send_to(&probe, format!("{target}:{port}"))?;

    let deadline = Instant::now() + timeout;
    let mut found: Vec<DiscoveredPeer> = Vec::new();
    let mut buffer = [0u8; 4096];
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            break;
        }
        socket.set_read_timeout(Some(remaining))?;
        match socket.recv_from(&mut buffer) {
            Ok((length, addr)) => {
                if let Some(peer) = parse_announce(&buffer[..length], &addr.ip().to_string()) {
                    found.push(peer);
                }
            }
            Err(err)
                if err.kind() == std::io::ErrorKind::WouldBlock
                    || err.kind() == std::io::ErrorKind::TimedOut =>
            {
                break;
            }
            Err(err) => return Err(PeerError::Io(err)),
        }
    }
    // Also ask Bonjour/mDNS when searching the whole LAN.
    if target == "255.255.255.255" {
        found.extend(browse_mdns(Duration::from_secs(1).min(timeout)));
    }
    Ok(collect_peers(found))
}

const MDNS_SERVICE: &str = "_syncflow._tcp.local.";

/// Best effort: any mDNS failure just means no extra peers.
fn browse_mdns(timeout: Duration) -> Vec<DiscoveredPeer> {
    let mut found = Vec::new();
    let Ok(daemon) = mdns_sd::ServiceDaemon::new() else {
        return found;
    };
    let Ok(events) = daemon.browse(MDNS_SERVICE) else {
        return found;
    };
    let deadline = Instant::now() + timeout;
    while let Ok(event) = events.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
        if let mdns_sd::ServiceEvent::ServiceResolved(info) = event {
            if let Some(address) = info.get_addresses_v4().into_iter().next() {
                found.push(DiscoveredPeer {
                    name: info
                        .get_property_val_str("name")
                        .unwrap_or("unknown")
                        .to_string(),
                    host: address.to_string(),
                    tcp_port: info.get_port(),
                    protocol: Some(PROTOCOL_VERSION),
                    hash_algorithm: info.get_property_val_str("hash").map(str::to_string),
                });
            }
        }
    }
    let _ = daemon.shutdown();
    found
}

/// Advertise over Bonjour/mDNS; dropping the daemon's handle is not
/// enough, so the responder shuts it down on stop.
fn advertise_mdns(name: &str, tcp_port: u16) -> Option<mdns_sd::ServiceDaemon> {
    let daemon = mdns_sd::ServiceDaemon::new().ok()?;
    let id = util::generate_uuid_v4();
    let properties = [("name", name), ("hash", HASH_ALGORITHM)];
    let info = mdns_sd::ServiceInfo::new(
        MDNS_SERVICE,
        &format!("syncflow-{}", &id[..8]),
        &format!("syncflow-{}.local.", &id[..8]),
        "",
        tcp_port,
        &properties[..],
    )
    .ok()?
    .enable_addr_auto();
    daemon.register(info).ok()?;
    Some(daemon)
}

/// Answers UDP discovery probes with this device's name and TCP port.
/// Dropping (or [`DiscoveryResponder::stop`]) ends the responder thread.
pub struct DiscoveryResponder {
    port: u16,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
    mdns: Option<mdns_sd::ServiceDaemon>,
}

impl std::fmt::Debug for DiscoveryResponder {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DiscoveryResponder")
            .field("port", &self.port)
            .finish_non_exhaustive()
    }
}

impl DiscoveryResponder {
    pub fn start(name: &str, tcp_port: u16, host: &str, udp_port: u16) -> PeerResult<Self> {
        let socket = UdpSocket::bind(format!("{host}:{udp_port}"))?;
        socket.set_read_timeout(Some(Duration::from_millis(200)))?;
        let port = socket.local_addr()?.port();
        let stop = Arc::new(AtomicBool::new(false));
        let thread_stop = Arc::clone(&stop);
        // Loopback-only responders stay off the network.
        let mdns = (host == "0.0.0.0")
            .then(|| advertise_mdns(name, tcp_port))
            .flatten();
        let name = name.to_string();
        let thread = thread::Builder::new()
            .name("syncflow-discovery".to_string())
            .spawn(move || {
                let reply = serde_json::to_vec(&json!({
                    "type": "announce",
                    "name": name,
                    "tcp_port": tcp_port,
                    "protocol": PROTOCOL_VERSION,
                    "hash_algorithm": HASH_ALGORITHM,
                }))
                .unwrap_or_default();
                let mut buffer = [0u8; 4096];
                while !thread_stop.load(Ordering::SeqCst) {
                    match socket.recv_from(&mut buffer) {
                        Ok((length, addr)) => {
                            let is_discover = serde_json::from_slice::<Value>(&buffer[..length])
                                .map(|message| msg_type(&message) == "discover")
                                .unwrap_or(false);
                            if is_discover {
                                let _ = socket.send_to(&reply, addr);
                            }
                        }
                        Err(err)
                            if err.kind() == std::io::ErrorKind::WouldBlock
                                || err.kind() == std::io::ErrorKind::TimedOut =>
                        {
                            continue;
                        }
                        Err(_) => return,
                    }
                }
            })?;
        Ok(DiscoveryResponder {
            port,
            stop,
            thread: Some(thread),
            mdns,
        })
    }

    /// The bound UDP port (useful when started with port 0).
    pub fn port(&self) -> u16 {
        self.port
    }

    pub fn stop(&mut self) {
        if let Some(daemon) = self.mdns.take() {
            let _ = daemon.shutdown();
        }
        self.stop.store(true, Ordering::SeqCst);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl Drop for DiscoveryResponder {
    fn drop(&mut self) {
        self.stop();
    }
}

// ---------------------------------------------------------------------------
// Exclusions (fnmatch globs, as in sync.py) and peer path safety
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
enum GlobToken {
    Literal(char),
    Star,
    Question,
    Class {
        negated: bool,
        ranges: Vec<(char, char)>,
    },
}

fn parse_glob(pattern: &str) -> Vec<GlobToken> {
    let chars: Vec<char> = pattern.chars().collect();
    let mut tokens = Vec::new();
    let mut index = 0;
    while index < chars.len() {
        match chars[index] {
            '*' => {
                tokens.push(GlobToken::Star);
                index += 1;
            }
            '?' => {
                tokens.push(GlobToken::Question);
                index += 1;
            }
            '[' => {
                // fnmatch character class: [!...] negates, a ']' right
                // after '[' or '[!' is a literal, 'a-z' is a range. An
                // unterminated '[' is a literal '['.
                let mut cursor = index + 1;
                let negated = cursor < chars.len() && chars[cursor] == '!';
                if negated {
                    cursor += 1;
                }
                let class_start = cursor;
                if cursor < chars.len() && chars[cursor] == ']' {
                    cursor += 1;
                }
                while cursor < chars.len() && chars[cursor] != ']' {
                    cursor += 1;
                }
                if cursor >= chars.len() || cursor == class_start {
                    tokens.push(GlobToken::Literal('['));
                    index += 1;
                    continue;
                }
                let inner = &chars[class_start..cursor];
                let mut ranges = Vec::new();
                let mut inner_index = 0;
                while inner_index < inner.len() {
                    if inner_index + 2 < inner.len() && inner[inner_index + 1] == '-' {
                        ranges.push((inner[inner_index], inner[inner_index + 2]));
                        inner_index += 3;
                    } else {
                        ranges.push((inner[inner_index], inner[inner_index]));
                        inner_index += 1;
                    }
                }
                tokens.push(GlobToken::Class { negated, ranges });
                index = cursor + 1;
            }
            other => {
                tokens.push(GlobToken::Literal(other));
                index += 1;
            }
        }
    }
    tokens
}

/// Whole-string glob match with `*`, `?` and `[...]` classes, matching
/// Python `fnmatch.fnmatch` on POSIX (case-sensitive, `*` crosses `/`).
pub(crate) fn glob_match(pattern: &str, value: &str) -> bool {
    let tokens = parse_glob(pattern);
    let chars: Vec<char> = value.chars().collect();
    // Classic DP over (token, char) prefixes.
    let mut previous = vec![false; chars.len() + 1];
    previous[0] = true;
    for token in &tokens {
        let mut current = vec![false; chars.len() + 1];
        match token {
            GlobToken::Star => {
                current[0] = previous[0];
                for index in 1..=chars.len() {
                    current[index] = previous[index] || current[index - 1];
                }
            }
            GlobToken::Question => {
                current[1..].copy_from_slice(&previous[..chars.len()]);
            }
            GlobToken::Literal(expected) => {
                for index in 1..=chars.len() {
                    current[index] = previous[index - 1] && chars[index - 1] == *expected;
                }
            }
            GlobToken::Class { negated, ranges } => {
                for index in 1..=chars.len() {
                    let ch = chars[index - 1];
                    let inside = ranges.iter().any(|(low, high)| *low <= ch && ch <= *high);
                    current[index] = previous[index - 1] && (inside != *negated);
                }
            }
        }
        previous = current;
    }
    previous[chars.len()]
}

/// True if a path matches any exclusion glob (path or basename match),
/// as in `sync.py::is_excluded`.
pub(crate) fn is_excluded(relative_path: &str, exclusions: &[String]) -> bool {
    let name = relative_path.rsplit('/').next().unwrap_or(relative_path);
    exclusions
        .iter()
        .any(|pattern| glob_match(pattern, relative_path) || glob_match(pattern, name))
}

pub(crate) fn apply_exclusions(manifest: &Manifest, exclusions: &[String]) -> Manifest {
    if exclusions.is_empty() {
        return manifest.clone();
    }
    let mut filtered = manifest.clone();
    filtered
        .entries
        .retain(|path, _| !is_excluded(path, exclusions));
    filtered
}

fn filtered_checkpoint(
    checkpoint: Option<BTreeMap<String, crate::model::FileEntry>>,
    exclusions: &[String],
) -> Option<BTreeMap<String, crate::model::FileEntry>> {
    checkpoint.map(|entries| {
        entries
            .into_iter()
            .filter(|(path, _)| !is_excluded(path, exclusions))
            .collect()
    })
}

/// Validate a peer-supplied relative path. Beyond the lexical escape
/// check shared with local sync, a peer may never address SyncFlow's own
/// metadata directories (`SyncFlow/`, `.syncflow/`) at the root — scans
/// never produce such paths, so they can only be an attack on the
/// checkpoint/journal/staging state. (The Python reference relies on
/// `resolve()` alone; this is a deliberate hardening.)
fn validate_relative_path(relative_path: &str) -> PeerResult<()> {
    util::resolve_under(Path::new("/"), relative_path)?;
    let first_segment = relative_path.split('/').next().unwrap_or("");
    if ROOT_METADATA_DIRS.contains(&first_segment) {
        return Err(PeerError::InvalidInput(format!(
            "path addresses SyncFlow metadata and is never synced: {relative_path:?}"
        )));
    }
    Ok(())
}

/// Resolve a peer-supplied path under `root`, refusing escapes, metadata
/// paths, and traversal through an existing symlink below the root (the
/// root itself may be a symlink, e.g. macOS `/tmp`). The Python endpoint
/// gets the symlink property from `Path.resolve()`; local Rust sync is
/// lexical only, which is not enough for remote input.
pub(crate) fn resolve_peer_path(root: &Path, relative_path: &str) -> PeerResult<PathBuf> {
    validate_relative_path(relative_path)?;
    let resolved = util::resolve_under(root, relative_path)?;
    let mut current = root.to_path_buf();
    for segment in relative_path.split('/') {
        current.push(segment);
        match fs::symlink_metadata(&current) {
            Ok(metadata) => {
                if metadata.file_type().is_symlink() {
                    return Err(PeerError::InvalidInput(format!(
                        "path traverses a symlink and is refused: {relative_path:?}"
                    )));
                }
            }
            Err(_) => break,
        }
    }
    Ok(resolved)
}

/// Validate a manifest received from a peer before planning against it.
/// The hash-algorithm check is what makes Python↔Rust file sync fail
/// cleanly instead of comparing BLAKE2b hashes to BLAKE3 hashes.
pub(crate) fn validate_peer_manifest(manifest: &Manifest) -> PeerResult<()> {
    if manifest.schema_version != crate::model::MANIFEST_SCHEMA_VERSION {
        return Err(PeerError::Protocol(format!(
            "unsupported manifest schema version {} (this peer speaks {})",
            manifest.schema_version,
            crate::model::MANIFEST_SCHEMA_VERSION
        )));
    }
    if manifest.hash_algorithm != HASH_ALGORITHM {
        return Err(PeerError::Protocol(format!(
            "unsupported hash algorithm {:?}: this peer uses {HASH_ALGORITHM} \
             and hashes are never compared across algorithms (the Python \
             reference uses blake2b-256, so Python and Rust peers can pair \
             and authenticate but cannot sync files until both use the \
             same hash algorithm)",
            manifest.hash_algorithm
        )));
    }
    for (path, entry) in &manifest.entries {
        validate_relative_path(path)?;
        if entry.path != *path {
            return Err(PeerError::Protocol(format!(
                "manifest entry path mismatch: key {path:?} vs entry {:?}",
                entry.path
            )));
        }
        if entry.hash.len() != 64 || !entry.hash.chars().all(|ch| ch.is_ascii_hexdigit()) {
            return Err(PeerError::Protocol(format!(
                "manifest entry {path:?} has a malformed hash"
            )));
        }
        if !entry.mtime.is_finite() {
            return Err(PeerError::Protocol(format!(
                "manifest entry {path:?} has a non-finite mtime"
            )));
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Server
// ---------------------------------------------------------------------------

/// Configuration for [`PeerServer`]. `state_dir` holds the device
/// registry (`devices.json`); it is device-local state, never library
/// metadata. While `pairing_code` is set, new devices may pair by
/// presenting it; clear it with [`PeerServer::set_pairing_code`] to stop
/// accepting pairings.
#[derive(Clone)]
pub struct PeerServerConfig {
    pub root: PathBuf,
    pub state_dir: PathBuf,
    pub host: String,
    pub port: u16,
    pub name: String,
    pub pairing_code: Option<String>,
    pub tls: Option<PeerTlsConfig>,
    pub progress: Option<ProgressCallback>,
}

impl PeerServerConfig {
    pub fn new(root: impl Into<PathBuf>, state_dir: impl Into<PathBuf>) -> Self {
        PeerServerConfig {
            root: root.into(),
            state_dir: state_dir.into(),
            host: "0.0.0.0".to_string(),
            port: DEFAULT_PEER_PORT,
            name: default_device_name(),
            pairing_code: None,
            tls: None,
            progress: None,
        }
    }
}

impl fmt::Debug for PeerServerConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PeerServerConfig")
            .field("root", &self.root)
            .field("state_dir", &self.state_dir)
            .field("host", &self.host)
            .field("port", &self.port)
            .field("name", &self.name)
            .field("pairing_code", &self.pairing_code.as_ref().map(|_| "<set>"))
            .field("tls", &self.tls)
            .finish_non_exhaustive()
    }
}

/// Best-effort device name when the caller does not supply one. `std`
/// has no hostname API; native apps know their device name and should
/// pass it explicitly (Python uses `socket.gethostname()`).
fn default_device_name() -> String {
    for variable in ["HOSTNAME", "COMPUTERNAME"] {
        if let Ok(name) = std::env::var(variable) {
            if !name.trim().is_empty() {
                return name;
            }
        }
    }
    "SyncFlow device".to_string()
}

struct ServerState {
    root: PathBuf,
    state_dir: PathBuf,
    registry: Mutex<DeviceRegistry>,
    name: String,
    pairing_code: Arc<Mutex<Option<String>>>,
    progress: Option<ProgressCallback>,
    /// Serialized writes: one sync session at a time (plan §6.5).
    sync_lock: Mutex<()>,
}

/// Serves one root directory to paired peers over TCP. Dropping (or
/// [`PeerServer::stop`]) stops accepting and joins the accept thread;
/// in-flight connection threads are detached, as in the Python server.
#[derive(Debug)]
pub struct PeerServer {
    port: u16,
    name: String,
    pairing_code: Arc<Mutex<Option<String>>>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl PeerServer {
    pub fn start(config: PeerServerConfig) -> PeerResult<Self> {
        let tls = config.tls.as_ref().map(tls::server_config).transpose()?;
        fs::create_dir_all(&config.state_dir)?;
        let listener = TcpListener::bind(format!("{}:{}", config.host, config.port))?;
        listener.set_nonblocking(true)?;
        let port = listener.local_addr()?.port();
        let pairing_code = Arc::new(Mutex::new(config.pairing_code.clone()));
        let state = Arc::new(ServerState {
            root: config.root.clone(),
            state_dir: config.state_dir.clone(),
            registry: Mutex::new(DeviceRegistry::new(config.state_dir.clone())),
            name: config.name.clone(),
            pairing_code: Arc::clone(&pairing_code),
            progress: config.progress.clone(),
            sync_lock: Mutex::new(()),
        });
        let stop = Arc::new(AtomicBool::new(false));
        let thread_stop = Arc::clone(&stop);
        let thread = thread::Builder::new()
            .name("syncflow-peer-server".to_string())
            .spawn(move || {
                while !thread_stop.load(Ordering::SeqCst) {
                    match listener.accept() {
                        Ok((stream, _addr)) => {
                            let state = Arc::clone(&state);
                            let tls = tls.clone();
                            // Accepted sockets inherit non-blocking mode on macOS.
                            let _ = stream.set_nonblocking(false);
                            let _ = thread::Builder::new()
                                .name("syncflow-peer-connection".to_string())
                                .spawn(move || handle_connection(&state, stream, tls));
                        }
                        Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                            thread::sleep(Duration::from_millis(25));
                        }
                        Err(_) => {
                            if thread_stop.load(Ordering::SeqCst) {
                                return;
                            }
                            thread::sleep(Duration::from_millis(25));
                        }
                    }
                }
            })?;
        Ok(PeerServer {
            port,
            name: config.name,
            pairing_code,
            stop,
            thread: Some(thread),
        })
    }

    /// The bound TCP port (useful when started with port 0).
    pub fn port(&self) -> u16 {
        self.port
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    /// Offer or withdraw pairing. While a code is set, any device that
    /// presents it (formatting-insensitive) is registered and issued a
    /// token; show the code only out of band (screen/QR, plan §8.3).
    pub fn set_pairing_code(&self, pairing_code: Option<String>) {
        *lock(&self.pairing_code) = pairing_code;
    }

    pub fn pairing_code(&self) -> Option<String> {
        lock(&self.pairing_code).clone()
    }

    pub fn stop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl Drop for PeerServer {
    fn drop(&mut self) {
        self.stop();
    }
}

fn handle_connection(
    state: &ServerState,
    stream: TcpStream,
    tls: Option<Arc<rustls::ServerConfig>>,
) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(120)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(120)));
    let _ = stream.set_nodelay(true);
    let Ok(address) = stream.peer_addr() else {
        return;
    };
    let stream: Box<dyn Stream> = match tls {
        Some(config) => match tls::accept(stream, config) {
            Ok(stream) => stream,
            Err(_) => return,
        },
        None => Box::new(stream),
    };
    let mut io = FrameIo::new(stream);
    // Connection-level failures end the session quietly, like the Python
    // handler; per-file failures are reported inside the sync itself.
    let _ = serve_connection(state, &mut io, address.ip());
}

fn serve_connection(state: &ServerState, io: &mut FrameIo, host: IpAddr) -> PeerResult<()> {
    let hello = io.recv_msg()?;
    if msg_type(&hello) != "hello"
        || hello.get("protocol").and_then(Value::as_u64) != Some(u64::from(PROTOCOL_VERSION))
    {
        let _ = io.send_msg(&json!({
            "type": "rejected",
            "reason": "unsupported protocol",
        }));
        return Ok(());
    }
    io.send_msg(&json!({
        "type": "hello_ack",
        "server_name": state.name,
        "protocol": PROTOCOL_VERSION,
        "pairing_available": lock(&state.pairing_code).is_some(),
        "hash_algorithm": HASH_ALGORITHM,
        "node_id": folder::node_id(&state.state_dir).ok(),
    }))?;
    let device = match authenticate(state, io, host)? {
        Some(device) => device,
        None => return Ok(()), // rejection already sent
    };
    loop {
        let message = io.recv_msg()?;
        match msg_type(&message) {
            "bye" => return Ok(()),
            "folder_open" => {
                let _guard = lock(&state.sync_lock);
                let served = folder_net::serve_folder(
                    &state.root,
                    &state.state_dir,
                    io,
                    &device.id,
                    &message,
                );
                if let Err(err) = served {
                    let _ = io.send_msg(&json!({"type": "error", "reason": err.to_string()}));
                    return Err(err);
                }
                emit(&state.progress, PeerEvent::new("folder_synced"));
            }
            "sync_request" => {
                let _guard = lock(&state.sync_lock);
                if let Err(err) = serve_sync(state, io, &device, &message) {
                    // A protocol/connection failure mid-sync aborts the
                    // session: the journal stays `in_progress`, the
                    // checkpoint does not advance, and already-verified
                    // files re-plan as unchanged next run. (Python
                    // records some of these as per-file failures and can
                    // desynchronize the stream; aborting is safer.)
                    let _ = io.send_msg(&json!({
                        "type": "error",
                        "reason": err.to_string(),
                    }));
                    return Err(err);
                }
            }
            other => {
                let _ = io.send_msg(&json!({
                    "type": "error",
                    "reason": format!("unexpected {other}"),
                }));
                return Ok(());
            }
        }
    }
}

fn authenticate(state: &ServerState, io: &mut FrameIo, host: IpAddr) -> PeerResult<Option<Device>> {
    let message = io.recv_msg()?;
    match msg_type(&message) {
        "pair" => {
            let expected = lock(&state.pairing_code).clone();
            let expected = match expected {
                Some(code) => code,
                None => {
                    io.send_msg(&json!({
                        "type": "rejected",
                        "reason": "pairing not offered",
                    }))?;
                    return Ok(None);
                }
            };
            if !pairing_codes_match(&expected, msg_str(&message, "code")) {
                io.send_msg(&json!({
                    "type": "rejected",
                    "reason": "wrong pairing code",
                }))?;
                return Ok(None);
            }
            let device_name = {
                let name = msg_str(&message, "device_name");
                if name.is_empty() {
                    "unknown device"
                } else {
                    name
                }
            };
            let platform = {
                let platform = msg_str(&message, "platform");
                if platform.is_empty() {
                    "unknown"
                } else {
                    platform
                }
            };
            let (device, token) = {
                let registry = lock(&state.registry);
                let device = registry.register(device_name, platform)?;
                let token = registry.issue_token(&device.id)?;
                (device, token)
            };
            folder_net::accept_partner(
                &state.state_dir,
                &message,
                device_name,
                platform,
                host,
                &device.id,
            )?;
            io.send_msg(&json!({
                "type": "paired",
                "platform": std::env::consts::OS,
                "device_id": device.id,
                "token": token,
            }))?;
            let mut event = PeerEvent::new("paired");
            event.device = Some(device.name.clone());
            emit(&state.progress, event);
            Ok(Some(device))
        }
        "auth" => {
            let device_id = msg_str(&message, "device_id").to_string();
            let token = msg_str(&message, "token").to_string();
            let verified = {
                let registry = lock(&state.registry);
                registry.verify_token(&device_id, &token)?
            };
            if verified {
                let device = lock(&state.registry).get(&device_id)?;
                folder_net::note_address(&state.state_dir, &device.id, host);
                io.send_msg(&json!({
                    "type": "auth_ok",
                    "device_id": device_id,
                }))?;
                Ok(Some(device))
            } else {
                io.send_msg(&json!({
                    "type": "rejected",
                    "reason": "authentication failed",
                }))?;
                Ok(None)
            }
        }
        _ => {
            io.send_msg(&json!({
                "type": "rejected",
                "reason": "authentication required",
            }))?;
            Ok(None)
        }
    }
}

fn serve_sync(
    state: &ServerState,
    io: &mut FrameIo,
    device: &Device,
    request: &Value,
) -> PeerResult<()> {
    let mode = SyncMode::parse(msg_str(request, "mode"))
        .map_err(|err| PeerError::Protocol(format!("invalid sync_request: {err}")))?;
    let exclusions: Vec<String> = match request.get("exclusions") {
        Some(Value::Array(items)) => items
            .iter()
            .map(|item| {
                item.as_str().map(str::to_string).ok_or_else(|| {
                    PeerError::Protocol(
                        "invalid sync_request: exclusions must be strings".to_string(),
                    )
                })
            })
            .collect::<PeerResult<Vec<String>>>()?,
        Some(_) => {
            return Err(PeerError::Protocol(
                "invalid sync_request: exclusions must be an array".to_string(),
            ));
        }
        None => Vec::new(),
    };
    let manifest_value = request
        .get("manifest")
        .cloned()
        .unwrap_or_else(|| json!({}));
    let client_manifest: Manifest = serde_json::from_value(manifest_value)
        .map_err(|err| PeerError::Protocol(format!("invalid sync_request manifest: {err}")))?;
    // Reject cross-algorithm manifests before writing any state.
    validate_peer_manifest(&client_manifest)?;

    let endpoint = LocalEndpoint::new(&state.root)?;
    fs::create_dir_all(&endpoint.root)?;
    let metadata = endpoint.metadata_root()?;
    for subdir in [
        "manifests/checkpoints",
        "history",
        "journal",
        "versions",
        "trash",
        "staging",
    ] {
        fs::create_dir_all(metadata.join(subdir))?;
    }

    let peer_key = PathBuf::from(format!("peer-{}", device.id));
    let checkpoint = filtered_checkpoint(
        sync::load_checkpoint(&metadata, &peer_key, &endpoint.root, mode)?,
        &exclusions,
    );
    let plan = build_plan(
        &apply_exclusions(&client_manifest, &exclusions),
        &apply_exclusions(&endpoint.scan()?, &exclusions),
        mode,
        checkpoint.as_ref(),
    );

    let transaction_id = util::generate_uuid_v4();
    let stamp = format!(
        "{}-{}",
        util::timestamp_slug(),
        transaction_id.chars().take(8).collect::<String>()
    );
    let started_at = util::utc_now_iso();
    let journal_path = metadata.join("journal").join(format!("{stamp}.json"));
    let planned_actions: Vec<Value> = plan
        .actions
        .iter()
        .filter(|action| action.kind != ActionKind::Unchanged)
        .map(sync::action_json)
        .collect();
    let mut journal = json!({
        "transaction_id": transaction_id,
        "status": "in_progress",
        "mode": mode.cli_name(),
        "transport": "peer-tcp",
        "source": format!("peer:{} ({})", device.name, device.id),
        "destination": util::path_string(&endpoint.root),
        "started_at": started_at,
        "planned_actions": planned_actions,
    });
    ensure_free_space(
        &endpoint.root,
        sync::incoming_bytes(&plan, Direction::SourceToDestination),
    )?;
    util::write_json_atomic(&journal_path, &journal)?;

    io.send_msg(&json!({
        "type": "plan",
        "actions": plan.actions.iter().map(sync::action_json).collect::<Vec<Value>>(),
    }))?;

    let moved = apply_peer_renames(io, &endpoint, &plan)?;
    let mut results: Vec<ActionResult> = Vec::new();
    for action in &plan.actions {
        let result = match moved.get(&action.path) {
            Some(detail) => {
                ActionResult::new(action.clone(), ActionStatus::Applied, detail.clone())
            }
            None => execute_action(state, io, &endpoint, action, &metadata, &stamp)?,
        };
        let mut event = PeerEvent::new("action");
        event.path = Some(action.path.clone());
        event.status = Some(result.status.as_str().to_string());
        emit(&state.progress, event);
        io.send_msg(&json!({
            "type": "action_result",
            "result": sync::result_json(&result),
        }))?;
        results.push(result);
    }

    let mut counts: BTreeMap<&str, u64> = BTreeMap::from([
        ("applied", 0),
        ("unchanged", 0),
        ("conflict", 0),
        ("failed", 0),
        ("cancelled", 0),
    ]);
    for result in &results {
        *counts.entry(result.status.as_str()).or_insert(0) += 1;
    }
    let success = counts["failed"] == 0 && counts["conflict"] == 0;
    let finished_at = util::utc_now_iso();

    // The checkpoint advances only on a fully successful, verified run.
    let mut checkpoint_updated = false;
    if success {
        let checkpoint_path = sync::checkpoint_path(&metadata, &peer_key, &endpoint.root, mode);
        let record = json!({
            "schema_version": sync::CHECKPOINT_SCHEMA_VERSION,
            "mode": mode.cli_name(),
            "source": format!("peer:{}", device.id),
            "destination": util::path_string(&endpoint.root),
            "transaction_id": transaction_id,
            "updated_at": finished_at,
            "hash_algorithm": HASH_ALGORITHM,
            "entries": sync::checkpoint_entries(&plan),
        });
        util::write_json_atomic(&checkpoint_path, &record)?;
        checkpoint_updated = true;
    }

    let history_path = metadata.join("history").join(format!("{stamp}.json"));
    let history_actions: Vec<Value> = results
        .iter()
        .filter(|result| result.action.kind != ActionKind::Unchanged)
        .map(sync::result_json)
        .collect();
    let history_record = json!({
        "transaction_id": transaction_id,
        "mode": mode.cli_name(),
        "transport": "peer-tcp",
        "source": format!("peer:{} ({})", device.name, device.id),
        "destination": util::path_string(&endpoint.root),
        "started_at": started_at,
        "finished_at": finished_at,
        "success": success,
        "counts": counts,
        "checkpoint_updated": checkpoint_updated,
        "actions": history_actions,
    });
    util::write_json_atomic(&history_path, &history_record)?;

    journal["status"] = json!(if success {
        "completed"
    } else {
        "completed_with_issues"
    });
    journal["finished_at"] = json!(finished_at);
    journal["counts"] = json!(counts);
    journal["checkpoint_updated"] = json!(checkpoint_updated);
    journal["history_record"] = json!(util::path_string(&history_path));
    util::write_json_atomic(&journal_path, &journal)?;

    io.send_msg(&json!({
        "type": "sync_complete",
        "success": success,
        "counts": counts,
        "results": results.iter().map(sync::result_json).collect::<Vec<Value>>(),
        "transaction_id": transaction_id,
    }))?;
    Ok(())
}

/// Apply detected renames as moves on whichever side they belong to,
/// returning a result detail for every path handled. A move that is not
/// safe is left out, so the normal transfer and trash path runs instead.
fn apply_peer_renames(
    io: &mut FrameIo,
    endpoint: &LocalEndpoint,
    plan: &SyncPlan,
) -> PeerResult<BTreeMap<String, String>> {
    let mut moved = BTreeMap::new();
    for (old, new) in detect_renames(plan) {
        let Some(removed) = plan.actions.iter().find(|action| action.path == old) else {
            continue;
        };
        let ok = match removed.direction {
            Some(Direction::DeleteDestination) => removed
                .dest_entry
                .as_ref()
                .is_some_and(|entry| sync::move_verified(endpoint, &old, &new, &entry.hash)),
            Some(Direction::DeleteSource) => match &removed.source_entry {
                // The entry for a client-side deletion is the client's copy.
                Some(entry) => request_move(io, &old, &new, &entry.hash)?,
                None => match &removed.dest_entry {
                    Some(entry) => request_move(io, &old, &new, &entry.hash)?,
                    None => false,
                },
            },
            _ => false,
        };
        if ok {
            let detail = format!("moved {old} -> {new} without copying");
            moved.insert(old, detail.clone());
            moved.insert(new, detail);
        }
    }
    Ok(moved)
}

fn request_move(io: &mut FrameIo, from: &str, to: &str, hash: &str) -> PeerResult<bool> {
    io.send_msg(&json!({"type": "move_file", "path": from, "to": to, "hash": hash}))?;
    let reply = io.recv_msg()?;
    Ok(msg_type(&reply) == "file_result" && reply.get("ok").and_then(Value::as_bool) == Some(true))
}

/// Execute one planned action. Per-file failures become a `failed`
/// result (plan §3.4); wire-protocol failures abort the session because
/// the stream can no longer be trusted to be in sync.
fn execute_action(
    state: &ServerState,
    io: &mut FrameIo,
    endpoint: &LocalEndpoint,
    action: &PlanAction,
    metadata: &Path,
    stamp: &str,
) -> PeerResult<ActionResult> {
    match execute_action_inner(state, io, endpoint, action, metadata, stamp) {
        Ok(result) => Ok(result),
        Err(err @ PeerError::Protocol(_)) => Err(err),
        Err(err) => Ok(ActionResult::new(
            action.clone(),
            ActionStatus::Failed,
            err.to_string(),
        )),
    }
}

fn execute_action_inner(
    state: &ServerState,
    io: &mut FrameIo,
    endpoint: &LocalEndpoint,
    action: &PlanAction,
    metadata: &Path,
    stamp: &str,
) -> PeerResult<ActionResult> {
    match action.kind {
        ActionKind::Unchanged => Ok(ActionResult::new(
            action.clone(),
            ActionStatus::Unchanged,
            action.reason.clone(),
        )),
        ActionKind::Conflict => execute_conflict(state, io, endpoint, action, metadata, stamp),
        ActionKind::Delete => match action.direction {
            Some(Direction::DeleteDestination) => {
                let target = resolve_peer_path(&endpoint.root, &action.path)?;
                if !target.is_file() {
                    return Ok(ActionResult::new(
                        action.clone(),
                        ActionStatus::Applied,
                        "already absent on server".to_string(),
                    ));
                }
                let preserved =
                    preserve_file(&target, &metadata.join("trash").join(stamp), &action.path)?;
                let mut result = ActionResult::new(
                    action.clone(),
                    ActionStatus::Applied,
                    "moved to server trash".to_string(),
                );
                result.preserved_path = Some(util::path_string(&preserved));
                Ok(result)
            }
            Some(Direction::DeleteSource) => {
                io.send_msg(&json!({
                    "type": "delete_file",
                    "path": action.path,
                }))?;
                let reply = io.recv_msg()?;
                let ok = msg_type(&reply) == "file_result"
                    && reply.get("ok").and_then(Value::as_bool) == Some(true);
                Ok(ActionResult::new(
                    action.clone(),
                    if ok {
                        ActionStatus::Applied
                    } else {
                        ActionStatus::Failed
                    },
                    if ok {
                        "moved to client trash".to_string()
                    } else {
                        msg_str(&reply, "detail").to_string()
                    },
                ))
            }
            _ => Ok(ActionResult::new(
                action.clone(),
                ActionStatus::Failed,
                "delete action without a direction".to_string(),
            )),
        },
        ActionKind::Add | ActionKind::Update => match action.direction {
            Some(Direction::SourceToDestination) => {
                receive_file(state, io, endpoint, action, metadata, stamp, None)
            }
            Some(Direction::DestinationToSource) => send_file(state, io, endpoint, action),
            _ => Ok(ActionResult::new(
                action.clone(),
                ActionStatus::Failed,
                "transfer action without a direction".to_string(),
            )),
        },
    }
}

/// Request a file from the client into staging, verify, rename. With
/// `target_rel`, the bytes land at a different relative path (conflict
/// copies) while the wire still names `action.path`.
fn receive_file(
    state: &ServerState,
    io: &mut FrameIo,
    endpoint: &LocalEndpoint,
    action: &PlanAction,
    metadata: &Path,
    stamp: &str,
    target_rel: Option<&str>,
) -> PeerResult<ActionResult> {
    let entry = action.source_entry.as_ref().ok_or_else(|| {
        PeerError::InvalidInput(format!(
            "plan action for {} has no source entry",
            action.path
        ))
    })?;
    let target_rel = target_rel.unwrap_or(&action.path);
    validate_relative_path(target_rel)?;
    let (part_path, sidecar_path) = staging_paths(&metadata.join("staging"), target_rel);
    if let Some(parent) = part_path.parent() {
        fs::create_dir_all(parent)?;
    }
    let offset = resume_offset(
        &part_path,
        &sidecar_path,
        target_rel,
        entry.size,
        &entry.hash,
    );
    write_sidecar(&sidecar_path, target_rel, entry.size, &entry.hash, offset)?;
    io.send_msg(&json!({
        "type": "request_file",
        "path": action.path,
        "offset": offset,
        "size": entry.size,
        "hash": entry.hash,
    }))?;

    let mut received = offset;
    {
        let mut part = OpenOptions::new()
            .write(true)
            .create(true)
            .append(offset > 0)
            .truncate(offset == 0)
            .open(&part_path)?;
        loop {
            let message = io.recv_msg()?;
            match msg_type(&message) {
                "chunk" => {
                    let length = msg_u64(&message, "length")
                        .ok_or_else(|| PeerError::Protocol("chunk without a length".to_string()))?;
                    // Always consume the payload before validating, so a
                    // merely-wrong chunk does not desync the stream.
                    let data = io.recv_chunk_data(length)?;
                    if msg_str(&message, "path") != action.path
                        || msg_u64(&message, "offset") != Some(received)
                    {
                        return Err(PeerError::Protocol(format!(
                            "unexpected chunk for {:?} at offset {:?} while \
                             receiving {:?} at {received}",
                            msg_str(&message, "path"),
                            msg_u64(&message, "offset"),
                            action.path
                        )));
                    }
                    if received + data.len() as u64 > entry.size {
                        return Err(PeerError::Protocol(format!(
                            "peer sent more bytes than the manifest size                              for {} ({} > {})",
                            action.path,
                            received + data.len() as u64,
                            entry.size
                        )));
                    }
                    part.write_all(&data)?;
                    received += data.len() as u64;
                    let mut event = PeerEvent::new("receiving");
                    event.path = Some(action.path.clone());
                    event.received = Some(received);
                    event.size = Some(entry.size);
                    emit(&state.progress, event);
                }
                "file_end" => break,
                other => {
                    return Err(PeerError::Protocol(format!(
                        "unexpected {other} mid-transfer"
                    )));
                }
            }
        }
        part.flush()?;
        part.sync_all()?;
    }

    if received != entry.size || hash_file(&part_path)? != entry.hash {
        let _ = fs::remove_file(&part_path);
        let _ = fs::remove_file(&sidecar_path);
        return Err(PeerError::Integrity(format!(
            "hash verification failed for {} over peer transfer; partial \
             discarded, destination untouched",
            action.path
        )));
    }
    let target_path = resolve_peer_path(&endpoint.root, target_rel)?;
    let mut preserved: Option<PathBuf> = None;
    if target_path.is_file() && target_rel == action.path {
        preserved = Some(preserve_file(
            &target_path,
            &metadata.join("versions").join(stamp),
            &action.path,
        )?);
    }
    move_into_place(&part_path, &target_path)?;
    let _ = fs::remove_file(&sidecar_path);
    util::set_mtime_best_effort(&target_path, entry.mtime);

    let mut detail = "transferred over peer connection and hash-verified".to_string();
    if offset > 0 {
        detail.push_str(&format!("; resumed from byte {offset}"));
    }
    let mut result = ActionResult::new(action.clone(), ActionStatus::Applied, detail);
    result.resumed_from_bytes = offset;
    result.preserved_path = preserved.map(|path| util::path_string(&path));
    Ok(result)
}

fn send_file(
    state: &ServerState,
    io: &mut FrameIo,
    endpoint: &LocalEndpoint,
    action: &PlanAction,
) -> PeerResult<ActionResult> {
    let entry = action.dest_entry.as_ref().ok_or_else(|| {
        PeerError::InvalidInput(format!(
            "plan action for {} has no destination entry",
            action.path
        ))
    })?;
    io.send_msg(&json!({
        "type": "send_file",
        "path": action.path,
        "size": entry.size,
        "hash": entry.hash,
        "mtime": entry.mtime,
    }))?;
    let ready = io.recv_msg()?;
    if msg_type(&ready) != "ready" {
        return Err(PeerError::Protocol(format!(
            "expected ready, got {}",
            msg_type(&ready)
        )));
    }
    let offset = msg_u64(&ready, "offset").unwrap_or(0);
    if offset > entry.size {
        return Err(PeerError::Protocol(format!(
            "peer asked to resume {} at byte {offset} beyond its size {}",
            action.path, entry.size
        )));
    }
    let source_path = resolve_peer_path(&endpoint.root, &action.path)?;
    let mut sent = offset;
    {
        let mut source = File::open(&source_path)?;
        source.seek(SeekFrom::Start(offset))?;
        let mut buffer = vec![0u8; NETWORK_CHUNK_SIZE];
        while sent < entry.size {
            let remaining = (entry.size - sent).min(NETWORK_CHUNK_SIZE as u64) as usize;
            let read = source.read(&mut buffer[..remaining])?;
            if read == 0 {
                break; // Source shrank mid-send; peer hash check will fail.
            }
            io.send_chunk(&action.path, sent, &buffer[..read])?;
            sent += read as u64;
            let mut event = PeerEvent::new("sending");
            event.path = Some(action.path.clone());
            event.sent = Some(sent);
            event.size = Some(entry.size);
            emit(&state.progress, event);
        }
    }
    io.send_msg(&json!({
        "type": "file_end",
        "path": action.path,
    }))?;
    let reply = io.recv_msg()?;
    let ok =
        msg_type(&reply) == "file_result" && reply.get("ok").and_then(Value::as_bool) == Some(true);
    let mut result = ActionResult::new(
        action.clone(),
        if ok {
            ActionStatus::Applied
        } else {
            ActionStatus::Failed
        },
        if ok {
            "sent to peer and hash-verified there".to_string()
        } else {
            let detail = msg_str(&reply, "detail");
            if detail.is_empty() {
                "peer rejected file".to_string()
            } else {
                detail.to_string()
            }
        },
    );
    result.resumed_from_bytes = offset;
    Ok(result)
}

fn execute_conflict(
    state: &ServerState,
    io: &mut FrameIo,
    endpoint: &LocalEndpoint,
    action: &PlanAction,
    metadata: &Path,
    stamp: &str,
) -> PeerResult<ActionResult> {
    if action.source_entry.is_some() && action.dest_entry.is_some() {
        // Keep the server version in place; save the peer version next
        // to it under a clearly marked conflict name.
        let conflict_rel = sync::conflict_relative_path(&action.path, stamp);
        let received = receive_file(
            state,
            io,
            endpoint,
            action,
            metadata,
            stamp,
            Some(&conflict_rel),
        )?;
        let mut result = ActionResult::new(
            action.clone(),
            ActionStatus::Conflict,
            format!(
                "{}; server version kept, peer version saved as \
                 {conflict_rel} — resolve manually",
                action.reason
            ),
        );
        result.resumed_from_bytes = received.resumed_from_bytes;
        result.conflict_copy = Some(util::path_string(&resolve_peer_path(
            &endpoint.root,
            &conflict_rel,
        )?));
        return Ok(result);
    }
    // Delete-vs-modify: the surviving file is the only copy. Keep it.
    let survivor = if action.source_entry.is_some() {
        "peer"
    } else {
        "server"
    };
    Ok(ActionResult::new(
        action.clone(),
        ActionStatus::Conflict,
        format!(
            "{}; {survivor} version kept untouched — resolve manually",
            action.reason
        ),
    ))
}

// ---------------------------------------------------------------------------
// Client
// ---------------------------------------------------------------------------

/// Configuration for [`PeerClient`].
#[derive(Clone)]
pub struct PeerClientConfig {
    pub host: String,
    pub port: u16,
    pub device_name: String,
    pub platform: String,
    pub timeout: Duration,
    pub tls: Option<PeerTlsConfig>,
}

impl PeerClientConfig {
    pub fn new(host: impl Into<String>, port: u16, device_name: impl Into<String>) -> Self {
        PeerClientConfig {
            host: host.into(),
            port,
            device_name: device_name.into(),
            platform: "unknown".to_string(),
            timeout: Duration::from_secs(60),
            tls: None,
        }
    }
}

impl fmt::Debug for PeerClientConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PeerClientConfig")
            .field("host", &self.host)
            .field("port", &self.port)
            .field("device_name", &self.device_name)
            .field("platform", &self.platform)
            .field("timeout", &self.timeout)
            .field("tls", &self.tls)
            .finish()
    }
}

/// Result of a successful pairing. Store `token` in the platform key
/// store (or [`save_peer_credentials`] headlessly); the server keeps
/// only its salted hash and will not show it again.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairingResult {
    pub device_id: String,
    pub token: String,
    pub server_name: Option<String>,
}

/// One per-file outcome in a [`PeerSyncReport`], flattened exactly like
/// the Python `ActionResult.to_dict()` wire shape.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PeerActionResult {
    pub kind: ActionKind,
    pub path: String,
    pub direction: Option<Direction>,
    pub reason: String,
    pub status: ActionStatus,
    pub detail: String,
    pub resumed_from_bytes: u64,
    pub preserved_path: Option<String>,
    pub conflict_copy: Option<String>,
}

impl PeerActionResult {
    fn from_wire(value: &Value) -> PeerResult<Self> {
        let kind = match msg_str(value, "kind") {
            "add" => ActionKind::Add,
            "update" => ActionKind::Update,
            "delete" => ActionKind::Delete,
            "unchanged" => ActionKind::Unchanged,
            "conflict" => ActionKind::Conflict,
            other => {
                return Err(PeerError::Protocol(format!(
                    "unknown action kind in sync report: {other:?}"
                )));
            }
        };
        let direction = match value.get("direction").and_then(Value::as_str) {
            None => None,
            Some("source_to_destination") => Some(Direction::SourceToDestination),
            Some("destination_to_source") => Some(Direction::DestinationToSource),
            Some("destination") => Some(Direction::DeleteDestination),
            Some("source") => Some(Direction::DeleteSource),
            Some(other) => {
                return Err(PeerError::Protocol(format!(
                    "unknown action direction in sync report: {other:?}"
                )));
            }
        };
        let status = match msg_str(value, "status") {
            "applied" => ActionStatus::Applied,
            "unchanged" => ActionStatus::Unchanged,
            "conflict" => ActionStatus::Conflict,
            "failed" => ActionStatus::Failed,
            // The Python report can carry "cancelled" from a cancelled
            // local run; peer sync has no cancellation, so treat it as
            // a failure rather than inventing a status.
            "cancelled" => ActionStatus::Failed,
            other => {
                return Err(PeerError::Protocol(format!(
                    "unknown action status in sync report: {other:?}"
                )));
            }
        };
        Ok(PeerActionResult {
            kind,
            path: msg_str(value, "path").to_string(),
            direction,
            reason: msg_str(value, "reason").to_string(),
            status,
            detail: msg_str(value, "detail").to_string(),
            resumed_from_bytes: msg_u64(value, "resumed_from_bytes").unwrap_or(0),
            preserved_path: value
                .get("preserved_path")
                .and_then(Value::as_str)
                .map(str::to_string),
            conflict_copy: value
                .get("conflict_copy")
                .and_then(Value::as_str)
                .map(str::to_string),
        })
    }
}

/// Completion report of a peer sync (the `sync_complete` message).
/// `success` is the server's checkpoint gate: true only when nothing
/// failed and no conflict is unresolved.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PeerSyncReport {
    pub success: bool,
    /// Counts by status name; `applied`/`unchanged`/`conflict`/
    /// `failed`/`cancelled` are always present.
    pub counts: BTreeMap<String, u64>,
    pub results: Vec<PeerActionResult>,
    pub transaction_id: Option<String>,
    pub server_name: Option<String>,
}

/// Connects to a [`PeerServer`] to pair and sync a local folder.
#[derive(Debug)]
pub struct PeerClient {
    config: PeerClientConfig,
    server_name: Mutex<Option<String>>,
    server_node_id: Mutex<Option<String>>,
    server_fingerprint: tls::SeenCertificate,
    pairing_available: Mutex<bool>,
}

impl PeerClient {
    pub fn new(config: PeerClientConfig) -> Self {
        PeerClient {
            config,
            server_name: Mutex::new(None),
            server_node_id: Mutex::new(None),
            server_fingerprint: Default::default(),
            pairing_available: Mutex::new(false),
        }
    }

    /// Server name from the most recent handshake, if any.
    pub fn server_name(&self) -> Option<String> {
        lock(&self.server_name).clone()
    }

    /// Folder-sync identity from the most recent handshake, if any.
    pub fn server_node_id(&self) -> Option<String> {
        lock(&self.server_node_id).clone()
    }

    /// The server's certificate fingerprint, when connected over TLS.
    pub fn server_fingerprint(&self) -> Option<String> {
        lock(&self.server_fingerprint).clone()
    }

    /// Whether the most recent handshake said pairing was offered.
    pub fn pairing_available(&self) -> bool {
        *lock(&self.pairing_available)
    }

    pub(crate) fn open(&self) -> PeerResult<FrameIo> {
        let mut last_error: Option<std::io::Error> = None;
        let mut stream: Option<TcpStream> = None;
        for address in (self.config.host.as_str(), self.config.port).to_socket_addrs()? {
            match TcpStream::connect_timeout(&address, self.config.timeout) {
                Ok(connected) => {
                    stream = Some(connected);
                    break;
                }
                Err(err) => last_error = Some(err),
            }
        }
        let stream = match stream {
            Some(stream) => stream,
            None => {
                return Err(PeerError::Io(last_error.unwrap_or_else(|| {
                    std::io::Error::new(
                        std::io::ErrorKind::AddrNotAvailable,
                        format!("no address for {}:{}", self.config.host, self.config.port),
                    )
                })));
            }
        };
        stream.set_read_timeout(Some(self.config.timeout))?;
        stream.set_write_timeout(Some(self.config.timeout))?;
        let _ = stream.set_nodelay(true);
        let stream: Box<dyn Stream> = match &self.config.tls {
            Some(config) => tls::connect(
                stream,
                &self.config.host,
                config,
                Arc::clone(&self.server_fingerprint),
            )?,
            None => Box::new(stream),
        };
        let mut io = FrameIo::new(stream);
        io.send_msg(&json!({
            "type": "hello",
            "protocol": PROTOCOL_VERSION,
            "device_name": self.config.device_name,
            "platform": self.config.platform,
            "hash_algorithm": HASH_ALGORITHM,
        }))?;
        let ack = io.recv_msg()?;
        if msg_type(&ack) != "hello_ack" {
            let reason = msg_str(&ack, "reason");
            return Err(PeerError::Protocol(format!(
                "unexpected handshake reply: {}",
                if reason.is_empty() {
                    ack.to_string()
                } else {
                    reason.to_string()
                }
            )));
        }
        *lock(&self.server_name) = ack
            .get("server_name")
            .and_then(Value::as_str)
            .map(str::to_string);
        *lock(&self.server_node_id) = ack
            .get("node_id")
            .and_then(Value::as_str)
            .map(str::to_string);
        *lock(&self.pairing_available) = ack
            .get("pairing_available")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        // Fail fast on a known-incompatible hash algorithm, before a
        // pairing code or token crosses the wire. Peers that do not
        // announce one (the Python reference) are allowed through:
        // pairing/auth interoperate, and file sync then fails visibly
        // per file instead of corrupting anything.
        if let Some(algorithm) = ack.get("hash_algorithm").and_then(Value::as_str) {
            if algorithm != HASH_ALGORITHM {
                return Err(PeerError::Protocol(format!(
                    "unsupported hash algorithm {algorithm:?}: this peer \
                     uses {HASH_ALGORITHM} and hashes are never compared \
                     across algorithms"
                )));
            }
        }
        Ok(io)
    }

    /// Pair using the short code shown by the server.
    pub fn pair(&self, code: &str) -> PeerResult<PairingResult> {
        let mut io = self.open()?;
        io.send_msg(&json!({
            "type": "pair",
            "code": code,
            "device_name": self.config.device_name,
            "platform": self.config.platform,
        }))?;
        let reply = io.recv_msg()?;
        if msg_type(&reply) != "paired" {
            let reason = msg_str(&reply, "reason");
            return Err(PeerError::Pairing(format!(
                "pairing rejected: {}",
                if reason.is_empty() {
                    reply.to_string()
                } else {
                    reason.to_string()
                }
            )));
        }
        Ok(PairingResult {
            device_id: msg_str(&reply, "device_id").to_string(),
            token: msg_str(&reply, "token").to_string(),
            server_name: self.server_name(),
        })
    }

    /// Sync `source_dir` with the peer in `mode`, authenticating with
    /// the credentials issued at pairing. Returns the server's
    /// completion report; a client-side history record is written
    /// best-effort, as in the Python client.
    pub fn sync(
        &self,
        source_dir: &Path,
        mode: SyncMode,
        device_id: &str,
        token: &str,
        exclusions: &[String],
        progress: Option<ProgressCallback>,
    ) -> PeerResult<PeerSyncReport> {
        let endpoint = LocalEndpoint::new(source_dir)?;
        let manifest = apply_exclusions(&endpoint.scan()?, exclusions);
        let metadata = endpoint.metadata_root()?;
        let mut io = self.open()?;
        io.send_msg(&json!({
            "type": "auth",
            "device_id": device_id,
            "token": token,
        }))?;
        let reply = io.recv_msg()?;
        if msg_type(&reply) != "auth_ok" {
            let reason = msg_str(&reply, "reason");
            return Err(PeerError::Authentication(format!(
                "authentication rejected: {}",
                if reason.is_empty() {
                    reply.to_string()
                } else {
                    reason.to_string()
                }
            )));
        }
        io.send_msg(&json!({
            "type": "sync_request",
            "mode": mode.cli_name(),
            "exclusions": exclusions,
            "manifest": serde_json::to_value(&manifest)?,
        }))?;

        let report = loop {
            let message = io.recv_msg()?;
            match msg_type(&message) {
                "plan" => emit(&progress, PeerEvent::new("plan")),
                "request_file" => {
                    self.upload(&mut io, &endpoint, &message, &progress)?;
                }
                "send_file" => {
                    self.download(&mut io, &endpoint, &metadata, &message, &progress)?;
                }
                "move_file" => {
                    let from = msg_str(&message, "path");
                    let to = msg_str(&message, "to");
                    let ok = validate_relative_path(from).is_ok()
                        && validate_relative_path(to).is_ok()
                        && sync::move_verified(&endpoint, from, to, msg_str(&message, "hash"));
                    io.send_msg(&json!({"type": "file_result", "path": from, "ok": ok}))?;
                }
                "delete_file" => {
                    self.delete_local(&mut io, &endpoint, &metadata, &message)?;
                }
                "action_result" => {
                    let mut event = PeerEvent::new("action");
                    if let Some(result) = message.get("result") {
                        event.path = Some(msg_str(result, "path").to_string());
                        event.status = Some(msg_str(result, "status").to_string());
                    }
                    emit(&progress, event);
                }
                "sync_complete" => break self.parse_report(&message)?,
                "rejected" | "error" => {
                    let reason = msg_str(&message, "reason");
                    return Err(PeerError::Protocol(format!(
                        "peer error: {}",
                        if reason.is_empty() {
                            message.to_string()
                        } else {
                            reason.to_string()
                        }
                    )));
                }
                other => {
                    return Err(PeerError::Protocol(format!("unexpected message {other:?}")));
                }
            }
        };
        let _ = io.send_msg(&json!({ "type": "bye" }));
        self.record_history(&endpoint, &metadata, mode, &report);
        Ok(report)
    }

    fn parse_report(&self, message: &Value) -> PeerResult<PeerSyncReport> {
        let mut counts: BTreeMap<String, u64> = BTreeMap::from([
            ("applied".to_string(), 0),
            ("unchanged".to_string(), 0),
            ("conflict".to_string(), 0),
            ("failed".to_string(), 0),
            ("cancelled".to_string(), 0),
        ]);
        if let Some(object) = message.get("counts").and_then(Value::as_object) {
            for (key, value) in object {
                if let Some(count) = value.as_u64() {
                    counts.insert(key.clone(), count);
                }
            }
        }
        let mut results = Vec::new();
        if let Some(items) = message.get("results").and_then(Value::as_array) {
            for item in items {
                results.push(PeerActionResult::from_wire(item)?);
            }
        }
        Ok(PeerSyncReport {
            success: message
                .get("success")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            counts,
            results,
            transaction_id: message
                .get("transaction_id")
                .and_then(Value::as_str)
                .map(str::to_string),
            server_name: self.server_name(),
        })
    }

    fn upload(
        &self,
        io: &mut FrameIo,
        endpoint: &LocalEndpoint,
        message: &Value,
        progress: &Option<ProgressCallback>,
    ) -> PeerResult<()> {
        let path = msg_str(message, "path").to_string();
        let offset = msg_u64(message, "offset").unwrap_or(0);
        let size = msg_u64(message, "size")
            .ok_or_else(|| PeerError::Protocol("request_file without a size".to_string()))?;
        if offset > size {
            return Err(PeerError::Protocol(format!(
                "peer asked to resume {path} at byte {offset} beyond its size {size}"
            )));
        }
        let source_path = resolve_peer_path(&endpoint.root, &path)?;
        let mut sent = offset;
        {
            let mut source = File::open(&source_path)?;
            source.seek(SeekFrom::Start(offset))?;
            let mut buffer = vec![0u8; NETWORK_CHUNK_SIZE];
            while sent < size {
                let remaining = (size - sent).min(NETWORK_CHUNK_SIZE as u64) as usize;
                let read = source.read(&mut buffer[..remaining])?;
                if read == 0 {
                    break; // File shrank; server hash check will fail.
                }
                io.send_chunk(&path, sent, &buffer[..read])?;
                sent += read as u64;
                let mut event = PeerEvent::new("sending");
                event.path = Some(path.clone());
                event.sent = Some(sent);
                event.size = Some(size);
                emit(progress, event);
            }
        }
        io.send_msg(&json!({
            "type": "file_end",
            "path": path,
        }))
    }

    fn download(
        &self,
        io: &mut FrameIo,
        endpoint: &LocalEndpoint,
        metadata: &Path,
        message: &Value,
        progress: &Option<ProgressCallback>,
    ) -> PeerResult<()> {
        let path = msg_str(message, "path").to_string();
        // Checked here so that a full disk ends the sync with its own message;
        // the sender cannot recover from a refusal at this point anyway.
        ensure_free_space(&endpoint.root, msg_u64(message, "size").unwrap_or(0))?;
        match self.download_inner(io, endpoint, metadata, message, progress) {
            Ok(()) => io.send_msg(&json!({
                "type": "file_result",
                "path": path,
                "ok": true,
            })),
            // A protocol failure means the stream is desynchronized;
            // abort the sync instead of pretending to continue.
            Err(err @ PeerError::Protocol(_)) => Err(err),
            Err(err) => io.send_msg(&json!({
                "type": "file_result",
                "path": path,
                "ok": false,
                "detail": err.to_string(),
            })),
        }
    }

    fn download_inner(
        &self,
        io: &mut FrameIo,
        endpoint: &LocalEndpoint,
        metadata: &Path,
        message: &Value,
        progress: &Option<ProgressCallback>,
    ) -> PeerResult<()> {
        let path = msg_str(message, "path").to_string();
        validate_relative_path(&path)?;
        let size = msg_u64(message, "size")
            .ok_or_else(|| PeerError::Protocol("send_file without a size".to_string()))?;
        let expected_hash = msg_str(message, "hash").to_string();
        let mtime = message.get("mtime").and_then(Value::as_f64).unwrap_or(0.0);
        for subdir in ["staging", "versions", "trash", "history"] {
            fs::create_dir_all(metadata.join(subdir))?;
        }
        let (part_path, sidecar_path) = staging_paths(&metadata.join("staging"), &path);
        if let Some(parent) = part_path.parent() {
            fs::create_dir_all(parent)?;
        }
        let offset = resume_offset(&part_path, &sidecar_path, &path, size, &expected_hash);
        write_sidecar(&sidecar_path, &path, size, &expected_hash, offset)?;
        io.send_msg(&json!({
            "type": "ready",
            "path": path,
            "offset": offset,
        }))?;

        let mut received = offset;
        {
            let mut part = OpenOptions::new()
                .write(true)
                .create(true)
                .append(offset > 0)
                .truncate(offset == 0)
                .open(&part_path)?;
            loop {
                let chunk_msg = io.recv_msg()?;
                match msg_type(&chunk_msg) {
                    "chunk" => {
                        let length = msg_u64(&chunk_msg, "length").ok_or_else(|| {
                            PeerError::Protocol("chunk without a length".to_string())
                        })?;
                        let data = io.recv_chunk_data(length)?;
                        if msg_str(&chunk_msg, "path") != path
                            || msg_u64(&chunk_msg, "offset") != Some(received)
                        {
                            return Err(PeerError::Protocol(format!(
                                "unexpected chunk for {:?} at offset {:?} \
                                 while receiving {path:?} at {received}",
                                msg_str(&chunk_msg, "path"),
                                msg_u64(&chunk_msg, "offset")
                            )));
                        }
                        if received + data.len() as u64 > size {
                            return Err(PeerError::Protocol(format!(
                                "peer sent more bytes than announced for                                  {path} ({} > {size})",
                                received + data.len() as u64
                            )));
                        }
                        part.write_all(&data)?;
                        received += data.len() as u64;
                        let mut event = PeerEvent::new("receiving");
                        event.path = Some(path.clone());
                        event.received = Some(received);
                        event.size = Some(size);
                        emit(progress, event);
                    }
                    "file_end" => break,
                    other => {
                        return Err(PeerError::Protocol(format!(
                            "unexpected {other} mid-transfer"
                        )));
                    }
                }
            }
            part.flush()?;
            part.sync_all()?;
        }
        if received != size || hash_file(&part_path)? != expected_hash {
            let _ = fs::remove_file(&part_path);
            let _ = fs::remove_file(&sidecar_path);
            return Err(PeerError::Integrity(format!(
                "hash verification failed for {path} from peer"
            )));
        }
        let target = resolve_peer_path(&endpoint.root, &path)?;
        if target.is_file() {
            let stamp = format!("{}-{}", util::timestamp_slug(), util::unique_suffix());
            preserve_file(&target, &metadata.join("versions").join(stamp), &path)?;
        }
        move_into_place(&part_path, &target)?;
        let _ = fs::remove_file(&sidecar_path);
        if mtime != 0.0 {
            util::set_mtime_best_effort(&target, mtime);
        }
        Ok(())
    }

    fn delete_local(
        &self,
        io: &mut FrameIo,
        endpoint: &LocalEndpoint,
        metadata: &Path,
        message: &Value,
    ) -> PeerResult<()> {
        let path = msg_str(message, "path").to_string();
        let outcome = (|| -> PeerResult<()> {
            let target = resolve_peer_path(&endpoint.root, &path)?;
            if target.is_file() {
                let stamp = format!("{}-{}", util::timestamp_slug(), util::unique_suffix());
                preserve_file(&target, &metadata.join("trash").join(stamp), &path)?;
            }
            Ok(())
        })();
        match outcome {
            Ok(()) => io.send_msg(&json!({
                "type": "file_result",
                "path": path,
                "ok": true,
            })),
            Err(err) => io.send_msg(&json!({
                "type": "file_result",
                "path": path,
                "ok": false,
                "detail": err.to_string(),
            })),
        }
    }

    fn record_history(
        &self,
        endpoint: &LocalEndpoint,
        metadata: &Path,
        mode: SyncMode,
        report: &PeerSyncReport,
    ) {
        // Best-effort on the client; the server record stands (Python
        // `_record_history`).
        let history_dir = metadata.join("history");
        if fs::create_dir_all(&history_dir).is_err() {
            return;
        }
        let stamp = format!("{}-{}", util::timestamp_slug(), util::unique_suffix());
        let actions: Vec<Value> = report
            .results
            .iter()
            .filter(|result| result.kind != ActionKind::Unchanged)
            .map(|result| {
                json!({
                    "kind": result.kind.as_str(),
                    "path": result.path,
                    "direction": result.direction.map(|direction| direction.as_str()),
                    "reason": result.reason,
                    "status": result.status.as_str(),
                    "detail": result.detail,
                    "resumed_from_bytes": result.resumed_from_bytes,
                    "preserved_path": result.preserved_path,
                    "conflict_copy": result.conflict_copy,
                })
            })
            .collect();
        let record = json!({
            "transaction_id": report.transaction_id,
            "mode": mode.cli_name(),
            "transport": "peer-tcp",
            "source": util::path_string(&endpoint.root),
            "destination": format!(
                "peer:{} ({}:{})",
                self.server_name().unwrap_or_default(),
                self.config.host,
                self.config.port
            ),
            "started_at": util::utc_now_iso(),
            "finished_at": util::utc_now_iso(),
            "success": report.success,
            "counts": report.counts,
            "checkpoint_updated": report.success,
            "actions": actions,
        });
        let _ = util::write_json_atomic(&history_dir.join(format!("{stamp}.json")), &record);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pairing_code_format_and_matching() {
        let code = generate_pairing_code().unwrap();
        assert_eq!(code.len(), 7);
        assert_eq!(code.as_bytes()[3], b'-');
        assert!(code.chars().all(|ch| ch.is_ascii_digit() || ch == '-'));
        // Formatting-insensitive, like the Python reference.
        assert!(pairing_codes_match("123-456", "123456"));
        assert!(pairing_codes_match("123456", " 123 456 "));
        assert!(!pairing_codes_match("123-456", "123-457"));
        assert!(!pairing_codes_match("", ""));
        assert!(!pairing_codes_match("123-456", ""));
    }

    #[test]
    fn token_hash_is_salted_and_not_plaintext() {
        let hash = hash_token("salt-a", "secret-token");
        assert_eq!(hash.len(), 64);
        assert!(!hash.contains("secret-token"));
        assert_ne!(hash, hash_token("salt-b", "secret-token"));
        assert_ne!(hash, hash_token("salt-a", "other-token"));
        assert_eq!(hash, hash_token("salt-a", "secret-token"));
    }

    #[test]
    fn glob_matching_mirrors_fnmatch() {
        assert!(glob_match("*.tmp", "a/b/c.tmp"));
        assert!(glob_match("Photos/*.jpg", "Photos/img.jpg"));
        assert!(!glob_match("Photos/*.jpg", "Photos/img.png"));
        assert!(glob_match("file?.txt", "file1.txt"));
        assert!(!glob_match("file?.txt", "file12.txt"));
        assert!(glob_match("[a-c]at", "bat"));
        assert!(!glob_match("[!a-c]at", "bat"));
        assert!(glob_match("[!a-c]at", "zat"));
        assert!(glob_match("literal[", "literal["));
        assert!(is_excluded("a/b.tmp", &["*.tmp".to_string()]));
        assert!(!is_excluded("a/b.txt", &["*.tmp".to_string()]));
    }

    #[test]
    fn announce_parsing_dedupes_and_sorts() {
        // Mirrors the Python simulated-discovery test: duplicate
        // announcements collapse, results sort by (name, host).
        let announce = br#"{"type":"announce","name":"Sim Mac","tcp_port":49320,"protocol":1}"#;
        let first = parse_announce(announce, "192.168.1.20").unwrap();
        let duplicate = parse_announce(announce, "192.168.1.20").unwrap();
        assert_eq!(first.name, "Sim Mac");
        assert_eq!(first.tcp_port, 49320);
        assert_eq!(first.protocol, Some(1));
        assert_eq!(first.hash_algorithm, None);
        let peers = collect_peers(vec![first, duplicate]);
        assert_eq!(peers.len(), 1);
        assert!(parse_announce(br#"{"type":"discover"}"#, "127.0.0.1").is_none());
        assert!(parse_announce(b"not json", "127.0.0.1").is_none());
    }

    #[test]
    fn peer_paths_refuse_metadata_and_escapes() {
        let root = Path::new("/tmp/example-root");
        assert!(resolve_peer_path(root, "Photos/img.jpg").is_ok());
        assert!(resolve_peer_path(root, "../outside.txt").is_err());
        assert!(resolve_peer_path(root, ".syncflow/journal/x.json").is_err());
        assert!(resolve_peer_path(root, "SyncFlow/library.json").is_err());
        assert!(resolve_peer_path(root, "/absolute.txt").is_err());
    }
}
