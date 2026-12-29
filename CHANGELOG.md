# Changelog

Every release is a git tag. One line per change to the C ABI, the Swift package or what an embedder must do; **Breaking** says what to do.

## Unreleased

## 0.15.6

- The repository moved to `potoo-app/nxroomserver`, and the Swift package downloads its framework from there. Point the dependency URL at the new address; the old one redirects.

## 0.15.5

- NEX: a player's address is given out as direct, not as behind a NAT, and once instead of twice. Super Mario 3D World lets another player join online now; until now its host ignored every join and the guest got error 2618-0502. Nothing to do. Not yet seen in the game itself.

## 0.15.4

- Splatoon 3: a battle or a Salmon Run shift can start and end. The game asks the server's referee for its go before each one (`@@RefereeRequest` in gamesync) and for the result after it; nothing answered, so a private battle broke up about 45 seconds after its start, with no error code. Nothing to do. Not yet seen in the game itself.
- NPLN: `match battle in room … is accepted`, `… started` and `… decided` in the log tell how far a battle's referee is.

## 0.15.3

- Splatoon 3: two players who search in the same rotation meet, in regular battles and Salmon Run from two players up, in Anarchy, X and League battles once eight search. Until now no two players could: every search carries its player's own id, and all of a search had to agree.
- Splatoon 3: a private battle has its ten places and a friends' room for eight its eight. Both had four when the game named no size.
- NPLN: log lines that start with `match ` tell each step of matchmaking, with players and rooms numbered instead of named. An embedder that filters the log can let them through.

## 0.15.2

- NPLN: a new session starts public as well as open, until its host changes that. Until now a session a game created itself started as not public; Super Mario Party Jamboree read that as a closed room, so every guest left right after joining with "Could not join."

## 0.15.1

- NPLN: every player reads a session's settings (open, public, password, properties) from gamesync `__gs/s`, and what the host writes to `__gs/m` changes the session itself. Until now a guest in Super Mario Party Jamboree found and joined a room, saw it as closed and left at once without a message.
- NPLN: a session with a password no longer counts as private in its gamesync settings.

## 0.15.0

- New: `roomserver_friends` (`RoomServer.setFriends(_:account:)`) tells who a player's friends are, by their accounts. When a game searches NEX DataStore for friends' uploads, as Clubhouse Games does for its globe, that player then sees only their own friends' ones. For a player whose friends were never told, the search finds everyone's, as before. To use it, call it for every player after each start, and again when a list changes.
- Every NEX call that names a player accepts the account id as well as the server's own player id: rankings, matchmaking searches, invitations, messages, and the players a DataStore object is sent to. A ranking record counts too, so a friend who is away can be looked up by account. Nothing to do.
- NEX DataStore finds a player's objects by their account id (the id token's `sub`, which is also the id in the game's friend list) as well as by the server's own player id: persistence slots, and searches that list owners. Clubhouse Games asks for its own globe card by account id, was told it had none and posted a new card every time. An owner in a kept record counts too, so a friend who is away is found. Nothing to do.

## 0.14.1

- NPLN leaderboards: a score a game names by its holder (`seasons/<id>/scoreHolders/<holder>`, as Super Mario Party Jamboree does) is on the board of that season. Until now such a board was empty in the game, though its scores were kept. Scores kept under the old name move to the new one the next time the game writes its leaderboards: the embedder is told to drop the old record and store the new one, as with any change.
- `KeptScore.name` (`roomserver_read_score`) is words instead of the game's raw id: `Trial_0000000a` is `Trial 10`, and a season is only named when it has a number.
- A score a game sends as a high ceiling minus something (a power of ten from 1,000,000,000 up, or the largest number of its type), so that the highest wins, is read as that something with `lowerIsBetter` true. The kept record itself stays as the game sent it. An embedder that shows scores has nothing to do.

## 0.14.0

