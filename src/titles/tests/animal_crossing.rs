use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use rmpv::Value;
use tokio::sync::mpsc::UnboundedReceiver;

use crate::blocks::http::Services;
use crate::kept::{Keeper, Record};
use crate::npln::token::Signer;
use crate::npln::unix;
use crate::plain::Request;
use std::time::SystemTime;

const HOST: &str = "api.hac.lp1.acbaa.srv.nintendo.net";
const MIME: &str = "application/x-msgpack";
const ANNA: u64 = 0x4e58_0000_0000_0001;

const USER: u64 = 6836860191668022451;
const LAND: u64 = 8113358053261706479;
const GAME_TOKEN_BUFFER: usize = 0x80;

struct Room {
    services: Services,
    signer: Signer,
    keeper: Keeper,
}

impl Room {
    fn new() -> Self {
        Self {
            services: Services::bundled(),
            signer: Signer::new(),
            keeper: Keeper::default(),
        }
    }

    fn ask(&self, bearer: &str, method: &str, path: &str, body: Value) -> (u16, Value) {
        let reply = self.services.for_host(HOST).unwrap().answer(
            &self.signer,
            &self.keeper,
            &Request {
                host: HOST.into(),
                method: method.into(),
                path: path.into(),
                headers: vec![("authorization".into(), format!("Bearer {bearer}"))],
                content_type: MIME.into(),
                body: packed(&body),
            },
        );
        assert_eq!(reply.mime(), MIME);
        (
            reply.code,
            rmpv::decode::read_value(&mut reply.body.as_slice()).unwrap(),
        )
    }

    fn takes(&self, record: &Record) -> bool {
        let service = self.services.for_record(&record.key).unwrap();
        service.take(&self.keeper, record)
    }

    fn settle_in(&self, bearer: &str, island: &str) -> (Value, Value) {
        let land = map([
            ("name", island.into()),
            ("display_id", 7.into()),
            ("in_app_id", 1234.into()),
            ("region", 1.into()),
            ("hemisphere", 0.into()),
        ]);
        let (code, land) = self.ask(bearer, "POST", "/api/v1/lands", land);
        assert_eq!(code, 200);
        let islander = map([
            ("name", "Anna".into()),
            ("birth_month", 4.into()),
            ("birth_date", 2.into()),
        ]);
        let (code, user) = self.ask(bearer, "POST", "/api/v1/users", islander);
        assert_eq!(code, 200);
        (land, user)
    }
}

fn map<const N: usize>(fields: [(&str, Value); N]) -> Value {
    Value::Map(fields.map(|(name, value)| (name.into(), value)).into())
}

fn packed(value: &Value) -> Vec<u8> {
    let mut body = Vec::new();
    rmpv::encode::write_value(&mut body, value).unwrap();
    body
}

fn last(kept: &mut UnboundedReceiver<Record>) -> Record {
    std::iter::from_fn(|| kept.try_recv().ok()).last().unwrap()
}

