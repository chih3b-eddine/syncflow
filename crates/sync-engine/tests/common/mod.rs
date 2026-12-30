//! Devices with folders and rules, shared by the tests.
#![allow(dead_code)]

use std::fs;
use std::path::{Path, PathBuf};

use sync_engine::{
    accept_rule, add_drive, add_rule, contact, list_partners, list_rules, overview, pair_partner,
    sync_rule, FolderSyncOptions, FolderSyncReport, Identity, Link, LocalFolder, PeerClientConfig,
    PeerResult, PeerServer, PeerServerConfig, Rule, RuleChoices, RuleSummary, Side, SyncMode,
};

pub struct Device {
    _temp: tempfile::TempDir,
    pub root: PathBuf,
    pub state: PathBuf,
}

impl Device {
    pub fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("folder");
        let state = temp.path().join("state");
        fs::create_dir_all(&root).unwrap();
        Device {
            _temp: temp,
            root,
            state,
        }
    }

    pub fn id(&self) -> String {
        use sync_engine::Folder;
        self.folder().id().to_string()
    }

    pub fn folder(&self) -> LocalFolder {
        LocalFolder::device(&self.root, &self.state).unwrap()
    }

    /// Another folder of this device.
    pub fn make(&self, path: &str) -> PathBuf {
        let folder = self.root.with_file_name(path);
        fs::create_dir_all(&folder).unwrap();
        folder
    }

    pub fn write(&self, path: &str, text: &str) {
        let target = self.root.join(path);
        fs::create_dir_all(target.parent().unwrap()).unwrap();
        fs::write(target, text).unwrap();
    }

    pub fn delete(&self, path: &str) {
        fs::remove_file(self.root.join(path)).unwrap();
    }

    pub fn read(&self, path: &str) -> String {
        fs::read_to_string(self.root.join(path)).unwrap()
    }

    pub fn exists(&self, path: &str) -> bool {
        self.root.join(path).exists()
    }

    pub fn files(&self) -> Vec<String> {
        files(&self.root)
    }

    pub fn rule(&self, id: &str) -> Option<Rule> {
        let mut rules = list_rules(&self.state).unwrap().into_iter();
        rules.find(|rule| rule.id == id)
    }

    pub fn card(&self, id: &str) -> RuleSummary {
        let seen = overview(&self.state, &[]).unwrap();
        seen.rules.into_iter().find(|rule| rule.id == id).unwrap()
    }

    pub fn sync(&self, rule: &str) -> PeerResult<FolderSyncReport> {
        self.sync_with(rule, &FolderSyncOptions::default())
    }

    pub fn sync_with(
        &self,
        rule: &str,
        options: &FolderSyncOptions<'_>,
    ) -> PeerResult<FolderSyncReport> {
        sync_rule(&self.state, rule, &client(0), options)
    }

    pub fn serve(&self) -> PeerServer {
        PeerServer::start(PeerServerConfig {
            host: "127.0.0.1".to_string(),
            port: 0,
            name: "Mac".to_string(),
            pairing_code: Some("123456".to_string()),
            ..PeerServerConfig::new(&self.state)
        })
        .unwrap()
    }
}

/// `name=contents` of every file directly in `root`, sorted.
pub fn files(root: &Path) -> Vec<String> {
    let mut found: Vec<String> = fs::read_dir(root)
        .unwrap()
        .map(|child| child.unwrap().path())
        .filter(|path| path.is_file())
        .map(|path| {
            let name = path.file_name().unwrap().to_str().unwrap();
            format!("{name}={}", fs::read_to_string(&path).unwrap())
        })
        .collect();
    found.sort();
    found
}

/// A rule both ways, for syncs that need no more than that.
pub fn link() -> Link {
    Link {
        id: "link".to_string(),
        ..Default::default()
    }
}

pub fn client(port: u16) -> PeerClientConfig {
    PeerClientConfig::new("127.0.0.1", port, "Phone")
}

pub fn choices(device: &str, folder: &Path) -> RuleChoices {
    RuleChoices {
        device: device.to_string(),
        folder: folder.to_str().unwrap().to_string(),
        other_folder: String::new(),
        mode: SyncMode::TwoWay,
        source: Side::ThisDevice,
        automatic: false,
    }
}

/// Two paired devices that can both reach each other.
pub struct Paired {
    pub phone: Device,
    pub mac: Device,
    pub servers: [PeerServer; 2],
    pub mac_id: String,
    pub phone_id: String,
}

impl Paired {
    pub fn new() -> Self {
        let (phone, mac) = (Device::new(), Device::new());
        let servers = [phone.serve(), mac.serve()];
        let identity = Identity {
            name: "Phone".to_string(),
            platform: "android".to_string(),
            port: servers[0].port(),
        };
        let config = client(servers[1].port());
        let mac_id = pair_partner(config, "123456", &identity, &phone.state)
            .unwrap()
            .id;
        let phone_id = list_partners(&mac.state).unwrap().remove(0).id;
        Paired {
            phone,
            mac,
            servers,
            mac_id,
            phone_id,
        }
    }

    /// The phone reaches the Mac, and both compare their rules.
    pub fn meet(&self) -> bool {
        contact(&self.phone.state, &self.mac_id, &client(0)).unwrap()
    }

    /// A rule for both devices' folders, added on the phone and accepted on the Mac.
    pub fn share(&self, change: impl FnOnce(&mut RuleChoices)) -> String {
        let mut chosen = choices(&self.mac_id, &self.phone.root);
        change(&mut chosen);
        let id = add_rule(&self.phone.state, &chosen).unwrap();
        self.meet();
        accept_rule(&self.mac.state, &id, self.mac.root.to_str().unwrap()).unwrap();
        self.meet();
        id
    }
}

/// A plugged-in drive.
pub struct Ssd {
    pub top: tempfile::TempDir,
}

impl Ssd {
    pub fn new() -> Self {
        Ssd {
            top: tempfile::tempdir().unwrap(),
        }
    }

    pub fn folder(&self) -> PathBuf {
        self.make("Copy")
    }

    pub fn make(&self, path: &str) -> PathBuf {
        let folder = self.top.path().join(path);
        fs::create_dir_all(&folder).unwrap();
        folder
    }

    pub fn known_to(&self, device: &Device) -> String {
        add_drive(&device.state, "SSD", self.top.path()).unwrap().id
    }

    pub fn choices(&self, device: &Device) -> RuleChoices {
        RuleChoices {
            other_folder: self.folder().to_str().unwrap().to_string(),
            ..choices(&self.known_to(device), &device.root)
        }
    }

    /// A rule between the device's folder and this drive's.
    pub fn share(&self, device: &Device) -> String {
        add_rule(&device.state, &self.choices(device)).unwrap()
    }
}
