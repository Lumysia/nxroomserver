# Decisions

## Language and libraries

- Written in Rust, with the NintendoClients Python client (MIT) as an outside test client: embedders on iOS cannot start a helper process, so the server must be a library, and Rust builds into one framework for macOS and iOS.
- Not Pretendo's nex-go and nex-protocols-go (AGPL, Go): their matchmaking and DataStore need PostgreSQL and MinIO, the Switch logins are unset and the WebSocket transport is experimental; a Go runtime inside an iOS app is not worth what is left.
- Not openpak/nex: Pretendo's libraries plus a central account server.
- NPLN with tonic, prost and hyper: the generated service traits make every method of a service exist, and hyper serves the TLS stream the shared listener already accepted.
- NPLN protobuf files compiled at build time with protox, so no `protoc` binary is needed on a Mac or in CI.
- A title's leaderboard order is data in `npln-titles.json` (`scores`): the client never says it when it registers a score, and it holds for all boards of the one title known to need it.
- A score is shown without knowing the game: no service names a board or a unit, so a board's name is the words of its own id, and a score within a thousandth of a ceiling only a counted-down score reaches (powers of ten from a billion up, the largest number of its type) is read as its distance from it. Exactly one below a ceiling is a highest possible score, not a countdown.
- NPLN protobuf files from openpak/npln (AGPL-3.0-only, the licensed public set); the services it lacks (timber, leaderboard, global counter) are written here stating only their wire facts. Kinnay's NPLN-Protocols carries no licence and is not copied.
- openpak/npln (Go) is read for what consoles were seen to need (token claims, the gamesync documents Pia signals through, a complete ICE answer); its account, ban and reward layers have no place in a room.

## NEX protocols

