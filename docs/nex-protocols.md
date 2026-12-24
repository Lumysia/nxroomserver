# NEX protocols

Every protocol in `nex-proto/` is generated; this is which of them the server answers. A method not listed as open has real behaviour, in memory for the room, and kept for the next room where the table says so.

| Protocol | Id | Answered | Kept across rooms | Open |
|---|---|---|---|---|
| Authentication | 10 | yes (the Switch methods) | | |
| Secure Connection | 11 | yes | | |
| NAT Traversal | 3 | yes | | the relay key is empty: every player is directly reachable in a room |
| Notification | 14 | sent to games | | invitations are stored but not announced: their event numbers are not known |
| Health, Monitoring | 18, 19 | yes | | |
| Match Making, Match Making Ext | 21, 50 | yes | | `find_by_description_regex`, `find_by_sql_query` |
| Matchmake Extension | 109 | yes | | |
| Matchmake Referee | 120 | yes | player stats | |
| Messaging, Message Delivery | 23, 27 | yes | | sending to several players in one call (not in the definitions) |
| Account Management | 25 | yes for a player's own data; account administration answers "access denied" | | |
| Utility | 110 | yes | unique ids of a player | integer settings come from the game's file in `src/titles/nex/`; every other game gets an empty table, and string settings are empty |
| Ranking | 112 | yes | scores and common data | |
| Ranking 2 | 122 | yes | scores and common data | seasons |
| DataStore | 115 | yes, with object bodies over HTTPS on the same listener | objects, ratings, persistence slots | notifications of new objects |
| Debug, Remote Log Device, Screening, AA User | 116, 1, 124, 123 | yes | | |
| Subscriber | 121 | contents by topic, statuses of the room's players | | `follow`, `unfollow_all_and_follow` and `unfollow` are acknowledged and do nothing; `get_following`, `get_follower`, `get_num_followers`, `get_timeline` (no public parameters) |
| Friends (3DS), Friends (Wii U), Nintendo Notification | 101, 102, 100 | no | | Nintendo 3DS and Wii U only: a Switch game asks the console for friends, not NEX |

## A game's own protocols

`src/titles/nex/` has a file per game whose server speaks more than the common set or that needs its own integer settings (Mario Party Superstars, PAC-MAN 99, Super Mario Bros. 35, Super Mario Maker 2, Super Smash Bros. Ultimate, Tetris 99); the title the server was started for picks it.

| Definitions | Game | Answered | Open |
|---|---|---|---|
| `matchmaking_mk8d`, `ranking_mk8d` | Mario Kart 8 Deluxe | tournaments (search objects, competitions, favourites), competition scores, score packs | `get_team_participants`, `find_community_by_owner`, `execute_delete_score_job` (no parameters in the definitions) |
| `matchmaking_mhxx` | Monster Hunter Generations Ultimate | friends as the room's players, communities by owner | |
| `matchmaking_eagle`, `ranking2_eagle` | Nintendo Switch Sports, Super Mario Bros. 35, Tetris 99, PAC-MAN 99 | rounds and stats, the player's own estimated rank | event points (no parameters in the definitions) |
| `datastore_smm2` | Super Mario Maker 2 | makers, courses with their files, plays, votes, comments, searches and rankings, endless runs, versus ratings, notifications, super worlds; all kept | Ninji Speedruns (there are no event courses, so every list is empty), clothes given out by the server, reports (accepted and not stored), replays (accepted, never served) |
| `datastore_smo` | Super Mario Odyssey | Luigi's Balloon World: balloons of other players by kingdom, the queues of who found or played one, a player's own balloons and achievement; kept | what `user_rank`, `additional_operation` and `is_cleared` mean |
| `utility_splatoon2`, `datastore_splatoon2`, `ranking_splatoon2` | Splatoon 2 | team tags, League, Splatfest votes and scores, X Power, event matches, play logs, plaza posts; kept | match results are accepted and dropped; no gear can be ordered; `delete_festival` deletes nothing |
| `utility_ssbu`, `matchmaking_ssbu`, `datastore_ssbu` | Super Smash Bros. Ultimate | arena codes, Shared Content with likes, the calls it makes at sign-in | online tournaments, spectating, events; DataStore 54 and the methods nobody has published |
| `utility_strikers`, `matchmaking_strikers` | Mario Strikers: Battle League | empty answers to the calls it makes at its start | what these calls are for |
| `matchmaking_smb35`, `matchmaking_sports` | Super Mario Bros. 35, Nintendo Switch Sports | the calls that end a session and name who attends | the attendants are not kept |
| `matchmaking_mk8`, `ranking_mk8`, `datastore_smm`, `datastore_miitopia_3ds` | Wii U and 3DS games | no | not Switch |

## The Eagle relay

Tetris 99, Super Mario Bros. 35 and PAC-MAN 99 do not connect their players to each other. When a player joins a session, the server sends notification 200000 with the address of a relay and a ticket, and the match runs over that WebSocket. `src/eagle/` is the relay, on the same listener as everything else, at `wss://eagle.lp1.s.n.srv.nintendo.net/eagle/<session>`. It logs a player in by the ticket, tells the others who is there, keeps the 32 counters of a session and passes the games' own calls on without reading them.

It speaks version 2 of the protocol, which the current versions of the three games use. Tetris 99 as first released (1.x) numbers its nodes differently and cannot connect.
