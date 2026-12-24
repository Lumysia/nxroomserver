use std::collections::BTreeMap;
use std::sync::Mutex;
use std::time::{Duration, SystemTime};

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use log::info;
use rmpv::Value;
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::kept::{Entries, Entry, Keeper, Record};
use crate::npln::token;
use crate::npln::unix;
use crate::plain::{Reply, Request};

pub const HOST: &str = ".acbaa.srv.nintendo.net";
pub const PART: &str = "acnh/";
const PLAYERS: &str = "acnh/players/";
const API: &str = "/api/v1/";
const MIME: &str = "application/x-msgpack";
const TOKEN_LIFE: Duration = Duration::from_secs(8 * 60 * 60);
const ASKED_AT_ONCE: usize = 1000;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Land {
    id: u64,
    name: String,
    display_id: u64,
    in_app_id: i64,
    region: u64,
    hemisphere: u64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Player {
    account: u64,
    name: String,
    land: Option<Land>,
    changed: i64,
}

#[derive(Default)]
pub struct Islands {
    players: Mutex<BTreeMap<u64, Player>>,
}

enum Refusal {
    BadRequest,
    NotFound,
    Unauthorized,
}

impl Refusal {
    fn reply(&self) -> Reply {
        let (status, code) = match self {
            Self::BadRequest => (400, "3000"),
            Self::NotFound => (404, "3004"),
            Self::Unauthorized => (401, "4001"),
        };
        packed(
            status,
            map([("category", "lib".into()), ("code", code.into())]),
        )
    }
}

struct Caller {
    account: u64,
    device: String,
    player: u64,
}

impl Caller {
    fn of(request: &Request) -> Option<Self> {
        let bearer = request
            .headers
            .iter()
            .find(|(name, _)| name == "authorization")?
            .1
            .strip_prefix("Bearer ")?;
        let claims = token::claims(bearer)?;
        Some(Self {
            account: u64::from_str_radix(claims["sub"].as_str()?, 16).ok()?,
            device: claims["di"].as_str().unwrap_or_default().to_string(),
            player: crate::services::player_id("", Some(bearer))?,
        })
    }

    fn session_token(&self, expires: i64) -> String {
        let header = json!({"alg": "none"});
        let claims = json!({
            "sub": format!("{:016x}", self.account),
            "di": self.device,
            "exp": expires,
        });
        let [header, claims] =
            [header, claims].map(|part| URL_SAFE_NO_PAD.encode(part.to_string()));
        format!("{header}.{claims}.")
    }

    fn digest(&self, kind: &str) -> [u8; 32] {
        let seed = format!("acnh-{kind}:{:016x}", self.player);
        let digest = aws_lc_rs::digest::digest(&aws_lc_rs::digest::SHA256, seed.as_bytes());
        digest.as_ref().try_into().expect("SHA-256 is 32 bytes")
    }

    fn id(&self, kind: &str) -> u64 {
        let first = self.digest(kind)[..8].try_into().expect("8 of 32 bytes");
        u64::from_be_bytes(first) >> 1 | 1
    }

    fn registration(&self, kind: &str) -> Value {
        map([
            ("id", self.id(kind).into()),
            (
                "password",
                token::hex(&self.digest(&format!("{kind}-password"))[..20]).into(),
            ),
        ])
    }
}

fn map<const N: usize>(fields: [(&str, Value); N]) -> Value {
    Value::Map(fields.map(|(name, value)| (name.into(), value)).into())
}

fn packed(code: u16, value: Value) -> Reply {
    let mut body = Vec::new();
    rmpv::encode::write_value(&mut body, &value).expect("a Vec takes every write");
    Reply {
        code,
        mime: MIME.into(),
        body,
    }
}

fn read(body: &[u8]) -> Result<Value, Refusal> {
    let mut rest = body;
    let value = rmpv::decode::read_value(&mut rest).map_err(|_| Refusal::BadRequest)?;
    if rest.is_empty() && value.is_map() {
        Ok(value)
    } else {
        Err(Refusal::BadRequest)
    }
}

fn field<'a, T>(
    value: &'a Value,
    name: &str,
    kind: impl Fn(&'a Value) -> Option<T>,
) -> Result<T, Refusal> {
    kind(&value[name]).ok_or(Refusal::BadRequest)
}

fn numbered(part: &str) -> Result<u64, Refusal> {
    part.parse().map_err(|_| Refusal::NotFound)
}

fn upload_digest(body: &[u8]) -> String {
    let digest = aws_lc_rs::digest::digest(&aws_lc_rs::digest::SHA1_FOR_LEGACY_USE_ONLY, body);
    token::hex(digest.as_ref())
}

fn line(request: &Request, code: u16) -> String {
    let path = request.path.split('?').next().unwrap_or_default();
    let shape: Vec<&str> = path
        .strip_prefix(API)
        .unwrap_or(path)
        .split('/')
        .map(|part| {
            let is_word =
                !part.is_empty() && part.bytes().all(|b| b.is_ascii_lowercase() || b == b'_');
            if is_word { part } else { "*" }
        })
        .collect();
    let asked = read(&request.body).ok();
    let fields: Vec<&str> = asked
        .iter()
        .flat_map(|body| body.as_map())
        .flatten()
        .filter_map(|(name, _)| name.as_str())
        .collect();
    format!(
        "island service {} {} -> {code}, given [{}]",
        request.method,
        shape.join("/"),
        fields.join(", ")
    )
}

impl Islands {
    pub fn answer(&self, keeper: &Keeper, request: &Request) -> Reply {
        let reply = self
            .answered(keeper, request)
            .unwrap_or_else(|refusal| refusal.reply());
        info!("{}", line(request, reply.code));
        reply
    }

    fn answered(&self, keeper: &Keeper, request: &Request) -> Result<Reply, Refusal> {
        let caller = Caller::of(request).ok_or(Refusal::Unauthorized)?;
        let path = request.path.split('?').next().unwrap_or_default();
        let parts: Vec<&str> = path
            .strip_prefix(API)
            .ok_or(Refusal::NotFound)?
            .split('/')
            .collect();
        let now = unix(SystemTime::now());
        let value = match (request.method.as_str(), parts.as_slice()) {
            ("POST", ["lands"]) => {
                let asked = read(&request.body)?;
                let land = Land {
                    id: caller.id("land"),
                    name: field(&asked, "name", Value::as_str)?.to_string(),
                    display_id: field(&asked, "display_id", Value::as_u64)?,
                    in_app_id: field(&asked, "in_app_id", Value::as_i64)?,
                    region: field(&asked, "region", Value::as_u64)?,
                    hemisphere: field(&asked, "hemisphere", Value::as_u64)?,
                };
                self.change(keeper, &caller, now, |player| player.land = Some(land));
                caller.registration("land")
            }
            ("POST", ["users"]) => {
                let asked = read(&request.body)?;
                let name = field(&asked, "name", Value::as_str)?.to_string();
                self.change(keeper, &caller, now, |player| player.name = name);
                caller.registration("user")
            }
            ("POST", ["auth_token"]) => {
                read(&request.body)?;
                let expires = now + TOKEN_LIFE.as_secs() as i64;
                map([
                    ("token", caller.session_token(expires).into()),
                    ("expire_at", expires.into()),
                ])
            }
            ("POST", ["lands", "updated_addresses"]) => {
                self.addresses(&read(&request.body)?, now)?
            }
            ("GET", ["friends"]) => map([("count", 0.into()), ("friends", Value::Array(vec![]))]),
            ("GET", ["friend_requests"]) => map([
                ("count", 0.into()),
                ("friend_requests", Value::Array(vec![])),
            ]),
            ("GET", ["message_cards" | "legacy_designs"]) => map([
                ("total", 0.into()),
                ("count", 0.into()),
                ("headers", Value::Array(vec![])),
            ]),
            ("PUT", ["users", id, "land" | "web_service_status"]) => {
                map([("id", numbered(id)?.into())])
            }
            ("GET", ["users", _, "profile_status"]) => {
                map([("user_profile", "ok".into()), ("land_profile", "ok".into())])
            }
            ("PUT", ["users" | "lands", id, "profile"]) => map([
                ("id", numbered(id)?.into()),
                ("digest", upload_digest(&request.body).into()),
                ("created_at", now.into()),
            ]),
            ("PUT", ["users", _, "icon"]) | ("POST", ["notification_tokens"]) => map([]),
            _ => return Err(Refusal::NotFound),
        };
        Ok(packed(200, value))
    }

    fn change(&self, keeper: &Keeper, caller: &Caller, now: i64, edit: impl FnOnce(&mut Player)) {
        let mut players = crate::sync::lock(&self.players);
        let player = players.entry(caller.id("user")).or_insert(Player {
            account: caller.account,
            name: String::new(),
            land: None,
            changed: now,
        });
        edit(player);
        player.changed = now;
        let entries: Entries = players
            .iter()
            .map(|(id, player)| {
                let entry = Entry {
                    owner: Some(player.account),
                    value: serde_json::to_vec(player).expect("a player is plain data"),
                };
                (format!("{PLAYERS}{id:016x}"), entry)
            })
            .collect();
        keeper.settle(PART, entries, Some(caller.account));
    }

    fn addresses(&self, asked: &Value, now: i64) -> Result<Value, Refusal> {
        let ids = field(asked, "user_ids", Value::as_array)?;
        let since = field(asked, "since", Value::as_i64)?;
        if ids.len() > ASKED_AT_ONCE {
            return Err(Refusal::BadRequest);
        }
        let players = crate::sync::lock(&self.players);
        let addresses = ids
            .iter()
            .filter_map(|id| {
                let id = id.as_u64()?;
                let player = players.get(&id).filter(|p| p.changed >= since)?;
                let land = player.land.as_ref()?;
                Some(map([
                    ("user_id", id.into()),
                    ("id", land.id.into()),
                    ("name", land.name.as_str().into()),
                    ("display_id", land.display_id.into()),
                    ("in_app_id", land.in_app_id.into()),
                ]))
            })
            .collect();
        Ok(map([
            ("accessed_at", now.into()),
            ("addresses", Value::Array(addresses)),
        ]))
    }

    pub fn take(&self, keeper: &Keeper, record: &Record) -> bool {
        let Some(id) = record
            .key
            .strip_prefix(PLAYERS)
            .and_then(|id| u64::from_str_radix(id, 16).ok())
        else {
            return false;
        };
        let mut players = crate::sync::lock(&self.players);
        match &record.value {
            Some(value) => match serde_json::from_slice(value) {
                Ok(player) => players.insert(id, player),
                Err(_) => return false,
            },
            None => players.remove(&id),
        };
        keeper.remember(record);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ANNA: u64 = 0x4e58_0000_0000_0001;

    const GAME_TOKEN_BUFFER: usize = 0x80;

    struct Room {
        islands: Islands,
        keeper: Keeper,
    }

    impl Room {
        fn new() -> Self {
            Self {
                islands: Islands::default(),
                keeper: Keeper::default(),
            }
        }

        fn ask(&self, bearer: &str, method: &str, path: &str, body: Value) -> (u16, Value) {
            let reply = self.islands.answer(
                &self.keeper,
                &Request {
                    host: format!("api.hac.lp1{HOST}"),
                    method: method.into(),
                    path: path.into(),
                    headers: vec![("authorization".into(), format!("Bearer {bearer}"))],
                    content_type: MIME.into(),
                    body: packed(200, body).body,
                },
            );
            assert_eq!(reply.mime(), MIME);
            (reply.code, read(&reply.body).ok().unwrap())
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
        let mut last = None;
        while let Ok(record) = kept.try_recv() {
            assert_eq!(record.account, ANNA);
            last = Some(record);
        }
        let second = Room::new();
        assert!(second.islands.take(&second.keeper, &last.unwrap()));
        let path = "/api/v1/lands/updated_addresses";
        let (_, found) = second.ask(&bearer, "POST", path, whose(&[&anna], 0));
        assert_eq!(found["addresses"][0]["name"].as_str(), Some("Reef"));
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

    #[test]
    fn a_calls_log_line_names_its_fields_and_nobody() {
        let body = map([("name", "Reef".into()), ("id", 77.into())]);
        let request = Request {
            host: HOST.into(),
            method: "PUT".into(),
            path: "/api/v1/users/8123/land?since=5".into(),
            headers: vec![],
            content_type: MIME.into(),
            body: packed(200, body).body,
        };
        assert_eq!(
            line(&request, 200),
            "island service PUT users/*/land -> 200, given [name, id]"
        );
    }
}
