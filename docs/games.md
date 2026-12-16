# Games

What each game asks of the server, and how far a room gets. "Links" is read from the game's own binary (the protocol clients and service names it carries); "calls" is what a real session was seen to send. Two-device play means two people in one room, each on their own device.

| Game | Build | Stack | Links | Two-device room |
|---|---|---|---|---|
| Clubhouse Games: 51 Worldwide Classics | v393216 | NEX 4.6.11, Pia 5.25.7 | Match Making, Matchmake Extension, NAT Traversal, Utility, Ranking, Ranking 2, DataStore, Subscriber | Plays: lobby, room code, a game together. Seen in its online menus (a lobby for friends, the lobby list, a search with anyone): sign-in with parameters, `register`, `get_integer_settings`, `create_matchmake_session_with_param`, `open_participation`, `browse_matchmake_session_no_holder_no_result_range`, `auto_matchmake_with_param_postpone`, `update_matchmake_session_part`, `end_participation`, `report_nat_properties`; all answered |
| Mario Kart 8 Deluxe | v1507328 | NEX 4.3.3, Pia 5.9.6 | Match Making, Matchmake Extension and its tournament methods, NAT Traversal, Utility, Ranking and competition ranking, DataStore (highlight reels) | Not tried yet |
| Animal Crossing: New Horizons | v2228224 | NEX 4.6.11, Pia 5.31.5, and an HTTP service of its own (`/api/v1/…`: sign-in token, islands, friends, dreams, designs) | Match Making, Matchmake Extension, NAT Traversal, Utility | Not yet: the airport first asks the game's HTTP service for a token, which the server does not answer |
| Pokémon Scarlet, Pokémon Violet | v786432 | NPLN, Pia 6.20.1 | auth, game sessions, matchmaker, gamesync, UGC store, and its own competition and trade box services | Union Circle, link trades and battles answered; not yet played by two people |
| Splatoon 3 | v2883584 | NPLN, Pia 6.32.3 | auth, friends, presence, game sessions, matchmaker, gamesync, leaderboard, global counter, maintenance, UGC store, and its own services (schedule, Splatfest, records, locker, lobby messages, cloud save, co-op scenario, replays, screening) | Not yet: its own services are not described |
| Super Mario Party Jamboree | v524288 | NPLN, Pia 6.34.0 | auth, friends, game sessions, matchmaker, gamesync, leaderboard, UGC store, app config | Not tried yet; app config is not answered |
| The Legend of Zelda: Breath of the Wild | v1114112 | none | no online services | Nothing to do |
| The Legend of Zelda: Tears of the Kingdom | v786432 | none | no online play | Nothing to do |
