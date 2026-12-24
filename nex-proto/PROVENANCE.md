# NEX protocol definitions

The `.proto` files here are the protocol definitions of [kinnay/NintendoClients](https://github.com/kinnay/NintendoClients) (`nintendo/files/proto/`, commit e604db2f7b0d3b9eca0fa61100200b40eca03dcc), copied unchanged under its MIT licence (`LICENSE` in this folder, © 2017 Yannik Marchand). They describe every NEX protocol that project knows: methods, their ids, parameters and results, and the structures they carry, with the game-specific variants (Mario Kart 8 Deluxe, Super Mario Maker 2, Monster Hunter, the "eagle" library).

`build/nex/` reads them at build time and writes the Rust in `nex::proto`: a structure per definition, and per protocol a handler trait with every method, the dispatch from a method id, and the request and response encodings. Conditions on the NEX version are settled for 4.0.0, the oldest version a Switch title speaks; structure revisions are read from each structure's own header.

`room/` holds what those definitions lack, in the same notation: `build/nex/` adds each file there to the one of the same name here, and a method in it replaces the one with the same number. Its files were written for this crate from facts:

| File | Where the shapes come from |
|---|---|
| `room/subscriber.proto` | The parameter types in [PretendoNetwork/nex-protocols-go](https://github.com/PretendoNetwork/nex-protocols-go) (AGPL-3.0), read as facts; the three follow methods are written without parameters because none are published |
| `room/matchmaking_mk8d.proto` | What [openpak/switch-nex](https://github.com/openpak/switch-nex) (AGPL-3.0) documents the game sends and reads |
| `room/datastore_smm2.proto` | The methods and parameters the upstream file lacks: what [openpak/switch-nex](https://github.com/openpak/switch-nex) (AGPL-3.0) and the NintendoClients wiki document the game sends and reads, as facts. The `Kept` structures are this server's own records |
| `room/datastore_smo.proto`, `room/utility_splatoon2.proto`, `room/datastore_splatoon2.proto`, `room/ranking_splatoon2.proto` | Methods and parameters the NintendoClients wiki and [openpak/switch-nex](https://github.com/openpak/switch-nex) (AGPL-3.0) document, as facts. The `Kept` structures are this server's own |
| `room/utility_ssbu.proto`, `room/matchmaking_ssbu.proto`, `room/datastore_ssbu.proto` | The layouts [FeReuss/ssbu-oof](https://github.com/FeReuss/ssbu-oof) (MIT) documents; names the notes lack are ours. The `Kept` structures are this server's own |
| `room/utility_strikers.proto`, `room/matchmaking_strikers.proto`, `room/matchmaking_smb35.proto`, `room/matchmaking_sports.proto` | Which answer each method expects, as openpak/switch-nex documents it |
| `room/house.proto` | Ours: what a title file may ask the room |
| `room/matchmaking_eagle.proto` | The upstream structure again, so that it holds the Eagle kind of result |

The integer settings in `src/titles/nex/` are the values openpak/switch-nex documents as read from each game, taken as facts.

What the definitions do not say comes from these places:

| What | Where from |
|---|---|
| Result codes | NintendoClients `nintendo/nex/errors.py` (MIT) |
| Which fields `UpdateMatchmakeSessionParam.modification_flags` and DataStore's `modifies_flag`, `comparison_flag` and `result_option` select; DataStore permissions, search targets and sort columns; Ranking modes, order and update modes; gathering flags; notification categories | The constants of [PretendoNetwork/nex-protocols-go](https://github.com/PretendoNetwork/nex-protocols-go) (AGPL-3.0), read as facts; no code was taken |
| How a server behaves where the definitions leave it open (who is notified of a join, what a search with tags matches, when a worse score is kept) | [PretendoNetwork/nex-protocols-common-go](https://github.com/PretendoNetwork/nex-protocols-common-go) (AGPL-3.0) and [openpak/nex](https://github.com/openpak/nex) (AGPL-3.0-only), read for behaviour; the code here is written for this crate |
| Which protocols and library versions a game links | The game's own binary (names of its protocol clients, its NEX and Pia version strings) |
| The Eagle relay's packets, login and notices | The NintendoClients wiki, and openpak/switch-nex `eagle/` (AGPL-3.0) for what each game expects, as facts |

The NintendoClients wiki and kinnay/NPLN-Protocols carry no licence and nothing is copied from them.
