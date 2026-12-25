# Releasing SyncFlow

How versions work, how a release is cut, what gets published, and how
auto-update behaves. The packaging entry point is
`scripts/package-release.py`; CI is `.github/workflows/release.yml`.

## Android APK

The release workflow builds an arm64 APK. To sign it with your own key,
create one once and keep a backup: losing it means users must uninstall
before updating.

```sh
keytool -genkeypair -v -keystore release.keystore -alias syncflow \
  -keyalg RSA -keysize 4096 -validity 10000
base64 < release.keystore   # value for ANDROID_KEYSTORE_BASE64
```

Add the repository secrets `ANDROID_KEYSTORE_BASE64`,
`ANDROID_KEYSTORE_PASSWORD`, `ANDROID_KEY_ALIAS` and
`ANDROID_KEY_PASSWORD`. Never commit the keystore. Without them the APK
is debug-signed, named `-debug`, and cannot be updated in place.

## Versioning: one source of truth

The repo-root **`VERSION`** file holds the version (currently `0.2.0` —
the Python CLI was already at 0.2.0 while the Rust crate and macOS
app said 0.1.0, so everything was reconciled *up* to 0.2.0 rather than
downgrading the Python package).

Versions are [semantic versions](https://semver.org); release tags are
`vX.Y.Z` (e.g. `v0.2.0`). A `-prerelease` suffix (`0.3.0-rc.1`) sorts
before the corresponding release.

Every consumer derives from `VERSION`:

| Consumer | Mechanism |
|---|---|
| Python package | `syncflow_engine/_version.py` reads `../../VERSION` in a checkout; installed builds use a generated fallback constant (the release tarball ships `VERSION` beside the package, so it reads that). `pyproject.toml` uses setuptools' dynamic `file` version. `syncflow --version` prints it. |
| Rust crate | `crates/sync-engine/build.rs` reads `../../VERSION` and exposes it as `sync_engine::VERSION` (falling back to the Cargo.toml version outside the repo). Cargo.toml's literal `version` is synced. |
| macOS app | SwiftPM can't read files outside the package at build time, so `apps/macos/Sources/SyncFlow/Version.swift` (`SyncFlowVersion.current`) is a checked-in generated copy; the `Info.plist` template's `CFBundleShortVersionString` is synced too. |
| Release workflow | Fails if the pushed tag is not exactly `v` + `VERSION`, or if any checked-in copy has drifted. |

After editing `VERSION`, regenerate the checked-in copies:

```sh
python3 scripts/sync-version.py           # rewrite copies
python3 scripts/sync-version.py --check   # verify only (CI/packaging)
```

## Cutting a release, step by step

1. **Bump the version.** Edit `VERSION`, run
   `python3 scripts/sync-version.py`, and add a `## [X.Y.Z]` section to
   `CHANGELOG.md` (it becomes the release notes; without one, the
   workflow falls back to commit subjects since the previous tag).
   Commit all of it.
2. **Dry-run (recommended).** Actions → Release → *Run workflow* with
   `dry_run` checked (the default). Every artifact is built and
   uploaded as workflow artifacts; nothing is published. Download and
   sanity-check them.
3. **Tag and push.**
   ```sh
   git tag vX.Y.Z
   git push origin main vX.Y.Z
   ```
   The tag push runs the Release workflow, which verifies
   tag == `v` + `VERSION`, runs the Python CLI tests (building/staging the Rust engine first), builds all artifacts,
   generates `SHA256SUMS` and release notes, and publishes a GitHub
   release via `softprops/action-gh-release`.
   (A manual *Run workflow* with `dry_run` unchecked also publishes,
   creating the `vX.Y.Z` tag at the dispatched ref if it doesn't exist
   yet — prefer the explicit tag push so the tag is deliberate.)

### First-time setup: workflow files must be pushed by the owner

The GitHub App that automation uses to push branches has **no
`workflows` permission**, so it cannot push `.github/workflows/*`
(including `release.yml` and `ci.yml`). The repository owner must push
workflow files personally, once (and again whenever they change):

```sh
git push origin <branch-with-workflow-changes>
```

Until `release.yml` is on the default branch, neither tag pushes nor
the manual *Run workflow* button will do anything.

## What gets published

Asset names embed the version; `SHA256SUMS` covers every asset.

| Asset | Contents |
|---|---|
| `syncflow-vX.Y.Z-python-macos-arm64.tar.gz` | Python CLI for macOS arm64: a thin wrapper over the Rust engine ([ADR 0003](adr/0003-rust-source-of-truth.md)), bundling the compiled native library (`syncflow_engine/native/libsync_engine.dylib`) and its UniFFI bindings, plus `VERSION`, `README.md`/`README.txt`, and an executable `syncflow` launcher. Extract and run `./syncflow …` from the extracted `syncflow-X.Y.Z-python-macos-arm64/` directory (needs `python3` ≥ 3.11; symlink the launcher onto PATH if you like, keep the directory together). This is the asset `syncflow update` stages on macOS arm64. |
| `syncflow-vX.Y.Z-macos-arm64-unsigned.tar.gz` | macOS app executable (arm64) with the Rust engine statically linked, **unsigned** — see below. |
| `SHA256SUMS` | SHA-256 of every asset above. |

That is the whole release: artifacts are trimmed to what is actually
used (macOS arm64). There is no platform-independent Python asset any
more — the CLI wraps a native library, so its tarball is per-platform
by construction — and no standalone Rust library artifact; the engine
ships inside the CLI tarball (and, eventually, inside the native
apps). Building the CLI tarball for another platform locally works
the same way and names it for that host (e.g.
`syncflow-vX.Y.Z-python-linux-x86_64.tar.gz` on Linux x86_64), but
only the macOS arm64 build is published.

Build the same artifacts locally (current platform) with:

```sh
python3 scripts/package-release.py            # python CLI tarball for this host, into dist/
python3 scripts/package-release.py --only python
python3 scripts/package-release.py --only macos-app --macos-arch arm64  # macOS only
```

Packaging the Python CLI builds the Rust engine fresh
(`cargo build --release`, host platform; `cargo` must be on PATH) and
stages the cdylib + checked-in Python bindings into a temporary tree —
it does not rely on, or modify, whatever
`scripts/build-python-cli.py` last staged in the checkout.

`dist/` is gitignored.

### Signing / notarization: TODO

The macOS build is a bare SwiftPM executable: **not code-signed, not
notarized, not a `.app` bundle**. The asset name and an in-tarball
`UNSIGNED-README.txt` say so, and Gatekeeper will refuse it by default.
Proper distribution needs, in order:

1. An Apple Developer Program membership and a *Developer ID
   Application* certificate (+ its private key) stored as CI secrets.
2. An Xcode app target (or manual bundle assembly) using
   `apps/macos/Info.plist` + `SyncFlow.entitlements`.
3. `codesign --options runtime` in the `macos-app` workflow job, then
   `xcrun notarytool submit` with an App Store Connect API key, then
   `xcrun stapler staple`, and only then dropping `-unsigned` from the
   asset name.

There is also no Sparkle-style signed update feed — updates are verified by
SHA-256 against `SHA256SUMS` from the same release, which protects
against corruption and partial downloads, not against a compromised
GitHub account. Treat release publishing credentials accordingly.

## Auto-update behavior and privacy

Both clients only ever *check*; neither installs anything by itself.

**Python CLI**

```sh
syncflow check-update [--json]   # report current vs latest
syncflow update [--dest DIR] [--yes] [--force]
```

`update` asks for confirmation (unless `--yes`), downloads the Python
CLI tarball matching the current platform (e.g.
`-python-macos-arm64.tar.gz` on macOS arm64) and `SHA256SUMS`,
verifies the SHA-256, and stages the tarball in
`./syncflow-<version>/` (or `--dest`) with printed install
instructions (extract it, run `./syncflow` from the extracted
directory, point your PATH/symlink at the new launcher). It never
replaces the running copy. If the release has no asset for this
platform or no `SHA256SUMS`, or the checksum mismatches, it refuses
and discards the download. Offline / API errors are reported plainly
with exit code 2.

**macOS app**

`UpdateChecker` checks at most **once per day** (throttled via
`UserDefaults`), shows a dismissible banner with the new version and a
link to the release page, and remembers dismissals per version. The
**Check for Updates** toggle in the menu-bar extra opts out entirely.

**Privacy.** A check is one unauthenticated GET to
`api.github.com/repos/chih3b-eddine/syncflow/releases/latest` with a
User-Agent naming the app and its version (`syncflow/<version>` /
`SyncFlow/<version> (macOS)`). No telemetry, no device identifiers, no
library or file information is sent. The CLI only checks when you run
`check-update`/`update`; the macOS app's daily check can be turned off
as above.
