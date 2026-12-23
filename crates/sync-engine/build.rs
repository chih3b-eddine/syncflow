//! Expose the repo-root `VERSION` file (the single source of truth,
//! see docs/releasing.md) to the crate as `SYNCFLOW_VERSION`, re-exported
//! as `sync_engine::VERSION`. Falls back to the Cargo.toml version when
//! the crate is built outside the repo (e.g. from a packaged tarball
//! without the repo root); scripts/sync-version.py keeps the two equal.

use std::path::Path;

fn main() {
    let version_file = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../VERSION");
    println!("cargo:rerun-if-changed={}", version_file.display());
    let version = std::fs::read_to_string(&version_file)
        .map(|text| text.trim().trim_start_matches('v').to_owned())
        .ok()
        .filter(|text| !text.is_empty())
        .unwrap_or_else(|| env!("CARGO_PKG_VERSION").to_owned());
    println!("cargo:rustc-env=SYNCFLOW_VERSION={version}");
}
