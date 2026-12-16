# nxroomserver

A small game server for Nintendo Switch online play inside a private room. One player in the room (the host) runs it, and every player's game talks to it instead of Nintendo's servers, so a game's own online mode (sign-in, matchmaking, rankings) works between the people in the room. Scores and stored documents can outlive the room: the embedder is told each player's records and gives them back to the next room's server.

It is meant to be embedded by an emulator or launcher that already connects players into a virtual LAN. It does no networking between players itself.

What it speaks:

- NEX, the protocol of most Switch games with online play (PRUDP Lite over WebSocket over TLS): ticket granting, secure connection, matchmaking with notifications, NAT traversal, utility, Ranking, Ranking 2 and DataStore. Anything else is logged and answered "not implemented".
- The NAT check (UDP 10025 and 10125), answered by each player's own host process.
- NPLN, the gRPC platform of newer titles (Pokémon Scarlet and Violet, Splatoon 3, Super Mario Bros. Wonder and others), on the same listener chosen by ALPN `h2`: every standard service (auth, friends, presence, game sessions, matchmaker, gamesync, messaging, datastore, UGC store, leaderboards, global counters, maintenance), per-title data in [`npln-titles.json`](npln-titles.json), and Scarlet and Violet's own competition and trade services.
- STUN and TURN answers for the ICE step of NPLN games, answered by each player's own host process like the NAT check.

Games known to work: Clubhouse Games: 51 Worldwide Classics.

## Using it

From Rust, add it as a git dependency pinned to a release tag and call `nxroomserver::start(addr, title)`. From C or another language, link the `cdylib` and use [`include/RoomServerFFI.h`](include/RoomServerFFI.h). On Apple platforms, add this repository as a Swift package pinned to a release and use the `RoomServerKit` product: each release carries the prebuilt `RoomServerFFI.xcframework` (macOS, iOS and the simulator). To build the framework yourself, run `./apple.sh` on a Mac (Xcode and rustup); the package then uses the local build.

What the host and every player's emulator must do around it (name resolution, TLS, routing, the id token) is in [docs/embedding.md](docs/embedding.md). How it is built is in [docs/architecture.md](docs/architecture.md).

## Building and testing

```sh
cargo test
cargo run --example serve
python3 tests/client.py <port>
```

`tests/client.py` needs [NintendoClients](https://github.com/kinnay/NintendoClients): three players log in, two of them land in one session and the owner is told. `tests/npln.rs` (part of `cargo test`) drives two NPLN players over TLS and HTTP/2 through sign-in, hosting, a room code, gamesync, matchmaking, a trade, messages and a leaderboard.

## Licence

AGPL-3.0-or-later. The protocol code is written from the [NintendoClients wiki](https://github.com/kinnay/NintendoClients/wiki); nothing from Nintendo is included. The NPLN protobuf files are written for this project ([provenance](npln-proto/PROVENANCE.md)). Nintendo Switch is a trademark of Nintendo; this project is not affiliated with Nintendo.
