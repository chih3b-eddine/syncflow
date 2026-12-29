//! Exposes the repo's VERSION file as `SYNCFLOW_VERSION`, or the Cargo.toml version outside the
//! repo.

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
