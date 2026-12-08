# Architecture

## Pieces

| Path | What |
|---|---|
| `src/nex/` | Protocol core: PRUDP Lite packets, RMC messages, Kerberos tickets, the wire types |
| `src/server.rs`, `src/tls.rs`, `src/websocket.rs` | The listener: WebSocket over TLS with a fresh self-signed certificate each start, the virtual connections, the secure login |
| `src/services/` | The protocols a game calls: ticket granting, secure connection, matchmaking and its notifications, NAT traversal, utility, records |
| `src/natcheck.rs` | The NAT check answers (UDP 10025 and 10125) |
| `src/titles/` | One small module per game that needs more than the core; unknown titles get generic settings |
| `src/ffi.rs`, `include/RoomServerFFI.h`, `RoomServerKit/` | The C ABI and the Swift package over it |

## How a room plays

- The server trusts the room: whoever reaches it is already a room member. Ticket granting accepts any well-formed id token and takes the player id from its `sub` and the device from `di`, so two devices of one person are two players.
- Matchmaking in a private room is simple: every player who searches with the same game attributes lands in the same open session.
- NAT traversal is trivial: every player is directly reachable on the room's virtual LAN, so a player's own station address is its public one.
- Ranking, Ranking 2 and DataStore keep their data in one place, `src/services/records.rs`. Ranking 2 is a real board of the room's players; DataStore answers "not found". Another backend (shared records between friends, say) replaces that module without touching protocol code.
