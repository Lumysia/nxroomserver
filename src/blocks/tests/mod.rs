use std::cell::Cell;

use prost_reflect::{DescriptorPool, DynamicMessage, MethodDescriptor, Value};
use tonic::Code;

use super::words::Scope;
use super::{Asked, Described, Look, Names, Store, calls, fields};
use crate::npln::services::ugcstore;

const CLUB: &str = include_str!("../testdata/club.toml");
const PARK: &str = include_str!("../testdata/park.toml");
const TENANT: &str = "tenants/t-made";

struct Player {
    id: &'static str,
    ids: Cell<u32>,
}

fn player(id: &'static str) -> Player {
    Player {
        id,
        ids: Cell::new(0),
    }
}

impl Names for Player {
    fn tenant(&self) -> String {
        TENANT.into()
    }

    fn user(&self) -> Option<String> {
        (!self.id.is_empty()).then(|| self.id.to_string())
    }

    fn user_name(&self, id: &str) -> String {
        format!("{TENANT}/users/{id}")
    }

    fn resolve(&self, name: &str) -> String {
        name.replace("tenants/current", TENANT)
            .replace("users/current", &format!("users/{}", self.id))
    }

    fn fresh_id(&self) -> String {
        self.ids.set(self.ids.get() + 1);
        format!("{}{}", self.id, self.ids.get())
    }
}

fn pool() -> DescriptorPool {
    let folder = concat!(env!("CARGO_MANIFEST_DIR"), "/src/blocks/testdata");
    let npln = concat!(env!("CARGO_MANIFEST_DIR"), "/npln-proto");
    let files = protox::compile(["club.proto", "park.proto"], [folder, npln]).unwrap();
    DescriptorPool::from_file_descriptor_set(files).unwrap()
}

struct Game {
    title: Described,
    store: Store,
    documents: ugcstore::Store,
}

fn described(text: &str) -> Result<Described, String> {
    Ok(Described::read(text, &pool())?.remove(0))
}

fn request(method: &MethodDescriptor, text: &str) -> DynamicMessage {
    let mut message = DynamicMessage::new(method.input());
    fields::assign(&Scope::default(), &mut message, &text.parse().unwrap()).unwrap();
    message
}

fn game() -> Game {
    game_of(CLUB)
}

fn game_of(text: &str) -> Game {
    Game {
        title: described(text).unwrap(),
        store: Store::default(),
        documents: Default::default(),
    }
}

impl Game {
    fn ask(
        &mut self,
        who: &Player,
        method: &str,
        request: &str,
    ) -> Result<DynamicMessage, tonic::Status> {
        let (method, _) = self
            .title
            .method("made.club.v1.ClubService", method)
            .unwrap();
        let message = self::request(&method, request);
        self.send(who, &method, &message)
    }

    fn send(
        &mut self,
        who: &Player,
        method: &MethodDescriptor,
        request: &DynamicMessage,
    ) -> Result<DynamicMessage, tonic::Status> {
        let service = method.parent_service();
        let found = self.title.method(service.full_name(), method.name());
        let asked = Asked {
            title: &self.title,
            who,
            method,
            call: found.unwrap().1,
            request,
        };
        calls::run(&asked, &mut self.store, &mut self.documents)
    }

    fn look(
        &mut self,
        who: &Player,
        method: &str,
        name: &str,
        seen: Option<&str>,
    ) -> Result<Look, tonic::Status> {
        let (method, call) = self
            .title
            .method("made.club.v1.ClubService", method)
            .unwrap();
        let mut message = DynamicMessage::new(method.input());
        message.set_field_by_name("name", Value::String(name.into()));
        let asked = Asked {
            title: &self.title,
            who,
            method: &method,
            call,
            request: &message,
        };
        calls::look(&asked, &mut self.store, &mut self.documents, seen)
    }

    fn open(&mut self, who: &Player) -> (String, String) {
        let opened = self
            .ask(who, "OpenClub", "club = { motto = \"hi\" }")
            .unwrap();
        (
            fields::text(&opened, "club.name"),
            fields::text(&opened, "member.name"),
        )
    }
}

fn text(message: &DynamicMessage, path: &str) -> String {
    fields::text(message, path)
}

fn number(message: &DynamicMessage, path: &str) -> i32 {
    match fields::get(message, path) {
        Some(Value::I32(n) | Value::EnumNumber(n)) => n,
        other => panic!("{path} is {other:?}"),
    }
}

fn flag(message: &DynamicMessage, path: &str) -> bool {
    fields::get(message, path) == Some(Value::Bool(true))
}

mod parks;
mod rules;

fn named(name: &str) -> String {
    format!("name = \"{name}\"")
}

#[test]
fn the_bundled_descriptions_fit_their_services() {
    assert_eq!(crate::npln::described::bundled().len(), 3);
}

