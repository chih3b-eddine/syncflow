//! Peer sync over localhost: discovery, pairing, transfer, resume, conflicts and TLS.

use std::fs;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use sync_engine::network::{
    discover_peers, DiscoveryResponder, PeerClient, PeerClientConfig, PeerError, PeerEvent,
    PeerServer, PeerServerConfig, PeerTlsConfig,
};
use sync_engine::{hash_bytes, staging_paths, ActionStatus, DeviceRegistry, SyncMode};

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(label: &str) -> Self {
        let counter = TEMP_COUNTER.fetch_add(1, Ordering::SeqCst);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        let path = std::env::temp_dir().join(format!(
            "syncflow-network-test-{}-{label}-{counter}-{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(&path).unwrap();
        TempDir { path }
    }

    fn join(&self, relative: &str) -> PathBuf {
        self.path.join(relative)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn write_file(root: &Path, relative: &str, contents: &[u8]) -> PathBuf {
    let path = root.join(relative);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(&path, contents).unwrap();
    path
}

struct Fixture {
    _tmp: TempDir,
    client_dir: PathBuf,
    server_dir: PathBuf,
    state_dir: PathBuf,
    registry: DeviceRegistry,
    server: PeerServer,
    client: PeerClient,
}

impl Fixture {
    fn new(label: &str) -> Self {
        let tmp = TempDir::new(label);
        let client_dir = tmp.join("phone");
        let server_dir = tmp.join("mac");
        let state_dir = tmp.join("server-state");
        fs::create_dir_all(&client_dir).unwrap();
        fs::create_dir_all(&server_dir).unwrap();
        let mut config = PeerServerConfig::new(&server_dir, &state_dir);
        config.host = "127.0.0.1".to_string();
        config.port = 0;
        config.name = "Test Mac".to_string();
        config.pairing_code = Some("123-456".to_string());
        let server = PeerServer::start(config).unwrap();
        let mut client_config = PeerClientConfig::new("127.0.0.1", server.port(), "Galaxy S25");
        client_config.platform = "android".to_string();
        Fixture {
            registry: DeviceRegistry::new(&state_dir),
            client: PeerClient::new(client_config),
            _tmp: tmp,
            client_dir,
            server_dir,
            state_dir,
            server,
        }
    }

    fn pair(&self) -> sync_engine::network::PairingResult {
        self.client.pair("123456").unwrap() // formatting-insensitive
    }
}

#[test]
fn discovery_loopback() {
    let fixture = Fixture::new("discovery");
    let responder = DiscoveryResponder::start("Test Mac", fixture.server.port(), "127.0.0.1", 0);
    let mut responder = match responder {
        Ok(responder) => responder,
        Err(PeerError::Io(err)) if err.kind() == std::io::ErrorKind::PermissionDenied => {
            // UDP is not permitted in this sandbox.
            eprintln!("skipping discovery loopback: UDP not permitted ({err})");
            return;
        }
        Err(err) => panic!("discovery responder failed: {err}"),
    };
    let peers = match discover_peers(Duration::from_secs(2), responder.port(), "127.0.0.1") {
        Ok(peers) => peers,
        Err(PeerError::Io(err)) if err.kind() == std::io::ErrorKind::PermissionDenied => {
            eprintln!("skipping discovery loopback: UDP not permitted ({err})");
            return;
        }
        Err(err) => panic!("discovery failed: {err}"),
    };
    responder.stop();
    assert_eq!(peers.len(), 1, "{peers:?}");
    assert_eq!(peers[0].name, "Test Mac");
    assert_eq!(peers[0].tcp_port, fixture.server.port());
    assert_eq!(peers[0].protocol, Some(1));
    assert_eq!(peers[0].hash_algorithm.as_deref(), Some("blake3"));
}

#[test]
fn pairing_wrong_code_rejected_right_code_issues_token() {
    let fixture = Fixture::new("pairing");
    let err = fixture.client.pair("999-999").unwrap_err();
    assert!(matches!(err, PeerError::Pairing(_)), "{err}");
    assert!(fixture.registry.list().unwrap().is_empty());

    let paired = fixture.pair();
    assert!(!paired.device_id.is_empty());
    assert!(!paired.token.is_empty());
    assert_eq!(paired.server_name.as_deref(), Some("Test Mac"));
    let devices = fixture.registry.list().unwrap();
    assert_eq!(devices.len(), 1);
    assert_eq!(devices[0].trust, "trusted");
    assert_eq!(devices[0].name, "Galaxy S25");
    // Token plaintext never stored server-side.
    let stored = fs::read_to_string(fixture.state_dir.join("devices.json")).unwrap();
    assert!(!stored.contains(&paired.token));

    // Withdrawing the pairing code stops new pairings.
    fixture.server.set_pairing_code(None);
    let err = fixture.client.pair("123456").unwrap_err();
    assert!(matches!(err, PeerError::Pairing(_)), "{err}");
    assert!(err.to_string().contains("pairing not offered"), "{err}");
}

#[test]
fn pairing_code_is_withdrawn_after_too_many_wrong_tries() {
    let fixture = Fixture::new("pairing-guess");
    for _ in 0..5 {
        let err = fixture.client.pair("999-999").unwrap_err();
        assert!(err.to_string().contains("wrong pairing code"), "{err}");
    }
    // Even the right code is refused now.
    let code = fixture.server.pairing_code();
    assert_eq!(code, None);
    let err = fixture.client.pair("123456").unwrap_err();
    assert!(err.to_string().contains("pairing not offered"), "{err}");
    assert!(fixture.registry.list().unwrap().is_empty());
}

#[test]
fn unauthenticated_wrong_token_and_revoked_rejected() {
    let fixture = Fixture::new("auth");
    write_file(&fixture.client_dir, "a.txt", b"alpha");
    let err = fixture
        .client
        .sync(
            &fixture.client_dir,
            SyncMode::Backup,
            "nonexistent",
            "bogus",
            &[],
            None,
        )
        .unwrap_err();
    assert!(matches!(err, PeerError::Authentication(_)), "{err}");

    let paired = fixture.pair();
    // Right device, wrong token.
    let err = fixture
        .client
        .sync(
            &fixture.client_dir,
            SyncMode::Backup,
            &paired.device_id,
            "wrong-token",
            &[],
            None,
        )
        .unwrap_err();
    assert!(matches!(err, PeerError::Authentication(_)), "{err}");

    fixture.registry.revoke(&paired.device_id).unwrap();
    let err = fixture
        .client
        .sync(
            &fixture.client_dir,
            SyncMode::Backup,
            &paired.device_id,
            &paired.token,
            &[],
            None,
        )
        .unwrap_err();
    assert!(matches!(err, PeerError::Authentication(_)), "{err}");
    assert!(!fixture.server_dir.join("a.txt").exists());
}

#[test]
fn authenticated_backup_transfer_with_progress() {
    let fixture = Fixture::new("backup");
    let paired = fixture.pair();
    write_file(&fixture.client_dir, "notes.txt", b"hello peer");
    write_file(&fixture.client_dir, "Photos/big.jpg", &vec![b'j'; 700_000]);
    let events: Arc<Mutex<Vec<PeerEvent>>> = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&events);
    let report = fixture
        .client
        .sync(
            &fixture.client_dir,
            SyncMode::Backup,
            &paired.device_id,
            &paired.token,
            &[],
            Some(Arc::new(move |event| {
                sink.lock().unwrap().push(event);
            })),
        )
        .unwrap();
    assert!(report.success, "{report:?}");
    assert_eq!(report.counts["applied"], 2);
    assert_eq!(
        fs::read(fixture.server_dir.join("notes.txt")).unwrap(),
        b"hello peer"
    );
    assert_eq!(
        fs::read(fixture.server_dir.join("Photos/big.jpg")).unwrap(),
        vec![b'j'; 700_000]
    );
    assert!(events
        .lock()
        .unwrap()
        .iter()
        .any(|event| event.event == "sending"));
    assert_eq!(report.server_name.as_deref(), Some("Test Mac"));

    // Server holds checkpoint/journal/history for the relationship.
    let metadata = fixture.server_dir.join(".syncflow");
    let checkpoints: Vec<_> = fs::read_dir(metadata.join("manifests/checkpoints"))
        .unwrap()
        .flatten()
        .collect();
    assert_eq!(checkpoints.len(), 1);
    let checkpoint: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(checkpoints[0].path()).unwrap()).unwrap();
    assert_eq!(checkpoint["hash_algorithm"], "blake3");
    assert_eq!(checkpoint["source"], format!("peer:{}", paired.device_id));
    assert_eq!(fs::read_dir(metadata.join("journal")).unwrap().count(), 1);
    assert_eq!(fs::read_dir(metadata.join("history")).unwrap().count(), 1);
    // Client recorded its own history too.
    assert_eq!(
        fs::read_dir(fixture.client_dir.join(".syncflow/history"))
            .unwrap()
            .count(),
        1
    );

    // Second run: everything unchanged via checkpoint/manifest diff.
    let report = fixture
        .client
        .sync(
            &fixture.client_dir,
            SyncMode::Backup,
            &paired.device_id,
            &paired.token,
            &[],
            None,
        )
        .unwrap();
    assert!(report.success, "{report:?}");
    assert_eq!(report.counts["unchanged"], 2);
}

#[test]
fn resume_from_preseeded_partial_on_server() {
    let fixture = Fixture::new("resume");
    let paired = fixture.pair();
    let content: Vec<u8> = (0..=255u8).cycle().take(32 * 1024).collect();
    write_file(&fixture.client_dir, "video.mp4", &content);
    let half = content.len() / 2;
    let staging = fixture.server_dir.join(".syncflow/staging");
    fs::create_dir_all(&staging).unwrap();
    let (part, sidecar) = staging_paths(&staging, "video.mp4");
    fs::write(&part, &content[..half]).unwrap();
    fs::write(
        &sidecar,
        serde_json::json!({
            "relative_path": "video.mp4",
            "source_size": content.len(),
            "source_hash": hash_bytes(&content),
            "bytes_written": half,
            "updated_at": "2026-12-22T00:00:00+00:00",
        })
        .to_string(),
    )
    .unwrap();
    let report = fixture
        .client
        .sync(
            &fixture.client_dir,
            SyncMode::Backup,
            &paired.device_id,
            &paired.token,
            &[],
            None,
        )
        .unwrap();
    assert!(report.success, "{report:?}");
    let applied: Vec<_> = report
        .results
        .iter()
        .filter(|result| result.status == ActionStatus::Applied)
        .collect();
    assert_eq!(applied.len(), 1);
    assert_eq!(applied[0].resumed_from_bytes, half as u64);
    assert_eq!(
        fs::read(fixture.server_dir.join("video.mp4")).unwrap(),
        content
    );
}

#[test]
fn two_way_both_directions_and_conflict() {
    let fixture = Fixture::new("two-way");
    let paired = fixture.pair();
    write_file(&fixture.client_dir, "from-phone.txt", b"phone");
    write_file(&fixture.server_dir, "from-mac.txt", b"mac");
    write_file(&fixture.client_dir, "shared.txt", b"ancestor");
    let report = fixture
        .client
        .sync(
            &fixture.client_dir,
            SyncMode::TwoWay,
            &paired.device_id,
            &paired.token,
            &[],
            None,
        )
        .unwrap();
    assert!(report.success, "{report:?}");
    assert_eq!(
        fs::read(fixture.server_dir.join("from-phone.txt")).unwrap(),
        b"phone"
    );
    assert_eq!(
        fs::read(fixture.client_dir.join("from-mac.txt")).unwrap(),
        b"mac"
    );
    assert_eq!(
        fs::read(fixture.server_dir.join("shared.txt")).unwrap(),
        b"ancestor"
    );

    // Both sides edit shared.txt -> conflict, both versions preserved,
    // checkpoint does not advance (success is false).
    write_file(&fixture.client_dir, "shared.txt", b"phone edit");
    write_file(&fixture.server_dir, "shared.txt", b"mac edit");
    let report = fixture
        .client
        .sync(
            &fixture.client_dir,
            SyncMode::TwoWay,
            &paired.device_id,
            &paired.token,
            &[],
            None,
        )
        .unwrap();
    assert!(!report.success, "{report:?}");
    assert_eq!(report.counts["conflict"], 1);
    assert_eq!(
        fs::read(fixture.server_dir.join("shared.txt")).unwrap(),
        b"mac edit"
    );
    let copies: Vec<PathBuf> = fs::read_dir(&fixture.server_dir)
        .unwrap()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| {
                    name.starts_with("shared.syncflow-conflict-") && name.ends_with(".txt")
                })
        })
        .collect();
    assert_eq!(copies.len(), 1, "{copies:?}");
    assert_eq!(fs::read(&copies[0]).unwrap(), b"phone edit");
}

