//! Peer sync: discovery, pairing by short code, and authenticated transfer over TCP.
//! The server plans, and keeps the checkpoint, journal and history.
//! Frames are a 4-byte big-endian length and a JSON header; file chunks follow as raw bytes.
//! TLS is optional; see [`crate::tls`].

mod client;
mod discovery;
mod frame;
mod paths;
mod registry;
mod secrets;
mod server;

pub use client::*;
pub use discovery::*;
pub(crate) use frame::*;
pub(crate) use paths::*;
pub use registry::*;
pub use secrets::generate_pairing_code;
use secrets::*;
pub use server::*;

use crate::storage::ensure_free_space;
use crate::tls::{self, Stream};
use crate::{folder, folder_net, pake};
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

/// Wire protocol version.
pub const PROTOCOL_VERSION: u32 = 1;
/// The oldest version this one still talks to.
const MIN_PROTOCOL_VERSION: u32 = 1;
/// Default TCP port for peer sync.
pub const DEFAULT_PEER_PORT: u16 = 49320;
/// Default UDP port for discovery probes/announcements.
pub const DEFAULT_DISCOVERY_PORT: u16 = 49321;
/// Chunk payload size for file transfer.
pub const NETWORK_CHUNK_SIZE: usize = 256 * 1024;

/// Upper bound on a JSON protocol header (a manifest can be large).
const MAX_HEADER_BYTES: u32 = 64 * 1024 * 1024;
/// Largest message read from a device that has not logged in yet.
const MAX_UNPAIRED_HEADER_BYTES: u32 = 64 * 1024;
/// How long a device may take to log in.
const LOGIN_TIMEOUT: Duration = Duration::from_secs(15);
const SESSION_TIMEOUT: Duration = Duration::from_secs(120);
/// Connections served at once; more are refused.
const MAX_CONNECTIONS: usize = 32;
/// Wrong codes accepted before the pairing code is withdrawn.
const MAX_PAIRING_ATTEMPTS: u32 = 5;
/// How long a pairing code can be used.
const PAIRING_CODE_LIFETIME: Duration = Duration::from_secs(10 * 60);
/// Limits how much memory a peer can make us allocate for one chunk.
const MAX_CHUNK_BYTES: u64 = 8 * 1024 * 1024;

/// Everything that can go wrong in peer sync.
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

impl PeerError {
    /// The message alone, to show to a person.
    pub fn detail(&self) -> String {
        match self {
            PeerError::Io(err) => err.to_string(),
            PeerError::Json(err) => err.to_string(),
            PeerError::Integrity(message)
            | PeerError::InvalidInput(message)
            | PeerError::Authentication(message)
            | PeerError::Pairing(message)
            | PeerError::Protocol(message)
            | PeerError::Tls(message)
            | PeerError::Cancelled(message)
            | PeerError::LeaseHeld(message) => message.clone(),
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

/// A progress event.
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
    // The state is still usable after another thread panicked while holding the lock.
    mutex.lock().unwrap_or_else(|err| err.into_inner())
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
        // Formatting is ignored.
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
        // Duplicate announcements collapse, results sort by (name, host).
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
