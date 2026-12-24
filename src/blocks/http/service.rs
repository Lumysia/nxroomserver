use std::collections::BTreeMap;
use std::sync::Mutex;
use std::time::SystemTime;

use aws_lc_rs::digest::{SHA1_FOR_LEGACY_USE_ONLY, digest};
use log::info;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value as Json};

use super::caller::Caller;
use super::description::{Call, Description, Fields, Find, Term};
use super::msgpack;
use crate::kept::{Entries, Entry, Keeper, Record};
use crate::npln::token::{self, Signer};
use crate::npln::unix;
use crate::plain::{Reply, Request};

const ASKED_AT_ONCE: usize = 1000;

#[derive(Clone, Serialize, Deserialize)]
struct Kept {
    account: u64,
    changed: i64,
    #[serde(flatten)]
    fields: Map<String, Json>,
}

enum Refusal {
    Malformed,
    Missing,
    Stranger,
}

struct Asked<'a> {
    caller: Caller,
    signer: &'a Signer,
    body: &'a [u8],
    fields: Json,
    wildcards: Vec<&'a str>,
    now: i64,
}

pub struct Service {
    description: Description,
    records: Mutex<BTreeMap<u64, Kept>>,
}

pub struct Services(Vec<Service>);

impl Services {
    pub fn bundled() -> Self {
        let read = |text: &&str| Service::new(text).expect("a bundled HTTP description");
        Self(crate::titles::HTTP.iter().map(read).collect())
    }

    pub fn for_host(&self, host: &str) -> Option<&Service> {
        self.0
            .iter()
            .find(|service| host.ends_with(&service.description.host))
    }

    pub fn for_record(&self, key: &str) -> Option<&Service> {
        self.0
            .iter()
            .find(|service| key.starts_with(&service.description.records.kept))
    }
}

fn matched<'a>(call: &Call, method: &str, parts: &[&'a str]) -> Option<Vec<&'a str>> {
    if call.method != method || call.path.len() != parts.len() {
        return None;
    }
    let pairs = || call.path.iter().zip(parts);
    pairs()
        .all(|(wanted, part)| wanted == "*" || wanted == part)
        .then(|| {
            pairs()
                .filter(|(wanted, _)| *wanted == "*")
                .map(|(_, part)| *part)
                .collect()
        })
}

impl Service {
    pub fn new(text: &str) -> Result<Self, String> {
        Ok(Self {
            description: Description::parse(text)?,
            records: Mutex::default(),
        })
    }

    pub fn answer(&self, signer: &Signer, keeper: &Keeper, request: &Request) -> Reply {
        let refused = &self.description.refused;
        let answered = self.answered(signer, keeper, request);
        let (code, value) = match &answered {
            Ok(value) => (200, value),
            Err(Refusal::Malformed) => (400, &refused.malformed),
            Err(Refusal::Missing) => (404, &refused.missing),
            Err(Refusal::Stranger) => (401, &refused.stranger),
        };
        info!("{}", self.line(request, code));
        Reply {
            code,
            mime: msgpack::MIME.into(),
            body: msgpack::write(value),
        }
    }

    fn line(&self, request: &Request, code: u16) -> String {
        let path = request.path.split('?').next().unwrap_or_default();
        let shape: Vec<&str> = path
            .strip_prefix(&self.description.path)
            .unwrap_or(path)
            .split('/')
            .map(|part| {
                let is_word =
                    !part.is_empty() && part.bytes().all(|b| b.is_ascii_lowercase() || b == b'_');
                if is_word { part } else { "*" }
            })
            .collect();
        let asked = msgpack::read(&request.body);
        let fields: Vec<&str> = asked
            .iter()
            .flat_map(|body| body.as_map())
            .flatten()
            .filter_map(|(name, _)| name.as_str())
            .collect();
        format!(
            "{} {} {} -> {code}, given [{}]",
            self.description.log,
            request.method,
            shape.join("/"),
            fields.join(", ")
        )
    }

