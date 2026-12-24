use prost_reflect::ReflectMessage;

use super::*;
use crate::nex::dynamic::{PROTOCOLS, pool};

struct Here(u64);

impl Dictionary for Here {
    fn message(&self, name: &str) -> Option<MessageDescriptor> {
        pool().get_message_by_name(&format!("nex.{name}"))
    }

    fn method(&self, name: &str) -> Option<MethodDescriptor> {
        let (file, method) = name.split_once('.')?;
        let mut protocols = PROTOCOLS.iter().filter(|p| p.file == file);
        protocols.find_map(|p| p.method(method))
    }

    fn refusal(&self, name: &str) -> Option<u32> {
        ["missing", "not yours"]
            .iter()
            .position(|known| *known == name)
            .map(|at| at as u32)
    }
}

impl World for Here {
    fn caller(&self) -> u64 {
        self.0
    }

    fn players(&self) -> Vec<u64> {
        vec![2, 3]
    }

    fn online(&self, player: u64) -> bool {
        player < 4
    }

    fn time(&self, seconds_from_now: i64) -> u64 {
        1000u64.saturating_add_signed(seconds_from_now)
    }

    fn ask(&mut self, _: &MethodDescriptor, _: DynamicMessage) -> Result<DynamicMessage, u32> {
        Err(7)
    }
}

fn read(text: &str) -> Result<Plans, String> {
    let mut table: toml::Table = toml::from_str(text).unwrap();
    let mut part = |key: &str| match table.remove(key) {
        Some(toml::Value::Table(table)) => table,
        _ => toml::Table::new(),
    };
    Plans::read(
        &Here(0),
        part("records"),
        part("views"),
        part("steps"),
        part("calls"),
    )
}

struct Game {
    plans: Plans,
    shelf: Shelf,
}

impl Game {
    fn new(text: &str) -> Self {
        let plans = read(text).unwrap();
        let shelf = Shelf::default();
        Self { plans, shelf }
    }

    fn ask(&mut self, player: u64, name: &str, fields: &[(&str, Value)]) -> Result<Value, u32> {
        let method = Here(0).method(name).unwrap();
        let mut request = DynamicMessage::new(method.input());
        for (name, value) in fields {
            request.set_field_by_name(name, value.clone());
        }
        let mut world = Here(player);
        let reply = self
            .plans
            .run(&mut self.shelf, &mut world, &method, request);
        let reply = reply.unwrap()?;
        let first = reply.descriptor().fields().next();
        Ok(first.map_or(Value::Bool(true), |field| {
            reply.get_field(&field).into_owned()
        }))
    }
}

const LIKES: &str = r#"
[records.course]
message = "account.AccountData"
id = "pid"
kept = true
made = "creation_date"

[records.like]
under = "course"
kept = true

[calls.utility.acquire_nex_unique_id]
make = "course"
reply = { unique_id = "course.pid" }

[calls.account.disable_account]
steps = [
    { find = "course", at = "request.pid", else = "missing" },
    { when = { "course.@maker" = "caller" }, refuse = "not yours" },
    { change = "like", at = "caller", missing = true },
    { change = "course", set = { groups = { count = "like", under = "course" } }, most = { expiry_date = "request.until" } },
]
reply = { result = "course.groups" }

[calls.account.delete_account]
steps = [{ drop = "course", at = "request.pid", own = "not yours", else = "missing" }]

[calls.account.get_name]
reply = { name = { join = [{ count = "like" }, { text = " of " }, { count = "course" }] } }
"#;

#[test]
fn every_player_counts_once_and_goes_with_the_record() {
    let mut game = Game::new(LIKES);
    let id = game.ask(1, "utility.acquire_nex_unique_id", &[]).unwrap();
    assert_ne!(id, Value::U64(0));
    let like = |game: &mut Game, player, until| {
        let fields = [("pid", id.clone()), ("until", Value::U64(until))];
        game.ask(player, "account.disable_account", &fields)
    };
    assert_eq!(like(&mut game, 1, 5), Err(1));
    assert_eq!(like(&mut game, 2, 5), Ok(Value::U32(1)));
    assert_eq!(like(&mut game, 2, 9), Ok(Value::U32(1)));
    assert_eq!(like(&mut game, 3, 4), Ok(Value::U32(2)));
    let Value::U64(number) = id else { panic!() };
    let row = game.shelf.under("course", &[]).next().unwrap().1;
    let field = |name| row.message.get_field_by_name(name).unwrap().into_owned();
    assert_eq!(field("expiry_date"), Value::U64(9));
    assert_eq!(field("creation_date"), Value::U64(1000));
    let name = game.ask(1, "account.get_name", &[]).unwrap();
    assert_eq!(name, Value::String("2 of 1".into()));
    let drop = |game: &mut Game, player, pid| {
        game.ask(
            player,
            "account.delete_account",
            &[("pid", Value::U64(pid))],
        )
    };
    assert_eq!(drop(&mut game, 2, number), Err(1));
    assert_eq!(drop(&mut game, 1, number + 1), Err(0));
    assert!(drop(&mut game, 1, number).is_ok());
    let name = game.ask(1, "account.get_name", &[]).unwrap();
    assert_eq!(name, Value::String("0 of 0".into()));
    let changed = game.shelf.take_changed();
    assert!(changed.contains("course") && changed.contains("like"));
    assert!(game.shelf.take_changed().is_empty());
}