#[test]
fn a_description_that_does_not_fit_is_refused_with_the_place() {
    let refused = |text: String| described(&text).err().unwrap();
    assert_eq!(
        refused(CLUB.replace("GetClub = { do = \"get\", record = \"club\" }\n", "")),
        "calls.ClubService.GetClub: not described"
    );
    assert_eq!(
        refused(CLUB.replace(
            "field = \"code\", digits = 4",
            "field = \"nope\", digits = 4"
        )),
        "records.club: field: no field nope"
    );
    assert_eq!(
        refused(CLUB.replace(
            "defaults = { state = \"IDLE\" }",
            "defaults = { state = \"SLEEPY\" }"
        )),
        "records.member: value: state cannot be \"SLEEPY\""
    );
    assert_eq!(
        refused(CLUB.replace("deck = \"request.deck.value\"", "deck = \"request.pack\"")),
        "calls.ClubService.Ready: set: no field pack"
    );
    assert_eq!(
        refused(CLUB.replace(
            "reply = { clubs = \"records\", next_page_token = \"next\" }",
            "name = \"name\""
        )),
        "calls.ClubService.ListClubs: request field: no field name"
    );
    assert!(refused(CLUB.replace("do = \"get\"", "do = \"guess\"")).contains("unknown variant"));
    assert!(refused(CLUB.replace("strict = true", "stirct = true")).contains("unknown field"));
}

#[test]
fn records_are_made_read_changed_and_removed_by_name() {
    let mut game = game();
    let ann = player("ann");
    let made = game
        .ask(
            &ann,
            "CreateClub",
            "club_id = \"owls\"\nclub = { motto = \"hoot\", seats = 4 }",
        )
        .unwrap();
    assert_eq!(text(&made, "name"), "tenants/t-made/clubs/owls");
    assert_eq!(text(&made, "code").len(), 4);
    assert!(made.has_field_by_name("create_time"));
    assert_eq!(
        fields::get(&made, "create_time"),
        fields::get(&made, "update_time")
    );
    let read = game
        .ask(&ann, "GetClub", &named("tenants/current/clubs/owls"))
        .unwrap();
    assert_eq!(read, made);
    let elsewhere = game
        .ask(
            &ann,
            "CreateClub",
            "parent = \"tenants/current/users/current\"",
        )
        .unwrap();
    assert_eq!(
        text(&elsewhere, "name"),
        "tenants/t-made/users/ann/clubs/ann1"
    );

    let whole = "club = { name = \"tenants/t-made/clubs/owls\", motto = \"whoo\", seats = 9, code = \"0\" }";
    let (method, _) = game
        .title
        .method("made.club.v1.ClubService", "UpdateClub")
        .unwrap();
    let mut request = request(&method, whole);
    let paths = Value::List(vec![
        Value::String("motto".into()),
        Value::String("seats".into()),
    ]);
    let mask = request.get_field_by_name_mut("update_mask").unwrap();
    mask.as_message_mut()
        .unwrap()
        .set_field_by_name("paths", paths);
    let changed = game.send(&ann, &method, &request).unwrap();
    assert_eq!(
        (text(&changed, "motto").as_str(), number(&changed, "seats")),
        ("whoo", 4)
    );
    assert_eq!(text(&changed, "code"), text(&made, "code"));

    let whole = "club = { name = \"tenants/t-made/clubs/owls\", seats = 9, code = \"0\" }";
    let replaced = game.ask(&ann, "UpdateClub", whole).unwrap();
    assert_eq!(
        (
            text(&replaced, "motto").as_str(),
            number(&replaced, "seats")
        ),
        ("", 9)
    );
    assert_eq!(text(&replaced, "code"), text(&made, "code"));
    assert_eq!(
        fields::get(&replaced, "create_time"),
        fields::get(&made, "create_time")
    );
    let nowhere = game.ask(
        &ann,
        "UpdateClub",
        "club = { name = \"tenants/t-made/clubs/none\" }",
    );
    assert_eq!(nowhere.unwrap_err().code(), Code::NotFound);

    game.ask(&ann, "DeleteClub", &named("tenants/t-made/clubs/owls"))
        .unwrap();
    let gone = game.ask(&ann, "GetClub", &named("tenants/t-made/clubs/owls"));
    assert_eq!(gone.unwrap_err().code(), Code::NotFound);
    let again = game.ask(&ann, "DeleteClub", &named("tenants/t-made/clubs/owls"));
    assert_eq!(again.unwrap_err().code(), Code::NotFound);
}

