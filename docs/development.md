# Development

## How it works

The Rust engine, `crates/sync-engine`, syncs, and decides what the Files,
Duplicates and Dashboard screens show. The apps call it through generated
[UniFFI](https://mozilla.github.io/uniffi-rs/) bindings. They hold the screens,
wording, notifications and most settings.

Rules that must hold:

- A file is copied to `staging/`, checked against its BLAKE3 hash, then renamed
  into place.
- Replaced files go to `versions/`, deleted files to `trash/`.
- What both sides held is recorded only for files that were really synced.
- One sync at a time per folder, enforced by a lease file that expires after
  two minutes.

Sync folders hold only the user's files, and the second version of a file edited on
both sides. SyncFlow's own files are in one hidden `.syncflow` folder per device
(`place.rs`):

| Device | Where | Records and keys (the state folder) |
|---|---|---|
| Mac | `~/.syncflow` | `~/.syncflow/state` |
| Phone | `.syncflow` at the top of its storage | The app's private storage: any app with file access can read the rest |
| SSD | `.syncflow` at the top of the drive | With the folder's data; an SSD has no keys |

A sync folder on an external disk has its data at the top of that disk, so moving a
file to the trash never means copying it. Older versions kept this data in `.syncflow`
inside the sync folder, and the Mac's records in `~/Library/Application Support/SyncFlow`.
`prepare_storage` moves both when the app starts.

Devices use TCP port 49320 and UDP port 49321. A USB cable carries the same
protocol through Android's accessory mode (`usb.rs`, `usb_host.rs`).

### Files

| In `.syncflow/folders/<name>-<hash>/` | Holds |
|---|---|
| `manifests/folder-cache.json` | Known hashes; safe to delete, costs a full read |
| `staging/` | Unfinished copies (`.part`) and how far they got |
| `versions/`, `trash/` | Replaced and deleted files, by time |

| In the state folder | Holds |
|---|---|
| `node.json` | This device's id |
| `links/<id>.json` | What both sides held after the last sync |
| `rules.json` | The sync mode with each device, its source, and when it was chosen. A drive keeps its own with its folder's data |
| `data-folder.json` | Where this device's `.syncflow` folder is |
| `partners.json`, `devices.json` | Paired devices: tokens to use, and hashes of tokens given out |
| `drives.json`, `approved-deletions.json` | Drives; deletions approved but not yet done |
| `auto-sync.json` | The last automatic sync with each device, so it is not repeated at once |
| `old-copies.json` | The size limit for replaced and deleted files |
| `tls/` | This device's certificate and key |

### Protocol

Each message is a 4-byte big-endian length and a JSON object with a `type`. File
data follows its `chunk` message as raw bytes.

1. `hello` / `hello_ack`: versions (`min_protocol` to `protocol`), names, ids.
2. `auth` with a token, or pairing: `pair_start` and `pair_share` (SPAKE2), then
   `pair` and `paired`, each with a proof of the shared key.
3. `folder_open`, with this side's `rule` (the sync mode). The other device lists its
   folder, sending `working` meanwhile, and answers `folder_opened` with its files, its
   record of the last sync and the rule both now use: the latest chosen. A side that
   sends no rule is an older version, which may only sync both ways.
4. `folder_get`, `folder_put`, `folder_remove`, `folder_rename`, one at a time.
5. `folder_save` with the new record, then `folder_close`.

A new message or field must not break the previous version; otherwise raise
`PROTOCOL_VERSION`.

## Build

To build both apps without installing anything, or to sign the APK with a release
key, see the [README](../README.md#build-both-apps).

To work on them, you need [Rust](https://rustup.rs). Run from the repository root.

**Mac app** (macOS 13+, Apple silicon, Xcode):

```sh
sh scripts/build-macos-engine.sh      # again after changing the engine
cd apps/macos && swift run SyncFlow
```

**Android app** (Android 11+, arm64; needs the Android SDK and NDK, Java 17
and `cargo-ndk`):

```sh
rustup target add aarch64-linux-android
(cd crates && cargo ndk -t arm64-v8a -o ../apps/android/app/src/main/jniLibs build --release -p sync-engine)
(cd apps/android && ./gradlew assembleDebug)
```

## Test

```sh
(cd crates && cargo fmt --all -- --check && cargo clippy --all-targets --all-features -- -D warnings && cargo test --all)
(cd apps/macos && swift test)
(cd apps/android && ./gradlew lintDebug testDebugUnitTest)
swiftlint
ktlint "apps/android/**/*.kt" "apps/android/**/*.kts"   # -F fixes the format
```

CI runs all of these and fails on any warning. The versions of
[SwiftLint](https://github.com/realm/SwiftLint) and
[ktlint](https://github.com/ktlint/ktlint) it uses are in `ci.yml`. Their
settings are in `.swiftlint.yml`, `.editorconfig` and `apps/android/app/lint.xml`.

After changing the engine's interface (`ffi/` or any exported type), run
`crates/generate-bindings.sh` and commit the result. CI fails if the bindings are
out of date.

## Release

The tag is the version. `VERSION` stays at `0.0.0` in the repository.

- **From a tag**: `git tag v1.2.3 && git push origin v1.2.3`
- **From GitHub**: Actions → Release → Run workflow, enter the version and untick
  `dry_run`

Leave `dry_run` ticked to build everything without publishing. A release runs
the same checks as a pull request first. Release notes are the commits since the
previous tag.

Publishing needs these repository secrets to sign the Android app:
`ANDROID_KEYSTORE_BASE64`, `ANDROID_KEYSTORE_PASSWORD`, `ANDROID_KEY_ALIAS`,
`ANDROID_KEY_PASSWORD`. Without them only a dry run works, with a debug-signed
app. Create the keystore once and back it up; without it, users must uninstall
before updating:

```sh
keytool -genkeypair -keystore release.keystore -alias syncflow \
  -keyalg RSA -keysize 4096 -validity 10000
base64 < release.keystore     # ANDROID_KEYSTORE_BASE64
```

The Mac app is not signed, so macOS blocks it at first.
