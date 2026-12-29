//! Peer sync over the network.

use super::*;
use std::path::Path;

use std::sync::Mutex;
use std::time::Duration;

use crate::network;

/// Peer sync error; the kinds let apps ask to pair again or re-enter the code.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Error)]
pub enum PeerSyncError {
    Io {
        detail: String,
    },
    Json {
        detail: String,
    },
    Integrity {
        detail: String,
    },
    InvalidInput {
        detail: String,
    },
    Authentication {
        detail: String,
    },
    Pairing {
        detail: String,
    },
    Protocol {
        detail: String,
    },
    Tls {
        detail: String,
    },
    Cancelled {
        detail: String,
    },
    LeaseHeld {
        detail: String,
    },
    /// It does not answer, or the connection was lost.
    Unreachable {
        detail: String,
    },
    NoSpace {
        detail: String,
    },
}

impl fmt::Display for PeerSyncError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            PeerSyncError::Io { detail: message } => write!(f, "io error: {message}"),
            PeerSyncError::Json { detail: message } => write!(f, "json error: {message}"),
            PeerSyncError::Integrity { detail: message } => {
                write!(f, "integrity error: {message}")
            }
            PeerSyncError::InvalidInput { detail: message } => {
                write!(f, "invalid input: {message}")
            }
            PeerSyncError::Authentication { detail: message } => {
                write!(f, "authentication error: {message}")
            }
            PeerSyncError::Pairing { detail: message } => write!(f, "pairing error: {message}"),
            PeerSyncError::Protocol { detail: message } => {
                write!(f, "peer protocol error: {message}")
            }
            PeerSyncError::Tls { detail: message } => {
                write!(f, "TLS unsupported: {message}")
            }
            PeerSyncError::Cancelled { detail: message } => write!(f, "cancelled: {message}"),
            PeerSyncError::LeaseHeld { detail: message } => write!(f, "lease held: {message}"),
            PeerSyncError::Unreachable { detail: message }
            | PeerSyncError::NoSpace { detail: message } => write!(f, "{message}"),
        }
    }
}

impl std::error::Error for PeerSyncError {}

impl From<network::PeerError> for PeerSyncError {
    fn from(error: network::PeerError) -> Self {
        use std::io::ErrorKind;
        match error {
            network::PeerError::Io(err) if err.kind() == ErrorKind::StorageFull => {
                PeerSyncError::NoSpace {
                    detail: err.to_string(),
                }
            }
            network::PeerError::Io(err)
                if matches!(
                    err.kind(),
                    ErrorKind::ConnectionRefused
                        | ErrorKind::ConnectionReset
                        | ErrorKind::HostUnreachable
                        | ErrorKind::NetworkUnreachable
                        | ErrorKind::NetworkDown
                        | ErrorKind::TimedOut
                ) =>
            {
                PeerSyncError::Unreachable {
                    detail: format!(
                        "the other device does not answer; open SyncFlow on it and check that \
                         both are on the same network ({err})"
                    ),
                }
            }
            network::PeerError::Protocol(message)
                if message.starts_with("connection closed by peer") =>
            {
                PeerSyncError::Unreachable {
                    detail: format!(
                        "the connection was lost; sync again to continue where it stopped ({message})"
                    ),
                }
            }
            network::PeerError::Io(err) => PeerSyncError::Io {
                detail: err.to_string(),
            },
            network::PeerError::Json(err) => PeerSyncError::Json {
                detail: err.to_string(),
            },
            network::PeerError::Integrity(message) => PeerSyncError::Integrity { detail: message },
            network::PeerError::InvalidInput(message) => {
                PeerSyncError::InvalidInput { detail: message }
            }
            network::PeerError::Authentication(message) => {
                PeerSyncError::Authentication { detail: message }
            }
            network::PeerError::Pairing(message) => PeerSyncError::Pairing { detail: message },
            network::PeerError::Protocol(message) => PeerSyncError::Protocol { detail: message },
            network::PeerError::Tls(message) => PeerSyncError::Tls { detail: message },
            network::PeerError::Cancelled(message) => PeerSyncError::Cancelled { detail: message },
            network::PeerError::LeaseHeld(message) => PeerSyncError::LeaseHeld { detail: message },
        }
    }
}

