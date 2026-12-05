// swift-tools-version: 6.0
import Foundation
import PackageDescription

let packageDir = URL(fileURLWithPath: #filePath).deletingLastPathComponent().path
let rustLibDir = packageDir + "/.build-rust"

let rustLinkerSettings: [LinkerSetting] = [
    .unsafeFlags(["-L", rustLibDir, "-lrawmakase_macos_ffi"]),
    .linkedFramework("AppKit"),
    .linkedFramework("CoreFoundation"),
    .linkedFramework("CoreGraphics"),
    .linkedFramework("CoreML"),
    .linkedFramework("CoreServices"),
    .linkedFramework("Foundation"),
    .linkedFramework("ImageIO"),
    .linkedFramework("Metal"),
    .linkedFramework("QuartzCore"),
    .linkedFramework("Security"),
    .linkedFramework("SystemConfiguration"),
    .linkedFramework("UniformTypeIdentifiers"),
    .linkedLibrary("iconv"),
    .linkedLibrary("z"),
]

let package = Package(
    name: "RAWmakase",
    platforms: [
        .macOS(.v15),
    ],
    products: [
        .executable(name: "RAWmakase", targets: ["RawmakaseApp"]),
        .library(name: "RawmakaseCore", targets: ["RawmakaseCore"]),
        .library(name: "RawmakaseViewport", targets: ["RawmakaseViewport"]),
        .library(name: "RawmakaseUI", targets: ["RawmakaseUI"]),
    ],
    targets: [
        .target(
            name: "CRAWmakaseFFI",
            path: "Sources/CRAWmakaseFFI",
            publicHeadersPath: "include"
        ),
        .target(
            name: "RawmakaseCore",
            dependencies: ["CRAWmakaseFFI"],
            path: "Sources/RawmakaseCore",
            linkerSettings: rustLinkerSettings
        ),
        .target(
            name: "RawmakaseViewport",
            dependencies: ["CRAWmakaseFFI", "RawmakaseCore"],
            path: "Sources/RawmakaseViewport"
        ),
        .target(
            name: "RawmakaseUI",
            dependencies: ["CRAWmakaseFFI", "RawmakaseCore", "RawmakaseViewport"],
            path: "Sources/RawmakaseUI"
        ),
        .executableTarget(
            name: "RawmakaseApp",
            dependencies: ["CRAWmakaseFFI", "RawmakaseCore", "RawmakaseViewport", "RawmakaseUI"],
            path: "Sources/RawmakaseApp",
            linkerSettings: rustLinkerSettings
        ),
        .testTarget(
            name: "RawmakaseAppTests",
            dependencies: ["CRAWmakaseFFI", "RawmakaseCore", "RawmakaseViewport", "RawmakaseUI"],
            path: "Tests/RawmakaseAppTests",
            linkerSettings: rustLinkerSettings
        ),
    ]
)
