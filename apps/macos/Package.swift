// swift-tools-version: 5.9
// Run scripts/build-macos-engine.sh first: it builds the SyncFlowEngineFFI XCFramework.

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
