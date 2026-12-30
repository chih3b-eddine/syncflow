//! Who may pair and who may connect.

use std::fs;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::PathBuf;
use std::time::Duration;

use serde_json::{json, Value};
use sync_engine::{
    list_partners, pair_partner, set_sync_mode, Identity, Partner, PeerClientConfig, PeerError,
    PeerResult, PeerServer, PeerServerConfig, RemoteFolder, Side, SyncMode,
};

struct Pair {
    _temp: tempfile::TempDir,
    mac_state: PathBuf,
    phone_state: PathBuf,
    server: PeerServer,
}

impl Pair {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let path = |name: &str| temp.path().join(name);
        let (mac, mac_state, phone_state) = (path("mac"), path("mac-state"), path("phone-state"));
        fs::create_dir_all(&mac).unwrap();
        fs::write(mac.join("private.txt"), "private").unwrap();
        let server = PeerServer::start(PeerServerConfig {
            host: "127.0.0.1".to_string(),
            port: 0,
            name: "Test Mac".to_string(),
            pairing_code: Some("123-456".to_string()),
            ..PeerServerConfig::new(&mac, &mac_state)
        })
        .unwrap();
        Pair {
            _temp: temp,
            mac_state,
            phone_state,
            server,
        }
    }

    fn config(&self) -> PeerClientConfig {
        PeerClientConfig::new("127.0.0.1", self.server.port(), "Test Phone")
    }

    fn pair(&self, code: &str) -> PeerResult<Partner> {
        let identity = Identity {
            name: "Test Phone".to_string(),
            platform: "android".to_string(),
            port: 1,
        };
        pair_partner(self.config(), code, &identity, &self.phone_state)
    }

    fn refusal(&self, code: &str) -> String {
        let err = self.pair(code).unwrap_err();
        assert!(matches!(err, PeerError::Pairing(_)), "{err}");
        err.to_string()
    }
}

#[test]
fn a_code_pairs_one_device_and_its_token_is_not_stored() {
    let pair = Pair::new();
    assert!(pair.refusal("999-999").contains("wrong pairing code"));
    assert!(list_partners(&pair.mac_state).unwrap().is_empty());

    let partner = pair.pair("123456").unwrap(); // The dash does not matter.
    assert_eq!(partner.name, "Test Mac");
    let known = fs::read_to_string(pair.mac_state.join("devices.json")).unwrap();
    assert!(known.contains("Test Phone") && !known.contains(&partner.token));

    assert!(pair.refusal("123456").contains("pairing not offered"));
}

#[test]
fn a_code_is_withdrawn_after_too_many_wrong_tries() {
    let pair = Pair::new();
    for _ in 0..5 {
        assert!(pair.refusal("999-999").contains("wrong pairing code"));
    }
    assert!(pair.refusal("123456").contains("pairing not offered"));
    assert!(list_partners(&pair.mac_state).unwrap().is_empty());
}

/// Send `messages` as an unknown program would, and return the last answer.
fn talk(port: u16, messages: &[Value]) -> Value {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    let mut answer = Value::Null;
    for message in messages {
        let text = message.to_string();
        stream
            .write_all(&(text.len() as u32).to_be_bytes())
            .unwrap();
        stream.write_all(text.as_bytes()).unwrap();
        let mut length = [0; 4];
        stream.read_exact(&mut length).unwrap();
        let mut body = vec![0; u32::from_be_bytes(length) as usize];
        stream.read_exact(&mut body).unwrap();
        answer = serde_json::from_slice(&body).unwrap();
    }
    answer
}

#[test]
fn a_device_that_is_not_paired_sees_nothing() {
    let pair = Pair::new();
    let partner = pair.pair("123456").unwrap();
    let hello = json!({"type": "hello", "protocol": 1, "device_name": "someone"});
    let login = |id: &str, token: &str| json!({"type": "auth", "device_id": id, "token": token});
    let port = pair.server.port();
    for attempt in [
        json!({"type": "folder_open", "node_id": "someone"}),
        login("nonexistent", "bogus"),
        login(&partner.device_id, "wrong"),
    ] {
        assert_eq!(talk(port, &[hello.clone(), attempt])["type"], "rejected");
    }

    let right = login(&partner.device_id, &partner.token);
    assert_eq!(
        talk(port, &[hello.clone(), right.clone()])["type"],
        "auth_ok"
    );
    // Paired, but naming a device it is not.
    let other = json!({"type": "folder_open", "node_id": "someone-else"});
    let answer = talk(port, &[hello.clone(), right.clone(), other]);
    assert_eq!(answer["type"], "error", "{answer}");
    // A request only old versions send.
    let old = json!({"type": "sync_request", "mode": "mirror"});
    assert_eq!(talk(port, &[hello, right, old])["type"], "error");
}

#[test]
fn an_older_version_cannot_sync_a_folder_that_goes_one_way() {
    let pair = Pair::new();
    let partner = pair.pair("123456").unwrap();
    let phone = list_partners(&pair.mac_state).unwrap().remove(0).id;
    let open = || {
        let login = json!({"type": "auth", "device_id": partner.device_id, "token": partner.token});
        talk(
            pair.server.port(),
            &[
                json!({"type": "hello", "protocol": 1, "device_name": "old"}),
                login,
                // An older version sends no rule.
                json!({"type": "folder_open", "node_id": phone}),
            ],
        )
    };
    assert_eq!(open()["type"], "folder_opened");
    for mode in [SyncMode::Mirror, SyncMode::Backup] {
        set_sync_mode(&pair.mac_state, &phone, mode, Side::OtherDevice).unwrap();
        let answer = open();
        assert_eq!(answer["type"], "error");
        assert!(answer["reason"].as_str().unwrap().contains("update"));
    }
}

#[test]
fn a_new_token_is_needed_after_unpairing() {
    let pair = Pair::new();
    let partner = pair.pair("123456").unwrap();
    let connect = || RemoteFolder::connect(&pair.phone_state, &partner.id, &pair.config());
    assert!(connect().is_ok());
    let known = list_partners(&pair.mac_state).unwrap().remove(0);
    sync_engine::unpair(&pair.mac_state, &known.id).unwrap();
    assert!(matches!(connect(), Err(PeerError::Authentication(_))));
}