- The wire shapes come from NintendoClients' definition files (MIT), compiled at build time, instead of hand-written readers per method: every method of every protocol exists with its name, a wrong field order cannot be typed in, and a protocol is added by its file. Pretendo's Go structures were the other candidate; the definitions are smaller, licensed MIT and already carry the Switch variants.
- NEX-version conditions are settled at build time for 4.0.0: every Switch title is 4.0.0 or later and every condition in the definitions sits at or below it, so one build serves all games and the server still needs no per-game version.
- Trailing fields and parameters a request does not carry take their defaults: games on older 4.x libraries send shorter structures (the header says how long), and refusing them would need a per-game version after all.
- A structure is written at revision 0 unless a handler says otherwise (the login's connection data is 1): revision 0 is what the games on record accept.
- A game's own protocols and settings are picked by the title the server was started for, from its file in `src/titles/nex/`: two games reuse the same method numbers of one protocol for different calls, so the numbers alone cannot tell.
- A game's own NEX methods are a description too, not Rust: the build writes a protobuf descriptor for every NEX structure and method besides the typed code, so a file can be checked against the definitions and one engine reads and writes any of them. It is a second engine beside the NPLN blocks (`src/blocks/plans/`), because those address records by a resource name in the record, and NEX records have only numbers.
- What a file asks of another method goes through that method's own bytes, so the shared handlers need no second entry.
- One generated handler trait per protocol, all implemented on one `Call` (the state lock, the caller): a method the server lacks is a missing function, found by the list in `docs/nex-protocols.md`, not a hole in a match.
- DataStore object ids are random 31-bit numbers: the oldest calls carry them in 32 bits, and ids drawn by different hosts must not meet when their records come together in a later room.
- DataStore bodies are served by the listener itself, under `datastore.lp1.s.n.srv.nintendo.net`: a name the embedder already routes, and the game is given the room CA with the address.
- Invitations are stored and listed but not announced: the event numbers a real server sends for them are not in any licensed source.
- Plain HTTP has one answer function for HTTP/1 and HTTP/2 (`src/plain.rs`), since a game picks either and both carried a copy of the UGC attachment paths.

## Shape

- Every mutex is taken through `sync::lock`, which takes back a poisoned lock: each update leaves the shared state usable, and one panicking task must not bring down the room server inside the app.

- NPLN and NEX share port 443. TLS offers `h2` first, and a connection is HTTP/2 when the client opens with the HTTP/2 preface, whatever TLS agreed; HTTP/2 requests that are not gRPC get the same plain 503 as HTTP/1 ones, except UGC attachments under `/npln-ugc/`.
- Every standard NPLN service is served for every title; a title's own services are a description in `src/titles/` served to any caller (only the games that define them call them, so a second tenant or a new build of one is not left out), and the request's `npln-tenant-id` picks the title, so two versions of one game share a room.
- NPLN identities are minted by the server from the engine's id token (same `sub`/`di` rule as NEX), ES256 tokens signed by a key made at start; friends are the room's other players.
- A new NPLN game session starts open and public whatever the creation request carries, and only its host's later updates change that. Super Mario Party Jamboree never sets `is_public` or writes `ip`, yet lets nobody in unless both `cp` and `ip` are true.
- Signed-in room players can discover non-public sessions in their tenant because the room is their friend group. Friend lists and session searches identify a player by PID across ordinary and prearranged users. Joining and managing a session still use the individual user ID.
- NPLN game sessions name `gamesync.lp1.npln.srv.nintendo.net:443` as their gamesync host: a Nintendo name, so the embedder's routing sends it to the server and its TLS trusts it, whichever name the game then sends as SNI.
- NEX automatch: a session an automatch made while closed (the postponed calls open it in the game's next call) counts as open to other searches until its owner first sets participation, so two friends searching at once share it instead of each waiting alone. Browsing sees it too: Clubhouse Games browses once, picks the game to search for from what it finds, and then waits without looking again.
- NEX search criteria compare every attribute, except the second one for the selection methods that use it as a distance (nearest neighbour, broadening range, broadening range with progress score): the server does not rank by distance, so it accepts any there. Other methods only choose among sessions that already match, and Clubhouse Games names one while asking for a game in the second attribute.
- NPLN matchmaking: a game's description can say who meets in each configuration (`docs/titles.md`); such a room starts only when it has the players the game waits for, since a client given a room that never fills leaves after a few seconds and counts it as a failure. Without a rule, tickets with the same configuration and agreeing attributes meet in one session, with a capacity from the request or the configuration name, else 4. A rule says which players may not meet, never who is the better match: a room of friends has too few to rank by rating or distance.
- A player has one search at a time: a new ticket cancels the older one, so nobody is matched with a search they have left.
- Share codes (documents, game sessions) are six capital letters without I, O and Z, read in any case: the games' entry screens take six characters, and Scarlet and Violet refuse any other length. A document keeps one code until it is deleted, and the code is kept with it, because players write codes down.
- ICE: the game is told STUN and TURN live at the NAT check's first address, port 3478, and each device answers its own game with `stun::Relay`; TURN data goes straight to the other member, so no relay runs on the host.

- The Swift package lives at the repository root with a URL-and-checksum binary target per release, since SwiftPM can't depend on a subfolder of a repository or on a gitignored framework; the manifest takes a local `apple.sh` build when present, so one manifest serves development and releases. The Release workflow builds the framework once and pins the tag to that exact zip, because rebuilding gives different bytes and a different checksum.
- The Swift package keeps the names `RoomServerKit` and `RoomServerFFI` and the C symbols keep the `roomserver_` prefix: they name the component, and the crate name carries the project name.

## Kept records

- A service lists its kept records whole and the keeper finds what changed by comparing with what it last told, instead of a hook in every write path: a new way to change a record can't be forgotten, and a room holds few records.
- A kept record is the service's own bytes under the game's own names (NPLN resource names, NEX principal ids), unread by the embedder: the ids a game stored inside its data stay valid in the next room because a player's ids come from the account and device alone.
- A record belongs to the account it was first told under: the player its name or holder names when that player is signed in, else whoever wrote it; a record given back keeps the owner it came with, so a friend's record is never told as someone else's.
- An embedder that shows scores asks the server to read them (`src/scores.rs`) instead of parsing keys and values itself: the layout stays the server's to change.
- A player who wants no scores but their own is served a filtered board, not an error or an empty reply of its own kind: the game gets what a room without other scores gives, which every game already meets the first time it is played.
- Changes queue from the server's start and one task hands them to the embedder's callback, so the callback never runs under a server lock.

## A game's own services

- A game's own services are data, not code: a description maps each call onto shared blocks (`docs/titles.md`). NPLN services follow Google's resource-oriented API rules (standard methods on named resources, field masks, etags, page tokens), so most calls are the same few moves and only the rules differ per game.
- Looked at first: Pretendo splits protocol definitions, shared handlers and a per-game server that wires them with hook functions, and openpak/npln has a Go module per title; both keep code per game. GripMock serves gRPC from descriptors and stub files but has no records. Taken from them: the split, with the per-game part as a description.
- Described services are served from the compiled descriptors with prost-reflect's dynamic messages (Apache-2.0, already in the build through protox) behind a tonic codec, so a new game adds no generated handlers. The generated types stay for the tests' clients.
- A description has no conditions or expressions: a rule that needs one becomes a named block with its own test. A small vocabulary can be checked whole against the descriptors when a description is read.
- Descriptions are TOML: one call per line reads as a table, and the file is checked at start, so a mistake fails the tests and not a game.
- Every change to a versioned record wakes its watchers except the one a rule marks silent (a pairing key taken back): a watcher compares versions, so a wake-up without a new version tells it nothing.
- A trade box's watch answers an absent box with a message, not `NOT_FOUND`: the game asks before its first surprise trade and gives up on any error. The reply's three fields exclude each other, as the game reads them, and `absent` is our name for the second.
- Records of described services belong to the room: kept records stay with the standard services until a real game shows what a game expects to find again.

## Plain HTTP calls

- Animal Crossing's own service is a description of its own kind (`src/blocks/http/`): it is plain HTTP with MessagePack bodies and has no protobuf descriptors for the other blocks to work on. It is picked by the host name's ending, as the environment part of the name varies.
- An island's and an islander's id and password come from a hash of the player id: the game may keep what it was given at its first registration, while every room is a new server, so every room gives the same ones. The server trusts the room and accepts any password.
- A token a game is given is signed when the signed one fits the size its description states, and unsigned when only that fits: nothing in a room checks the signature, and a game that finds the token too long signs nobody in.
- Nobody is a best friend of anybody there, though NEX and NPLN treat the whole room as friends: a best friend may use tools on the island.
- Validation (`src/validation.rs`) has nothing per game: a question states how many records follow, so their size, which differs between games, comes from its length. The signature covers the records, the game version and the mode as sent.
- The validation key is one RSA key in the repository (`ca/validation-key.pem`), public on purpose like the room CA's: a game keeps the public key and its version in its save and checks other players' records with it, so every room must sign with the same one, and a secret key would add nothing, since the server signs for anyone in the room. Its version is far from the small numbers a real service would count up from, so a save that goes elsewhere still reads as holding another key.
- Validation accepts every record: whether a record is a legal one is the players' business in a room of friends, and knowing would take each game's own data.
- The `g<id>-lp1.p.srv.nintendo.net` hosts are not served: games send peer-to-peer statistics there as UDP datagrams and wait for no answer.
- A game's plain HTTP calls on the listener (the ZNC server, api-lp1.znc) are logged by request line and answered 503: consoles call ZNC only for the phone app's voice chat, which a room has no counterpart for, and games play on after the 503.

## TLS

- One room CA with a key derived from a public constant (`src/tls.rs`), its certificate in `ca/room-ca.pem`: games that verify the chain themselves (NPLN's gRPC) need an authority the host can give every device ahead of time, and a secret key would add nothing, since the room's links already authenticate members.
- Leaf keys are ECDSA P-256: Switch titles' OpenSSL 1.1.1 offers only the P-256 group and rejects a server certificate on any other curve ("wrong curve"), and rcgen's default on aws-lc is P-384.
- A leaf per SNI name, signed on first use and cached (at most 256 names): routed names are any depth under Nintendo's domains, which wildcards cannot cover, and the leaf alone is sent so a verifier always finds the anchor in its own store.

## NPLN logging

- The Tower service logs each RPC at response headers, so stream latency measures opening. Generate summaries from tonic's schema to cover new scalar fields and repeated counts without decoding the body twice. Omit bytes, credentials and personal profile fields. Separate polling limits by method, caller and outcome so a busy caller cannot hide a peer's failure.

## NPLN tenants

- A call's tenant is its `npln-tenant-id`, else the `tid` in its token (`gamesync` or `npln` claims): the gamesync host is called without the header, and only a call with neither is refused.
- Gamesync names are relative to the token's game session: the token's user session is `userSessions/<id>` (the game splits it and aborts on anything else), as documents are `docs/...`.
- An update mask of `*` means the whole document (Scarlet sends it for its member document); any other mask copies only its paths.
- Stardew Valley's gamesync `mcn` (`Farm4Player`) stays in the catalogue: the game stamps no `_BaseConfigName` and its joiners drop farms whose properties carry one (openpak/npln titles/stardew-valley), so the value cannot come from its own requests. Every other title gets its session's own config name.
- Gamesync `__gs/s` is what everyone in a session reads of its settings, and `__gs/m` is where the host writes them: a joiner takes `cp` and `ip` from `s` alone and leaves a session where either is false or missing. `s` carries the reader's own user session fields too, as consoles were seen to get (openpak/npln); the two sets share no key. `ip` is what the host set, whether or not there is a password: `pw` says that by itself.
- A host name with the Switch environment placeholder (`%`) is accepted: the HTTP/2 library refuses it as an authority and offers no switch, so `src/placeholder.rs` decodes each header block a client sends and writes it again with `lp1` filled in, as literals that use no table. The decoder is `loona-hpack` (MIT); writing literals needs no encoder. A block that does not decode ends the rewriting for that connection and the bytes pass as they came.

## Splatoon 3's own services

- Rotations are dealt from the slot's own start time, so every room shows the same stages for the same hours without any store or clock of its own. The dealt values are a deck: within a slot no stage or mode comes twice until the deck is used up.
- A new save gets rank 3 and the weapon licence. The game keeps private battles and Salmon Run closed below them, and a room of two to eight friends cannot fill the regular battles that would raise the rank.
- Splatfest answers name a festival a year away instead of an error: the game asks at every start and retries an error.
- Two searches meet when their `match_hash` is the same, the game's own digest of the rotation's rule and stages, or of the Salmon Run shift. Every ticket also carries the player's `uid`, so the rule for undescribed games, that all attributes agree, could never pair two players.
- Regular battles and Salmon Run meet from two players up and stay open to more. Anarchy, X and League wait for all eight, because the game itself holds those rooms until eight are in; pairing fewer would leave them in a room that never starts.
- The size of each kind of room is written down, not read from the number in the configuration's name: `private_match_config` holds ten and `join_room_8_no_referee_config` eight.
- Replay and scenario codes are a digest of the document's name. The same replay gets the same code in every room, and only the documents have to be kept.
- What a service needs across games stays in the blocks; the file `src/titles/splatoon_3.toml` holds only the game's own names and numbers.

## NPLN matchmaking in the log

- Lines that start with `match ` tell who searches, opens, joins, is refused, leaves and what opens or closes a room. Players and rooms are numbered in the order they were seen, so an embedder can keep the lines without keeping an id.

## NPLN errors

- An error is sent as headers, then trailers with an `nn.npln.errdetails.NError`, in one place (`src/npln/replies.rs`) for all services. Splatoon 3 repeats a call without end when the detail is missing. The detail code is always the generic one of its gRPC code, since no more exact ones are known to matter. The number in a game's error dialog follows from it (Scarlet and Violet: module 2321, `(grpc code - 1) * 384 + code`).

## The match referee

- A game that asks for a referee writes `@@RefereeRequest/<id>` in gamesync and watches `@@RefereeResult`. The answer is one document there, `<id>` again, with the request's own fields and a `status`: -1 accepted, 0 started once every player's `@@Profile/<id>/User/<session>` is in, 1 decided once every player's `@@RefereeReport` is in (`src/npln/services/gamesync/referee.rs`). The order and the names come from openpak/npln's notes and agree with how the game reads them.
- The game ignores a status that comes before its own step, so the server waits for all players of the request who are still in the room, and repeats the current answer to a player who writes late. A spectator is not waited for; a player who leaves no longer is.
- Every console of a battle writes the same request, only if it does not exist yet. The later ones get `ALREADY_EXISTS`, which the game takes as done.
- The first report decides. `deemed_result` is added to each player from the winning team in it, with the numbers a title gives under `[referee]`; a title without that table has no referee.
