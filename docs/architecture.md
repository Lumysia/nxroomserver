# Architecture

## Pieces

| Path | What |
|---|---|
| `src/nex/` | Protocol core: PRUDP Lite packets, RMC messages, Kerberos tickets, the wire types |
| `src/server.rs`, `src/tls.rs`, `src/websocket.rs` | The listener: WebSocket over TLS with a certificate for the name each client asks for, signed by the room CA (`ca/room-ca.pem`), the virtual connections, the secure login |
| `src/services/` | The protocols a game calls: ticket granting, secure connection, matchmaking and its notifications, NAT traversal, utility, records |
| `src/npln/` | NPLN: gRPC over HTTP/2 on the same listener. `call.rs` reads the tenant and token of a request and logs every call, `described.rs` serves the described services of `src/titles/` from their descriptors, `token.rs` signs ES256 tokens, `services/` holds one file per standard service, `titles.rs` reads `npln-titles.json` |
| `npln-proto/`, `build.rs` | The NPLN protobuf files and their build-time compilation |
| `src/natcheck.rs` | The NAT check answers (UDP 10025 and 10125) |
| `src/stun.rs` | STUN and TURN answers for NPLN games' ICE step, kept per device |
| `src/blocks/` | What a game's own services are built from, knowing no game: named records, short codes, pairing, exchange, tallies and watches, run from a description |
| `src/titles/` | One description per game that has services of its own (`docs/titles.md`); most games need none. `scarlet_violet.toml` is Pokémon Scarlet and Violet's timber services |
| `src/ffi.rs`, `include/RoomServerFFI.h`, `RoomServerKit/` | The C ABI and the Swift package over it |

## How a room plays

- The server trusts the room: whoever reaches it is already a room member. Ticket granting accepts any well-formed id token and takes the player id from its `sub` and the device from `di`, so two devices of one person are two players.
- Matchmaking in a private room is simple: every player who searches with the same game attributes lands in the same open session.
- NAT traversal is trivial: every player is directly reachable on the room's virtual LAN, so a player's own station address is its public one.
- Ranking, Ranking 2 and DataStore keep their data in one place, `src/services/records.rs`. Ranking 2 is a real board of the room's players; DataStore answers "not found".
- Records that outlive the room go through `src/kept.rs`: after a call that can change them, a service lists what it holds under a key prefix, and the keeper tells the embedder each record that changed or went, under the account that owns it. The embedder stores them and gives them back to a later server (`Server::keep`), so a board or a stored document is there again in the next room, whoever hosts it. Kept today: NPLN leaderboard holders and scores and UGC documents and attachments (`src/npln/kept.rs`), NEX Ranking 2 scores and common data.

## How an NPLN game plays

The game signs in with the id token its emulator made (`Auth.IssueToken`) and gets an access token naming its user. A host creates a game session (`CreateGameSessionCreationTicket`, then tracks it to SUCCEEDED) or puts players together through the Matchmaker; others find it by short code, by friend or by search and join. Each member then trades its matchmaking id token for a gamesync token and keeps a `KeepUserSession` stream open, watching the session's documents: one member document per player carrying its station rank (the lowest is Pia's session host), the session's settings, and a mailbox per player that the others write Pia's signalling into. Pia then asks for ICE servers and connects the players directly on the room's network, as it would on the internet.
