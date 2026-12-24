# NPLN protobuf files

`proto/` is written for this crate and shares its AGPL-3.0-or-later licence. It describes the NPLN services openpak's protocol notes cover, one file per package. It was written clean-room: one contributor extracted only the interoperability facts (package, service, method, message, field and enum names, numbers, types and options) from [openpak/npln](https://github.com/openpak/npln) commit 9a3fdc0fc1ffe4983efedfd629202b223d3281c6 into tables; a second contributor, who never saw those files, wrote `proto/` from the tables alone. The compiled descriptors match the originals', and the first contributor reviewed the result for anything carried over beyond those facts.

The messages of `proto/toyohr/` were completed later from the field names, numbers and types in openpak/npln commit 4e381da, facts only and by one contributor; no code of its handlers was used.

`room/` is written for this crate: the services openpak's set does not cover (`nn.npln.timber.v1` of Pokémon Scarlet and Violet, `nn.npln.leaderboard.v1`, `nn.npln.globalcounter.v1`, and `nn.npln.ikaros.v1` of Pokémon Legends: Z-A, which has timber's competition messages under its own service name). Each file states only what interoperating with the games needs (service and method names, field numbers and types), in its own structure. Those facts were learned from public reverse-engineering notes on NPLN (Kinnay's NintendoClients wiki and his NPLN-Protocols notes) and are to be confirmed against our own traffic captures.

`third_party/google/rpc/status.proto` is Google's file from [googleapis](https://github.com/googleapis/googleapis), unchanged, under the Apache License 2.0 stated in its header.

`build.rs` compiles every file into Rust (prost and tonic) at build time with protox, so no `protoc` is needed.