pub(super) type PeerFfiResult<T> = Result<T, PeerSyncError>;

/// A peer found by discovery. Discovery is never authentication: this
/// only says a SyncFlow device claims to exist at `host:tcp_port`.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct DiscoveredPeer {
    pub name: String,
    pub host: String,
    pub tcp_port: u16,
    pub protocol: Option<u32>,
    pub hash_algorithm: Option<String>,
}

impl From<network::DiscoveredPeer> for DiscoveredPeer {
    fn from(peer: network::DiscoveredPeer) -> Self {
        DiscoveredPeer {
            name: peer.name,
            host: peer.host,
            tcp_port: peer.tcp_port,
            protocol: peer.protocol,
            hash_algorithm: peer.hash_algorithm,
        }
    }
}

/// Result of pairing. Store `token` in the platform key store
/// (Keychain/Keystore); the server keeps only its salted hash.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct PairingResult {
    pub device_id: String,
    pub token: String,
    pub server_name: Option<String>,
    /// To save with the credentials; `None` without encryption.
    pub server_fingerprint: Option<String>,
}

impl From<network::PairingResult> for PairingResult {
    fn from(result: network::PairingResult) -> Self {
        PairingResult {
            device_id: result.device_id,
            token: result.token,
            server_name: result.server_name,
            server_fingerprint: result.server_fingerprint,
        }
    }
}

/// One per-file outcome of a peer sync.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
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

impl From<network::PeerActionResult> for PeerActionResult {
    fn from(result: network::PeerActionResult) -> Self {
        PeerActionResult {
            kind: result.kind.into(),
            path: result.path,
            direction: result.direction.map(Direction::from),
            reason: result.reason,
            status: result.status.into(),
            detail: result.detail,
            resumed_from_bytes: result.resumed_from_bytes,
            preserved_path: result.preserved_path,
            conflict_copy: result.conflict_copy,
        }
    }
}

/// Result of a peer sync. `success` means nothing failed or conflicted.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct PeerSyncReport {
    pub success: bool,
    pub counts: HashMap<String, u64>,
    pub results: Vec<PeerActionResult>,
    pub transaction_id: Option<String>,
    pub server_name: Option<String>,
}

impl From<network::PeerSyncReport> for PeerSyncReport {
    fn from(report: network::PeerSyncReport) -> Self {
        PeerSyncReport {
            success: report.success,
            counts: report.counts.into_iter().collect(),
            results: report
                .results
                .into_iter()
                .map(PeerActionResult::from)
                .collect(),
            transaction_id: report.transaction_id,
            server_name: report.server_name,
        }
    }
}

/// Credentials issued at pairing. `server_name` may be empty.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct PeerCredentials {
    pub host: String,
    pub port: u16,
    pub device_id: String,
    pub token: String,
    pub server_name: String,
    pub paired_at: String,
    pub fingerprint: Option<String>,
}

impl From<network::PeerCredentials> for PeerCredentials {
    fn from(credentials: network::PeerCredentials) -> Self {
        PeerCredentials {
            host: credentials.host,
            port: credentials.port,
            device_id: credentials.device_id,
            token: credentials.token,
            server_name: credentials.server_name,
            paired_at: credentials.paired_at,
            fingerprint: credentials.fingerprint,
        }
    }
}

/// Save pairing credentials to `peers.json` in `state_dir`; returns its path.
#[uniffi::export]
pub fn save_peer_credentials(
    state_dir: String,
    host: String,
    port: u16,
    device_id: String,
    token: String,
    server_name: String,
    fingerprint: Option<String>,
) -> PeerFfiResult<String> {
    let path = network::save_peer_credentials(
        &host,
        port,
        &device_id,
        &token,
        &server_name,
        fingerprint.as_deref(),
        Some(Path::new(&state_dir)),
    )?;
    Ok(path.to_string_lossy().into_owned())
}

