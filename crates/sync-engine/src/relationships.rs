//! Persistent sync relationships (plan §4: mode is per folder
//! relationship). Port of `syncflow_engine/relationships.py`, including
//! the `relationships.json` shape in the device state directory, so a
//! state directory written by the Python engine is readable here and
//! vice versa. The schedule field is stored and displayed; scheduled
//! execution belongs to the native apps' background schedulers or cron.

use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::control::{CancellationToken, SyncProgress};
use crate::error::{Error, Result};
use crate::model::{SyncMode, SyncResult};
use crate::network::default_state_dir;
use crate::sync::{sync_directories_with_control, SyncOptions};
use crate::util;

/// One persistent source -> destination sync relationship.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Relationship {
    pub id: String,
    pub name: String,
    pub source: String,
    pub destination: String,
    /// Serialized as the CLI name (`two-way`), matching Python.
    #[serde(
        serialize_with = "serialize_mode",
        deserialize_with = "deserialize_mode"
    )]
    pub mode: SyncMode,
    #[serde(default)]
    pub exclusions: Vec<String>,
    #[serde(default)]
    pub schedule: Option<String>,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub created_at: String,
    #[serde(default)]
    pub last_run_at: Option<String>,
    #[serde(default)]
    pub last_status: Option<String>,
}

fn default_true() -> bool {
    true
}

fn serialize_mode<S: serde::Serializer>(
    mode: &SyncMode,
    serializer: S,
) -> std::result::Result<S::Ok, S::Error> {
    serializer.serialize_str(mode.cli_name())
}

fn deserialize_mode<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> std::result::Result<SyncMode, D::Error> {
    let value = String::deserialize(deserializer)?;
    SyncMode::parse(&value).map_err(serde::de::Error::custom)
}

/// Resolve the state directory (override, else `$SYNCFLOW_HOME`, else
/// `~/.syncflow`), creating it if needed. Shared with the device
/// registry in [`crate::network`].
pub fn resolve_state_dir(override_dir: Option<&Path>) -> Result<PathBuf> {
    default_state_dir(override_dir).map_err(|err| match err {
        crate::network::PeerError::Io(err) => Error::Io(err),
        crate::network::PeerError::Json(err) => Error::Json(err),
        other => Error::InvalidInput(other.to_string()),
    })
}

fn absolute(path: &Path) -> PathBuf {
    if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()
            .map(|cwd| cwd.join(path))
            .unwrap_or_else(|_| path.to_path_buf())
    }
}

/// JSON-backed CRUD store for relationships in the state directory.
/// Loads/saves on every operation, like the Python store.
#[derive(Debug, Clone)]
pub struct RelationshipStore {
    state_dir: PathBuf,
}

impl RelationshipStore {
    pub fn new(state_dir: impl Into<PathBuf>) -> Self {
        RelationshipStore {
            state_dir: state_dir.into(),
        }
    }

    pub fn with_default_state_dir(override_dir: Option<&Path>) -> Result<Self> {
        Ok(RelationshipStore::new(resolve_state_dir(override_dir)?))
    }

    pub fn state_dir(&self) -> &Path {
        &self.state_dir
    }

    fn path(&self) -> PathBuf {
        self.state_dir.join("relationships.json")
    }

    fn load(&self) -> Result<Vec<Relationship>> {
        let path = self.path();
        if !path.is_file() {
            return Ok(Vec::new());
        }
        Ok(serde_json::from_str(&fs::read_to_string(&path)?)?)
    }

    fn save(&self, relationships: &[Relationship]) -> Result<()> {
        fs::create_dir_all(&self.state_dir)?;
        util::write_json_atomic(&self.path(), &relationships)
    }

    /// Create and persist a relationship. Names must be unique.
    pub fn create(
        &self,
        name: &str,
        source: &Path,
        destination: &Path,
        mode: SyncMode,
        exclusions: Vec<String>,
        schedule: Option<String>,
    ) -> Result<Relationship> {
        let mut relationships = self.load()?;
        if relationships.iter().any(|r| r.name == name) {
            return Err(Error::InvalidInput(format!(
                "a relationship named {name:?} already exists"
            )));
        }
        let relationship = Relationship {
            id: util::generate_uuid_v4(),
            name: name.to_string(),
            source: util::path_string(&absolute(source)),
            destination: util::path_string(&absolute(destination)),
            mode,
            exclusions,
            schedule,
            enabled: true,
            created_at: util::utc_now_iso(),
            last_run_at: None,
            last_status: None,
        };
        relationships.push(relationship.clone());
        self.save(&relationships)?;
        Ok(relationship)
    }

    pub fn list(&self) -> Result<Vec<Relationship>> {
        self.load()
    }

    /// Look up by exact id, id prefix, or name.
    pub fn get(&self, id_or_name: &str) -> Result<Relationship> {
        let relationships = self.load()?;
        for rel in &relationships {
            if rel.id == id_or_name || rel.name == id_or_name {
                return Ok(rel.clone());
            }
        }
        let matches: Vec<&Relationship> = relationships
            .iter()
            .filter(|r| r.id.starts_with(id_or_name))
            .collect();
        if matches.len() == 1 {
            return Ok(matches[0].clone());
        }
        Err(Error::InvalidInput(format!(
            "no relationship matching {id_or_name:?}"
        )))
    }

    /// Delete a relationship definition (never touches synced files).
    pub fn delete(&self, id_or_name: &str) -> Result<Relationship> {
        let target = self.get(id_or_name)?;
        let remaining: Vec<Relationship> = self
            .load()?
            .into_iter()
            .filter(|r| r.id != target.id)
            .collect();
        self.save(&remaining)?;
        Ok(target)
    }

    pub fn update(&self, relationship: &Relationship) -> Result<()> {
        let updated: Vec<Relationship> = self
            .load()?
            .into_iter()
            .map(|r| {
                if r.id == relationship.id {
                    relationship.clone()
                } else {
                    r
                }
            })
            .collect();
        self.save(&updated)
    }

    /// Run a relationship now, recording last-run status on it.
    pub fn run(
        &self,
        id_or_name: &str,
        progress: Option<&dyn Fn(&SyncProgress)>,
        cancel: &CancellationToken,
    ) -> Result<SyncResult> {
        let mut relationship = self.get(id_or_name)?;
        if !relationship.enabled {
            return Err(Error::InvalidInput(format!(
                "relationship {:?} is disabled",
                relationship.name
            )));
        }
        let options = SyncOptions {
            exclusions: relationship.exclusions.clone(),
            ..SyncOptions::default()
        };
        let result = sync_directories_with_control(
            Path::new(&relationship.source),
            Path::new(&relationship.destination),
            relationship.mode,
            &options,
            progress,
            cancel,
        )?;
        relationship.last_run_at = Some(result.finished_at.clone());
        relationship.last_status = Some(
            if result.success() {
                "success"
            } else if result.cancelled {
                "cancelled"
            } else {
                "completed_with_issues"
            }
            .to_string(),
        );
        self.update(&relationship)?;
        Ok(result)
    }
}