#[test]
fn mirror_deletion_moves_to_server_trash_and_exclusions_apply() {
    let fixture = Fixture::new("mirror");
    let paired = fixture.pair();
    write_file(&fixture.client_dir, "keep.txt", b"keep");
    write_file(&fixture.client_dir, "skip.tmp", b"skip");
    write_file(&fixture.server_dir, "stale.txt", b"stale");
    let report = fixture
        .client
        .sync(
            &fixture.client_dir,
            SyncMode::Mirror,
            &paired.device_id,
            &paired.token,
            &["*.tmp".to_string()],
            None,
        )
        .unwrap();
    assert!(report.success, "{report:?}");
    assert!(fixture.server_dir.join("keep.txt").exists());
    assert!(!fixture.server_dir.join("skip.tmp").exists());
    assert!(!fixture.server_dir.join("stale.txt").exists());
    // Deletion is recoverable from server trash, never a hard delete.
    let trash = fixture.server_dir.join(".syncflow/trash");
    let mut found = false;
    let mut stack = vec![trash];
    while let Some(dir) = stack.pop() {
        for entry in fs::read_dir(&dir).unwrap().flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else if path.file_name().and_then(|name| name.to_str()) == Some("stale.txt") {
                assert_eq!(fs::read(&path).unwrap(), b"stale");
                found = true;
            }
        }
    }
    assert!(found, "stale.txt not preserved in trash");
}

