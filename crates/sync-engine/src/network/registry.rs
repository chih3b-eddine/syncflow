//! Devices this one lets in, and the credentials it uses with others.

use super::*;

/// Trust status of a known device.
pub const TRUST_TRUSTED: &str = "trusted";
pub const TRUST_PENDING: &str = "pending";
pub const TRUST_REVOKED: &str = "revoked";

/// A known device. Only a salted hash of its token is kept.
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

pub(super) fn default_platform() -> String {
    "unknown".to_string()
}

pub(super) fn default_trust() -> String {
    TRUST_PENDING.to_string()
}

/// The state directory: `override_dir`, else `$SYNCFLOW_HOME`, else `~/.syncflow`.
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

/// Expand a leading `~/` to the home directory.
pub(super) fn expand_tilde(path: &Path) -> PeerResult<PathBuf> {
    let text = path.to_string_lossy();
    if text == "~" {
        return home_dir();
    }
    if let Some(rest) = text.strip_prefix("~/") {
        return Ok(home_dir()?.join(rest));
    }
    Ok(path.to_path_buf())
}

pub(super) fn home_dir() -> PeerResult<PathBuf> {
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

/// Known devices, in `devices.json`.
/// Read on every use, so revoking a device takes effect at once.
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

    /// Issue a new token and return it; only its salted hash is stored.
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
    /// Updates `last_seen_at` on success.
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

/// Credentials issued at pairing, stored with `0600` permissions.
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
    /// The only certificate to accept; `None` when paired without encryption.
    #[serde(default)]
    pub fingerprint: Option<String>,
}

/// Store credentials issued at pairing in `peers.json` (mode `0600` on
/// Unix). Returns the file path.
pub fn save_peer_credentials(
    host: &str,
    port: u16,
    device_id: &str,
    token: &str,
    server_name: &str,
    fingerprint: Option<&str>,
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
            fingerprint: fingerprint.map(str::to_string),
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