#[test]
fn a_key_is_read_as_it_was_spelled() {
    let mut game = Game::new(LIKES);
    let row = |order| Row {
        message: DynamicMessage::new(game.plans.kinds["like"].message.clone()),
        maker: 1,
        order,
    };
    let key = parse("12/~612f62").unwrap();
    assert_eq!(spell(&key), "12/~612f62");
    assert_eq!((parse("x"), parse("~6"), parse("~zz")), (None, None, None));
    let (new, old) = (row(9), row(3));
    game.shelf.restore("like", key.clone(), new);
    game.shelf.restore("like", parse("2/1").unwrap(), old);
    assert!(game.shelf.take_changed().is_empty());
    assert_eq!(game.shelf.get("like", &key).unwrap().order, 9);
}

#[test]
fn a_reply_works_out_its_values() {
    let mut game = Game::new(
        r#"
[calls.monitoring.get_cluster_members.reply]
members = { each = "players", reverse = { caller = 1 }, show = { join = ["rank", { text = "/" }, "total", { text = ":" }, "item"] } }

[calls.account.get_name.reply]
name = { join = [
    { pick = "request.pid", among = { 1 = { text = "a" } }, other = { text = "b" } },
    { plus = ["request.pid", 4, { minus = [3, 1] }] },
    { times = [3, { over = [9, 2] }] },
    { least = [4, { most = [2, 3] }] },
    { if = { none = { of = "caller", above = 5 } }, then = { text = "c" } },
    { nth = "players", at = 1 },
    { time = "-1m" },
    { ask = "account.get_name", other = { text = "d" } },
    { sum = "players", of = "item", where = { item = { above = 2 } } },
    { first = ["", 0, 6] },
] }
"#,
    );
    let name = |game: &mut Game, pid| {
        let name = game.ask(1, "account.get_name", &[("pid", Value::U64(pid))]);
        name.unwrap().as_str().unwrap().to_string()
    };
    assert_eq!(name(&mut game, 1), "a7123c3940d36");
    assert_eq!(name(&mut game, 9), "b15123c3940d36");
    let hosts = |game: &mut Game, player| {
        let hosts = game.ask(player, "monitoring.get_cluster_members", &[]);
        let hosts = hosts.unwrap();
        let hosts = hosts.as_list().unwrap().iter().filter_map(Value::as_str);
        hosts.collect::<Vec<_>>().join(" ")
    };
    assert_eq!(hosts(&mut game, 1), "1/2:3 2/2:2");
    assert_eq!(hosts(&mut game, 5), "1/2:2 2/2:3");
}

#[test]
fn a_mistake_in_a_description_is_named() {
    let call = |body: &str| {
        read(&format!("[calls.account.get_name]\n{body}"))
            .err()
            .unwrap()
    };
    let cases = [
        ("reply = { nome = 1 }", "nome"),
        ("reply = { name = \"request.pod\" }", "pod"),
        ("reply = { name = \"nobody.x\" }", "nobody"),
        ("reply = { name = { view = \"x\" } }", "view"),
        (
            "reply = { name = { count = \"players\", were = 1 } }",
            "were",
        ),
        ("find = \"course\"", "course"),
        ("steps = [{ when = { caller = 1 } }]", "something to do"),
        ("refuse = \"whatever\"", "whatever"),
        ("to = \"account.fly\"", "fly"),
        ("cheese = 1", "cheese"),
    ];
    for (body, named) in cases {
        let error = call(body);
        assert!(error.contains(named), "{body}: {error}");
    }
}
