# Queue

- DataStore keeps nothing: every lookup answers "not found".
- Only Clubhouse Games has been played end to end on NEX.
- NPLN has not met a real game yet: Pokémon Scarlet and Violet is the first. The timber, leaderboard and global counter files state wire facts from public notes, to be checked against a capture.
- NPLN `BatchTransformContent` answers each item "unimplemented": the published message nests itself and cannot be the real one.
- NPLN state lives in memory and ends with the room.
- Two players who search at the same moment can land in two gatherings: a postponed automatch creates a session that opens participation only in the game's next call (OpenParticipation), so a search in between finds nothing open and creates a second one. Clubhouse Games then waits alone in each until a player leaves and searches again. Joining the not-yet-open session of the same search, or merging the two, would fix it.
