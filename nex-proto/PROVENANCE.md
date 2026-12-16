# NEX protocol definitions

The `.proto` files here are the protocol definitions of [kinnay/NintendoClients](https://github.com/kinnay/NintendoClients) (`nintendo/files/proto/`, commit e604db2f7b0d3b9eca0fa61100200b40eca03dcc), copied unchanged under its MIT licence (`LICENSE` in this folder, © 2017 Yannik Marchand). They describe every NEX protocol that project knows: methods, their ids, parameters and results, and the structures they carry, with the game-specific variants (Mario Kart 8 Deluxe, Super Mario Maker 2, Monster Hunter, the "eagle" library).

`build/nex.rs` reads them at build time and writes the Rust in `nex::proto`: a structure per definition, and per protocol a handler trait with every method, the dispatch from a method id, and the request and response encodings. Conditions on the NEX version are settled for 4.0.0, the oldest version a Switch title speaks; structure revisions are read from each structure's own header.

What the definitions do not say comes from these places:

| What | Where from |
|---|---|
| Result codes | NintendoClients `nintendo/nex/errors.py` (MIT) |
| Which fields `UpdateMatchmakeSessionParam.modification_flags` and DataStore's `modifies_flag`, `comparison_flag` and `result_option` select; DataStore permissions, search targets and sort columns; Ranking modes, order and update modes; gathering flags; notification categories | The constants of [PretendoNetwork/nex-protocols-go](https://github.com/PretendoNetwork/nex-protocols-go) (AGPL-3.0), read as facts; no code was taken |
| How a server behaves where the definitions leave it open (who is notified of a join, what a search with tags matches, when a worse score is kept) | [PretendoNetwork/nex-protocols-common-go](https://github.com/PretendoNetwork/nex-protocols-common-go) (AGPL-3.0) and [openpak/nex](https://github.com/openpak/nex) (AGPL-3.0-only), read for behaviour; the code here is written for this crate |
| Which protocols and library versions a game links | The game's own binary (names of its protocol clients, its NEX and Pia version strings) |

The NintendoClients wiki and kinnay/NPLN-Protocols carry no licence and nothing is copied from them.
