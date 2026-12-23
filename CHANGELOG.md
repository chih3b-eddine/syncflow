# Changelog

All notable changes to SyncFlow are recorded here. The version in the
repo-root `VERSION` file is the single source of truth; releases are
tagged `vX.Y.Z` (see `docs/releasing.md`). The release workflow uses the
matching section below as the GitHub release notes.

## [Unreleased]

- macOS app now bundles and uses the Rust engine (target architecture):
  the Swift `LocalSyncEngine` and all Swift sync logic are deleted;
  `RustSyncEngine` maps the app protocol onto the UniFFI Swift bindings,
  statically linked via an XCFramework built by
  `scripts/build-macos-engine.sh` (arm64 only). Conflict resolution is
  now destination-side Rust semantics. First compile is macOS CI;
  device testing on the M4/SSD is still pending.

- Rust is now the single source of truth for the sync engine
  (`docs/adr/0003-rust-source-of-truth.md`): the Python CLI is a thin
  wrapper over the Rust engine's UniFFI bindings, and the duplicated
  pure-Python engine modules are deleted. Build/stage the native
  library for the CLI with `python3 scripts/build-python-cli.py`.
  `--version`, `check-update`, `update` and `encryption-status` work
  without the native library; engine commands name that fix command
  when it is missing.
- Breaking: file hashing is BLAKE3 (was BLAKE2b-256 in the Python
  engine), so manifest/checkpoint hashes differ from previous Python
  runs and the first sync re-plans files against old checkpoints.
- Breaking: TLS peer transport is not yet available in the Rust
  engine. `--cert`/`--key` (`serve`) and `--cafile`/`--insecure`
  (`pair`/`peer-sync`) are still accepted but now fail with a clear
  error instead of syncing in plaintext; use a trusted LAN or
  Tailscale until TLS lands.
- Breaking: `syncflow_engine` no longer re-exports the engine API
  (`SyncMode`, `sync_directories`, ...); it exports `__version__`
  only. Use the CLI or `syncflow_engine._native.load_bindings()`.
- Breaking: release artifacts are trimmed to what is used — the
  unsigned macOS arm64 app, a per-platform Python CLI tarball
  (`syncflow-vX.Y.Z-python-macos-arm64.tar.gz`, bundling the Rust
  engine's native library + UniFFI bindings with a `syncflow`
  launcher; extract and run `./syncflow`), and `SHA256SUMS`. The
  platform-independent Python zipapp/source tarball and the
  standalone Rust library artifacts are gone. `syncflow update` now
  stages the CLI tarball matching the current platform (still
  confirmation + SHA-256 verification, never self-replacing).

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
