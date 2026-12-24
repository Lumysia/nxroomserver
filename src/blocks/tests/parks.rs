use prost_reflect::{DynamicMessage, ReflectMessage, Value};
use tonic::Code;

use super::super::{Asked, Look, calls, fields};
use super::{Game, PARK, Player, described, game_of, named, player, request, text};

const SERVICE: &str = "made.park.v1.ParkService";

fn park() -> Game {
    game_of(PARK)
}

impl Game {
    fn visit(
        &mut self,
        who: &Player,
        method: &str,
        text: &str,
    ) -> Result<DynamicMessage, tonic::Status> {
        let (method, _) = self.title.method(SERVICE, method).unwrap();
        self.send(who, &method, &request(&method, text))
    }

    fn listen(&mut self, who: &Player, asked: &str, seen: Option<&str>) -> Look {
        let (method, call) = self.title.method(SERVICE, "Listen").unwrap();
        let request = request(&method, asked);
        let asked = Asked {
            title: &self.title,
            who,
            method: &method,
            call,
            request: &request,
        };
        calls::look(&asked, &mut self.store, &mut self.documents, seen).unwrap()
    }

    fn draw(&mut self, folder: &str, id: &str) -> String {
        let name = format!("tenants/t-made/documents/{folder}/{id}");
        super::super::Documents::write(&mut self.documents, &name, Default::default());
        name
    }
}

fn list(message: &DynamicMessage, path: &str) -> Vec<Value> {
    let value = fields::get(message, path).expect("a list");
    value.as_list().expect("a list").to_vec()
}

fn entry(message: &DynamicMessage, path: &str, name: &str) -> Value {
    let map = fields::get(message, path).expect("a map");
    let map = map.as_message().unwrap().clone();
    let fields = map.get_field_by_name("fields").unwrap().into_owned();
    let found = fields.as_map().unwrap()[&prost_reflect::MapKey::String(name.into())].clone();
    let value = found.as_message().unwrap().clone();
    let kind = value.descriptor().oneofs().next().unwrap();
    let set = kind.fields().find(|f| value.has_field(f)).expect("a value");
    value.get_field(&set).into_owned()
}

#[test]
fn a_clock_deals_the_same_shows_to_everyone() {
    let ask = "at = { seconds = 1767245400 }";
    let mut game = park();
    let first = game.visit(&player("ann"), "Program", ask).unwrap();
    let again = game.visit(&player("bob"), "Program", ask).unwrap();
    assert_eq!(first, again);
    let shows = list(&first, "shows");
    assert_eq!(shows.len(), 4);
    let mut end = None;
    for show in &shows {
        let show = show.as_message().unwrap();
        assert!(text(show, "name").starts_with("tenants/t-made/gates/main/shows/"));
        let stages = list(show, "stages");
        assert_eq!(stages.len(), 2);
        assert_ne!(stages[0], stages[1]);
        assert!(end.is_none() || end == fields::get(show, "start"));
        end = fields::get(show, "end");
    }
    let later = game.visit(
        &player("ann"),
        "Program",
        "at = { seconds = 1767252600 }\ngate = \"tenants/current/gates/west\"",
    );
    assert_ne!(text(&later.unwrap(), "etag"), text(&first, "etag"));
}

#[test]
fn a_refusal_has_its_own_code() {
    let refused = park().visit(&player("ann"), "Tickets", "");
    assert_eq!(refused.unwrap_err().code(), Code::FailedPrecondition);
}

#[test]
fn a_strict_record_is_made_once_and_starts_no_lower_than_its_floor() {
    let mut game = park();
    let ann = player("ann");
    let trip = game.visit(&ann, "StartTrip", "").unwrap();
    assert_eq!(text(&trip, "name"), "tenants/t-made/trips/ann");
    assert_eq!(entry(&trip, "bag", "apples"), Value::I64(3));
    let again = game.visit(&ann, "StartTrip", "");
    assert_eq!(again.unwrap_err().code(), Code::AlreadyExists);
}

#[test]
fn a_keyed_record_is_one_for_the_same_people_in_any_order() {
    let mut game = park();
    let ann = player("ann");
    let friends = |a: &str, b: &str| format!("friends = [\"users/{a}\", \"users/{b}\"]");
    let one = game.visit(&ann, "Team", &friends("ann", "bob")).unwrap();
    let two = game.visit(&ann, "Team", &friends("bob", "ann")).unwrap();
    let other = game.visit(&ann, "Team", &friends("bob", "cat")).unwrap();
    assert_eq!(text(&one, "name"), text(&two, "name"));
    assert_ne!(text(&one, "name"), text(&other, "name"));
    let alone = game.visit(&ann, "Team", "").unwrap();
    assert_eq!(
        list(&alone, "friends"),
        [Value::String("tenants/t-made/users/ann".into())]
    );
}

#[test]
fn a_document_is_opened_with_defaults_and_filled_by_what_is_given() {
    let mut game = park();
    let ann = player("ann");
    let first = game.visit(&ann, "OpenPass", "").unwrap();
    assert_eq!(
        text(&first, "name"),
        "tenants/t-made/documents/passes/ann/Data"
    );
    assert_eq!(entry(&first, "fields", "stamps"), Value::I64(0));
    assert_eq!(entry(&first, "fields", "level"), Value::I64(1));
    let ride = game.visit(&ann, "OpenPass", "ride = { height = 140 }");
    let ride = ride.unwrap();
    assert_eq!(entry(&ride, "fields", "height_fast"), Value::I64(140));
    assert_eq!(entry(&ride, "fields", "rides_fast"), Value::I64(0));
    assert_eq!(entry(&ride, "fields", "level"), Value::I64(0));
}

