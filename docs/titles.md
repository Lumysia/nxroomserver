# A game's own services

Most games need nothing here: NEX games use the shared protocols in `src/services/` (one with methods of its own: `docs/nex-titles.md`), and NPLN games use the standard services in `src/npln/services/`. A game that also calls services of its own gets a description: a TOML file in `src/titles/` that maps each of its calls onto the shared blocks in `src/blocks/`. A game has no Rust code.

Adding a game:

1. Write its wire facts as a `.proto` under `npln-proto/room/` (see `npln-proto/PROVENANCE.md` for what may go in one).
2. Write `src/titles/<game>.toml` and add it to `DESCRIPTIONS` in `src/titles/mod.rs`.
3. Run `cargo test`: every bundled description is checked against its services when it is read, and a call, record, field or value that does not fit is refused with its place (`calls.TradeBoxService.TrackTradeBox: until: no field stat`).
4. Cover its flows with a test that drives the generated client against a server, as `tests/timber.rs` does.

`src/titles/scarlet_violet.toml` and `src/titles/splatoon_3.toml` are the worked examples; `src/blocks/testdata/club.toml` and `park.toml` are made-up games that together use every block.

## The file

```toml
packages = ["nn.npln.timber.v1"]

[records.trade_box]
message = "TradeBox"
collection = "tradeBoxes"
parent = "user"

[calls.TradeBoxService]
DeleteTradeBox = { do = "delete", record = "trade_box" }
```

`packages` are the protobuf packages the file describes. Games that share a service under different package names share one file; a service only one of the packages has is served there alone, and a message is looked for in the package itself first. `[records.<kind>]` names the kinds of record the game keeps, and `[calls.<Service>]` gives every method of a service one block. A service's methods must all be described.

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
| `kept` | Records of this kind outlive the room, as kept records under `npln/described/` |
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
| `answer` | Answers `reply` and keeps nothing; with `clock`, the times and draws of a schedule | `clock` |
| `refuse` | Answers an error: `not_found`, `failed_precondition`, `permission_denied` or `unimplemented` | `status` |
| `open` | Answers a stored document, made with its kind's defaults when it is missing, after writing what the request gives | `document`, `from`, `given`, `floor`, `steps`, `set` |
| `find` | Answers a stored document or "not found" | `name` |
| `select` | Answers the documents of a folder, latest first | `folders`, `by`, `limit`, `most`, `strict` |
| `share`, `resolve` | A code for a stored document, and the document of a code | `code`, `name` |
| `vote` | Counts one vote per player on a field of a stored document | `tally`, `name` |
| `send` | Posts a message to the feeds named by request fields | `feed`, `to` |
| `receive` | A stream of the posts to the caller and to the `hear` feeds, from the token `after` on | `feed`, `hear`, `after`, `start`, `change`, `idle` |
| `watch` | A stream: `change` is sent at once and on every new version; or `done` is sent when the record matches `until` and ends the stream, with `start` sent once for a record that does not match yet, `absent` sent once when there is no such record (without it that is `NOT_FOUND`) and `idle` sent while nothing happens | `name`, `change`, `until`, `start`, `done`, `absent`, `idle` |

Any call can have `assume`: values for request fields the game leaves empty. `create` also takes `key`, request fields whose values name the record, so that the same people get the same one in any order, `floor`, the least a number starts with, and `strict`, which refuses to make a record twice.

`name`, `from`, `parent`, `id`, `mask`, `etag` and `each` name fields of the request; `name` and `parent` default to the fields of those names. `upsert` makes the record when it is missing, `strict` answers "not found" for a missing one, `unless` refuses while the record matches, and `etag` refuses when the request carries another version than the record has.

Values in `set`, `defaults`, `where`, `unless` and `until` are plain: a number, a boolean, text, an enum value by name, a table for a message, `"now"` or `"now+30d"` for a time, and `"request.<field>"` for a value of the request. A request value that is absent leaves the field alone, and a repeated one in `where` matches any of its items, or everything when empty.

A call answers its record when the method returns that message, and nothing when the method returns an empty one. Any other answer is spelled out with `reply`, whose values may also be `"record"`, `"record.name"`, `"records"`, `"member"` and `"next"` (the next page token).

Text can hold words in braces, `"{tenant}/users/{user}/tags/{fresh}"`, and a word alone is its value. Beside those above there are `tenant`, `user`, `fresh` (a new id), `document`, `documents`, `code`, `token`, `post`, `slots` and `digest` (of the rest of the answer, for an etag). `.id` after a name is its last segment, `.stamp` after a time is `YYYYMMDDhhmmss`, and `"today+7d"` counts from midnight. A table for a free-form `MapValue` field becomes one, with `[]` for an empty list.

There are no conditions or expressions. A rule a game needs that these cannot say becomes a new block in `src/blocks/` with its own test and a name a description can use, never a game check in shared code.

