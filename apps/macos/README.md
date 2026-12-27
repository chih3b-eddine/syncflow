# SyncFlow for macOS

Native Swift + SwiftUI client for the SyncFlow personal file-sync ecosystem
(Android phone + Mac + portable external SSD library), implementing the macOS
client from the product plan (`docs/product-plan.md` §5.2, §12.2, §13). The
sync engine is Rust (`crates/sync-engine`, single source of truth, ADR 0003),
statically linked into the app and called through UniFFI Swift bindings —
there is no Swift sync logic.

## Verification status

**These screens have not yet been compiled or run by their author**; the macOS
CI job is their first compile (engine XCFramework, `swift build`, `swift
test`). Not tried on a real Mac or SSD. Targets macOS 13+, arm64 only.

How to use it: [user guide](../../docs/user-guide.md). The screens mirror the
[Android app](../android/README.md).

## Code

All in `Sources/SyncFlow/`:

| File | Holds |
|---|---|
| `SyncFlowApp.swift` | Window and menu-bar item |
| `Views/` | Devices, Files, Duplicates, Dashboard, Settings, panels, previews, shared controls |
| `AppModel.swift` | UI state and actions, server for paired devices |
| `Theme.swift` | Colours and glass surfaces |
| `Motion.swift` | Animation settings, press feedback, drag-to-choose, loading sign |
| `Background.swift`, `Liquid.swift`, `Waves.swift` | The circle, liquid and wave backgrounds |
| `Listing.swift`, `Formatting.swift` | What the screens derive from the engine |
| `Settings.swift`, `UpdateChecker.swift` | Preferences, update check |
| `Logo.swift` | The app icon, embedded because there is no app bundle |

The glass look is drawn by the app (a blur material with a bright edge);
Apple's Liquid Glass needs a newer macOS than this targets. Pairing
credentials are kept by the engine in
`~/Library/Application Support/SyncFlow/state/`.

Tests (`Tests/SyncFlowTests/`): listing and duplicate logic, one sync through
the engine bindings, and the update checker.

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
`swift run` produces an unsandboxed executable.

## Sandbox, signing, notarization

`SyncFlow.entitlements` and `Info.plist` are templates for a future Xcode app
target. Signing, notarization, `.app` packaging and security-scoped bookmarks
(needed to keep folder access under App Sandbox) are not done; the SwiftPM
executable above is what CI verifies.

## Known limitations

- Not yet device-verified.
- A sync started by another device shows no progress here; the screens refresh
  every 15 seconds.
- Symlinks are not followed, and empty folders are not synced.
- No file watcher: syncs are started by you, apart from the daily SSD sync.
