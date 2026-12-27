# Games

What each game asks of the server, and how far a room gets. "Links" is read from the game's own binary (the protocol clients and service names it carries); "calls" is what a real session was seen to send. Two-device play means two people in one room, each on their own device.

| Game | Build | Stack | Links | Two-device room |
|---|---|---|---|---|
| Clubhouse Games: 51 Worldwide Classics | v393216 | NEX 4.6.11, Pia 5.25.7 | Match Making, Matchmake Extension, NAT Traversal, Utility, Ranking, Ranking 2, DataStore, Subscriber | Plays: lobby, room code, a game together. Seen in its online menus (a lobby for friends, the lobby list, a search with anyone): sign-in with parameters, `register`, `get_integer_settings`, `create_matchmake_session_with_param`, `open_participation`, `browse_matchmake_session_no_holder_no_result_range`, `auto_matchmake_with_param_postpone`, `update_matchmake_session_part`, `end_participation`, `report_nat_properties`; all answered |
| Mario Kart 8 Deluxe | v1507328 | NEX 4.3.3, Pia 5.9.6 | Match Making, Matchmake Extension and its tournament methods, NAT Traversal, Utility, Ranking and competition ranking, DataStore (highlight reels) | Not tried yet |
| Super Mario 3D World + Bowser's Fury | v262144 | NEX 4.6.4, Pia 5.32.0 | Match Making, Matchmake Extension, NAT Traversal, and the phone app's voice chat | Not tried yet. Only 3D World plays online, and the game makes no network call before a player starts or looks for a room |
| Animal Crossing: New Horizons | v2228224 | NEX 4.6.11, Pia 5.31.5, and an HTTP service of its own (`/api/v1/…`: islands, sign-in token, friends, dreams, designs) | Match Making, Matchmake Extension, NAT Traversal, Utility | Not yet. Seen at the airport ("I want visitors", "Via online play"): before anything else the game registers its island with its own service over HTTP/2 (`POST /api/v1/lands`, MessagePack), and until it accepts an answer it never reaches NEX. That service is answered now (`src/titles/animal_crossing.toml`): islands, islanders, the sign-in token, friends' islands, and empty lists for friends, requests, messages and older designs. The game accepts the first two answers (island and islander); the rest is checked against what it reads, not yet tried |
| Pokémon Scarlet, Pokémon Violet | v786432 | NPLN, Pia 6.20.1 | auth, game sessions, matchmaker, gamesync, UGC store, and its own competition and trade box services | A Union Circle formed and was joined by two sessions on one computer, each seeing the other. Two devices, one with each game, met in a link trade; the validation service it then asks (`/v1/validate`) was missing and is answered now, and link trades work between them. Surprise trades, link battles, public Tera raids and rental teams are answered as the game reads them and untried |
| Splatoon 3 | v2883584 | NPLN, Pia 6.32.3 | auth, friends, presence, game sessions, matchmaker, gamesync, leaderboard, global counter, maintenance, UGC store, and its own services (schedule, Splatfest, records, locker, lobby messages, cloud save, co-op scenario, replays, screening) | Signs in and searches; no battle played yet: its own services are answered, with a rotation every two hours that is the same in every room, and no Splatfest |
| Super Mario Party Jamboree | v524288 | NPLN, Pia 6.34.0 | auth, friends, game sessions, matchmaker, gamesync, leaderboard, UGC store, app config | Seen before its ranking, profile and join-friend calls were fixed, and not since. App config is answered without settings, which leaves the game without a cut-off by connection delay |
| The Legend of Zelda: Breath of the Wild | v1114112 | none | no online services | Nothing to do |
| The Legend of Zelda: Tears of the Kingdom | v786432 | none | no online play | Nothing to do |

## Trying a game on two devices

Two people, each on their own device, in one room:

1. One opens a room for the game and the other joins it. Both start the game from the room, so both run it against the room's server.
2. In the game, both go to its online menu. The game signs in by itself; nobody types anything.
3. One makes the lobby or room the game offers, and the other finds it:
   - Clubhouse Games: Online, Play with Friends, Create a Lobby on one device; Online, Play with Friends, Choose a Lobby on the other. "Play with Anyone" also pairs two devices that search at the same time.
   - Mario Kart 8 Deluxe: Online Play, Friends, Create Room on one device; Online Play, Friends, then the room in the list on the other.
   - Super Mario 3D World: go to the world map and press R for the network menu. Choose online play, then Create Room on one device and Join Game on the other. Bowser's Fury has no online play.
   - Pokémon Scarlet and Violet: connect to the internet from the menu (L), then Poké Portal, Union Circle: one forms a group and reads out the Link Code, the other joins with it. Link Trade and Link Battle work the same way with a code both enter.
   - Animal Crossing: New Horizons: at the airport, "I want visitors", "Via online play" on one device; "I want to go visiting" on the other.
   - Super Mario Party Jamboree: online play with friends, one makes the room and the other joins it.
4. If a game shows an error code instead, the server's log has one line per call the game made and how it was answered; the last lines and the code are what a report needs. The lines that begin `first call`, `island service`, `opens gathering`, `search` and `browse` name no player and can be shared: they tell each kind of call the game reached and how it was first answered.

A single device can only show that sign-in and the menus work, and that a lobby or an open gate gets its session. Whether a match really starts takes two devices, since the games talk to each other directly once the server has paired them.
