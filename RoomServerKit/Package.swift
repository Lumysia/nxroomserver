// swift-tools-version:5.9
import PackageDescription

let package = Package(
    name: "RoomServerKit",
    platforms: [.macOS(.v13), .iOS(.v17)],
    products: [.library(name: "RoomServerKit", targets: ["RoomServerKit"])],
    targets: [
        .binaryTarget(name: "RoomServerFFI", path: "RoomServerFFI.xcframework"),
        .target(name: "RoomServerKit", dependencies: ["RoomServerFFI"]),
    ]
)
