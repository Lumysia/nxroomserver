# Architecture

## Pieces

| Path | What |
|---|---|
| `src/nex/` | Protocol core: PRUDP Lite packets, RMC messages, Kerberos tickets, the wire types |
| `src/server.rs`, `src/tls.rs`, `src/websocket.rs` | The listener: WebSocket over TLS with a certificate for the name each client asks for, signed by the room CA (`ca/room-ca.pem`), the virtual connections, the secure login |
| `nex-proto/`, `build/nex/` | The NEX protocol definitions and their build-time compilation into `nex::proto`: structures, one handler trait per protocol with every method, the dispatch by method id, request and response encodings |
| `src/services/` | The handlers of the protocols a game calls, one file per family (`docs/nex-protocols.md`); `records.rs` lists what is kept; `described.rs` answers what only some games ask, from their files in `src/titles/nex/` |
| `src/plain.rs` | Plain HTTP on the listener, for HTTP/1 and HTTP/2 alike: the files of NEX DataStore objects and NPLN UGC attachments, and the calls to a game's own HTTP service |
| `src/validation.rs` | The validation service games ask before online trades and rated battles: hands out its public key and signs the records a game sends |
| `src/placeholder.rs` | Under the HTTP/2 server: a client's header blocks rewritten with `lp1` where a host name carries the Switch environment placeholder `%`, which an HTTP/2 library refuses |
| `src/npln/` | NPLN: gRPC over HTTP/2 on the same listener. `call.rs` reads the tenant and token of a request and logs every call, `described.rs` serves the described services of `src/titles/` from their descriptors, `replies.rs` finishes every reply with the headers and error details NPLN sends, `meeting.rs` reads who may meet in a room, `token.rs` signs ES256 tokens, `services/` holds one module per standard service, `titles.rs` reads `npln-titles.json` (tenants, title ids, and whether a title's leaderboards rank the lowest score first) |
| `npln-proto/`, `build.rs` | The NPLN protobuf files and their build-time compilation |
| `src/natcheck.rs` | The NAT check answers (UDP 10025 and 10125) |
| `src/stun.rs` | STUN and TURN answers for NPLN games' ICE step, kept per device |
| `src/blocks/` | What a game's own services are built from, knowing no game: named records, short codes, pairing, exchange, tallies and watches, clocks that deal a schedule, stored documents, votes and message feeds, run from a description. `http/` does the same for a game's plain HTTP service |
| `src/titles/` | One description per game that has services of its own (`docs/titles.md`); most games need none. `scarlet_violet.toml` is Pokémon Scarlet and Violet's timber services. `animal_crossing.toml` is Animal Crossing: New Horizons' HTTP service |
| `src/ffi.rs`, `include/RoomServerFFI.h`, `RoomServerKit/` | The C ABI and the Swift package over it |

## How a room plays

- The server trusts the room: whoever reaches it is already a room member. Ticket granting accepts any well-formed id token and takes the player id from its `sub` and the device from `di`, so two devices of one person are two players.
- Matchmaking in a private room is simple: every player who searches with the same game attributes lands in the same open session, and a session is only joined when it has every attribute one of the search's criteria names.
- NAT traversal is trivial: every player is directly reachable on the room's virtual LAN, so a player's own station address is its public one, and the server says so (`type=2`, one address per player). Called "behind NAT", a game with a single address never gives its peers its connection id.
- Ranking, Ranking 2, DataStore, the referee's stats and a player's unique ids are real and in memory: a board ranks the room's players and the scores given back from earlier rooms, a stored object is found by search, rated and fetched. An object's body travels over HTTPS on the same listener (`/nex-datastore/`), under a Nintendo name so the embedder routes it, with the room CA handed to the game in the same answer.
- Friends are the room's players: whatever a game asks about friends (their sessions, their notification data, objects shared with friends) is answered with everyone connected.
- Records that outlive the room go through `src/kept.rs`: after a call that can change them, a service lists what it holds under a key prefix, and the keeper tells the embedder each record that changed or went, under the account that owns it. The embedder stores them and gives them back to a later server (`Server::keep`), so a board or a stored document is there again in the next room, whoever hosts it. Kept today: NPLN leaderboard holders and scores and UGC documents and attachments (`src/npln/kept.rs`), and on NEX Ranking and Ranking 2 scores and common data, DataStore objects with their bodies, ratings and persistence slots, referee stats and unique ids (`src/services/records.rs`).

## How an NPLN game plays

The game signs in with the id token its emulator made (`Auth.IssueToken`) and gets an access token naming its user. A host creates a game session (`CreateGameSessionCreationTicket`, then tracks it to SUCCEEDED) or puts players together through the Matchmaker; others find it by short code, by friend or by search and join. Each member then trades its matchmaking id token for a gamesync token and keeps a `KeepUserSession` stream open, watching the session's documents: one member document per player carrying its station rank (the lowest is Pia's session host), the session's settings, and a mailbox per player that the others write Pia's signalling into. Pia then asks for ICE servers and connects the players directly on the room's network, as it would on the internet.
