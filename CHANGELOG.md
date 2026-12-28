# Changelog

All notable changes to SyncFlow are recorded here. The version in the
repo-root `VERSION` file is the single source of truth; releases are
tagged `vX.Y.Z` (see `docs/releasing.md`). The release workflow uses the
matching section below as the GitHub release notes.

## [Unreleased]

- New app icon: the gradient S.
- A plain background (black in dark mode) replaces the moving shapes.
- Sync and pair over a USB cable between phone and Mac, with no developer
  options: plug in and open SyncFlow.
- Duplicates: the newest copy of each file is kept by default.
- Android: a light tap on a folder or a step back now shows its highlight.
- Android: the QR scanner stays upright.
- The app is black from the moment it opens, including the Mac title bar.
- The highlight on the tabs and the theme selector can be dragged. It stretches
  like liquid as it slides, and bounces into place.
- A quick tap now shows the press highlight, not only a long one.
- One loading sign everywhere: an infinity loop in the icon's colours.
- Duplicates and Recently deleted: tap a file to preview it.
- The Clean tab is now called Duplicates, and the icon no longer repeats in
  every screen's header.
- Tabs are now Devices, Files, Duplicates, Stats and Settings, with a sliding
  highlight and the app name and version under them. Adding a device moved to
  a button at the top of Devices.
- App icon, accent colours taken from it, and press feedback (glow, bounce and
  an optional vibration).
- Files: a clickable path bar, filters by file type and synced devices, sorting
  by name, type or date modified, tinted folders, and previews of pictures,
  songs and PDFs.
- Duplicates: scan again, and choose which copy to keep for all groups at once.
- Stats: one card per device with a bar of file types.
- "Check for updates now" shows progress and answers in a popup. Panel titles
  and close buttons stay in place while their content scrolls.

## [0.2.0]

First packaged release.

**The apps were redesigned around one sync folder per device.** Where later
entries describe libraries, sync modes, saved folder pairs, the activity log,
certificate import or USB through `adb reverse` in the apps, those are gone
from the apps; the command line still has them.

- One sync folder per device; everything inside it syncs both ways. Empty
  folders are not synced.
- A deletion is applied elsewhere only after you approve it.
- Pairing works both ways; connections between the apps are always encrypted.
- New Home, Files, Duplicates, Dashboard and Settings screens, the same on
  Android and macOS.
- Deleted files can be restored for 30 days.
- Pairing tokens are now stored by the engine in the app's private data, not in
  the Android Keystore or macOS Keychain.

- A sync stops before writing when the destination does not have enough free
  space.
- Engine and apps can sync a selection of files and folders.
- Android: create and recognise the SSD library; syncs run as a foreground
  service with notifications, a queue, pause and cancel; saved folder pairs and
  exclusions; file browsing with multi-selection, search and duplicate review
  (unverified).
- macOS: copy selected files; list and revoke paired devices (unverified).
- Pairing tokens are kept in the Android Keystore and the macOS Keychain.
- Fixed: the generated Kotlin bindings did not compile. Breaking for binding
  users: the error field `message` is now `detail`.
- User, recovery and device-replacement guides.

- Peer sync supports TLS (`--cert`/`--key` on `serve`, `--cafile` on
  `pair`/`peer-sync`). Plaintext remains the default.
- Local syncs reuse hashes of unchanged files instead of re-reading them.
- Mirror and two-way syncs, local and peer, apply renames as moves.
- `serve --pair --qr` shows a pairing link as a QR code; `pair` accepts it.
- Peer sync card in the macOS app; first Android app (both unverified).
- `prune --max-bytes` caps the space used by old versions and trash.
- Bonjour/mDNS discovery alongside UDP broadcast.
- Android: five tabs, sync modes with preview, conflicts, history, drive
  detection, QR pairing, USB through `adb reverse` (unverified).
- macOS: receive from the phone, with pairing code and QR (unverified).
- Release workflow builds an Android APK.
- `syncflow --version`, `check-update` and `update`; macOS update banner.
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
