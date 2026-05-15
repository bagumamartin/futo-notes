// swift-tools-version:5.3
import PackageDescription

let package = Package(
    name: "tauri-plugin-futo-bg-sync",
    platforms: [
        .iOS(.v14),
    ],
    products: [
        .library(name: "tauri-plugin-futo-bg-sync", type: .static, targets: ["tauri-plugin-futo-bg-sync"]),
    ],
    dependencies: [
        .package(name: "Tauri", path: "../.tauri/tauri-api"),
    ],
    targets: [
        .target(
            name: "tauri-plugin-futo-bg-sync",
            dependencies: [
                .byName(name: "Tauri"),
            ],
            path: "Sources"
        ),
    ]
)
