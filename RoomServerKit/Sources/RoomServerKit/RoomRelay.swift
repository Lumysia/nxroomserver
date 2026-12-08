import Foundation
import RoomServerFFI

public final class RoomRelay: @unchecked Sendable {
    public static let port: UInt16 = 3478

    public enum Output: Equatable {
        case engine(port: UInt16, from: UInt32, fromPort: UInt16, bytes: [UInt8])
        case room(to: UInt32, port: UInt16, fromPort: UInt16, bytes: [UInt8])
    }

    private let handle: OpaquePointer

    public init?(server: UInt32, own: UInt32) {
        guard let handle = roomserver_relay_new(server, Self.port, own) else { return nil }
        self.handle = handle
    }

    deinit {
        roomserver_relay_free(handle)
    }

    public func fromEngine(_ bytes: [UInt8], clientPort: UInt16) -> Output? {
        read(capacity: bytes.count + 128) { out, capacity, meta in roomserver_relay_from_engine(handle, clientPort, bytes, bytes.count, out, capacity, meta) }
    }

    public func fromRoom(_ bytes: [UInt8], from: UInt32, fromPort: UInt16, toPort: UInt16) -> Output? {
        guard roomserver_relay_relays(handle, toPort) else { return nil }
        return read(capacity: bytes.count + 128) { out, capacity, meta in roomserver_relay_from_room(handle, from, fromPort, toPort, bytes, bytes.count, out, capacity, meta) }
    }

    private func read(capacity: Int, _ call: (UnsafeMutablePointer<UInt8>, Int, UnsafeMutablePointer<roomserver_relay_output>) -> Int) -> Output? {
        var out = [UInt8](repeating: 0, count: capacity)
        var meta = roomserver_relay_output()
        let size = out.withUnsafeMutableBufferPointer { call($0.baseAddress!, $0.count, &meta) }
        guard size > 0 else { return nil }
        let bytes = Array(out[0..<size])
        return meta.to_room == 0
            ? .engine(port: meta.port, from: meta.address, fromPort: meta.local_port, bytes: bytes)
            : .room(to: meta.address, port: meta.port, fromPort: meta.local_port, bytes: bytes)
    }
}