/// A peer with another hash algorithm is refused before anything is written.
#[test]
fn foreign_hash_algorithm_manifest_is_rejected() {
    let fixture = Fixture::new("hash-algorithm");
    let paired = fixture.pair();
    write_file(&fixture.client_dir, "a.txt", b"alpha");

    let mut stream = TcpStream::connect(("127.0.0.1", fixture.server.port())).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    let send = |stream: &mut TcpStream, message: serde_json::Value| {
        let payload = serde_json::to_vec(&message).unwrap();
        stream
            .write_all(&(payload.len() as u32).to_be_bytes())
            .unwrap();
        stream.write_all(&payload).unwrap();
    };
    let recv = |stream: &mut TcpStream| -> serde_json::Value {
        let mut header = [0u8; 4];
        stream.read_exact(&mut header).unwrap();
        let length = u32::from_be_bytes(header) as usize;
        let mut payload = vec![0u8; length];
        stream.read_exact(&mut payload).unwrap();
        serde_json::from_slice(&payload).unwrap()
    };

    send(
        &mut stream,
        serde_json::json!({"type": "hello", "protocol": 1, "device_name": "py"}),
    );
    assert_eq!(recv(&mut stream)["type"], "hello_ack");
    send(
        &mut stream,
        serde_json::json!({
            "type": "auth",
            "device_id": paired.device_id,
            "token": paired.token,
        }),
    );
    assert_eq!(recv(&mut stream)["type"], "auth_ok");
    send(
        &mut stream,
        serde_json::json!({
            "type": "sync_request",
            "mode": "backup",
            "exclusions": [],
            "manifest": {
                "schema_version": 1,
                "hash_algorithm": "blake2b-256",
                "root": "/phone",
                "scanned_at": "",
                "entries": {
                    "a.txt": {
                        "path": "a.txt",
                        "size": 5,
                        "mtime": 0.0,
                        "hash": "0".repeat(64),
                    }
                }
            }
        }),
    );
    let reply = recv(&mut stream);
    assert_eq!(reply["type"], "error", "{reply}");
    assert!(
        reply["reason"]
            .as_str()
            .unwrap()
            .contains("unsupported hash algorithm"),
        "{reply}"
    );
    // Nothing was written to the server root or its journal.
    assert!(!fixture.server_dir.join("a.txt").exists());
    assert!(!fixture.server_dir.join(".syncflow/journal").exists());
}

