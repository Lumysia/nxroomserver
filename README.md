# Room server

The game server a room's host runs for its guests, so a game's own Online mode works inside a room. It speaks NEX, the protocol of Nintendo's Switch game servers. NPLN (gRPC, newer titles) is a later, separate service in this directory.

## Decision

Written here in Rust, from the [NintendoClients wiki](https://github.com/kinnay/NintendoClients/wiki) and its Python client (MIT), which is also the test client.

| Option | Why not |
|---|---|
| Pretendo's nex-go, nex-protocols-go, nex-protocols-common-go (Go, AGPL) | Matchmaking and DataStore in common-go need PostgreSQL (`pq`) and MinIO, the Switch logins are unset and the WebSocket transport is experimental. A Go runtime next to Burrow's Rust in the iPhone app for what is left is not worth it. |
| openpak/nex (AGPL) | Pretendo's libraries plus a central account server. |

Rust fits because Burrow is Rust: same toolchain, built like `BurrowFFI` into a framework for macOS and iOS, linked into the launcher and the iPhone shell (iOS cannot start a helper process).

## Shape

- `src/nex/` the protocol core: PRUDP Lite packets, RMC messages, Kerberos tickets, the wire types.
- `src/server.rs` WebSocket over TLS (a fresh self-signed certificate each start), the virtual connections, the secure login.
- `src/services/` the protocols a game calls: ticket granting (accepts any id token the engine mints, the player id is its `sub`), secure connection, matchmaking with its notifications, NAT traversal, utility, records. Everything else is logged and answered "not implemented".
- `src/natcheck.rs` the NAT check (UDP 10025 and 10125) every member's bridge answers locally.
- `src/titles/` one small module per game. Clubhouse Games needs only the core.
- `src/ffi.rs`, `include/RoomServerFFI.h`, `RoomServerKit/` start and stop for the app. `apple.sh` builds `RoomServerFFI.xcframework`. The host's `VlanBridge` starts the server and hands it every room connection to 10.13.0.1:443.

Matchmaking in a private room is simple: every player who searches with the same game attributes lands in the same open session. NAT traversal is trivial, every player is directly reachable on the room's virtual LAN, so a player's own station address is its public one.

Ranking, Ranking 2 and DataStore keep their data in one place, `src/services/records.rs` (Ranking 2 is a real board of the room's players, DataStore answers "not found"), so a backend of friends' records (Burrow) or public ones (Nostr) replaces it there without touching the protocol code.

## Around it

- Engine (patches 9016, 9017): in a room, Nintendo's server names resolve to `DM_ROOM_SERVER` (the host, 10.13.0.1) and the NAT check's two servers to `DM_ROOM_NAT` and `DM_ROOM_NAT_ALT` (10.13.255.253 and .254, addresses no player has, since the virtual LAN drops a device's datagrams from its own address). Name resolution and TLS run in a room for those names, and TLS accepts any certificate. The room's QUIC links already authenticate every member.

## Testing

`cargo test`, then `cargo run --example serve` and `python3 tests/client.py <port>` (NintendoClients installed): three players log in, two of them land in one session and the owner is told.
