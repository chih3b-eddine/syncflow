# SyncFlow for macOS

SwiftUI app with a menu-bar item. The screens match the
[Android app](../android/README.md). [How to build](../../docs/development.md#build).

Code is in `Sources/SyncFlow/`:

| File | Holds |
|---|---|
| `AppModel.swift` | State and actions, server for paired devices |
| `Views/` | Screens and panels |
| `Motion.swift`, `Theme.swift` | Animation, colours |

`SyncFlow.icon` is the icon for macOS 26 and later, in its default, dark, clear
and tinted styles. Edit it with Apple's Icon Composer;
`scripts/build-macos-icon.sh` compiles it (macOS 26, Xcode 26).

`Sources/SyncFlowEngine` is generated: do not edit it. `Info.plist` goes
into the released `.app`; `SyncFlow.entitlements` is for a future signed app.
