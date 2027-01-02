// swift-tools-version: 6.0
import PackageDescription

let package = Package(
    name: "FormaIosHost",
    platforms: [
        .iOS(.v17),
        .macOS(.v14),
    ],
    products: [
        .library(name: "FormaIosHost", targets: ["FormaIosHost"]),
    ],
    targets: [
        .binaryTarget(
            name: "FormaUniffi",
            path: ".uniffi/FormaUniffi.xcframework"
        ),
        .target(
            name: "FormaUniFFI",
            dependencies: ["FormaUniffi"],
            path: ".uniffi/FormaUniFFI"
        ),
        .target(
            name: "FormaIosHost",
            dependencies: ["FormaUniFFI"],
            linkerSettings: [
                .linkedFramework("CoreFoundation"),
                .linkedFramework("CoreGraphics"),
                .linkedFramework("CoreText"),
                .linkedFramework("CoreVideo"),
                .linkedFramework("Foundation"),
                .linkedFramework("Metal"),
                .linkedFramework("QuartzCore"),
                .linkedFramework("WebKit", .when(platforms: [.iOS])),
                .linkedFramework("AppKit", .when(platforms: [.macOS])),
                .linkedFramework("Carbon", .when(platforms: [.macOS])),
            ]
        ),
        .testTarget(
            name: "FormaIosHostTests",
            dependencies: ["FormaIosHost", "FormaUniFFI"]
        ),
    ]
)
