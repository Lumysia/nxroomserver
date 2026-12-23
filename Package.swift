// swift-tools-version:5.9
import Foundation
import PackageDescription

let release = (version: "0.9.0", checksum: "2fa8e4c92176d36c9a9649c423881ef64d6ce3bd5ff9e4201c7c77645ad525a4")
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
