# SyncFlow for Android

**Not yet built with the Android SDK or run on a device by the author of the
current screens.** CI builds it. Test with copies of your files. How to use it:
[user guide](../../docs/user-guide.md).

The app needs "All files access", so it is for sideloading only.

## Code

All in `app/src/main/java/com/syncflow/app/`:

| File | Holds |
|---|---|
| `MainActivity.kt`, `AppShell.kt` | Entry point, header, bottom tabs |
| `*Screen.kt`, `Sheets.kt`, `FolderPicker.kt` | Devices, Files, Duplicates, Dashboard, Settings, panels |
| `Listing.kt` | Filters, sorting, file types and duplicate rules |
| `Preview.kt` | Picture, song and PDF previews |
| `Theme.kt`, `Widgets.kt`, `Icons.kt`, `Format.kt` | Look, shared controls, text formatting |
| `Motion.kt` | Animation settings, press feedback, drag-to-choose, loading sign |
| `Background.kt`, `Liquid.kt`, `Waves.kt` | The circle, liquid and wave backgrounds |
| `AppViewModel.kt` | UI state and actions |
| `SyncWorker.kt` | Foreground sync jobs and the daily drive sync |
| `Network.kt` | Server for paired devices while the app is open |
| `Settings.kt`, `Updates.kt` | Preferences, update check |

The screens mirror the [Mac app](../macos/README.md). Sync behaviour lives in
the Rust engine, called through the generated bindings in
`crates/sync-engine/bindings/kotlin`.

## Build

Needs the Android SDK and NDK, Gradle 8.9+ and
[`cargo-ndk`](https://github.com/bbqsrc/cargo-ndk).

```sh
rustup target add aarch64-linux-android
(cd crates && cargo ndk -t arm64-v8a -o ../apps/android/app/src/main/jniLibs build --release -p sync-engine)
(cd apps/android && gradle assembleDebug)
```
