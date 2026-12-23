# SyncFlow for macOS

Native Swift + SwiftUI client for the SyncFlow personal file-sync ecosystem
(Android phone + Mac + portable external SSD library), implementing the macOS
client from the product plan (`docs/product-plan.md` §5.2, §12.2, §13) on top
of the sync semantics proven by the tested Python reference engine in
`syncflow_engine/`.

## Verification status

**CI-verified 2026-12-22; device verification pending.**

`swift build` + `swift test` passed on a macOS GitHub Actions runner on
2026-12-22. It has not yet been run on the target MacBook Air 13" M4 or
against the real SSD — that manual run is the next check. It targets
macOS 13+ with conservative Swift 5.9 / SwiftUI / AppKit / CryptoKit APIs
only.

## Implemented scope

App shell and navigation (plan §13, dark-first charcoal/navy, electric blue +
soft cyan, rounded cards):

- **Home** — this Mac, connected volumes with recognized SyncFlow libraries
  (a folder containing `SyncFlow/library.json`, identified by stable library
  ID), active job with progress/cancel, recent activity, issues needing
  attention (unresolved conflicts, failed runs).
- **Files** — folder picker (`NSOpenPanel`), security-scoped bookmarks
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
- **Devices** — trusted-device local store, pairing by 6-digit short code
  (entry + this Mac's expiring code), rename, revoke (auditable record kept),
  removable-volume list.
- **Menu bar extra** — status (idle/syncing %/conflicts), run a relationship,
  cancel, open window, quit.

Engine (`Sources/SyncFlow/Engine/`, behind the `SyncEngine` protocol — the
documented UniFFI boundary for the future shared Rust engine, plan §5.2):

- `LocalSyncEngine`: Swift port of the Python reference engine for local
  folders and directly attached volumes.
- Modes (plan §4): **backup** send-only, deletions never propagate;
  **mirror** destination reflects source, destination-only files to trash;
  **two-way** both directions, deletions propagate, both-changed since the
  last verified checkpoint (or delete-vs-modify) is a conflict with both
  versions preserved as a `.syncflow-conflict-…` copy.
- Scan ignores OS noise (`.DS_Store`, `._*`, `.Spotlight-V100`, `.Trashes`,
  `.fseventsd`) and the metadata root; SHA-256 via CryptoKit
  (`hash_algorithm: "sha256"` recorded in manifests — the Python prototype
  records `blake2b-256`, so hashes are never compared across algorithms).
- Chunked copy into staging `.part` + JSON sidecar (resumable after crash or
  SSD unplug), hash-verify before marking synced, then move into place;
  overwrites preserved in `versions/`, deletions in `trash/` — nothing is
  silently discarded.
- Journal (starts `in_progress` as a crash/unplug recovery marker), history,
  and checkpoint JSON in the destination metadata root: `SyncFlow/` for a
  portable library, `.syncflow/` for a plain folder. The checkpoint advances
  only on a fully successful run. Progress callback + cooperative
  cancellation throughout.
- Volume monitoring via `FileManager.mountedVolumeURLs` + `NSWorkspace`
  mount/unmount/rename notifications; sleep prevention during a sync via a
  `ProcessInfo` activity assertion, released promptly after (plan §12.2).
- App state (relationships, devices, bookmarks, history) persisted as JSON in
  `~/Library/Application Support/SyncFlow/appstate.json`, written atomically.

Tests (`Tests/SyncFlowTests/`, XCTest, pure logic): plan classification for
all three modes incl. checkpoint/conflict/delete-vs-modify cases, checkpoint
entries, duplicate/name-collision detection, ignored-name rules, conflict-copy
naming, SHA-256 known vector.

## How CI builds it

GitHub Actions on a macOS runner (the SwiftPM executable is the
CI-verifiable form of the app):

```yaml
runs-on: macos-14   # or newer; deployment floor is macOS 13
steps:
  - uses: actions/checkout@v4
  - name: Build
    working-directory: apps/macos
    run: swift build
  - name: Test
    working-directory: apps/macos
    run: swift test
```

`Package.swift` uses swift-tools-version 5.9, one executable product/target
(`SyncFlow`, `Sources/SyncFlow/`) and one test target
(`Tests/SyncFlowTests/`). No third-party dependencies: SwiftUI, AppKit,
Foundation, CryptoKit only.

## How to run locally on a Mac

Requires macOS 13+ and Xcode 15+ (or the standalone Swift toolchain):

```sh
cd apps/macos
swift build
swift run SyncFlow        # launches the app window + menu-bar extra
swift test                # pure-logic engine tests
```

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

- **Not yet device-verified** on the MacBook Air M4 / real SSD (CI build and tests are green; see verification status above).
- **No network/USB transport yet.** Pairing records local trust only; a paired
  phone is not reachable until the connection adapters land (plan §8). Sync
  today is Mac ↔ local folder / directly attached SSD library. The UI says so
  rather than faking a connection.
- **Rust/UniFFI engine not consumed yet.** Generated Swift bindings exist
  (`crates/sync-engine/bindings/swift/`), but `LocalSyncEngine` still
  implements the same semantics behind the `SyncEngine` protocol until
  the Rust library is packaged (XCFramework) and the UniFFI conformance
  replaces it without UI changes.
- **Hash algorithm differs from the Python prototype** (SHA-256 here,
  BLAKE2b-256 there). Manifests record the algorithm; checkpoints written by
  one client are not reused by the other, so a first cross-client run simply
  re-plans from scratch (identical files still compare by their own scan).
- Symlinks are not followed or indexed; empty directories are not tracked
  (same as the reference engine; the Rust engine must decide symlink
  semantics explicitly).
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
