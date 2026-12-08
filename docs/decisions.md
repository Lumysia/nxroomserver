# Decisions

## Language and libraries

- Written in Rust from the NintendoClients wiki, with its Python client (MIT) as the test client: embedders on iOS cannot start a helper process, so the server must be a library, and Rust builds into one framework for macOS and iOS.
- Not Pretendo's nex-go and nex-protocols-go (AGPL, Go): their matchmaking and DataStore need PostgreSQL and MinIO, the Switch logins are unset and the WebSocket transport is experimental; a Go runtime inside an iOS app is not worth what is left.
- Not openpak/nex: Pretendo's libraries plus a central account server.

## Shape

- The Swift package keeps the names `RoomServerKit` and `RoomServerFFI` and the C symbols keep the `roomserver_` prefix: they name the component, and the crate name carries the project name.
