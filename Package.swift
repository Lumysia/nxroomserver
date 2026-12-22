// swift-tools-version:5.9
import Foundation
import PackageDescription

let release = (version: "0.7.2", checksum: "425824d905131f3ac1ac89c3d5cee7f72cd286c0c4d3d189e8eba19a5f51da53")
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
