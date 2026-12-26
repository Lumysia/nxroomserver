# AGENTS.md

nxroomserver is the game server a room's host runs for the other players in the room, so a Switch game's own online mode works between friends without Nintendo's servers. It is a Rust library with a C ABI and a Swift package on top (`RoomServerKit`). It speaks NEX today; NPLN (the gRPC services of newer titles) shares the same listener, TLS and player identities. Emulators and apps embed it; this repository has no app code and depends on none.

## Layout

- `src/nex/`: the NEX protocol core (PRUDP Lite, RMC, Kerberos tickets, wire types). `nex-proto/`: the NEX protocol definitions (NintendoClients', MIT), which `build/nex/`, together with our own additions in `nex-proto/room/`, turns into `nex::proto` at build time: structures, a handler trait per protocol, request and response encodings. `src/services/`: the handlers, one file per protocol family; `src/services/described.rs` answers the methods only some games have from the game's file in `src/titles/nex/`, which also holds its integer settings (`docs/nex-titles.md`). `src/blocks/`: what a game's own services are built from (records, codes, pairing, exchange, watches), knowing no game. `src/titles/`: one description per gRPC game that has services of its own, no code (`docs/titles.md`); a plain HTTP service is described the same way over `src/blocks/http/`.
- `src/server.rs`, `src/tls.rs`, `src/websocket.rs`: the listener (WebSocket over TLS, a certificate per asked name signed by the room CA in `ca/room-ca.pem`) and the connections on it. `src/plain.rs`: plain HTTP on the listener (stored files of NEX DataStore and NPLN UGC). `src/natcheck.rs`: the NAT check answers.
- `src/ffi.rs` and `include/RoomServerFFI.h`: the C ABI, the only API embedders outside Rust see. `RoomServerKit/` holds the Swift sources over it, and the root `Package.swift` is the Swift package: it uses the framework `apple.sh` built when one is there and the current release's otherwise. `apple.sh` builds `RoomServerFFI.xcframework` into `RoomServerKit/` (macOS and iOS, device and simulator); `APPLE_PLATFORMS` (any of `macos ios ios-sim`, all when empty) limits the slices, `APPLE_PREBUILT` assembles libraries already under `target/` instead of building them (the Release workflow builds each slice on its own runner, since three optimized compiles don't fit one); it needs macOS with Xcode and rustup, the devcontainer covers the Rust side only.
- `examples/serve.rs` runs a server on a local port; `tests/client.py` drives it with the NintendoClients library.
- `docs/architecture.md`: how it is built and why. `docs/embedding.md`: what a host must do around it. `docs/titles.md` and `docs/nex-titles.md`: how a game's own NPLN services and NEX methods are described. `docs/nex-protocols.md`: which NEX protocols are answered. `docs/games.md`: what each tried game asks for and how far it gets. `docs/decisions.md`: implementation choices. `docs/queue.md`: known gaps. `CHANGELOG.md`: every change embedders must know about.

## Checks

- `cargo fmt --check`, `cargo clippy --locked --all-targets -- -D warnings`, `cargo test --locked`.
- On a Mac: `./apple.sh && swift build`.
- A real login: `cargo run --example serve`, then `python3 tests/client.py <port>` with NintendoClients installed.
- CI runs the cargo job when Rust code or the build files change and the Apple job when the C ABI, the Swift package or the build files change; Markdown-only changes run nothing. One run covers one tree: merging cancels the pull request's run and `main` skips what a green one passed; a release commit's framework is built by the Release workflow only.

## Design rules

- The C ABI and `RoomServerKit` are what embedders pin: every change to either adds a line to `CHANGELOG.md` in the same pull request, breaking ones marked **Breaking** with what to do.
- Protocol code is written from licensed definitions and from facts (`nex-proto/PROVENANCE.md`, `npln-proto/PROVENANCE.md`): no code, keys, certificates or assets from Nintendo, nothing copied from unlicensed sources (the NintendoClients wiki, NPLN-Protocols), and no copied code under licences incompatible with AGPL-3.0-or-later. A NEX method's wire shape is never written by hand: it comes from `nex-proto/`.
- The server trusts the room, not the game: whoever reaches it is already a room member, so logins accept any well-formed token and the player id comes from it. Nothing here talks to the internet.
- One listener for everything a game reaches by name (port 443, NEX over WebSocket and NPLN over HTTP/2, told apart by the first bytes the client sends after TLS), so the embedder routes one address.
- Records (rankings, DataStore and the like) live behind one module, `src/services/records.rs`, so a different backend replaces it without touching protocol code.
- Per-title behaviour lives in `src/titles/` as a description over `src/blocks/`, never as title checks inside the protocol core or the blocks; a rule the blocks cannot say becomes a new block with its own test.
- No dependency on any app, emulator or network library of an embedder: the host hands connections and NAT-check datagrams in through the ABI.

## Working on the project