/// Load the credentials saved for `host:port`, or `None`.
#[uniffi::export]
pub fn load_peer_credentials(
    state_dir: String,
    host: String,
    port: u16,
) -> PeerFfiResult<Option<PeerCredentials>> {
    let credentials = network::load_peer_credentials(&host, port, Some(Path::new(&state_dir)))?;
    Ok(credentials.map(PeerCredentials::from))
}

/// PEM file paths and options for a TLS peer connection. A server needs
/// `cert_file` + `key_file`; a client verifies against `ca_file`.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct PeerTlsFiles {
    pub cert_file: Option<String>,
    pub key_file: Option<String>,
    pub ca_file: Option<String>,
    /// Encrypt without verifying the server. Safe while pairing, where the code proves it.
    pub insecure: bool,
    /// Accept only the certificate with this fingerprint.
    pub fingerprint: Option<String>,
}

pub(super) fn peer_tls(tls: Option<PeerTlsFiles>) -> Option<network::PeerTlsConfig> {
    tls.map(|tls| network::PeerTlsConfig {
        cert_file: tls.cert_file.map(PathBuf::from),
        key_file: tls.key_file.map(PathBuf::from),
        ca_file: tls.ca_file.map(PathBuf::from),
        insecure: tls.insecure,
        fingerprint: tls.fingerprint,
    })
}

/// How to reach and identify to a peer, shared by the client calls.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct PeerConnectionConfig {
    pub host: String,
    pub port: u16,
    pub device_name: String,
    pub platform: String,
    /// `None` connects in plaintext (trusted networks only).
    pub tls: Option<PeerTlsFiles>,
}

impl PeerConnectionConfig {
    fn client(&self) -> network::PeerClient {
        network::PeerClient::new(self.client_config())
    }

    pub(crate) fn client_config(&self) -> network::PeerClientConfig {
        let mut config =
            network::PeerClientConfig::new(self.host.clone(), self.port, self.device_name.clone());
        config.platform = self.platform.clone();
        config.tls = peer_tls(self.tls.clone());
        config
    }
}

/// Render `text` (a `syncflow://pair?...` link) as a terminal QR code.
#[uniffi::export]
pub fn render_pairing_qr(text: String) -> PeerFfiResult<String> {
    use qrcode::render::unicode::Dense1x2;
    let code = qrcode::QrCode::new(text.as_bytes()).map_err(|err| PeerSyncError::InvalidInput {
        detail: format!("cannot encode QR code: {err}"),
    })?;
    // Inverted so it scans on the usual dark terminal background.
    Ok(code
        .render::<Dense1x2>()
        .dark_color(Dense1x2::Light)
        .light_color(Dense1x2::Dark)
        .build())
}

/// Generate a short pairing code (e.g. `483-920`) to show out of band
/// while a peer server offers pairing.
#[uniffi::export]
pub fn generate_pairing_code() -> PeerFfiResult<String> {
    Ok(network::generate_pairing_code()?)
}

/// Look for peers for `timeout_ms`. `target` is a broadcast address or one host.
#[uniffi::export]
pub fn discover_peers(
    timeout_ms: u64,
    port: u16,
    target: String,
) -> PeerFfiResult<Vec<DiscoveredPeer>> {
    let peers = network::discover_peers(Duration::from_millis(timeout_ms), port, &target)?;
    Ok(peers.into_iter().map(DiscoveredPeer::from).collect())
}

/// Pair with a peer using the short code it shows. Returns the device
/// id + token to store in the platform key store.
#[uniffi::export]
pub fn pair_with_peer(
    connection: PeerConnectionConfig,
    code: String,
) -> PeerFfiResult<PairingResult> {
    Ok(connection.client().pair(&code)?.into())
}