fn id_token(account: u64, device: u64) -> String {
    let claims = format!(r#"{{"sub":"{account:016x}","di":"{device:016x}"}}"#);
    format!("h.{}.s", URL_SAFE_NO_PAD.encode(claims))
}

fn whose(users: &[&Value], since: i64) -> Value {
    map([
        (
            "user_ids",
            Value::Array(users.iter().map(|u| u["id"].clone()).collect()),
        ),
        ("since", since.into()),
    ])
}

#[test]
fn an_island_gets_an_id_and_a_password_that_are_the_same_in_every_room() {
    let bearer = id_token(ANNA, 0xaa);
    let (land, user) = Room::new().settle_in(&bearer, "Reef");
    assert!(land["id"].as_u64().is_some() && user["id"].as_u64().is_some());
    assert_eq!(land["password"].as_str().unwrap().len(), 40);
    assert_ne!(land["id"], user["id"]);
    assert_eq!(Room::new().settle_in(&bearer, "Reef"), (land, user.clone()));
    let (_, other) = Room::new().settle_in(&id_token(ANNA, 0xbb), "Reef");
    assert_ne!(other["id"], user["id"]);
}

#[test]
fn a_registered_player_signs_in_and_finds_a_friends_island() {
    let room = Room::new();
    let bearer = id_token(ANNA, 0xaa);
    let (_, anna) = room.settle_in(&bearer, "Reef");
    let (land, ben) = room.settle_in(&id_token(ANNA + 1, 0xbb), "Dune");
    let (code, pass) = room.ask(&bearer, "POST", "/api/v1/auth_token", anna.clone());
    assert_eq!(code, 200);
    assert!(pass["expire_at"].as_i64().unwrap() > unix(SystemTime::now()));
    let token = pass["token"].as_str().unwrap();
    assert!(token.len() < GAME_TOKEN_BUFFER, "{} bytes", token.len());
    let path = "/api/v1/lands/updated_addresses";
    let (_, found) = room.ask(token, "POST", path, whose(&[&ben], 0));
    assert_eq!(found["addresses"][0]["name"].as_str(), Some("Dune"));
    assert_eq!(found["addresses"][0]["id"], land["id"]);
    assert_eq!(found["addresses"][0]["user_id"], ben["id"]);
    let later = found["accessed_at"].as_i64().unwrap() + 60;
    let (_, none) = room.ask(token, "POST", path, whose(&[&ben], later));
    assert!(none["addresses"].as_array().unwrap().is_empty());
    let (_, registered) = room.ask(token, "POST", "/api/v1/users", anna_again());
    assert_eq!(registered["id"], anna["id"]);
}

#[test]
fn a_changed_user_or_island_is_answered_with_every_field_the_game_requires() {
    let room = Room::new();
    let bearer = id_token(ANNA, 0xaa);
    let (land, user) = room.settle_in(&bearer, "Reef");
    let put = |kind: &str, owner: &Value, what: &str| {
        let id = owner["id"].as_u64().unwrap();
        let path = format!("/api/v1/{kind}/{id}/{what}");
        let (code, reply) = room.ask(&bearer, "PUT", &path, map([]));
        assert_eq!(code, 200, "{path}");
        assert_eq!(reply["id"].as_u64(), Some(id), "{path}");
        reply
    };
    put("users", &user, "land");
    put("users", &user, "web_service_status");
    for reply in [
        put("users", &user, "profile"),
        put("lands", &land, "profile"),
    ] {
        let digest = reply["digest"].as_str().unwrap();
        assert_eq!(digest.len(), 40);
        assert!(digest.bytes().all(|b| b.is_ascii_hexdigit()));
        assert!(reply["created_at"].as_i64().unwrap() > 0);
    }
}

#[test]
fn a_profiles_standing_is_told_in_a_word_the_game_knows() {
    let room = Room::new();
    let bearer = id_token(ANNA, 0xaa);
    let (_, user) = room.settle_in(&bearer, "Reef");
    let path = format!("/api/v1/users/{}/profile_status", user["id"]);
    let (code, standing) = room.ask(&bearer, "GET", &path, map([]));
    assert_eq!(code, 200);
    assert_eq!(standing["user_profile"].as_str(), Some("ok"));
    assert_eq!(standing["land_profile"].as_str(), Some("ok"));
}

fn anna_again() -> Value {
    map([("name", "Anna".into())])
}

#[test]
fn an_island_is_known_in_a_later_room_that_was_given_its_record() {
    let first = Room::new();
    let mut kept = first.keeper.changes().unwrap();
    let bearer = id_token(ANNA, 0xaa);
    let (_, anna) = first.settle_in(&bearer, "Reef");
    let record = last(&mut kept);
    assert_eq!(record.account, ANNA);
    let second = Room::new();
    assert!(second.takes(&record));
    let path = "/api/v1/lands/updated_addresses";
    let (_, found) = second.ask(&bearer, "POST", path, whose(&[&anna], 0));
    assert_eq!(found["addresses"][0]["name"].as_str(), Some("Reef"));
}

#[test]
fn ids_passwords_and_records_are_those_of_earlier_versions() {
    let room = Room::new();
    let mut kept = room.keeper.changes().unwrap();
    let (land, user) = room.settle_in(&id_token(ANNA, 0xaa), "Reef");
    let known = |id: u64, password: &str| map([("id", id.into()), ("password", password.into())]);
    assert_eq!(
        land,
        known(LAND, "d76f6667d09c4b0d7d25ed2053a2ab82207b453f")
    );
    assert_eq!(
        user,
        known(USER, "9793e664dc824ec754d675db6d774091ccf69633")
    );
    let written = last(&mut kept);
    assert_eq!(written.key, format!("acnh/players/{USER:016x}"));
    let earlier = format!(
        r#"{{"account":{ANNA},"name":"Anna","land":{{"id":{LAND},"name":"Reef","display_id":7,"in_app_id":1234,"region":1,"hemisphere":0}},"changed":1766590000}}"#
    );
    let fields = |json: &[u8]| {
        let mut fields: serde_json::Value = serde_json::from_slice(json).unwrap();
        fields["changed"] = 0.into();
        fields
    };
    assert_eq!(fields(&written.value.unwrap()), fields(earlier.as_bytes()));
    let later = Room::new();
    assert!(later.takes(&Record {
        account: ANNA,
        key: written.key,
        value: Some(earlier.into_bytes()),
    }));
    let path = "/api/v1/lands/updated_addresses";
    let (_, found) = later.ask(&id_token(ANNA, 0xaa), "POST", path, whose(&[&user], 0));
    assert_eq!(found["addresses"][0]["id"].as_u64(), Some(LAND));
}

#[test]
fn what_the_service_lacks_and_what_is_malformed_is_refused_in_its_own_words() {
    let room = Room::new();
    let bearer = id_token(ANNA, 0xaa);
    let refused = |bearer: &str, path: &str, body| {
        let (code, reply) = room.ask(bearer, "POST", path, body);
        (code, reply["code"].as_str().unwrap().to_string())
    };
    assert_eq!(
        refused("nothing", "/api/v1/lands", map([])),
        (401, "4001".into())
    );
    assert_eq!(
        refused(&bearer, "/api/v1/lands", map([])),
        (400, "3000".into())
    );
    assert_eq!(
        refused(&bearer, "/api/v1/dreams", map([])),
        (404, "3004".into())
    );
}
