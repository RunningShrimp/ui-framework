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
        .target(name: "FormaIosHost"),
        .testTarget(
            name: "FormaIosHostTests",
            dependencies: ["FormaIosHost"]
        ),
    ]
)