/// Sync `source_dir` with a paired peer.
#[uniffi::export]
pub fn sync_with_peer(
    connection: PeerConnectionConfig,
    source_dir: String,
    mode: SyncMode,
    device_id: String,
    token: String,
    exclusions: Vec<String>,
) -> PeerFfiResult<PeerSyncReport> {
    let client = connection.client();
    let report = client.sync(
        &PathBuf::from(source_dir),
        mode.into(),
        &device_id,
        &token,
        &exclusions,
        None,
    )?;
    Ok(report.into())
}

/// Handle to a running peer server. Created by [`start_peer_server`];
/// `stop()` is idempotent and dropping the handle also stops it.
#[derive(Debug, uniffi::Object)]
pub struct PeerServerHandle {
    inner: Mutex<Option<network::PeerServer>>,
}

#[uniffi::export]
impl PeerServerHandle {
    /// The bound TCP port (useful when started with port 0).
    pub fn port(&self) -> u16 {
        self.inner
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .as_ref()
            .map(|server| server.port())
            .unwrap_or(0)
    }

    /// Whether another device is syncing with this one right now.
    pub fn is_syncing(&self) -> bool {
        self.inner
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .as_ref()
            .is_some_and(|server| server.is_syncing())
    }

    /// Offer or withdraw pairing with a short code shown out of band.
    pub fn set_pairing_code(&self, pairing_code: Option<String>) {
        if let Some(server) = self
            .inner
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .as_ref()
        {
            server.set_pairing_code(pairing_code);
        }
    }

    /// Stop accepting connections. In-flight syncs are not interrupted.
    pub fn stop(&self) {
        let server = self
            .inner
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .take();
        drop(server);
    }
}

/// Serve `root` to paired peers. New devices can pair while `pairing_code` is set.
#[uniffi::export]
pub fn start_peer_server(
    root: String,
    state_dir: String,
    host: String,
    port: u16,
    name: String,
    pairing_code: Option<String>,
    tls: Option<PeerTlsFiles>,
) -> PeerFfiResult<Arc<PeerServerHandle>> {
    let mut config = network::PeerServerConfig::new(PathBuf::from(root), PathBuf::from(state_dir));
    config.host = host;
    config.port = port;
    config.name = name;
    config.pairing_code = pairing_code;
    config.tls = peer_tls(tls);
    Ok(PeerServerHandle::wrap(network::PeerServer::start(config)?))
}

impl PeerServerHandle {
    pub(crate) fn wrap(server: network::PeerServer) -> Arc<Self> {
        Arc::new(PeerServerHandle {
            inner: Mutex::new(Some(server)),
        })
    }
}

/// Handle to a running discovery responder. Created by
/// [`start_discovery_responder`]; `stop()` is idempotent.
#[derive(Debug, uniffi::Object)]
pub struct DiscoveryResponderHandle {
    inner: Mutex<Option<network::DiscoveryResponder>>,
}

#[uniffi::export]
impl DiscoveryResponderHandle {
    /// The bound UDP port (useful when started with port 0).
    pub fn port(&self) -> u16 {
        self.inner
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .as_ref()
            .map(|responder| responder.port())
            .unwrap_or(0)
    }

    pub fn stop(&self) {
        let responder = self
            .inner
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .take();
        drop(responder);
    }
}

/// Start answering UDP discovery probes with this device's name and the
/// TCP port its peer server listens on. Discovery is not authentication.
#[uniffi::export]
pub fn start_discovery_responder(
    name: String,
    tcp_port: u16,
    host: String,
    udp_port: u16,
) -> PeerFfiResult<Arc<DiscoveryResponderHandle>> {
    let responder = network::DiscoveryResponder::start(&name, tcp_port, &host, udp_port)?;
    Ok(Arc::new(DiscoveryResponderHandle {
        inner: Mutex::new(Some(responder)),
    }))
}
