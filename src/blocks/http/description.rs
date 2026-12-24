use std::collections::BTreeMap;

use serde::Deserialize;
use serde_json::Value as Json;
use toml::{Table, Value};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Written {
    host: String,
    path: String,
    log: String,
    seed: String,
    ids: Vec<String>,
    records: Records,
    token: Token,
    refused: Refused,
    calls: BTreeMap<String, WrittenCall>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Records {
    pub kept: String,
    pub id: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Token {
    pub hours: i64,
    pub bytes: usize,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Refused {
    pub malformed: Json,
    pub missing: Json,
    pub stranger: Json,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WrittenCall {
    needs: Option<BTreeMap<String, Kind>>,
    #[serde(default)]
    keep: Table,
    find: Option<WrittenFind>,
    #[serde(default)]
    reply: Table,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WrittenFind {
    ids: String,
    since: String,
    having: String,
    each: Table,
}

#[derive(Clone, Copy, PartialEq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Text,
    Natural,
    Integer,
    List,
}

impl Kind {
    pub fn fits(self, value: &Json) -> bool {
        match self {
            Self::Text => value.is_string(),
            Self::Natural => value.is_u64(),
            Self::Integer => value.is_i64(),
            Self::List => value.is_array(),
        }
    }
}

pub struct Description {
    pub host: String,
    pub path: String,
    pub log: String,
    pub seed: String,
    pub records: Records,
    pub token: Token,
    pub refused: Refused,
    pub calls: Vec<Call>,
}

pub struct Call {
    pub method: String,
    pub path: Vec<String>,
    pub needs: Option<BTreeMap<String, Kind>>,
    pub keep: Fields,
    pub find: Option<Find>,
    pub reply: Fields,
}

pub struct Find {
    pub ids: String,
    pub since: String,
    pub having: String,
    pub each: Fields,
}

pub type Fields = Vec<(String, Term)>;

pub enum Term {
    Fixed(Json),
    Table(Fields),
    Now,
    Request(String),
    Path(usize),
    BodySha1,
    Token,
    TokenExpires,
    CallerId(String),
    CallerPassword(String),
    Found,
    RecordId,
    Record(Vec<String>),
}

struct Scope<'a> {
    ids: &'a [String],
    needs: Option<&'a BTreeMap<String, Kind>>,
    wildcards: usize,
    finds: bool,
    in_record: bool,
}

impl Scope<'_> {
    fn fields(&self, table: Table, at: &str) -> Result<Fields, String> {
        table
            .into_iter()
            .map(|(name, value)| {
                let term = self.term(value, &format!("{at}.{name}"))?;
                Ok((name, term))
            })
            .collect()
    }

    fn term(&self, value: Value, at: &str) -> Result<Term, String> {
        match value {
            Value::Table(table) => Ok(Term::Table(self.fields(table, at)?)),
            Value::String(text) => self
                .named(&text)
                .ok_or_else(|| format!("{at}: no value {text}")),
            other => serde_json::to_value(other)
                .map(Term::Fixed)
                .map_err(|e| format!("{at}: {e}")),
        }
    }

    fn named(&self, text: &str) -> Option<Term> {
        let parts: Vec<&str> = text.split('.').collect();
        match parts.as_slice() {
            ["now"] => Some(Term::Now),
            ["token"] => Some(Term::Token),
            ["token", "expires"] => Some(Term::TokenExpires),
            ["body", "sha1"] => Some(Term::BodySha1),
            ["found"] if self.finds => Some(Term::Found),
            ["request", name] if self.needs?.contains_key(*name) => {
                Some(Term::Request(name.to_string()))
            }
            ["path", number] => {
                let number: usize = number.parse().ok()?;
                (1..=self.wildcards)
                    .contains(&number)
                    .then(|| Term::Path(number - 1))
            }
            ["caller", kind, what] if self.ids.iter().any(|id| id == kind) => match *what {
                "id" => Some(Term::CallerId(kind.to_string())),
                "password" => Some(Term::CallerPassword(kind.to_string())),
                _ => None,
            },
            ["record", "id"] if self.in_record => Some(Term::RecordId),
            ["record", rest @ ..] if self.in_record && !rest.is_empty() => Some(Term::Record(
                rest.iter().map(|part| part.to_string()).collect(),
            )),
            [_] if text != "found" => Some(Term::Fixed(text.into())),
            _ => None,
        }
    }
}

const RECORD_FIELDS: [&str; 3] = ["id", "account", "changed"];

fn call(ids: &[String], name: &str, written: WrittenCall) -> Result<Call, String> {
    let at = format!("calls.{name}");
    let (method, path) = name
        .split_once(' ')
        .ok_or_else(|| format!("{at}: no method and path"))?;
    let path: Vec<String> = path.split('/').map(str::to_string).collect();
    let scope = |in_record| Scope {
        ids,
        needs: written.needs.as_ref(),
        wildcards: path.iter().filter(|part| *part == "*").count(),
        finds: written.find.is_some(),
        in_record,
    };
    if let Some(name) = RECORD_FIELDS
        .iter()
        .find(|n| written.keep.contains_key(**n))
    {
        return Err(format!("{at}.keep: {name} is the server's own"));
    }
    let keep = scope(false).fields(written.keep, &format!("{at}.keep"))?;
    let reply = scope(false).fields(written.reply, &format!("{at}.reply"))?;
    let find = match written.find {
        None => None,
        Some(find) => {
            let needed = |name: &str| written.needs.as_ref().and_then(|n| n.get(name)).copied();
            for (name, kind) in [(&find.ids, Kind::List), (&find.since, Kind::Integer)] {
                if needed(name) != Some(kind) {
                    return Err(format!("{at}.find: {name} is not needed as that kind"));
                }
            }
            let record = Scope {
                ids,
                needs: written.needs.as_ref(),
                wildcards: 0,
                finds: false,
                in_record: true,
            };
            Some(Find {
                each: record.fields(find.each, &format!("{at}.find.each"))?,
                ids: find.ids,
                since: find.since,
                having: find.having,
            })
        }
    };
    Ok(Call {
        method: method.into(),
        path,
        needs: written.needs,
        keep,
        find,
        reply,
    })
}

impl Description {
    pub fn parse(text: &str) -> Result<Self, String> {
        let written: Written = toml::from_str(text).map_err(|e| e.to_string())?;
        if !written.ids.contains(&written.records.id) {
            return Err(format!("records.id: no id {}", written.records.id));
        }
        let calls = written
            .calls
            .into_iter()
            .map(|(name, written_call)| call(&written.ids, &name, written_call))
            .collect::<Result<_, _>>()?;
        Ok(Self {
            host: written.host,
            path: written.path,
            log: written.log,
            seed: written.seed,
            records: written.records,
            token: written.token,
            refused: written.refused,
            calls,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn with(call: &str) -> Result<Description, String> {
        Description::parse(&format!(
            r#"
            host = ".club.example"
            path = "/v1/"
            log = "club service"
            seed = "club"
            ids = ["member"]
            records = {{ kept = "club/", id = "member" }}
            token = {{ hours = 1, bytes = 4096 }}
            refused = {{ malformed = {{}}, missing = {{}}, stranger = {{}} }}
            [calls]
            {call}
            "#
        ))
    }

    #[test]
    fn a_description_that_does_not_fit_is_refused_with_its_place() {
        for (call, refusal) in [
            (r#""GET" = {}"#, "calls.GET: no method and path"),
            (
                r#""GET a" = { reply = { x = "request.y" } }"#,
                "calls.GET a.reply.x: no value request.y",
            ),
            (
                r#""GET a/*" = { reply = { x = "path.2" } }"#,
                "calls.GET a/*.reply.x: no value path.2",
            ),
            (
                r#""GET a" = { reply = { x = { y = "caller.club.id" } } }"#,
                "calls.GET a.reply.x.y: no value caller.club.id",
            ),
            (
                r#""GET a" = { reply = { x = "record.name" } }"#,
                "calls.GET a.reply.x: no value record.name",
            ),
            (
                r#""GET a" = { reply = { x = "found" } }"#,
                "calls.GET a.reply.x: no value found",
            ),
            (
                r#""PUT a" = { keep = { changed = 1 } }"#,
                "calls.PUT a.keep: changed is the server's own",
            ),
            (
                r#""GET a" = { find = { ids = "ids", since = "t", having = "x", each = {} } }"#,
                "calls.GET a.find: ids is not needed as that kind",
            ),
        ] {
            assert_eq!(with(call).err().as_deref(), Some(refusal));
        }
        assert!(with(r#""GET a" = { repy = {} }"#).is_err());
        assert!(with(r#""GET a/*" = { reply = { x = "path.1", y = "ok" } }"#).is_ok());
    }
}
