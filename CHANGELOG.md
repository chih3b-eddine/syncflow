# Changelog

All notable changes to SyncFlow are recorded here. The version in the
repo-root `VERSION` file is the single source of truth; releases are
tagged `vX.Y.Z` (see `docs/releasing.md`). The release workflow uses the
matching section below as the GitHub release notes.

## [Unreleased]

## [0.2.0]

First packaged release. Version numbers across the Python engine
(already 0.2.0), the Rust crate, and the macOS app are reconciled to a
single `VERSION` file at 0.2.0.

- GitHub release packaging: Python zipapp + source tarball, Rust engine
  library with Swift/Kotlin UniFFI bindings (macOS arm64/x86_64, Linux
  x86_64, Windows x86_64), unsigned macOS app builds, `SHA256SUMS`.
- `syncflow --version`, `syncflow check-update`, and `syncflow update`
  (downloads, SHA-256-verifies, and stages a release; never replaces
  itself silently).
- macOS app update banner with a daily, opt-out GitHub Releases check.
