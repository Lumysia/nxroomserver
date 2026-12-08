# nxroomserver

A small game server for Nintendo Switch online play inside a private room. One player in the room (the host) runs it, and every player's game talks to it instead of Nintendo's servers, so a game's own online mode (sign-in, matchmaking, rankings) works between the people in the room.

It is meant to be embedded by an emulator or launcher that already connects players into a virtual LAN. It does no networking between players itself.

What it speaks:

- NEX, the protocol of most Switch games with online play (PRUDP Lite over WebSocket over TLS): ticket granting, secure connection, matchmaking with notifications, NAT traversal, utility, Ranking, Ranking 2 and DataStore. Anything else is logged and answered "not implemented".
- The NAT check (UDP 10025 and 10125), answered by each player's own host process.
- NPLN, the gRPC services of newer titles, is in progress and will share the same listener.

Games known to work: Clubhouse Games: 51 Worldwide Classics.

## Using it

From Rust, add it as a git dependency pinned to a release tag and call `nxroomserver::start(addr, title)`. From C or another language, link the `cdylib` and use [`include/RoomServerFFI.h`](include/RoomServerFFI.h). On Apple platforms, run `./apple.sh` on a Mac (Xcode and rustup) to build `RoomServerFFI.xcframework`, then depend on the Swift package in [`RoomServerKit/`](RoomServerKit).

What the host and every player's emulator must do around it (name resolution, TLS, routing, the id token) is in [docs/embedding.md](docs/embedding.md). How it is built is in [docs/architecture.md](docs/architecture.md).

## Building and testing

```sh
cargo test
cargo run --example serve
python3 tests/client.py <port>
```

`tests/client.py` needs [NintendoClients](https://github.com/kinnay/NintendoClients): three players log in, two of them land in one session and the owner is told.

## Licence

AGPL-3.0-or-later. The protocol code is written from the [NintendoClients wiki](https://github.com/kinnay/NintendoClients/wiki); nothing from Nintendo is included. Nintendo Switch is a trademark of Nintendo; this project is not affiliated with Nintendo.
