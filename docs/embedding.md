# Embedding

The server is one process-wide instance: start it when a room opens on the host, stop it when the room closes.

## The host

- `roomserver_start(title_id, log, context)` starts the server for a game and returns the local TCP port it listens on (0 on failure). It listens on 127.0.0.1 only; the host forwards to it every room connection to the server's room address on port 443. `log` receives one line per event, from server threads, until `roomserver_stop` returns.
- `roomserver_stop()` ends the server and drops every connection.
- `roomserver_matched(accounts, capacity)` tells which players found each other: the accounts (the id token's `sub`) of every player who shares a NEX session or an NPLN game session with another player. A host can show it as "matched" in its room diagnostics.
- Records that outlive the room: the `record` callback of `roomserver_start` is told every change to a player's kept record (a score, a board entry, a stored document or object): the account that owns it, a key, and the value or that it is gone. Store them per account and game without reading them, and give the ones the room should see back with `roomserver_keep` after the next start (the host's own, the other players', their friends'); a record given back is not told again. Keys and values are only meaningful to the server, for the same game.
- Scores: `roomserver_read_score(key, value, length, score)` reads a kept record as a score (its board, value, and the order and time where the record holds them) and needs no running server; false means the record is something else. Boards have no titles or units: a game sends a number, or a short name on NPLN.
- `roomserver_own_scores_only(account, own_only)` shows that player's game no scores but its own, for a player who doesn't want to see the others'. Set it after each start; it can change while the room is open.
- `roomserver_friends(account, friends, count)` tells who that player's friends are, by their accounts, and replaces what was told before. A game that searches NEX DataStore for friends' uploads (Clubhouse Games' globe) then finds only those; for a player whose friends were never told it finds everyone's. Set it after each start and when the list changes.
- In Swift: `RoomServer.start(titleID:log:kept:)`, `RoomServer.keep(_:)`, `KeptScore(_:)`, `RoomServer.showOwnScoresOnly(_:account:)`, `RoomServer.setFriends(_:account:)`, `RoomServer.stop()`, `RoomServer.matched()`, `RoomServer.gamePort` (443).

## Every player's device

- Name resolution: in a room, the game's Nintendo server names resolve to the host's room address (the server), and the NAT check's two server names to two addresses no player has (a virtual LAN usually drops a device's datagrams from its own address).
- TLS: the server presents, for the name in the client's SNI, a certificate signed by the room CA (`ca/room-ca.pem`, `tls::ROOM_CA_PEM`). Games that check the chain themselves against their built-in authorities (NPLN titles run gRPC with their own TLS stack) need the host to hand out that CA as the built-in certificates. The CA's key is derived from a public constant, so it proves nothing: the room's own links between players are what authenticate members.
- The id token the game sends must carry `sub` (the player id, hex); with `di` (the device id, hex) two devices of one person are two players. The signature is not checked.
- TLS for NPLN: the game must be able to negotiate ALPN `h2` (newer titles ask for it; the server picks `h2` over anything else).
- STUN and TURN for NPLN games: each device keeps one relay for its game (`roomserver_relay_new(nat_check_address, 3478, own_room_address)`, Swift `RoomRelay(server:own:)`). Every datagram the game sends to the NAT check's first address on port 3478 goes to `roomserver_relay_from_engine` (`fromEngine`); every datagram that arrives from another member goes first to `roomserver_relay_from_room` (`fromRoom`), and only when that returns nothing on to the game as usual. An output for the engine is sent to the game's port from the given address and port; an output for the room is sent to that member's address and port from the given local port.
- NAT check: each device answers its own game's datagrams to UDP 10025 and 10125 at the two NAT check addresses by calling `roomserver_nat_check` (Swift: `RoomServer.natCheck`) with the request, both endpoints and the two addresses; a non-empty reply is sent back from the returned source address and port.
