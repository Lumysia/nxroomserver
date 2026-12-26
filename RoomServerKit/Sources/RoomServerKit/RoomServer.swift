import Foundation
import RoomServerFFI

/// A record of one player that outlives the room: a score, a board entry, a stored document.
/// The key and value are the server's own; an embedder stores and returns them unread.
public struct KeptRecord: Hashable, Sendable {
    /// The account (the id token's `sub`) of the player it belongs to.
    public var account: UInt64
    public var key: String
    /// Nil when the record is gone.
    public var value: Data?

    public init(account: UInt64, key: String, value: Data?) {
        self.account = account
        self.key = key
        self.value = value
    }
}

/// A kept record read as a score on one of the game's boards.
public struct KeptScore: Hashable, Sendable {
    /// The same for every score on one board of one game, in every room.
    public var board: String
    /// What the game calls the board: a number, or a short name on newer titles.
    public var name: String
    public var value: Int64
    /// Nil when the game doesn't say which end of the board wins.
    public var lowerIsBetter: Bool?
    /// Nil when the record holds no time.
    public var time: Date?

    /// Nil when the record is something other than a score, or gone.
    public init?(_ record: KeptRecord) {
        guard let bytes = record.value else { return nil }
        var score = roomserver_score()
        let read = bytes.withUnsafeBytes { bytes in
            roomserver_read_score(record.key, bytes.bindMemory(to: UInt8.self).baseAddress, bytes.count, &score)
        }
        guard read else { return nil }
        board = String(decoding: record.key.utf8.prefix(score.board_length), as: UTF8.self)
        name = withUnsafeBytes(of: score.name) { String(decoding: $0.prefix { $0 != 0 }, as: UTF8.self) }
        value = score.value
        lowerIsBetter = score.lower_is_better < 0 ? nil : score.lower_is_better == 1
        time = score.time == 0 ? nil : Date(timeIntervalSince1970: TimeInterval(score.time))
    }
}

public enum RoomServer {
    public static let gamePort: UInt16 = 443
    public static let natCheckPorts: Set<UInt16> = [10025, 10125]

    private static let lock = NSLock()
    nonisolated(unsafe) private static var sink: ((String) -> Void)?
    nonisolated(unsafe) private static var keeper: ((KeptRecord) -> Void)?

    private static func locked<T>(_ body: () -> T) -> T {
        lock.lock()
        defer { lock.unlock() }
        return body()
    }

    /// Starts the server for a game. `kept` receives every change to a record that outlives the
    /// room, from a server thread; give them back with `keep` after the next start.
    public static func start(titleID: UInt64, log: @escaping @Sendable (String) -> Void,
                             kept: @escaping @Sendable (KeptRecord) -> Void = { _ in }) -> UInt16? {
        locked {
            sink = log
            keeper = kept
        }
        let port = roomserver_start(titleID, { line, _ in
            guard let line else { return }
            let text = String(cString: line)
            RoomServer.locked { RoomServer.sink }?(text)
        }, { account, key, value, length, removed, _ in
            guard let key else { return }
            let data = removed ? nil : value.map { Data(bytes: $0, count: length) } ?? Data()
            let record = KeptRecord(account: account, key: String(cString: key), value: data)
            RoomServer.locked { RoomServer.keeper }?(record)
        }, nil)
        return port == 0 ? nil : port
    }

    public static func stop() {
        roomserver_stop()
        locked {
            sink = nil
            keeper = nil
        }
    }

    /// Gives the running server a record kept from an earlier room; false when no server runs
    /// or the record isn't one it knows.
    @discardableResult
    public static func keep(_ record: KeptRecord) -> Bool {
        guard let value = record.value else { return roomserver_keep(record.account, record.key, nil, 0) }
        return value.withUnsafeBytes { bytes in
            roomserver_keep(record.account, record.key, bytes.bindMemory(to: UInt8.self).baseAddress, bytes.count)
        }
    }

    /// Whether the game of this account is shown only its own scores on every board; the others in
    /// the room still see all of them. False when no server runs.
    @discardableResult
    public static func showOwnScoresOnly(_ ownOnly: Bool, account: UInt64) -> Bool {
        roomserver_own_scores_only(account, ownOnly)
    }

    /// Who the friends of this account are, by their accounts, replacing what was told before. A
    /// game's search for friends' uploads then finds only theirs; until it is told, it finds
    /// everyone's. False when no server runs.
    @discardableResult
    public static func setFriends(_ friends: Set<UInt64>, account: UInt64) -> Bool {
        let friends = Array(friends)
        return roomserver_friends(account, friends, friends.count)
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
