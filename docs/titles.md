# A game's own services

Most games need nothing here: NEX games use the shared protocols in `src/services/`, and NPLN games use the standard services in `src/npln/services/`. A game that also calls services of its own gets a description: a TOML file in `src/titles/` that maps each of its calls onto the shared blocks in `src/blocks/`. A game has no Rust code.

Adding a game:

1. Write its wire facts as a `.proto` under `npln-proto/room/` (see `npln-proto/PROVENANCE.md` for what may go in one).
2. Write `src/titles/<game>.toml` and add it to `DESCRIPTIONS` in `src/titles/mod.rs`.
3. Run `cargo test`: every bundled description is checked against its services when it is read, and a call, record, field or value that does not fit is refused with its place (`calls.TradeBoxService.TrackTradeBox: until: no field stat`).
4. Cover its flows with a test that drives the generated client against a server, as `tests/timber.rs` does.

`src/titles/scarlet_violet.toml` is the worked example, and `src/blocks/testdata/club.toml` a made-up game that uses every block.

## The file

```toml
package = "nn.npln.timber.v1"

[records.trade_box]
message = "TradeBox"
collection = "tradeBoxes"
parent = "user"

[calls.TradeBoxService]
DeleteTradeBox = { do = "delete", record = "trade_box" }
```

`package` is the protobuf package. `[records.<kind>]` names the kinds of record the game keeps, and `[calls.<Service>]` gives every method of a service one block. A service's methods must all be described.

## Records

A record is one protobuf message with a `name` field, kept under that name. Names follow the game's own resource names: `<parent>/<collection>/<id>`, or `<parent>/<singleton>` for the one record of its kind under a parent.

| Key | Meaning |
|---|---|
| `message` | The message type, in the package |
| `collection` or `singleton` | The name segment of this kind |
| `parent` | Where a record goes when the call names no parent: `"tenant"`, `"user"` (the caller), or another kind, whose record must then exist |
| `count` | A number field of the parent kind that counts its records of this kind |
| `id = "caller"` | The id is the caller's user id, so each player has one; `<collection>/current` in a name is then the caller's own |
| `given_name` | A name in the created message is kept |
| `stamp` | `create` and `update`: time fields the server writes |
| `defaults` | Values for fields a created record leaves unset |
| `fixed` | Fields a whole-record update cannot change |
| `mutable` | The only fields an update mask can change (all when left out) |
| `code` | `field` and `digits`: a created record with no code gets an unused one of that many digits |
| `version` | A text field that gets a new value on every change (an etag) |
| `on_demand` | Reading or changing a record that is not there makes an empty one |

Four rules can be put on a kind. Each runs by itself after any call that writes a record of the kind.

| Rule | Meaning |
|---|---|
| `standing` | `field`, `values`, `set`: when a list asks for one of these values of the field, a record with it exists, made from `set` the first time |
| `pair` | `when`, `size`, `key = { record, field }`: records under one parent that match `when` are put together `size` at a time and each gets the same fresh key, written to `field` of its `record` (an `on_demand` singleton below it). A record that stops matching loses its key without its watchers being told |
| `exchange` | `when`, `swap`, `set`: two records that match `when`, made by different players, trade the `swap` fields and get `set` |
| `finish` | `tally`, `count`, `flags`: finishing a record adds one to `count` on its record of kind `tally`, and one to a `flags` counter when that flag of the finished record is true. The tally is the record of that kind the finished one sits under |

## Calls

| `do` | What it does | Keys |
|---|---|---|
| `get` | Answers one record | `name` |
| `create` | Makes a record from a message of the request; with `each`, one per item of a repeated request field | `from`, `parent`, `id`, `set`, `each` |
| `update` | Replaces a record, or only the paths of a field mask | `from`, `mask`, `upsert` |
| `set` | Writes given values to a record, and to its children | `name`, `set`, `children`, `etag` |
| `delete` | Removes a record, and the kinds in `with` below it | `name`, `with`, `unless`, `strict` |
| `list` | Answers the records that match, a page at a time (`page_size`, `page_token`) | `parent`, `where` |
| `code` | Answers the record whose code is the last segment of the asked name | `name` |
| `host` | Makes a record and the caller's `member` record under it, and writes the member's name to `owner` | `from`, `set`, `member`, `member_from`, `owner` |
| `finish` | Removes a record and applies its kind's `finish` rule | `name` |
| `watch` | A stream: `change` is sent at once and on every new version; or `done` is sent when the record matches `until` and ends the stream, with `start` sent once for a record that does not match yet, `absent` sent once when there is no such record (without it that is `NOT_FOUND`) and `idle` sent while nothing happens | `name`, `change`, `until`, `start`, `done`, `absent`, `idle` |

`name`, `from`, `parent`, `id`, `mask`, `etag` and `each` name fields of the request; `name` and `parent` default to the fields of those names. `upsert` makes the record when it is missing, `strict` answers "not found" for a missing one, `unless` refuses while the record matches, and `etag` refuses when the request carries another version than the record has.

Values in `set`, `defaults`, `where`, `unless` and `until` are plain: a number, a boolean, text, an enum value by name, a table for a message, `"now"` or `"now+30d"` for a time, and `"request.<field>"` for a value of the request. A request value that is absent leaves the field alone, and a repeated one in `where` matches any of its items, or everything when empty.

A call answers its record when the method returns that message, and nothing when the method returns an empty one. Any other answer is spelled out with `reply`, whose values may also be `"record"`, `"record.name"`, `"records"`, `"member"` and `"next"` (the next page token).

There are no conditions or expressions. A rule a game needs that these cannot say becomes a new block in `src/blocks/` with its own test and a name a description can use, never a game check in shared code.

## Who meets whom

Matchmaking is a standard service, but which players belong together is each game's own choice. Without a rule, tickets of one configuration meet when their attributes agree. A description that has the game's `title`, as `src/npln/titles.rs` spells it, can say more:

```toml
title = "Pokémon Scarlet and Violet"

[matching.BoxTrade]
players = 2
same = ["password"]

[matching.RaidPublic]
teams = { owner = { min = 1, max = 1 }, participant = { min = 0, max = 3 } }
fit = ["difficulty"]
most = ["progress"]
shown = true

[search.RaidPublicSearch]
of = "RaidPublic"
most = ["difficulty"]
```

`[matching.<configuration>]` takes either `players`, and the room starts when that many have come, or `teams`, and it starts when every team has its `min`. A room whose teams have places left takes more players until it is full. The attributes a player brings are compared with those of the room's first player:

| Key | Meaning |
|---|---|
| `same` | Both have the same value, or neither has one; an empty text is none |
| `fit` | What the newcomer asks for is what the host has; what it does not ask for does not matter |
| `most` | The host's number is not above the newcomer's |
| `shown` | The host's attributes are also properties of the game session, so that a list of sessions shows them |

`[search.<configuration>]` says which configuration's rooms (`of`) a session search lists, with the same keys.

## What a game still carries

- Its `.proto`: service, method and field names and numbers are facts of the game.
- The rules in its description, which are the game's own choices. For Scarlet and Violet: which ladders always stand and their seasons' length, that a link battle pairs two players, which fields of a competition an update may change, that a surprise trade swaps the payload and its signature, that a finished battle counts on the player's battle stats, and who may meet in each kind of room.

Nothing of Scarlet and Violet needed code of its own. What changed for it on the way: its log lines show a call's names, numbers and flags rather than every plain field; the error texts are the blocks' ("trade box not found"); a watcher hears of an invalidated notification at once instead of at the next change; every competition code is unused, not only a hosted one's; and an invitation created with no parent is refused instead of stored under an empty name.