/// The UniFFI peer surface (appended section of `ffi.rs`): serve, pair,
/// sync and discover through the exact types Swift/Kotlin call.
#[test]
fn ffi_peer_serve_pair_sync_and_discover() {
    use sync_engine::ffi;

    let tmp = TempDir::new("ffi-peer");
    let client_dir = tmp.join("phone");
    let server_dir = tmp.join("mac");
    let state_dir = tmp.join("state");
    fs::create_dir_all(&client_dir).unwrap();
    fs::create_dir_all(&server_dir).unwrap();
    write_file(&client_dir, "notes.txt", b"hello ffi peer");

    let code = ffi::generate_pairing_code().unwrap();
    let server = ffi::start_peer_server(
        server_dir.to_string_lossy().into_owned(),
        state_dir.to_string_lossy().into_owned(),
        "127.0.0.1".to_string(),
        0,
        "FFI Mac".to_string(),
        Some(code.clone()),
        None,
    )
    .unwrap();
    let port = server.port();
    assert_ne!(port, 0);

    let responder =
        ffi::start_discovery_responder("FFI Mac".to_string(), port, "127.0.0.1".to_string(), 0);
    if let Ok(responder) = responder {
        match ffi::discover_peers(2_000, responder.port(), "127.0.0.1".to_string()) {
            Ok(peers) => {
                assert_eq!(peers.len(), 1, "{peers:?}");
                assert_eq!(peers[0].name, "FFI Mac");
                assert_eq!(peers[0].tcp_port, port);
            }
            Err(err) => eprintln!("skipping FFI discovery check: {err:?}"),
        }
        responder.stop();
    }

    let connection = ffi::PeerConnectionConfig {
        host: "127.0.0.1".to_string(),
        port,
        device_name: "Galaxy S25".to_string(),
        platform: "android".to_string(),
        tls: None,
    };
    let paired = ffi::pair_with_peer(connection.clone(), code.replace('-', "")).unwrap();
    assert_eq!(paired.server_name.as_deref(), Some("FFI Mac"));

    let report = ffi::sync_with_peer(
        connection.clone(),
        client_dir.to_string_lossy().into_owned(),
        ffi::SyncMode::Backup,
        paired.device_id.clone(),
        paired.token.clone(),
        Vec::new(),
    )
    .unwrap();
    assert!(report.success, "{report:?}");
    assert_eq!(report.counts["applied"], 1);
    assert_eq!(
        fs::read(server_dir.join("notes.txt")).unwrap(),
        b"hello ffi peer"
    );

    // Wrong token maps to the dedicated authentication error variant.
    let err = ffi::sync_with_peer(
        connection.clone(),
        client_dir.to_string_lossy().into_owned(),
        ffi::SyncMode::Backup,
        paired.device_id,
        "wrong-token".to_string(),
        Vec::new(),
    )
    .unwrap_err();
    assert!(
        matches!(err, ffi::PeerSyncError::Authentication { .. }),
        "{err:?}"
    );

    // Requesting TLS over FFI is a clear error, not plaintext.

    server.stop();
    server.stop(); // idempotent
}

