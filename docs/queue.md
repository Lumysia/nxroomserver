# Queue

- Only Clubhouse Games has been played end to end on NEX; Mario Kart 8 Deluxe is next (`docs/games.md`).
- Clubhouse Games: two players who browse before either has made a session, with different first picks, each wait alone though they share another pick; one of them searching again finds the other. The browse chooses the game, so putting them together afterwards would play a game only one picked.
- On NPLN, Pokémon Scarlet's Union Circle is the only session two players have formed. The timber, leaderboard and global counter files state wire facts from public notes, to be checked against a capture.
- NPLN `BatchTransformContent` answers each item "unimplemented": the published message nests itself and cannot be the real one.
- NPLN state other than kept records lives in memory and ends with the room: the datastore service, global counters and the records of described services (`src/blocks/`) are not kept. Keeping a described kind is a list of its records for `src/kept.rs`, but a competition user kept from an old room names competitions the new room does not have, so it waits for a check with the real game.
- Descriptions serve gRPC only. A game whose own API is plain HTTP needs a front that reads its requests into records; the blocks need no change for it.
- A NEX game's own protocol methods are still a module in `src/titles/`: RMC structures have no descriptor a description could be checked against.
- A record given back replaces what the server holds under that key; nothing compares which is newer.
- `src/npln/services/leaderboard.rs` is past 500 lines and wants splitting (board queries from holder and score writes).
- NEX Subscriber is not answered: the definitions name its methods without parameters, and Clubhouse Games links it.
- Animal Crossing: New Horizons' own HTTP service is answered from public notes and has not met the game yet. Known from sessions before it: no answer gives the game error 2219-1999, an HTTP status such as 503 gives 2219-2503 (2000 plus the status), and a 200 or 201 whose map the game does not accept gives 2219-0021. The notes give no answer for the calls that change a user or an island and for `notification_tokens`; they get an empty map. Best friends, messages, dreams and designs are not kept, and a call without an answer is logged with its method and path.
- Splatoon 3's own services (`nn.npln.toyohr.v1`) and Super Mario Party Jamboree's app config (`nn.npln.appconfig.v1`) are not answered.
- NEX invitations are not announced to the invited player, only listed when asked.
- Mario Kart 8 Deluxe tournaments, a room's messages, account custom data and block lists end with the room.
- Super Mario Maker 2's DataStore protocol is generated and unanswered.
- NEX DataStore has no size limit per object beyond the listener's 64 MB, and expired objects are only dropped when a new one is posted.
- The log tells a stream's opening, not an error sent inside it: a watch refused in the stream reads `-> ok`.
