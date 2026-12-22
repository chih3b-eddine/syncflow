// swift-tools-version: 5.9
//
// SyncFlow for macOS — SwiftPM package.
//
// The CI-verifiable form of the app is this SwiftPM executable target:
// GitHub Actions builds it with `swift build` (and runs `swift test`) on a
// macOS runner. A signed, notarized .app bundle (Xcode app target, App
// Sandbox entitlements, Info.plist) is Phase 6 packaging work in the product
// plan; see README.md and the SyncFlow.entitlements / Info.plist templates
// kept beside this file for that future target.

import PackageDescription

let package = Package(
    name: "SyncFlow",
    platforms: [
        .macOS(.v13)
    ],
    products: [
        .executable(name: "SyncFlow", targets: ["SyncFlow"])
    ],
    targets: [
        .executableTarget(
            name: "SyncFlow",
            path: "Sources/SyncFlow"
        ),
        .testTarget(
            name: "SyncFlowTests",
            dependencies: ["SyncFlow"],
            path: "Tests/SyncFlowTests"
        )
    ]
)