#[test]
fn documents_are_shown_voted_for_and_shared_by_code() {
    let mut game = park();
    let (ann, bob) = (player("ann"), player("bob"));
    let names: Vec<_> = (0..5)
        .map(|n| game.draw("drawings", &format!("d{n}")))
        .collect();
    game.draw("photos", "p0");
    let shown = |game: &mut Game, ask: &str| {
        list(&game.visit(&ann, "ShowDrawings", ask).unwrap(), "documents").len()
    };
    assert_eq!(shown(&mut game, ""), 3);
    assert_eq!(shown(&mut game, "params = { limit = 2 }"), 2);
    assert_eq!(shown(&mut game, "kind = \"MyPhotos\""), 1);

    for who in [&ann, &ann, &bob] {
        game.visit(who, "LikeDrawing", &named(&names[1])).unwrap();
    }
    let code = game.visit(&ann, "ShareDrawing", &named(&names[1])).unwrap();
    let same = game.visit(&bob, "ShareDrawing", &named(&names[1])).unwrap();
    assert_eq!(code, same);
    let short = text(&code, "name").rsplit('/').next().unwrap().to_string();
    assert!(short.len() == 12 && short.starts_with('D'));
    let found = game
        .visit(&bob, "OpenShared", &named(&format!("codes/{short}")))
        .unwrap();
    assert_eq!(text(&found, "document.name"), names[1]);
    assert_eq!(entry(&found, "document.fields", "likes"), Value::I64(2));

    game.visit(&ann, "FindDrawing", &named(&names[0])).unwrap();
    for (method, name) in [
        ("FindDrawing", "tenants/t-made/documents/drawings/none"),
        ("LikeDrawing", "tenants/t-made/documents/drawings/none"),
        ("ShareDrawing", "tenants/t-made/documents/drawings/none"),
        ("OpenShared", "tenants/t-made/codes/D0"),
    ] {
        let none = game.visit(&ann, method, &named(name));
        assert_eq!(none.unwrap_err().code(), Code::NotFound, "{method}");
    }
}

#[test]
fn a_feed_is_heard_in_order_and_from_where_it_stopped() {
    let mut game = park();
    let (ann, bob) = (player("ann"), player("bob"));
    let Look::Changed(seen, open) = game.listen(&bob, "", None) else {
        panic!("a listener is told at once");
    };
    assert!(open.has_field_by_name("quiet"));
    assert!(matches!(game.listen(&bob, "", Some(&seen)), Look::Same(_)));
    for word in ["one", "two"] {
        let wave = format!("friends = [\"tenants/t-made/users/bob\"]\ntext = \"{word}\"");
        game.visit(&ann, "Wave", &wave).unwrap();
    }
    let Look::Changed(seen, first) = game.listen(&bob, "", Some(&seen)) else {
        panic!("a post is heard");
    };
    assert_eq!(text(&first, "post.text"), "one");
    assert_eq!(text(&first, "post.from"), "tenants/t-made/users/ann");
    let Look::Changed(_, second) = game.listen(&bob, "", Some(&seen)) else {
        panic!("the next post is heard");
    };
    assert_eq!(text(&second, "post.text"), "two");
    let resume = format!("token = \"{}\"", text(&first, "post.token"));
    let Look::Changed(seen, start) = game.listen(&bob, &resume, None) else {
        panic!("a listener is told at once");
    };
    assert!(start.has_field_by_name("quiet"));
    let Look::Changed(_, missed) = game.listen(&bob, &resume, Some(&seen)) else {
        panic!("what was missed is heard");
    };
    assert_eq!(text(&missed, "post.text"), "two");
}

#[test]
fn a_park_that_does_not_fit_is_refused_with_the_place() {
    for (from, to, place) in [
        (
            "clock = \"show\"",
            "clock = \"shoe\"",
            "calls.ParkService.Program",
        ),
        (
            "deal.stage\", \"deal.stage",
            "deal.stage\", \"deal.rule",
            "calls.ParkService.Program",
        ),
        ("every = \"2h\"", "every = \"soon\"", "clocks.show"),
        (
            "document = \"pass\"",
            "document = \"path\"",
            "calls.ParkService.OpenPass",
        ),
        (
            "table = \"ride\"",
            "table = \"slide\"",
            "calls.ParkService.OpenPass",
        ),
        (
            "code = \"drawing\"",
            "code = \"doodle\"",
            "calls.ParkService",
        ),
        ("feed = \"waves\"", "feed = \"waifs\"", "calls.ParkService"),
        (
            "hear = [\"place\"]",
            "hear = [\"plaice\"]",
            "calls.ParkService.Listen",
        ),
        (
            "key = [\"friends\"]",
            "key = [\"fiends\"]",
            "calls.ParkService.Team",
        ),
    ] {
        let refused = described(&PARK.replace(from, to)).err();
        let refused = refused.unwrap_or_else(|| panic!("{to} is taken"));
        assert!(refused.starts_with(place), "{refused}");
    }
}
