// swift-tools-version: 5.9
//
// SyncFlow for macOS — SwiftPM package.
//
// Target architecture: the sync engine is Rust (crates/sync-engine, the
// single source of truth, ADR 0003), exposed to Swift through UniFFI.
// This package has three targets:
//
// - `SyncFlowEngineFFI`: binaryTarget XCFramework wrapping the Rust
//   static library + UniFFI C header/modulemap. It is a build product
//   (gitignored), assembled by scripts/build-macos-engine.sh, which
//   must run before `swift build` on a fresh checkout. CI and the
//   release workflow do this; see README.md for the dev commands.
// - `SyncFlowEngine`: the checked-in generated UniFFI Swift bindings
//   (Sources/SyncFlowEngine/SyncFlowEngine.swift, copied there by
//   crates/generate-bindings.sh — never edit by hand).
// - `SyncFlow`: the SwiftUI app. It calls the bindings directly; there is
//   no second implementation of any engine behaviour in Swift.
//
// The CI-verifiable form of the app is this SwiftPM executable target:
// GitHub Actions builds it with `swift build` (and runs `swift test`)
// on a macOS runner. A signed, notarized .app bundle (Xcode app target,
// App Sandbox entitlements, Info.plist) is Phase 6 packaging work in
// the product plan; see README.md and the SyncFlow.entitlements /
// Info.plist templates kept beside this file for that future target.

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
        .binaryTarget(
            name: "SyncFlowEngineFFI",
            path: "Frameworks/SyncFlowEngineFFI.xcframework"
        ),
        .target(
            name: "SyncFlowEngine",
            dependencies: ["SyncFlowEngineFFI"],
            path: "Sources/SyncFlowEngine",
            // The engine reaches phones on a USB cable through these.
            linkerSettings: [
                .linkedFramework("IOKit"),
                .linkedFramework("CoreFoundation")
            ]
        ),
        .executableTarget(
            name: "SyncFlow",
            dependencies: ["SyncFlowEngine"],
            path: "Sources/SyncFlow"
        ),
        .testTarget(
            name: "SyncFlowTests",
            dependencies: ["SyncFlow", "SyncFlowEngine"],
            path: "Tests/SyncFlowTests"
        )
    ]
)
