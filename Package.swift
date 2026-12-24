// swift-tools-version:5.9
import Foundation
import PackageDescription

let release = (version: "0.10.1", checksum: "6590ae23ee854a9a32b71ea52a589f1915f4ac5cf94e6f09bedaea75a3035d7f")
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