- Mario Kart 8 Deluxe's tournaments, their scores and score packs outlive the room, as kept records under `nex/own/`. An embedder that stores kept records has nothing to do.
- Super Mario Maker 2's course world is answered: uploading and downloading courses, searches and rankings, likes, comments, Endless Challenge, versus and co-op results, notifications and super worlds. There are no Ninji Speedruns. Written from public notes and tested with made-up data, not yet tried with the game. Everything is a kept record under `nex/own/` and `nex/datastore/`, course files included; an embedder that stores kept records has nothing to do.
- Splatoon 2 (League, Splatfest, X Power, event matches, play logs, plaza posts), Super Mario Odyssey (Luigi's Balloon World) and Super Smash Bros. Ultimate (arena codes, Shared Content) get answers to the methods only they have, and Mario Strikers, Super Mario Bros. 35 and Nintendo Switch Sports to the calls that were refused. Written from public notes and tested with made-up data, not yet tried with the games. Scores, posts and shared items are kept records under `nex/own/`; an embedder that stores kept records has nothing to do.
- Super Mario Bros. 35, Tetris 99 and PAC-MAN 99 get the relay their matches run on. The game opens it at `eagle.lp1.s.n.srv.nintendo.net`, which goes to the same port as the other `*.s.n.srv.nintendo.net` names; an embedder that routes names one by one adds it. Tested with a made-up client, not yet with the games.
- A NEX Ranking 2 board tells the game that higher scores come first in its settings too, as its chart already did. Nothing to do.

## 0.13.0

- Mario Party Superstars, Tetris 99, PAC-MAN 99, Super Mario Bros. 35 and Super Mario Maker 2 get the settings they ask for when they go online. With the empty table they got before, the first went back to its menu, Tetris 99 showed 2-ARZNA-0008 and Super Mario Maker 2 locked its online modes. Values from public notes on each game, not yet tried on a device. Nothing to do.
- Mario Kart 8 Deluxe is told which of the players it asks about are in a race, and NEX Subscriber (Luigi's Mansion 3, Clubhouse Games) is answered: contents by topic and players' statuses. Nothing to do.
- `nn.npln.appconfig.v1` is answered: Super Mario Party Jamboree asks for its network settings and gets none, which means no cut-off by connection delay. Not yet tried.
- NPLN leaderboards: `holders/default` and `scores/default` name the caller, so players no longer share one entry, and PlateUp! ranks the shortest time first. Not yet tried. A PlateUp! score already kept under `default` stays under that shared name. Nothing to do.
- NPLN `BatchTransformContent` changes each content it names, and a global counter's season has a start and an end around today. Nothing to do.

## 0.12.0

- Splatoon 3's own services (`nn.npln.toyohr.v1`) are answered: the stage rotations, Salmon Run shifts and season, the cloud save, power and rank records, lockers and drawings, replay and scenario codes, lobby messages and player reports. No Splatfest runs. A new player's save starts with rank 3 and the weapon licence, so that private battles and Salmon Run are open in a room too small for the regular ones. Checked against public notes and with made-up data, not yet tried with the game. Embedders: saves, shared documents and tags are kept records under `npln/described/` and `npln/ugc/`; nothing to do when kept records are stored.
- Pokémon Legends: Z-A's competitions (`nn.npln.ikaros.v1`) are answered like Scarlet and Violet's. Not yet tried.
- An NPLN error carries the `NError` detail the real service adds, and arrives after the reply's headers; every NPLN reply says its kind in `npln-grpc-type`. A game's error dialog can now show the exact number. Nothing to do.

## 0.11.1

Tagged but never published: it has no framework, so pin 0.12.0 instead.

- Animal Crossing: New Horizons gets a sign-in token that fits its 128-byte buffer, and the fields it requires after changing a user or uploading a profile; with either wrong the game stops with 2219-0021. Checked against what the game reads, not yet tried past registering an island. Nothing to do.

## 0.11.0

- Pokémon Scarlet and Violet players meet as the game expects: a search with a link code only meets the same code, a multi battle waits for its four players, and a public Tera raid takes a host and up to three joiners who asked for such a raid. The list of public raids is no longer always empty. Checked against what the game reads, not yet tried on two devices. Nothing to do.
- Share codes for stored documents (Scarlet and Violet's rental teams) are six letters, the only length the game takes, instead of nine digits, and outlive the room: they are kept records under `npln/ugc/aliases/`. An embedder that stores kept records has nothing to do.
- Scarlet and Violet's competition users have the names the game uses (`competitionUsers/<id>`), and each player's `current` is their own.
- A player's new NPLN search ends their older one, and nobody is matched with themselves.

## 0.10.1

- Surprise trades in Pokémon Scarlet and Violet: a game that asks for its trade box is told there is none, or how the box stands, instead of an error, so it goes on to hand its Pokémon in. Two players of the room each hand one in and get the other's. Checked against what the game reads, not yet tried in a trade. Nothing to do.

## 0.10.0

- The validation service games ask before an online trade or a rated battle (`*.vp.n.srv.nintendo.net`, `POST /v1/public_key` and `/v1/validate`) is answered. Without it link trades in Pokémon Scarlet and Violet end in "undergoing maintenance" (2-ALZXA-0019, 2-ALZYA-0019); checked against what the game reads, not yet tried in a trade. It signs whatever the room's players bring and checks nothing. Embedders: resolve that host to the room server; nothing to do when every name under `nintendo.net` already does.
- A plain HTTP call no service answers is told once per server in the log, `first call HTTP POST <host><path> -> 503, no such service`, with path parts that could name a player shown as `*`. Nothing to do.

## 0.9.0

- A kept record can be read as a score: `roomserver_read_score` (Swift: `KeptScore(record)`) tells its board, what the game calls the board, the value and, where the record holds them, which end wins and when it was set. It needs no running server, so an embedder can show scores outside a room. Nothing to do.
- `roomserver_own_scores_only(account, own_only)` (Swift: `RoomServer.showOwnScoresOnly(_:account:)`) shows one player's game only that player's scores on every NEX Ranking, Ranking 2 and NPLN board, as in a room where nobody else has played; the others still see all of them. Nothing to do.

## 0.8.0

- The log tells each kind of call a game makes and each way it was answered once per server (`first call <name> -> ok` or the code), with no player in the line, so an embedder that filters the log can keep how far a game got.
- Animal Crossing: New Horizons' own HTTP service (`*.acbaa.srv.nintendo.net`) is answered on the listener: islands, islanders, the sign-in token and friends' islands. What a player registers is a kept record under `acnh/`. Embedders: resolve that host to the room server and store its kept records as the others; nothing else to do.
- Two new log lines name no player: `island service <method> <call> -> <status>, given [<field names>]` for each call to that service, and `opens gathering …` with mode and attributes for each NEX session made. An embedder that filters the log can let them through.

## 0.7.3

- A NEX browse for open sessions also finds one an automatch has just made and its owner has not opened yet, so of two players who search one right after the other, the second sees what the first picked (Clubhouse Games). Nothing to do.

## 0.7.2

- NEX matchmaking compares every attribute a search names. The second attribute used to be skipped whenever a search named a selection method, so a player could be put in a session of a game they had not picked (Clubhouse Games). It is now left out only for the methods that rank by the distance to it (1, 2 and 4). A criterion's alternatives (`"3|7"`) are understood. Nothing to do.
- Each NEX matchmaking search writes one log line: game mode, attributes, criteria with their selection method, and the gathering it joins or creates; a browse writes its criteria and how many sessions it finds. No player ids or names. Nothing to do.

## 0.7.1

- A game that names its server with the Switch environment placeholder (`api.hac.%.….srv.nintendo.net`) now reaches the server over HTTP/2: such a request used to be dropped before any service saw it, and the game showed a connection error. HTTP/2 is also recognised by what the client sends first, not only by what TLS agreed. Nothing to do.

## 0.7.0

- NEX is served from generated protocol definitions (`nex-proto/`), and far more of it is answered: DataStore with its object bodies, Ranking, messaging, the match referee, communities, invitations, friends' sessions, account data, and the extra protocols of Mario Kart 8 Deluxe, Monster Hunter Generations Ultimate and Nintendo Switch Sports (`docs/nex-protocols.md`). The C ABI and the Swift package are unchanged.
- A game fetches and sends NEX DataStore objects over HTTPS at `datastore.lp1.s.n.srv.nintendo.net`: the name must resolve to the server like the game's other Nintendo names. Nothing to do when every name under `nintendo.net` already does.
- More records are kept: NEX Ranking scores and common data, DataStore objects (with their bodies, up to the size the game stored), referee stats and unique ids. Keys of records kept by 0.5.0 are read as before. Nothing to do; an embedder that limits a record's size should allow for stored objects.
- Rust embedders: `services::Gatherings` and the service modules changed shape. **Breaking** only for code that reached into them.

## 0.6.0

- Pokémon Scarlet and Violet's own services (link battles, ranked ladders, surprise trades) are served from a description over shared blocks instead of code of their own (`docs/titles.md`); the game's calls are answered as before. The C ABI and the Swift package are unchanged. Nothing to do.
- Rust embedders: `titles::scarlet_violet` and `npln::State::timber` are gone; `blocks` and `npln::described` take their place. **Breaking** only for code that reached into them.

## 0.5.0

- Records that outlive the room: `roomserver_start` takes a `record` callback after `log` and tells it every change to a player's kept record (NPLN leaderboard holders and scores, UGC documents and attachments, NEX Ranking 2 scores and common data) with the account that owns it; `roomserver_keep` gives one back to a later room's server. Swift: `RoomServer.start(titleID:log:kept:)`, `RoomServer.keep(_:)`, `KeptRecord`. **Breaking** for C embedders: pass the callback or null as the third argument. Rust: `Server::kept()` and `Server::keep()`.
- A first NPLN `UpdateHolder` creates the player's holder instead of answering "holder not found" (Super Mario Party Jamboree showed "connecting to ranking failed"). Nothing to do.

## 0.4.1

- Two players who search at the same moment meet in one session: a session an automatch just made takes other automatch searches until its owner opens or closes participation. Nothing to do.

## 0.4.0

- `roomserver_matched` (Swift `RoomServer.matched()`) returns the accounts of players who share a game session with another player. Nothing to do.
- The Swift package moved to the repository root, and each release carries `RoomServerFFI.xcframework.zip`: depend on `https://github.com/Lumysia/nxroomserver` at a release tag (product `RoomServerKit`) instead of a local `RoomServerKit/` path. **Breaking** for Swift embedders.
- `nxroomserver::start` and `start_with` return a `Server` (its `address` and `matched()`) instead of the bare address. **Breaking** for Rust embedders: read `.address`.

## 0.3.8

- The NPLN protobuf files in `npln-proto/proto` are a clean-room rewrite under this crate's AGPL-3.0-or-later licence, replacing openpak's AGPL-3.0-only copies; the generated Rust is unchanged. Nothing to do.

## 0.3.7

- Every NPLN call is logged once with its method, caller, request and response summary, status and latency, rate-limited per method, caller and outcome. Nothing to do.

## 0.3.6

- A session query's property that the session never set matches when the query asks for that type's zero value. Super Mario Party Jamboree asks friends' sessions for an empty search word its hosts never set, so join-friend found nothing. Nothing to do.

## 0.3.5

- A session query's log line names the search config, the query's properties and one rejected session's properties, so a property mismatch shows which property. Nothing to do.

## 0.3.4

- Game session queries find sessions by player, not by one of the player's sign-in ids, and signed-in room peers find private sessions in their tenant. A Super Mario Party Jamboree guest found nothing because the host hosted under its prearranged id. Nothing to do.

## 0.3.3

- Unsetting a UGC attachment that was never set succeeds, as deleting a missing document does. Super Mario Party Jamboree unsets one in its first profile commit and backed out of worldwide play when refused. Nothing to do.

## 0.3.2

- A gamesync write whose precondition needs a document finds the documents the server serves for the session (a station's mailbox, member and settings documents), not only stored ones, and a first write to one starts from what was served. A guest joining a Scarlet or Violet Union Circle was refused "document does not exist" and dropped. Nothing to do.

## 0.3.1

- Timber (competitions and trade boxes) is served to any NPLN tenant, not only the catalogue's Scarlet and Violet tenant, so a new build or another title that calls it is answered. `npln-titles.json` no longer lists services. Nothing to do.

## 0.3.0

- **Breaking** (Rust API only): `start` and `start_with` take the title id (`u64`) instead of a `titles::Title`, and `titles::find`, `titles::ALL` and `titles::Title` are gone; every NEX game is served the same way. The C ABI and `RoomServerKit` are unchanged.

## 0.2.8

- A panic while a lock was held no longer turns every later call on that lock into a panic inside the embedding app; the server takes the lock back and goes on. Nothing to do.

## 0.2.7

- A gamesync update whose mask is `*` replaces the document's fields; it wrote nothing before, so a game's own session document lost what it wrote and Scarlet's Union Circle could hang at "creating". A stored member document also reads with the member fields it did not write. The gamesync stream and writes are logged at debug level. Nothing to do.

## 0.2.6

- A gamesync token names its user session `userSessions/<id>`, relative to its game session, as the game reads it (Scarlet aborted on the full path when creating a Union Circle). Nothing to do.

## 0.2.5

- NPLN calls without `npln-tenant-id` take the tenant from their token (gamesync calls send none). Nothing to do.

## 0.2.4

- Server certificates use P-256 keys, the only curve Switch titles' TLS (OpenSSL 1.1.1 in NPLN's gRPC) accepts. Nothing to do.

## 0.2.3

- TLS certificates are signed by a fixed room CA, `ca/room-ca.pem` (also `tls::ROOM_CA_PEM`), one per SNI name. A host must give that CA to games as their built-in certificate authorities: NPLN titles verify the chain themselves and closed the handshake against the old self-signed certificate.

## 0.2.2

- The start line in the log names the NPLN title next to the NEX one. Log text only, nothing to do.

## 0.2.1

- `apple.sh` builds only the slices `APPLE_PLATFORMS` names (`macos`, `ios`, `ios-sim`); unset or empty builds all three as before.

## 0.2.0

- NPLN on the same listener (ALPN `h2`): every standard service, per-title data in `npln-titles.json`, Pokémon Scarlet and Violet's competition and trade services. Embedders: the game's TLS must be able to negotiate `h2`.
- C ABI `roomserver_relay_new`, `roomserver_relay_free`, `roomserver_relay_relays`, `roomserver_relay_from_engine`, `roomserver_relay_from_room`; Swift `RoomRelay`: the STUN and TURN answers each device gives its NPLN game (docs/embedding.md).

## 0.1.0

- First release as its own repository, with the history it had inside the app it was written for. NEX: ticket granting, secure connection, matchmaking with notifications, NAT traversal, utility, Ranking, Ranking 2 (room board) and DataStore (empty); the NAT check; C ABI `roomserver_start`, `roomserver_stop`, `roomserver_nat_check`; Swift package `RoomServerKit`.
