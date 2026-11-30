// swift-tools-version: 6.0
// The Swift side of the example: the SwiftUI editor over the UniFFI binding
// of src/ (the Rust side). scripts/build.sh builds the Rust side for each
// Apple target into build/RawmakaseFFI.xcframework and generates the
// binding's Swift into Sources/RawmakaseBinding/; run it before building
// this package.
import PackageDescription

let package = Package(
    name: "RawmakaseSwift",
    // The library links ImageIO's name for an ISO gain map, which macOS 15
    // and iOS 18 added (docs/embedding.md, "Depending on it").
    platforms: [.macOS(.v15), .iOS(.v18)],
    products: [
        .library(name: "Editor", targets: ["Editor"]),
        .executable(name: "EditorApp", targets: ["EditorApp"]),
    ],
    targets: [
        // The Rust side, a static library for each target, and the C header
        // UniFFI generates for it.
        .binaryTarget(name: "RawmakaseFFI", path: "build/RawmakaseFFI.xcframework"),
        // The Swift UniFFI generates from the built Rust side.
        .target(name: "RawmakaseBinding", dependencies: ["RawmakaseFFI"]),
        // The editor's model and its views, shared by the app and the tests.
        .target(name: "Editor", dependencies: ["RawmakaseBinding"]),
        // The window, for macOS (`swift run EditorApp`).
        .executableTarget(name: "EditorApp", dependencies: ["Editor"]),
        // The Swift tests; `tests/` is the Rust side's.
        .testTarget(
            name: "EditorTests", dependencies: ["Editor", "RawmakaseBinding"],
            path: "SwiftTests/EditorTests"),
    ]
)
