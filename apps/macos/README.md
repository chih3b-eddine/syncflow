# SyncFlow for macOS

SwiftUI app with a menu-bar item. The screens match the
[Android app](../android/README.md). [How to build](../../docs/development.md#build).

Code is in `Sources/SyncFlow/`:

| File | Holds |
|---|---|
| `AppModel.swift` | State and actions, server for paired devices |
| `Views/` | Screens and panels |
| `Motion.swift`, `Theme.swift` | Animation, colours |

`Sources/SyncFlowEngine` is generated: do not edit it. `Info.plist` and
`SyncFlow.entitlements` are templates for a future signed app.
