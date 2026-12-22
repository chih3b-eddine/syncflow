//! SyncFlow shared synchronization engine.
//!
//! This crate is the Rust implementation of the shared engine from the
//! SyncFlow product plan (§5.2): the logic every endpoint (Android,
//! macOS, portable SSD library) shares, while native apps own platform
//! file access, permissions, discovery and UI. It reproduces the
//! semantics of the tested Python reference engine in `syncflow_engine/`
//! — that package's tests are the behavioral specification for this port.
//!
//! # What is implemented
//!
//! - Sync modes per relationship (plan §4): backup (send-only, deletions
//!   never propagate), mirror (destination reflects source, deletions go
//!   to trash) and two-way (both directions; both-changed since the
//!   checkpoint, or delete-vs-modify, is a conflict preserving both
//!   versions). See [`plan::build_plan`] and [`sync::sync_directories`].
//! - Portable SSD library identity and layout (plan §6): stable library
//!   ID in `SyncFlow/library.json`, `data/{Photos,Videos,Documents,
//!   Music,Other}`, and `manifests/ history/ versions/ trash/ staging/
//!   journal/` metadata. See [`library::init_library`].
//! - Chunked, resumable, hash-verified transfers (plan §9): staging
//!   `.part` files with JSON sidecar checkpoints, BLAKE3 verification
//!   before an atomic rename into place, cross-filesystem fallback.
//!   See [`transfer::copy_resumable`].
//! - Duplicate and name-collision detection (plan §10), version/trash
//!   preservation (plan §11), journal + history records for every run,
//!   and a checkpoint that advances only after a fully successful,
//!   verified run.
//! - OS-noise ignore rules (`.DS_Store`, `._*`, `.Spotlight-V100`,
//!   `.Trashes`, `.fseventsd`) and metadata directories (`SyncFlow/`,
//!   `.syncflow/`) excluded from scans (plan §9).
//!
//! # What is not implemented here
//!
//! Connection adapters (USB device-to-device, Wi-Fi, remote), discovery
//! and pairing, the wire protocol, encryption at rest, and the native
//! Android/macOS apps. The plan's §18 crate list (`storage`, `manifests`,
//! `transfer`, `discovery`, `protocol`) is folded into modules of this
//! single crate for now — see `crates/README.md` for the module map — so
//! there are no empty placeholder crates. `discovery` and `protocol`
//! have no module yet because there is no code to put in them.
//!
//! UniFFI bindings for Kotlin/Swift are defined as a contract in
//! `uniffi/syncflow.udl` but are not wired into the build yet; see
//! `crates/README.md`.
//!
//! # Example shape
//!
//! ```no_run
//! use std::path::Path;
//! use sync_engine::{sync_directories, Result, SyncMode};
//!
//! fn backup_photos() -> Result<bool> {
//!     let result = sync_directories(
//!         Path::new("/phone/DCIM"),
//!         Path::new("/Volumes/SSD/Photos"),
//!         SyncMode::Backup,
//!     )?;
//!     Ok(result.success())
//! }
//! ```

pub mod duplicates;
pub mod error;
pub mod hash;
pub mod library;
pub mod model;
pub mod plan;
pub mod scan;
pub mod sync;
pub mod transfer;

pub(crate) mod util;

pub use duplicates::{find_exact_duplicates, find_name_collisions, DuplicateGroup, NameCollision};
pub use error::{Error, Result};
pub use hash::{hash_bytes, hash_file, HASH_ALGORITHM};
pub use library::{
    init_library, library_status, recognize_library, LibraryInfo, LibraryStatus, DATA_CATEGORIES,
    LIBRARY_SCHEMA_VERSION, METADATA_DIR_NAME, METADATA_SUBDIRS,
};
pub use model::{
    ActionKind, ActionResult, ActionStatus, Direction, FileEntry, Manifest, PlanAction, SyncMode,
    SyncPlan, SyncResult, MANIFEST_SCHEMA_VERSION,
};
pub use plan::build_plan;
pub use scan::{is_ignored_name, scan_directory, IGNORED_NAMES, ROOT_METADATA_DIRS};
pub use sync::{
    load_checkpoint, load_history, metadata_root_for, plan_directories, sync_directories,
    sync_directories_with_chunk_size, CHECKPOINT_SCHEMA_VERSION, PLAIN_METADATA_DIR_NAME,
};
pub use transfer::{
    copy_resumable, move_into_place, preserve_file, staging_paths, DEFAULT_CHUNK_SIZE,
};

/// Engine crate version.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