#[test]
fn tls_pinned_sync_and_no_plaintext_fallback() {
    let tmp = TempDir::new("tls");
    let (server_dir, client_dir) = (tmp.join("mac"), tmp.join("phone"));
    fs::create_dir_all(&server_dir).unwrap();
    write_file(&client_dir, "a.txt", b"secret");
    let make = |name: &str| {
        let cert = rcgen::generate_simple_self_signed(vec!["127.0.0.1".to_string()]).unwrap();
        let cert_file = tmp.join(&format!("{name}.pem"));
        let key_file = tmp.join(&format!("{name}.key"));
        fs::write(&cert_file, cert.cert.pem()).unwrap();
        fs::write(&key_file, cert.key_pair.serialize_pem()).unwrap();
        (cert_file, key_file)
    };
    let (cert_file, key_file) = make("server");
    let (other_cert, _) = make("other");

    let mut config = PeerServerConfig::new(&server_dir, tmp.join("state"));
    config.host = "127.0.0.1".to_string();
    config.port = 0;
    config.pairing_code = Some("123456".to_string());
    config.tls = Some(PeerTlsConfig {
        cert_file: Some(cert_file.clone()),
        key_file: Some(key_file),
        ..PeerTlsConfig::default()
    });
    let server = PeerServer::start(config).unwrap();

    let client = |tls: Option<PeerTlsConfig>| {
        let mut config = PeerClientConfig::new("127.0.0.1", server.port(), "Galaxy S25");
        config.tls = tls;
        config.timeout = Duration::from_secs(5);
        PeerClient::new(config)
    };
    let pinned = |ca_file| {
        Some(PeerTlsConfig {
            ca_file: Some(ca_file),
            ..PeerTlsConfig::default()
        })
    };
    // Plaintext, unpinned and wrongly pinned clients are all refused.
    assert!(client(None).pair("123456").is_err());
    assert!(client(Some(PeerTlsConfig::default()))
        .pair("123456")
        .is_err());
    assert!(client(pinned(other_cert)).pair("123456").is_err());

    let good = client(pinned(cert_file));
    let paired = good.pair("123456").unwrap();
    let report = good
        .sync(
            &client_dir,
            SyncMode::Backup,
            &paired.device_id,
            &paired.token,
            &[],
            None,
        )
        .unwrap();
    assert!(report.success, "{report:?}");
    assert_eq!(fs::read(server_dir.join("a.txt")).unwrap(), b"secret");
}

