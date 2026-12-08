# NPLN protobuf files

`proto/` and `third_party/` are copied unchanged (apart from deleting the generated Go files) from [openpak/npln](https://github.com/openpak/npln), folder `proto`, commit 9a3fdc0fc1ffe4983efedfd629202b223d3281c6 (2026-12-06). They are licensed AGPL-3.0-only. This crate is AGPL-3.0-or-later, so a build that contains them can only be conveyed under AGPL-3.0.

`room/` is written for this crate: the services openpak's set does not cover (`nn.npln.timber.v1` of Pokémon Scarlet and Violet, `nn.npln.leaderboard.v1`, `nn.npln.globalcounter.v1`). Each file states only what interoperating with the games needs (service and method names, field numbers and types), in its own structure. Those facts were learned from public reverse-engineering notes on NPLN (Kinnay's NintendoClients wiki and his NPLN-Protocols notes) and are to be confirmed against our own traffic captures.

`build.rs` compiles every file into Rust (prost and tonic) at build time with protox, so no `protoc` is needed.
