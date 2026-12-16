# Queue

- DataStore keeps nothing: every lookup answers "not found".
- Only Clubhouse Games has been played end to end on NEX.
- NPLN has not met a real game yet: Pokémon Scarlet and Violet is the first. The timber, leaderboard and global counter files state wire facts from public notes, to be checked against a capture.
- NPLN `BatchTransformContent` answers each item "unimplemented": the published message nests itself and cannot be the real one.
- NPLN state other than kept records lives in memory and ends with the room: the datastore service, global counters and the records of described services (`src/blocks/`) are not kept. Keeping a described kind is a list of its records for `src/kept.rs`, but a competition user kept from an old room names competitions the new room does not have, so it waits for a check with the real game.
- Descriptions serve gRPC only. A game whose own API is plain HTTP needs a front that reads its requests into records; the blocks need no change for it.
- A NEX game's own protocol methods are still a module in `src/titles/`: RMC structures have no descriptor a description could be checked against.
- NEX DataStore is not kept, since it keeps nothing; which calls Clubhouse Games makes for its friends' figures has not been captured yet.
- A record given back replaces what the server holds under that key; nothing compares which is newer.
- `src/npln/services/leaderboard.rs` is past 500 lines and wants splitting (board queries from holder and score writes).
