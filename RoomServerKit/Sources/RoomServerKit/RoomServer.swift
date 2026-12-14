import Foundation
import RoomServerFFI

public enum RoomServer {
    public static let gamePort: UInt16 = 443
    public static let natCheckPorts: Set<UInt16> = [10025, 10125]

    private static let lock = NSLock()
    nonisolated(unsafe) private static var sink: ((String) -> Void)?

    private static func locked<T>(_ body: () -> T) -> T {
        lock.lock()
        defer { lock.unlock() }
        return body()
    }

    public static func start(titleID: UInt64, log: @escaping @Sendable (String) -> Void) -> UInt16? {
        locked { sink = log }
        let port = roomserver_start(titleID, { line, _ in
            guard let line else { return }
            let text = String(cString: line)
            RoomServer.locked { RoomServer.sink }?(text)
        }, nil)
        return port == 0 ? nil : port
    }

    public static func stop() {
        roomserver_stop()
        locked { sink = nil }
    }

    public static func matched() -> Set<UInt64> {
        var accounts = [UInt64](repeating: 0, count: 16)
        while true {
            let count = roomserver_matched(&accounts, accounts.count)
            if count <= accounts.count { return Set(accounts.prefix(count)) }
            accounts = [UInt64](repeating: 0, count: count)
        }
    }

    public static func natCheck(_ request: [UInt8], from: (address: UInt32, port: UInt16), to: (address: UInt32, port: UInt16),
                                servers: (primary: UInt32, secondary: UInt32)) -> (reply: [UInt8], address: UInt32, port: UInt16)? {
        var reply = [UInt8](repeating: 0, count: 64)
        var address: UInt32 = 0
        var port: UInt16 = 0
        let addresses = [servers.primary, servers.secondary]
        let size = roomserver_nat_check(request, request.count, from.address, from.port, to.address, to.port, addresses,
                                        &reply, reply.count, &address, &port)
        return size == 0 ? nil : (Array(reply[0..<size]), address, port)
    }
}
