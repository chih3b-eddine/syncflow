# SyncFlow for Android

Kotlin and Jetpack Compose. The screens match the [Mac app](../macos/README.md).
[How to build](../../docs/development.md#build).

It needs access to all files, so it can be sideloaded but not published on Google Play.

Code is in `app/src/main/java/com/syncflow/app/`:

| File | Holds |
|---|---|
| `AppViewModel.kt` | State and actions |
| `SyncWorker.kt` | Background syncs |
| `Network.kt`, `Cable.kt` | Server for paired devices, USB cable |
| `*Screen.kt`, `*Sheets.kt` | Screens and panels |
| `Widgets.kt`, `Motion.kt`, `Theme.kt` | Shared controls, animation, colours |