#[test]
fn a_group_opens_with_its_first_member_and_counts_who_joins() {
    let mut game = game();
    let (ann, bob) = (player("ann"), player("bob"));
    let opened = game
        .ask(&ann, "OpenClub", "club = { motto = \"hi\" }")
        .unwrap();
    let club = text(&opened, "club.name");
    assert_eq!(text(&opened, "member.name"), format!("{club}/members/ann"));
    assert_eq!(text(&opened, "club.founder"), format!("{club}/members/ann"));
    assert_eq!(number(&opened, "club.members"), 1);
    assert_eq!(number(&opened, "member.state"), 1);
    assert!(flag(&opened, "club.open"));

    game.ask(&bob, "JoinClub", &format!("parent = \"{club}\""))
        .unwrap();
    game.ask(&bob, "JoinClub", &format!("parent = \"{club}\""))
        .unwrap();
    assert_eq!(
        number(
            &game.ask(&bob, "GetClub", &named(&club)).unwrap(),
            "members"
        ),
        2
    );
    let stranger = game.ask(&bob, "JoinClub", "parent = \"tenants/t-made/clubs/none\"");
    assert_eq!(stranger.unwrap_err().code(), Code::NotFound);
    let unsigned = game.ask(&player(""), "JoinClub", &format!("parent = \"{club}\""));
    assert_eq!(unsigned.unwrap_err().code(), Code::Unauthenticated);

    let open = game.ask(&ann, "DeleteClub", &named(&club));
    assert_eq!(open.unwrap_err().code(), Code::FailedPrecondition);
    let closed = game.ask(&ann, "CloseClub", &named(&club)).unwrap();
    assert!(!flag(&closed, "open") && closed.has_field_by_name("close_time"));
    let member = format!("{club}/members/bob");
    assert!(flag(
        &game.ask(&bob, "Rest", &named(&member)).unwrap(),
        "closed"
    ));
    game.ask(&ann, "DeleteClub", &named(&club)).unwrap();
    assert_eq!(
        game.ask(&bob, "Rest", &named(&member)).unwrap_err().code(),
        Code::NotFound
    );
}

#[test]
fn a_list_filters_pages_and_keeps_standing_records() {
    let mut game = game();
    let ann = player("ann");
    for id in ["a", "b", "c"] {
        game.ask(
            &ann,
            "CreateClub",
            &format!("club_id = \"{id}\"\nclub = {{ level = \"CASUAL\" }}"),
        )
        .unwrap();
    }
    let mut list = |levels: &[i32], more: &str| {
        let (method, _) = game
            .title
            .method("made.club.v1.ClubService", "ListClubs")
            .unwrap();
        let mut request = request(&method, more);
        let levels = levels.iter().map(|l| Value::EnumNumber(*l)).collect();
        request.set_field_by_name("levels", Value::List(levels));
        game.send(&ann, &method, &request).unwrap()
    };
    let count = |reply: &DynamicMessage| {
        fields::get(reply, "clubs")
            .unwrap()
            .as_list()
            .unwrap()
            .len()
    };
    assert_eq!(count(&list(&[], "")), 3);
    let first = list(&[1], "page_size = 2");
    assert_eq!(
        (count(&first), text(&first, "next_page_token").as_str()),
        (2, "2")
    );
    let rest = list(&[1], "page_size = 2\npage_token = \"2\"");
    assert_eq!(
        (count(&rest), text(&rest, "next_page_token").as_str()),
        (1, "")
    );

    let league = list(&[2], "");
    assert_eq!(count(&league), 1);
    let standing = fields::get(&league, "clubs").unwrap().as_list().unwrap()[0]
        .as_message()
        .unwrap()
        .clone();
    assert_eq!(
        (
            text(&standing, "motto").as_str(),
            number(&standing, "seats")
        ),
        ("the league", 100)
    );
    assert_eq!(text(&standing, "code"), "");
    assert_eq!(list(&[2], ""), league);
    assert_eq!(count(&list(&[], "")), 4);
}

#[test]
fn a_code_finds_its_record() {
    let mut game = game();
    let (ann, bob) = (player("ann"), player("bob"));
    let (club, _) = game.open(&ann);
    let code = text(&game.ask(&ann, "GetClub", &named(&club)).unwrap(), "code");
    let found = game
        .ask(
            &bob,
            "FindClub",
            &named(&format!("tenants/current/codes/{code}")),
        )
        .unwrap();
    assert_eq!(text(&found, "club"), club);
    assert_eq!(text(&found, "name"), format!("tenants/t-made/codes/{code}"));
    let wrong = game.ask(&bob, "FindClub", &named("tenants/current/codes/x"));
    assert_eq!(wrong.unwrap_err().code(), Code::NotFound);
    let none = game.ask(&bob, "FindClub", &named(""));
    assert_eq!(none.unwrap_err().code(), Code::NotFound);
}

#[test]
fn many_records_are_made_in_one_call() {
    let mut game = game();
    let ann = player("ann");
    let (club, _) = game.open(&ann);
    let (method, _) = game
        .title
        .method("made.club.v1.ClubService", "BatchJoinClub")
        .unwrap();
    let mut request = DynamicMessage::new(method.input());
    request.set_field_by_name("parent", Value::String(club.clone()));
    let item = DynamicMessage::new(
        method
            .input()
            .get_field_by_name("requests")
            .unwrap()
            .kind()
            .as_message()
            .unwrap()
            .clone(),
    );
    request.set_field_by_name("requests", Value::List(vec![Value::Message(item)]));
    let reply = game.send(&ann, &method, &request).unwrap();
    let members = fields::get(&reply, "members").unwrap();
    assert_eq!(members.as_list().unwrap().len(), 1);
    assert_eq!(
        text(members.as_list().unwrap()[0].as_message().unwrap(), "name"),
        format!("{club}/members/ann")
    );
}