    fn answered(
        &self,
        signer: &Signer,
        keeper: &Keeper,
        request: &Request,
    ) -> Result<Json, Refusal> {
        let caller = Caller::of(request).ok_or(Refusal::Stranger)?;
        let path = request.path.split('?').next().unwrap_or_default();
        let parts: Vec<&str> = path
            .strip_prefix(&self.description.path)
            .ok_or(Refusal::Missing)?
            .split('/')
            .collect();
        let (call, wildcards) = self
            .description
            .calls
            .iter()
            .find_map(|call| Some((call, matched(call, &request.method, &parts)?)))
            .ok_or(Refusal::Missing)?;
        let fields = match &call.needs {
            None => Json::Null,
            Some(needs) => {
                let body = msgpack::read(&request.body).ok_or(Refusal::Malformed)?;
                let fields = msgpack::json(&body);
                if !needs.iter().all(|(name, kind)| kind.fits(&fields[name])) {
                    return Err(Refusal::Malformed);
                }
                fields
            }
        };
        let asked = Asked {
            caller,
            signer,
            body: &request.body,
            fields,
            wildcards,
            now: unix(SystemTime::now()),
        };
        if !call.keep.is_empty() {
            let kept = self.fields(&call.keep, &asked, None, &[])?;
            self.keep(keeper, &asked, kept);
        }
        let found = match &call.find {
            Some(find) => self.found(find, &asked)?,
            None => vec![],
        };
        Ok(self.fields(&call.reply, &asked, None, &found)?.into())
    }

    fn fields(
        &self,
        fields: &Fields,
        asked: &Asked,
        record: Option<(u64, &Kept)>,
        found: &[Json],
    ) -> Result<Map<String, Json>, Refusal> {
        fields
            .iter()
            .map(|(name, term)| Ok((name.clone(), self.value(term, asked, record, found)?)))
            .collect()
    }

    fn value(
        &self,
        term: &Term,
        asked: &Asked,
        record: Option<(u64, &Kept)>,
        found: &[Json],
    ) -> Result<Json, Refusal> {
        let Description { seed, token, .. } = &self.description;
        let expires = asked.now + token.hours * 60 * 60;
        Ok(match term {
            Term::Fixed(value) => value.clone(),
            Term::Table(fields) => self.fields(fields, asked, record, found)?.into(),
            Term::Now => asked.now.into(),
            Term::Request(name) => asked.fields[name].clone(),
            Term::Path(index) => {
                let number = asked.wildcards[*index].parse::<u64>();
                number.map_err(|_| Refusal::Missing)?.into()
            }
            Term::BodySha1 => {
                token::hex(digest(&SHA1_FOR_LEGACY_USE_ONLY, asked.body).as_ref()).into()
            }
            Term::Token => asked
                .caller
                .token(asked.signer, expires, token.bytes)
                .ok_or(Refusal::Malformed)?
                .into(),
            Term::TokenExpires => expires.into(),
            Term::CallerId(kind) => asked.caller.id(seed, kind).into(),
            Term::CallerPassword(kind) => asked.caller.password(seed, kind).into(),
            Term::Found => found.into(),
            Term::RecordId => record.map(|(id, _)| id).into(),
            Term::Record(path) => record
                .and_then(|(_, kept)| {
                    let (first, rest) = path.split_first()?;
                    rest.iter()
                        .try_fold(kept.fields.get(first)?, |value, name| value.get(name))
                })
                .cloned()
                .unwrap_or_default(),
        })
    }

    fn keep(&self, keeper: &Keeper, asked: &Asked, fields: Map<String, Json>) {
        let account = asked.caller.account;
        let Description { seed, records, .. } = &self.description;
        let mut held = crate::sync::lock(&self.records);
        let kept = held
            .entry(asked.caller.id(seed, &records.id))
            .or_insert(Kept {
                account,
                changed: asked.now,
                fields: Map::new(),
            });
        kept.fields.extend(fields);
        kept.changed = asked.now;
        let entries: Entries = held
            .iter()
            .map(|(id, kept)| {
                let entry = Entry {
                    owner: Some(kept.account),
                    value: serde_json::to_vec(kept).expect("a record is plain data"),
                };
                (format!("{}{id:016x}", records.kept), entry)
            })
            .collect();
        keeper.settle(&records.kept, entries, Some(account));
    }