- Examples, fixtures, tests and docs use made-up data only: no real player ids, tokens, friend codes or captured traffic from a real account.
- Everything in the repo (code, docs, commits) is English.
- Ordinary implementation choices are yours: decide, write the choice and its one-line reason in `docs/decisions.md` (replacing any line it supersedes, no dates), and mention it in your report. Scope and direction belong to the maintainers; ask about those.
- If a requested approach looks weaker than an alternative, say so with the reason before building it.
- Report each state separately: implemented, tested (which checks, which real run), committed, pushed, CI. Say plainly what was not verified.
- Commit on a branch as you go. Merge to `main`, tag, release or publish only when the task asks for it.
- Work only in this checkout, on the current branch. Temporary files go under `target/` or a git-ignored path and are removed when done.

## Delegating to subagents

Do the work yourself by default: design, code, fixes and review. A subagent starts cold and hands back a summary you must check, so it usually costs more than it saves. Hand off only simple work that would burn your context for little (a mechanical sweep over many files, a long log to search), to a smaller model that fits the job.

- A brief says what and why, not how: the goal, the decisions that apply, the non-obvious constraints, which files it owns, the checks that decide "done", and a progress file to update after each step.
- Parallel subagents only on disjoint files. Each shared helper has one owner.
- A subagent's summary is a claim. Read its diff and rerun the checks before building on it.
- A reviewer is at least as strong as the writer and marks each finding *likely* (ordinary use: data loss, crash, wrong result) or *rare* (hostile input, odd timing, limits nobody reaches). Fix the likely ones with a regression test; put rare ones in `docs/queue.md` unless the fix is cheap and local.

## Long work

- Any run can be cut off. For work longer than a few steps, keep `docs/progress/<task>.md`: the goal, what is done, decisions, what is next, updated after each step, ending with `## Final`. When the work merges, move what lasts into `docs/decisions.md` and `docs/queue.md` and delete the file.
- Finish the whole goal in one run. Don't end your turn to wait for something while work remains you can do.
- Leftovers and known bugs go into `docs/queue.md` the moment you find them, not into a promise in your report.

## Before building

- Before writing any non-trivial component, look for maintained libraries and better approaches. Check the licence (MIT/Apache/BSD/CC0 to ship; AGPL-compatible copyleft only with care; non-commercial and unlicensed work only as ideas), upkeep, and that it runs on our versions. Adopt, adapt or write our own, and record why in `docs/decisions.md`.
- Take versions of Rust, crates, actions and tools from current official sources, not memory.

## Code

- No backward compatibility while the project has no users outside its first embedder: when a format or name changes, change it everywhere and delete the old one. Every 0.x release counts as having no users; breaking changes go in `CHANGELOG.md` instead.
- Few general mechanisms, no special cases. When something breaks, fix the shared layer or the data, not the one call site. No matching on error text or hostnames as a substitute for a real signal.
- Define each list, limit or constant once and derive variants from it.
- Reproduce a bug before fixing it; a confident guess from reading code is often wrong.
- Untrusted bytes are decoded strictly and sizes are checked before work is done; a malformed packet closes that connection, never the server.
- CI is where the suites run. Locally, run only the quick checks you need while writing. Keep CI time low: CI runs on pull requests and `main`; push docs together with the next code batch, never alone to a PR that has code.
- Tests and examples that start servers end them on every exit path.
- If a test can't pass, explain why in the progress file. Never loosen or move an assertion to make it green.
- Split a file by responsibility before it grows past about 500 lines.
- No dead code, commented-out code or bare `TODO`; unfinished work is in `docs/queue.md`.
- No comments in code. Names and structure explain it; keep one only when the code cannot be understood without it, or a tool reads it (licence header, shebang, `// swift-tools-version`, `#![...]` attributes, `///` on the C ABI where the contract is not in the signature).
- README and other public docs are for users and embedders. Notes for maintainers and agents go here or in `docs/`.

## Git

- Conventional Commits, one-line subjects, a body only when the why isn't obvious. The repo's local author identity is set on purpose; commits use it as configured.
- PR titles are Conventional Commit subjects (`feat: ...`, `fix(nex): ...`), because a squash merge makes the title the commit on `main`; CI checks it (`.github/workflows/pr-title.yml`).
- Squash merges by default. Whoever merges a branch deletes it, local and remote, in the same step (`gh pr merge --squash --delete-branch`) and runs `git fetch --prune`.
- In GitHub Actions, reference actions by major tag (`@v7`), not by commit SHA.
- After a rebase, check that your `CHANGELOG.md` lines are still under `Unreleased`: when a release landed in between, git can place them under the released version without a conflict.
- Releases: move the `Unreleased` part of `CHANGELOG.md` under the new version's heading, bump `version` in `Cargo.toml`, squash-merge to `main` as `chore: release vX.Y.Z`, then run the Release workflow (`gh workflow run release.yml`): it checks the bump, builds the framework, commits the package's pin to it, tags `vX.Y.Z` and publishes the release with the framework and that changelog section. Embedders pin the tag and its commit. Never tag by hand: the tag's `Package.swift` must name its own framework.
- Versions follow semver, and the bump comes from the commit types since the last tag: below 1.0, `feat` or a breaking change (`!` / `BREAKING CHANGE`) is a minor bump and `fix`/`perf` a patch; from 1.0, breaking is major, `feat` minor, `fix` patch; docs/ci/chore/test alone need no release. The Release workflow runs `.github/scripts/release-bump-check.py`, which fails a bump too small for the commits; run it with the new version before the release PR.
