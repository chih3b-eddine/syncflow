# SyncFlow for Android

**Not yet built with the Android SDK or run on a device.** Test with copies of
your files. How to use it: [user guide](../../docs/user-guide.md).

The app needs "All files access", so it is for sideloading only.

## Code

All in `app/src/main/java/com/syncflow/app/`:

| File | Holds |
|---|---|
| `MainActivity.kt`, `*Screen.kt`, `Common.kt`, `FolderPicker.kt` | Compose UI |
| `AppViewModel.kt` | UI state and actions |
| `SyncWorker.kt`, `SyncJob.kt` | Foreground sync jobs, queue and daily backup |
| `TokenStore.kt` | Pairing tokens, encrypted with the Android Keystore |
| `ActivityLog.kt` | History file |

Sync behaviour lives in the Rust engine, called through the generated bindings
in `crates/sync-engine/bindings/kotlin`.

## Build

Needs the Android SDK and NDK, Gradle 8.9+ and
[`cargo-ndk`](https://github.com/bbqsrc/cargo-ndk).

```sh
rustup target add aarch64-linux-android
(cd crates && cargo ndk -t arm64-v8a -o ../apps/android/app/src/main/jniLibs build --release -p sync-engine)
(cd apps/android && gradle assembleDebug)
```
