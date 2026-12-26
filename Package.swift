// swift-tools-version:5.9
import Foundation
import PackageDescription

let release = (version: "0.14.1", checksum: "5024ca99ffe37c4dcb551e1f2e3ae4dfd431f4015c03204292fde2cda81cada9")
let built = "RoomServerKit/RoomServerFFI.xcframework"

let package = Package(
    name: "nxroomserver",
    platforms: [.macOS(.v13), .iOS(.v17)],
    products: [.library(name: "RoomServerKit", targets: ["RoomServerKit"])],
    targets: [
        FileManager.default.fileExists(atPath: "\(Context.packageDirectory)/\(built)")
            ? .binaryTarget(name: "RoomServerFFI", path: built)
            : .binaryTarget(
                name: "RoomServerFFI",
                url: "https://github.com/Lumysia/nxroomserver/releases/download/v\(release.version)/RoomServerFFI.xcframework.zip",
                checksum: release.checksum
            ),
        .target(name: "RoomServerKit", dependencies: ["RoomServerFFI"], path: "RoomServerKit/Sources/RoomServerKit"),
    ]
)