## Schedules, documents and feeds

```toml
[clocks.versus]
every = "2h"
before = 1
count = 12
at = "current_time"
deal = { rule = [1, 2, 3, 4] }
slot = { start_time = "slot.start", end_time = "slot.end", rule = "deal.rule" }

[documents.weapon]
folder = "{tenant}/documents/users/{user}/weapons"
id = "{request.weapon_id}"
defaults = { rate = 1500.0 }

[codes.replay]
start = "R"
letters = "0123456789ABCDEF"
length = 16

[feeds.lobby]
message = "ReceivedMessage"
token = "{time}-{count}"
post = { body = "request.body", sender = "{tenant}/users/{user}" }
```

- A clock cuts time into slots of `every`, the same in every room. An answer with that `clock` gets `count` slots from `before` the one at the request's `at` time (now when absent), each made from the `slot` template where a list says `"slots"`. `slot.start`, `slot.end` and `slot.number` tell its place; every `deal.<deck>` draws the next card of a deck shuffled by the slot's number.
- A document lives in the UGC store, where the game reads and writes it with the standard calls. `[tables.<name>]` holds groups of fields whose names carry `{}`; `given.<request field>` says which `table` is filled in, under which name (`named`), and what else is `set`, when the request has that field. Fields that are there already keep their values.
- A code is a digest of the document's name, so it is the same in every room.
- A feed keeps the latest posts per name; `token` tells a listener where it stopped.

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

`[matching.<configuration>]` takes either `players`, and the room starts when that many have come, or `teams`, and it starts when every team has its `min`. `players` is a number, or `{ min, max }` for a game that starts with a few and lets more in. A room with places left takes more players until it is full, while its host keeps it open. A rule also gives the size of a room of that configuration that a player opens, unless the request names one. The attributes a player brings are compared with those of the room's first player:

| Key | Meaning |
|---|---|
| `same` | Both have the same value, or neither has one; an empty text is none |
| `fit` | What the newcomer asks for is what the host has; what it does not ask for does not matter |
| `most` | The host's number is not above the newcomer's |
| `shown` | The host's attributes are also properties of the game session, so that a list of sessions shows them |

`[search.<configuration>]` says which configuration's rooms (`of`) a session search lists, with the same keys.

## Plain HTTP services

A game whose own service is plain HTTP with MessagePack bodies gets a file of its own kind, listed in `HTTP` in `src/titles/mod.rs` and run by `src/blocks/http/`. `src/titles/animal_crossing.toml` is the worked example. It is checked when it is read, and a value that does not fit is refused with its place.

| Key | Meaning |
|---|---|
| `host`, `path` | The ending of the host names it answers, and what every path starts with |
| `log` | What its log lines start with |
| `ids`, `seed` | The kinds of id a player has. Each id and its password are hashes of the seed, the kind and the player, so they are the same in every room; changing either word gives every player new ones |
| `records` | The one kept record of each player: `kept` is the start of its key and `id` the kind of id it is kept under |
| `token` | `hours` it lives and the most `bytes` the game has room for; it is signed when that fits |
| `refused` | The body of a refusal: `malformed` (400), `missing` (404), `stranger` (401, no usable token) |

`[calls."<METHOD> <path>"]` describes one call; `*` stands for one path part. A call that is not described is `missing`.

| Key | Meaning |
|---|---|
| `needs` | The fields the request must have, each `text`, `natural`, `integer` or `list`. Without it the body is not read |
| `keep` | Fields written to the caller's record |
| `find` | Looks up records: `ids` and `since` name the request fields that hold the ids and the earliest change, `having` the field a record must have, and `each` is what is told of one |
| `reply` | The answer's fields, an empty map when left out |

Values are plain, or one of: `now`, `token`, `token.expires`, `request.<field>`, `path.<n>` (the number at the n-th `*`), `body.sha1`, `caller.<kind>.id`, `caller.<kind>.password`, `found` (what `find` found), and inside `each` `record.id` and `record.<field>`. Any other text with a dot is refused.

## What a game still carries

- Its `.proto`: service, method and field names and numbers are facts of the game.
- The rules in its description, which are the game's own choices. For Scarlet and Violet: which ladders always stand and their seasons' length, that a link battle pairs two players, which fields of a competition an update may change, that a surprise trade swaps the payload and its signature, that a finished battle counts on the player's battle stats, and who may meet in each kind of room.

Nothing of Scarlet and Violet needed code of its own. What changed for it on the way: its log lines show a call's names, numbers and flags rather than every plain field; the error texts are the blocks' ("trade box not found"); a watcher hears of an invalidated notification at once instead of at the next change; every competition code is unused, not only a hosted one's; and an invitation created with no parent is refused instead of stored under an empty name.
