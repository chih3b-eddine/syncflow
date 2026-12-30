//! Two devices as the apps run them: separate processes, encrypted, paired by code.

use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use sync_engine::ffi::{
    accept_rule, add_rule, contact_device, pair_device, pairing_fingerprint, rules_overview,
    settle_versions, start_device_server, sync_rule, FolderOptions, PeerConnectionConfig,
    PeerSyncError,
};
use sync_engine::{
    FolderSyncReport, KeepVersion, Overview, RuleChoices, RuleState, Side, SyncMode,
};

const CODE: &str = "123-456";
const SERVER: &str = "SYNCFLOW_TEST_SERVER";

/// Not a test of its own: the other device, when started by [`Devices::new`].
#[test]
fn other_device() {
    let Ok(base) = std::env::var(SERVER) else {
        return;
    };
    let state = format!("{base}/mac-state");
    let server =
        start_device_server(state.clone(), 0, "Mac".to_string(), Some(CODE.to_string())).unwrap();
    let fingerprint = pairing_fingerprint(state.clone()).unwrap();
    println!("\nready {} {fingerprint}", server.port());
    // Someone here accepts every rule, until the test is done.
    std::thread::spawn(move || loop {
        let seen = rules_overview(state.clone(), String::new()).unwrap();
        for rule in seen.rules {
            if rule.state == RuleState::Asked {
                accept_rule(state.clone(), rule.id, format!("{base}/mac")).unwrap();
            }
        }
        std::thread::sleep(Duration::from_millis(20));
    });
    let _ = std::io::stdin().read_to_end(&mut Vec::new());
}

struct Devices {
    temp: tempfile::TempDir,
    server: Child,
    fingerprint: String,
    connection: PeerConnectionConfig,
}

impl Devices {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        fs::create_dir(temp.path().join("mac")).unwrap();
        fs::create_dir(temp.path().join("phone")).unwrap();
        let mut server = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "other_device", "--nocapture"])
            .env(SERVER, temp.path())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let line = BufReader::new(server.stdout.take().unwrap())
            .lines()
            .map(Result::unwrap)
            .find(|line| line.starts_with("ready "))
            .expect("the other device did not start");
        let mut words = line.split(' ').skip(1);
        let port = words.next().unwrap().parse().unwrap();
        Devices {
            temp,
            server,
            fingerprint: words.next().unwrap().to_string(),
            connection: PeerConnectionConfig {
                host: "127.0.0.1".to_string(),
                port,
                device_name: "Phone".to_string(),
                platform: "android".to_string(),
            },
        }
    }

    fn mac(&self) -> PathBuf {
        self.temp.path().join("mac")
    }

    fn phone(&self) -> PathBuf {
        self.temp.path().join("phone")
    }

    fn root(&self) -> String {
        self.phone().to_str().unwrap().to_string()
    }

    fn state(&self) -> String {
        format!("{}-state", self.root())
    }

    fn pair(&self, code: &str, fingerprint: Option<String>) -> Result<String, PeerSyncError> {
        let connection = self.connection.clone();
        pair_device(
            connection,
            code.to_string(),
            49320,
            self.state(),
            fingerprint,
        )
    }

    /// Add a rule with the paired device and wait until it is accepted there.
    fn share(&self, device: &str) -> String {
        let choices = RuleChoices {
            device: device.to_string(),
            folder: self.root(),
            other_folder: String::new(),
            mode: SyncMode::TwoWay,
            source: Side::ThisDevice,
            automatic: true,
        };
        let id = add_rule(self.state(), choices).unwrap();
        let end = Instant::now() + Duration::from_secs(10);
        while self.look().rules[0].state != RuleState::Ready {
            assert!(Instant::now() < end, "never accepted");
            contact_device(self.state(), device.to_string(), self.connection.clone());
        }
        id
    }

    fn sync(&self, rule: &str) -> Result<FolderSyncReport, PeerSyncError> {
        sync_rule(
            self.state(),
            rule.to_string(),
            self.connection.clone(),
            FolderOptions::default(),
            None,
            None,
        )
    }

    fn look(&self) -> Overview {
        rules_overview(self.state(), String::new()).unwrap()
    }

    fn turn_off(&mut self) {
        let _ = self.server.kill();
        let _ = self.server.wait();
    }
}

impl Drop for Devices {
    fn drop(&mut self) {
        self.turn_off();
    }
}

fn write(folder: &Path, path: &str, bytes: &[u8]) {
    let target = folder.join(path);
    fs::create_dir_all(target.parent().unwrap()).unwrap();
    fs::File::create(target).unwrap().write_all(bytes).unwrap();
}

#[test]
fn a_typed_code_pairs_and_syncs_both_ways() {
    let devices = Devices::new();
    assert!(devices.pair("000-000", None).is_err());
    let mac = devices.pair(CODE, None).unwrap();
    let rule = devices.share(&mac);
    write(&devices.phone(), "photos/one.jpg", &vec![b'p'; 3_000_000]);
    write(&devices.mac(), "notes.txt", b"from the mac");

    let report = devices.sync(&rule).unwrap();

    assert_eq!(report.sent, ["photos/one.jpg"]);
    assert_eq!(report.received, ["notes.txt"]);
    let photo = fs::metadata(devices.mac().join("photos/one.jpg")).unwrap();
    assert_eq!(photo.len(), 3_000_000);
    let notes = fs::read(devices.phone().join("notes.txt")).unwrap();
    assert_eq!(notes, b"from the mac");
    // The code worked once.
    assert!(devices.pair(CODE, None).is_err());
}

#[test]
fn a_conflict_is_settled_on_both_devices() {
    let devices = Devices::new();
    let mac = devices.pair(CODE, None).unwrap();
    let rule = devices.share(&mac);
    write(&devices.phone(), "notes.txt", b"first");
    devices.sync(&rule).unwrap();
    assert!(!devices.look().rules[0].sync_due);
    write(&devices.phone(), "notes.txt", b"from the phone");
    write(&devices.mac(), "notes.txt", b"from the mac!");
    assert!(devices.look().rules[0].sync_due);
    assert_eq!(devices.sync(&rule).unwrap().conflicts, ["notes.txt"]);

    let copy = devices.look().rules.remove(0).conflicts.remove(0).copy.path;
    let wanted = fs::read(devices.phone().join(&copy)).unwrap();
    settle_versions(devices.root(), devices.state(), copy, KeepVersion::Copy).unwrap();
    assert!(devices.sync(&rule).unwrap().complete());

    for folder in [devices.phone(), devices.mac()] {
        let files: Vec<_> = fs::read_dir(&folder)
            .unwrap()
            .map(|child| child.unwrap())
            .filter(|child| child.path().is_file())
            .map(|child| child.file_name())
            .collect();
        assert_eq!(files, ["notes.txt"]);
        assert_eq!(fs::read(folder.join("notes.txt")).unwrap(), wanted);
    }
    assert!(!devices.look().rules[0].sync_due);
}

#[test]
fn a_device_that_is_off_is_reported_as_such() {
    let mut devices = Devices::new();
    let mac = devices.pair(CODE, None).unwrap();
    let rule = devices.share(&mac);
    devices.turn_off();
    let err = devices.sync(&rule).unwrap_err();
    assert!(matches!(err, PeerSyncError::Unreachable { .. }), "{err}");
}

#[test]
fn a_scanned_code_refuses_another_certificate() {
    let devices = Devices::new();
    assert!(devices.pair(CODE, Some("0".repeat(64))).is_err());
    devices
        .pair(CODE, Some(devices.fingerprint.clone()))
        .unwrap();
}
