// swift-tools-version:5.9
import Foundation
import PackageDescription

let release = (version: "0.11.1", checksum: "b555959eaa2807c9eb93a3f3a20517ff5ac4ed0c3cecefd76303bda69380962a")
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