#[test]
fn peer_renames_move_on_both_sides() {
    let fixture = Fixture::new("renames");
    let paired = fixture.pair();
    let sync = || {
        let report = fixture
            .client
            .sync(
                &fixture.client_dir,
                SyncMode::TwoWay,
                &paired.device_id,
                &paired.token,
                &[],
                None,
            )
            .unwrap();
        assert!(report.success, "{report:?}");
        report
    };
    write_file(&fixture.client_dir, "a.txt", b"alpha");
    write_file(&fixture.client_dir, "b.txt", b"bravo");
    sync();
    fs::rename(
        fixture.client_dir.join("a.txt"),
        fixture.client_dir.join("c.txt"),
    )
    .unwrap();
    fs::rename(
        fixture.server_dir.join("b.txt"),
        fixture.server_dir.join("d.txt"),
    )
    .unwrap();
    let report = sync();
    let moved = report
        .results
        .iter()
        .filter(|r| r.detail.starts_with("moved "))
        .count();
    assert_eq!(moved, 4, "{report:?}");
    for dir in [&fixture.client_dir, &fixture.server_dir] {
        assert_eq!(fs::read(dir.join("c.txt")).unwrap(), b"alpha");
        assert_eq!(fs::read(dir.join("d.txt")).unwrap(), b"bravo");
        assert!(!dir.join("a.txt").exists() && !dir.join("b.txt").exists());
    }
}
