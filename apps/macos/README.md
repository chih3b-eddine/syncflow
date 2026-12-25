# SyncFlow for macOS

Native Swift + SwiftUI client for the SyncFlow personal file-sync ecosystem
(Android phone + Mac + portable external SSD library), implementing the macOS
client from the product plan (`docs/product-plan.md` §5.2, §12.2, §13). The
sync engine is Rust (`crates/sync-engine`, single source of truth, ADR 0003),
statically linked into the app and called through UniFFI Swift bindings —
there is no Swift sync logic.

## Verification status

**Rust-engine swap landed 2026-12-24; CI compile + device verification
pending.** The previous Swift-engine app was CI-verified 2026-12-22. The
Rust-backed build's first compile is the macOS CI job (it builds the
engine XCFramework, then `swift build` + `swift test`); it has not yet
been run on the target MacBook Air 13" M4 or against the real SSD — that
manual run is the next check after CI. Targets macOS 13+, arm64 only,
conservative Swift 5.9 / SwiftUI / AppKit APIs.

## Implemented scope

App shell and navigation (plan §13, dark-first charcoal/navy, electric blue +
soft cyan, rounded cards):

- **Home** — this Mac, connected volumes with recognized SyncFlow libraries
  (a folder containing `SyncFlow/library.json`, identified by stable library
  ID), active job with progress/cancel, recent activity, issues needing
  attention (unresolved conflicts, failed runs).
- **Files** — copy selected files and folders into another folder (backup
  mode); folder picker (`NSOpenPanel`), security-scoped bookmarks
  persisted across launches, browse bookmarked folders and volumes with
  size/date, name filter, multi-selection, reveal in Finder, hand a folder to
  Sync setup as source/destination, duplicate + name-collision scan
  (review-only; never auto-deletes).
- **Sync** — folder relationships (source, destination, mode) with
  plain-language mode descriptions and a mirror warning; create/delete; dry-run
  plan preview; run now with per-file/byte progress and cancellation.
- **Activity** — run history (success/issues/cancelled/failed, per-file
  detail) and conflict resolution: keep both / keep source / keep destination,
  recorded in the history store, losing version preserved.
- **Devices** — sync with another computer (pairing token in the Keychain),
  receive from the phone (pairing code and QR), list and revoke paired
  devices, removable-volume list. The older trusted-device cards on this tab
  are a local list only and do not affect who can connect.
- **Menu bar extra** — status (idle/syncing %/conflicts), run a relationship,
  cancel, open window, quit.

Engine (`Sources/SyncFlow/Engine/`, behind the `SyncEngine` protocol):

- `RustSyncEngine`: the sole conformance — a thin mapping layer over the
  UniFFI bindings (`SyncFlowEngine` SwiftPM target, generated code) and
  the Rust static library (XCFramework binaryTarget). Planning, hashing
  (BLAKE3), chunked resumable transfer, journal/checkpoint, duplicates,
  library recognition and conflict resolution all run in Rust,
  identically to the Python CLI.
- Modes (plan §4): **backup** send-only, deletions never propagate;
  **mirror** destination reflects source, destination-only files to trash;
  **two-way** both directions, deletions propagate, both-changed since the
  last verified checkpoint is a conflict with both versions preserved.
  Overwrites go to `versions/`, deletions to `trash/` — nothing is
  silently discarded. Progress callbacks + cooperative cancellation are
  wired through the Rust progress listener / cancel handle.
- Volume monitoring via `FileManager.mountedVolumeURLs` + `NSWorkspace`
  mount/unmount/rename notifications; sleep prevention during a sync via a
  `ProcessInfo` activity assertion, released promptly after (plan §12.2).
- App state (relationships, devices, bookmarks, history) persisted as JSON in
  `~/Library/Application Support/SyncFlow/appstate.json`, written atomically.

Tests (`Tests/SyncFlowTests/`, XCTest): UniFFI mapping-layer unit tests,
engine-backed plan/sync/duplicates/library tests through the real Rust
engine, and update-checker logic tests.

## How CI builds it

GitHub Actions on a macOS runner. The Rust engine XCFramework must be
assembled before `swift build` (SwiftPM binaryTarget):

```yaml
runs-on: macos-latest
steps:
  - uses: actions/checkout@v4
  - uses: dtolnay/rust-toolchain@stable
    with: { targets: aarch64-apple-darwin }
  - run: sh scripts/build-macos-engine.sh
  - run: swift build
    working-directory: apps/macos
  - run: swift test
    working-directory: apps/macos
```

`Package.swift` uses swift-tools-version 5.9: binaryTarget
`SyncFlowEngineFFI` (XCFramework, gitignored build product), target
`SyncFlowEngine` (checked-in generated UniFFI Swift bindings, copied by
`crates/generate-bindings.sh` — never edit by hand), executable `SyncFlow`,
and the test target. No third-party Swift dependencies.

## How to run locally on a Mac

Requires macOS 13+, Xcode 15+ (or standalone Swift toolchain), and Rust
with the arm64 target:

```sh
rustup target add aarch64-apple-darwin
sh scripts/build-macos-engine.sh   # builds Frameworks/SyncFlowEngineFFI.xcframework
cd apps/macos
swift build
swift run SyncFlow        # launches the app window + menu-bar extra
swift test
```

Re-run `scripts/build-macos-engine.sh` after changing the Rust engine.
`swift run` produces an unsandboxed executable; behavior matches the future
signed app because folder access already goes through `NSOpenPanel` +
security-scoped bookmarks.

## Sandbox, signing, notarization (Phase 6)

`SyncFlow.entitlements` and `Info.plist` beside this README are templates for
the future Xcode app target: App Sandbox, user-selected file read/write,
app-scoped bookmarks (the pair that makes bookmark persistence work), and
network client/server reserved for the Wi-Fi peer adapter. There is no
separate removable-volume entitlement — SSD access comes from the user
picking it in the open panel and keeping the bookmark; volume detection needs
no entitlement. Code signing, notarization, and `.app` packaging are plan
Phase 6; the SwiftPM executable above is what CI verifies until then.

## Known limitations

- **Not yet device-verified** on the MacBook Air M4 / real SSD, and the
  Rust-backed build's first compile is macOS CI (see verification status).
- **Network sync is Wi-Fi or `adb reverse` USB only**, and is not encrypted
  unless you choose a certificate. A network sync cannot be cancelled.
- **Conflict resolution is destination-side** (Rust engine semantics):
  resolving inside the destination tree, source reconciles next sync.
  Peer pairing from the old Swift/Python era must be redone (ADR 0003).
- Symlinks are not followed or indexed; empty directories are not tracked
  (Rust engine semantics; symlink handling must be decided explicitly).
- No FSEvents watcher yet: scans are the reconciliation source of truth
  (plan §9), runs are user-triggered. Scheduling, exclusions, retention
  limits for versions/trash, and encryption at rest are later phases.
- Conflict resolution and duplicate review never hard-delete; versions/trash
  cleanup is manual for now.
- **Auto-update check is CI-verified only.** `UpdateChecker` polls the
  GitHub Releases API at most once a day (opt-out in the menu bar) and
  shows a banner linking to the release; it does not download or install
  anything. It has not run on a real Mac yet, and no release exists to
  check against until the first `v*` tag is published (docs/releasing.md).