    fn found(&self, find: &Find, asked: &Asked) -> Result<Vec<Json>, Refusal> {
        let ids = asked.fields[&find.ids].as_array();
        let ids = ids
            .filter(|ids| ids.len() <= ASKED_AT_ONCE)
            .ok_or(Refusal::Malformed)?;
        let since = asked.fields[&find.since].as_i64().unwrap_or_default();
        let held = crate::sync::lock(&self.records);
        ids.iter()
            .filter_map(Json::as_u64)
            .filter_map(|id| Some((id, held.get(&id)?)))
            .filter(|(_, kept)| kept.changed >= since)
            .filter(|(_, kept)| kept.fields.get(&find.having).is_some_and(|f| !f.is_null()))
            .map(|record| Ok(self.fields(&find.each, asked, Some(record), &[])?.into()))
            .collect()
    }

    pub fn take(&self, keeper: &Keeper, record: &Record) -> bool {
        let id = record
            .key
            .strip_prefix(&self.description.records.kept)
            .and_then(|id| u64::from_str_radix(id, 16).ok());
        let Some(id) = id else {
            return false;
        };
        let mut held = crate::sync::lock(&self.records);
        match &record.value {
            Some(value) => match serde_json::from_slice(value) {
                Ok(kept) => held.insert(id, kept),
                Err(_) => return false,
            },
            None => held.remove(&id),
        };
        keeper.remember(record);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CLUB: &str = r#"
        host = ".club.example"
        path = "/v1/"
        log = "club service"
        seed = "club"
        ids = ["member"]
        records = { kept = "club/", id = "member" }
        token = { hours = 1, bytes = 4096 }
        refused = { malformed = {}, missing = {}, stranger = {} }
        [calls]
        "POST passes" = { reply = { pass = "token" } }
    "#;

    fn request(method: &str, path: &str, body: Json) -> Request {
        let bearer = format!("h.{}.s", "eyJzdWIiOiI0ZTU4MDAwMDAwMDAwMDAxIn0");
        Request {
            host: "api.club.example".into(),
            method: method.into(),
            path: path.into(),
            headers: vec![("authorization".into(), format!("Bearer {bearer}"))],
            content_type: msgpack::MIME.into(),
            body: msgpack::write(&body),
        }
    }

    #[test]
    fn a_calls_log_line_names_its_fields_and_nobody() {
        let service = Service::new(CLUB).unwrap();
        let body = serde_json::json!({"id": 77, "name": "Reef"});
        assert_eq!(
            service.line(&request("PUT", "/v1/users/8123/land?since=5", body), 200),
            "club service PUT users/*/land -> 200, given [id, name]"
        );
    }

    #[test]
    fn a_token_is_signed_where_the_game_has_room_for_it() {
        let signer = Signer::new();
        let pass = |most_bytes: usize| {
            let text = CLUB.replace("4096", &most_bytes.to_string());
            let service = Service::new(&text).unwrap();
            let request = request("POST", "/v1/passes", serde_json::json!({}));
            let reply = service.answer(&signer, &Keeper::default(), &request);
            let body = msgpack::json(&msgpack::read(&reply.body).unwrap());
            (reply.code, body["pass"].as_str().map(str::to_string))
        };
        let now = unix(SystemTime::now());
        let (_, signed) = pass(4096);
        assert!(signer.verify(&signed.unwrap(), now).is_some());
        let (_, short) = pass(127);
        let short = short.unwrap();
        assert!(short.len() <= 127 && signer.verify(&short, now).is_none());
        assert_eq!(token::claims(&short).unwrap()["sub"], "4e58000000000001");
        assert_eq!(pass(10), (400, None));
    }
}
