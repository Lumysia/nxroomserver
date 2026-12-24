# A NEX game's own methods

Most NEX games need nothing here: the shared protocols in `src/services/` answer them. A game that adds methods of its own, or asks for settings, gets a TOML file in `src/titles/nex/`. The file is read by `src/blocks/plans/`, which knows no game and no protocol; `src/services/described.rs` connects it to NEX.

To add a game, make sure its methods are in `nex-proto/` (or state their shape under `nex-proto/room/`), write the file, list it in `src/titles/mod.rs`, and cover it with a test like those in `src/services/tests/described.rs`. A name that does not exist, whether a field, a record, a method or a word of the file itself, is refused when the file is read, and `cargo test` reads them all.

```toml
name = "A Made-up Game"
ids = ["0100000000001000"]

[settings.0]
4 = 60

[records.cup]
message = "matchmaking_mk8d.SimpleSearchObject"
id = "id"
owner = "owner"
kept = true

[calls.matchmaking_mk8d.create_competition]
make = "cup"
from = "request.competition"
reply = { competition = "cup" }

[calls.matchmaking_mk8d.delete_competition]
drop = "cup"
at = "request.id"
own = "access denied"
else = "invalid argument"
```

`[settings.N]` is the integer settings table N the game reads from Utility. `[calls.<file>.<method>]` answers one method of `nex-proto/<file>.proto`. A method with no entry goes to the shared protocols, and so does a whole file named in `[pass]`: `matchmaking_eagle = "matchmaking"` hands every method the two files both name to the shared one, unchanged.

`uses = ["eagle"]` takes over what several games share, from `src/titles/nex/shared/`; what the game's own file says about the same method, record or view wins. `[relay]` says that the game plays through the Eagle relay (`docs/nex-protocols.md`): `outlives_session = true` keeps a player's connection open after leaving the session, `lists_itself = true` puts the server among the nodes a player is told of.

## Records

A record is one structure under a key. The key is a list of numbers and texts: first the key of the record it sits under, if any, then its own parts.

| Key | Meaning |
|---|---|
| `message` | The structure, as `<file>.<Structure>`; left out for a record that only marks that something was done |
| `under` | The kind it sits under; removing that record removes this one |
| `parts` | How many key parts are its own (1) |
| `id` | The field that gets a new number, which is then the key: random for a kept kind, so that two rooms do not give out the same one, else counted from 1 |
| `owner` | The field that gets the player who made it |
| `code` | `field`, `length` and `letters` (digits when left out): an unused code when the game gave none |
| `made`, `changed` | Fields that get the time |
| `start` | Values of a new record |
| `kept` | The record outlives the room, as a kept record under `nex/own/<kind>/` |

A kept record is stored by field number, and the numbers follow the order of the definition, so a structure that kept records use may only grow at its end.

## Steps

A call is one step written in place, or several in `steps`, and then a `reply` that names the fields of the answer. A record a step touches is known by its kind afterwards.

| Step | What it does | Keys |
|---|---|---|
| `find` | Looks a record up | `at`, or `where`, `under` and `sort` for the first that matches |
| `make` | Makes a record | `at` unless the kind has an `id`, `from` (a whole structure) |
| `change` | Changes a record | `at` unless it is known already, `from`, `missing = true` to make it when it is not there |
| `drop` | Removes a record, or all that match | `at`, or `where` and `under` |
| `for` | Runs the steps in `do` for every item | the keys of a list, below |
| `do` | Runs a list of steps as one, usually with a `when` or a shared list | |
| `to` | Calls a method, whose answer is then `answer` | `with` |
| `let` | Gives values a name | |
| `refuse` | Ends the call with an error | |

`make` and `change` take `set`, `init` (only when unset), `add`, `least`, `most`, `push` (when not in the list yet) and `pull`, each a table of fields. `{ at = .., by = .. }` as a value means one place of a list, or one key of a map. All values are worked out before any is written. With `from`, the fields the server gives out (`id`, `owner`, `code`, `made`) stay as they are.

Steps that several calls share are written once as `[[steps.<name>]]`; `do = "<name>"` stands for them, and they are read as if written in that place, so they see the names given before.

Any step can have `when`, a condition, and `else`, the error when what it needs is not there; without `else` it is passed over. `own` is the error for a player who did not make the record. An error is a name (`"access denied"`, `"invalid argument"`, `"not implemented"`, `"object not found"`) or a number.

## Values

A text is a path: `request.param.id`, `cup.owner`, `answer.gid`, `cup.attributes.0`. `caller` is the asking player, `players` the others in the room, `now` the time, `random` a new number each time (as a `sort` it shuffles). A record also has `@key` (`@key.1` for its second part), `@maker` and `@order`. A table is one of these, or the fields of the structure that is wanted there (inside `fields` when a field is named like one of these words):

| Word | Value |
|---|---|
| `text` | The text itself |
| `look`, `at` | A record; `show` for a value of it, `other` when it is not there |
| `each` | A list made from the records of a kind or from a list, one `show` for each |
| `count`, `sum` with `of` | How many there are, or their total |
| `if`, `then`, `other` | One or the other |
| `first` | The first that is not empty |
| `pick`, `among`, `other` | By a table of constants |
| `nth`, `at` | One item of a list |
| `plus`, `minus`, `times`, `over`, `least`, `most` | Whole numbers |
| `join` | Texts put together |
| `online` | Whether a player is in the room |
| `time` | A time from now, such as `"-7d"` |
| `ask`, `with`, `show`, `other` | The answer of another method |
| `view` | A value from `[views.<name>]` (`message`, `copy` and `fields`, or a `value`) that several calls share |
| `copy`, `fields` | A structure taken over field by field, by name, and then changed in `fields` |

A structure with later revisions is sent as its first one unless its `revision` field says otherwise. A map is a list of `{ key = .., value = .. }`. The files of a course or a picture are DataStore objects: `datastore.prepare_post_object` hands out the upload form, and `house.get_file` says where a finished one is read. A method inherited from a shared protocol is written under the shared file, as `[calls.datastore.delete_object]`.

A list (`each`, `count`, `sum`, `for`, `every`) takes `under` (a known record's kind, or the first parts of the key), `ids` (these, in this order), `where`, `sort` (a value, `{ down = value }`, or a list of them), `reverse` (a condition), `range` (an offset and a size from the request), `limit` and `as` (its name for the item, `item` or the kind otherwise). Records come oldest first. Inside, `place` counts from 0 before anything is left out, `rank` from 1 after sorting, and `total` is the number before `range`.

A condition is a table of paths, all of which must hold: equal to a value, or a table of `is`, `not`, `above`, `below`, `from`, `upto`, `in`, `has`, `bits` (shares a bit with) and `asked` (equal, or nothing was asked for). `true` and `false` ask whether there is something there. `any` takes a list of conditions, `none` one that must not hold, `every` a list with `holds` for each item, and `of` a worked-out value to test.

`nex-proto/room/house.proto` lists what a file may ask the room beyond the game protocols; no game can call it.
