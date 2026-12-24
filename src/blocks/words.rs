use std::collections::BTreeMap;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use prost_reflect::{DynamicMessage, Kind, ReflectMessage, Value};

use super::clocks::{Clock, Slot};
use super::description::Described;
use super::{Names, fields, maps};

#[derive(Clone)]
pub enum Word {
    Value(Value),
    Time(SystemTime),
    Table(BTreeMap<&'static str, Word>),
}

#[derive(Clone, Default)]
pub struct Scope<'a> {
    title: Option<&'a Described>,
    who: Option<&'a dyn Names>,
    words: BTreeMap<&'static str, Option<Word>>,
    pub clock: Option<(&'a Clock, SystemTime)>,
    pub slot: Option<Slot<'a>>,
}

pub fn last(name: &str) -> &str {
    name.rsplit('/').next().unwrap_or(name)
}

pub fn full(title: &Described, who: &dyn Names, name: &str) -> String {
    let name = who.resolve(name);
    let Some(me) = who.user() else {
        return name;
    };
    let mut own = false;
    let parts = name.split('/').map(|part| {
        let mine = own && part == "current";
        own = !mine && title.owned(part);
        if mine { me.as_str() } else { part }
    });
    parts.collect::<Vec<_>>().join("/")
}

pub fn length(text: &str) -> Option<Duration> {
    let unit = match text.chars().last()? {
        's' => 1,
        'm' => 60,
        'h' => 3600,
        'd' => 24 * 3600,
        _ => return None,
    };
    let count: u64 = text[..text.len() - 1].parse().ok()?;
    Some(Duration::from_secs(count.checked_mul(unit)?))
}

pub fn time(text: &str) -> Option<SystemTime> {
    let now = SystemTime::now();
    let mut parts = text.split('+');
    let start = match parts.next()? {
        "now" => now,
        "today" => {
            let since = now.duration_since(UNIX_EPOCH).unwrap_or_default().as_secs();
            UNIX_EPOCH + Duration::from_secs(since - since % (24 * 3600))
        }
        _ => return None,
    };
    parts.try_fold(start, |at, more| at.checked_add(length(more)?))
}

fn stamp(at: SystemTime) -> String {
    let since = at.duration_since(UNIX_EPOCH).unwrap_or_default().as_secs() as i64;
    let days = since / 86400 + 719_468;
    let era = days / 146_097;
    let day_of_era = days % 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let shifted = (5 * day_of_year + 2) / 153;
    let month = if shifted < 10 {
        shifted + 3
    } else {
        shifted - 9
    };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    let day = day_of_year - (153 * shifted + 2) / 5 + 1;
    let (hour, minute, second) = (since / 3600 % 24, since / 60 % 60, since % 60);
    format!("{year:04}{month:02}{day:02}{hour:02}{minute:02}{second:02}")
}

impl<'a> Scope<'a> {
    pub fn new(title: &'a Described, who: &'a dyn Names, request: &DynamicMessage) -> Self {
        let user = who.user().map(Value::String).map(Word::Value);
        Self {
            title: Some(title),
            who: Some(who),
            ..Self::default()
        }
        .with("request", Some(Word::message(request)))
        .with("tenant", Some(Word::Value(Value::String(who.tenant()))))
        .with("user", user)
    }

    pub fn example(request: &DynamicMessage) -> Self {
        let text = || Some(Word::Value(Value::String("a".into())));
        Self::default()
            .with("request", Some(Word::message(request)))
            .with("tenant", text())
            .with("user", text())
    }

    pub fn with(mut self, name: &'static str, word: Option<Word>) -> Self {
        self.words.insert(name, word);
        self
    }

    fn named(&self, text: String) -> String {
        match (self.title, self.who) {
            (Some(title), Some(who)) if text.starts_with("tenants/") => full(title, who, &text),
            _ => text,
        }
    }

    fn walk(&self, value: Value, path: &[&str], set: bool) -> Result<Option<Value>, ()> {
        let value = match value {
            Value::String(text) => Value::String(self.named(text)),
            Value::List(items) if items.iter().all(|i| i.as_str().is_some()) => {
                let named = |i: &Value| Value::String(self.named(i.as_str().unwrap().into()));
                Value::List(items.iter().map(named).collect())
            }
            other => other,
        };
        let Some((part, rest)) = path.split_first() else {
            return Ok(set.then_some(value));
        };
        match &value {
            Value::String(name) if *part == "id" && rest.is_empty() => {
                Ok(Some(Value::String(last(name).into())))
            }
            Value::Message(message) if maps::is_map(&message.descriptor()) => {
                match maps::entry(message, part) {
                    Some(found) => self.walk(found, rest, set),
                    None => Ok(None),
                }
            }
            Value::Message(message) => {
                let field = message.descriptor().get_field_by_name(part).ok_or(())?;
                let whole = field.kind().as_message().is_some() && !field.is_list();
                let set = set && (!whole || message.has_field(&field));
                self.walk(message.get_field(&field).into_owned(), rest, set)
            }
            _ => Err(()),
        }
    }

    fn follow(&self, word: &Word, path: &[&str]) -> Result<Option<Word>, ()> {
        match (word, path) {
            (Word::Value(value), _) => Ok(self.walk(value.clone(), path, true)?.map(Word::Value)),
            (Word::Time(at), []) => Ok(Some(Word::Time(*at))),
            (Word::Time(at), ["stamp"]) => Ok(Some(Word::Value(Value::String(stamp(*at))))),
            (Word::Table(table), [part, rest @ ..]) => {
                self.follow(table.get(part).ok_or(())?, rest)
            }
            _ => Err(()),
        }
    }

    pub fn word(&self, text: &str) -> Option<Result<Option<Word>, String>> {
        let mut path = text.split('.');
        let head = path.next()?;
        let path: Vec<&str> = path.collect();
        let wrong = || format!("no field {}", path.join("."));
        let known = match (head, path.as_slice()) {
            ("fresh", []) => {
                let fresh = self.who.map_or("a".into(), |who| who.fresh_id());
                return Some(Ok(Some(Word::Value(Value::String(fresh)))));
            }
            ("deal", [deck]) => {
                let slot = self.slot.as_ref()?;
                let card = slot.draw(deck).ok_or_else(wrong);
                return Some(card.map(|n| Some(Word::Value(Value::I64(n)))));
            }
            ("slot", _) => &Some(self.slot.as_ref()?.word()),
            _ => self.words.get(head)?,
        };
        Some(match known {
            Some(word) => self.follow(word, &path).map_err(|()| wrong()),
            None => Ok(None),
        })
    }

    pub fn text(&self, text: &str) -> Result<String, String> {
        let mut out = String::new();
        let mut rest = text;
        while let Some(open) = rest.find('{') {
            out.push_str(&rest[..open]);
            rest = &rest[open + 1..];
            let word = rest
                .find('}')
                .and_then(|end| Some((end, self.word(&rest[..end])?)));
            match word {
                Some((end, found)) => {
                    if let Some(found) = found?.and_then(|w| fit(&Kind::String, w)) {
                        out.push_str(found.as_str().unwrap_or_default());
                    }
                    rest = &rest[end + 1..];
                }
                None => out.push('{'),
            }
        }
        out.push_str(rest);
        Ok(self.named(out))
    }

    pub fn string(&self, path: &str) -> String {
        let found = self.word(&format!("request.{path}")).and_then(Result::ok);
        let found = found.flatten().and_then(|w| fit(&Kind::String, w));
        found
            .and_then(|v| v.as_str().map(str::to_string))
            .unwrap_or_default()
    }
}

impl Word {
    pub fn message(message: &DynamicMessage) -> Self {
        Self::Value(Value::Message(message.clone()))
    }

    pub fn text(text: impl Into<String>) -> Self {
        Self::Value(Value::String(text.into()))
    }
}

pub fn whole(value: &Value) -> Option<i64> {
    Some(match value {
        Value::I32(n) | Value::EnumNumber(n) => (*n).into(),
        Value::I64(n) => *n,
        Value::U32(n) => (*n).into(),
        Value::U64(n) => i64::try_from(*n).ok()?,
        _ => return None,
    })
}

fn real(value: &Value) -> Option<f64> {
    match value {
        Value::F64(n) => Some(*n),
        Value::F32(n) => Some((*n).into()),
        other => whole(other).map(|n| n as f64),
    }
}

pub fn fit(kind: &Kind, word: Word) -> Option<Value> {
    let value = match word {
        Word::Value(value) => value,
        Word::Time(at) if *kind == Kind::String => {
            let since = at.duration_since(UNIX_EPOCH).unwrap_or_default();
            return Some(Value::String(since.as_secs().to_string()));
        }
        Word::Time(at) => {
            let since = at.duration_since(UNIX_EPOCH).unwrap_or_default();
            return fields::span(kind, "google.protobuf.Timestamp", since);
        }
        Word::Table(_) => return None,
    };
    Some(match (kind, &value) {
        (Kind::String, Value::String(_))
        | (Kind::Bytes, Value::Bytes(_))
        | (Kind::Bool, Value::Bool(_)) => value,
        (Kind::String, _) => Value::String(whole(&value)?.to_string()),
        (Kind::Bytes, Value::String(text)) => Value::Bytes(text.clone().into_bytes().into()),
        (Kind::Message(wanted), Value::Message(have)) if *wanted == have.descriptor() => value,
        (Kind::Int32 | Kind::Sint32 | Kind::Sfixed32, _) => {
            Value::I32(i32::try_from(whole(&value)?).ok()?)
        }
        (Kind::Int64 | Kind::Sint64 | Kind::Sfixed64, _) => Value::I64(whole(&value)?),
        (Kind::Uint32 | Kind::Fixed32, _) => Value::U32(u32::try_from(whole(&value)?).ok()?),
        (Kind::Uint64 | Kind::Fixed64, _) => Value::U64(u64::try_from(whole(&value)?).ok()?),
        (Kind::Enum(_), _) => Value::EnumNumber(i32::try_from(whole(&value)?).ok()?),
        (Kind::Double, _) => Value::F64(real(&value)?),
        (Kind::Float, _) => Value::F32(real(&value)? as f32),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_time_reads_as_its_calendar_stamp() {
        let at = |seconds| stamp(UNIX_EPOCH + Duration::from_secs(seconds));
        assert_eq!(at(0), "19700101000000");
        assert_eq!(at(951_782_399), "20000228235959");
        assert_eq!(at(951_782_400), "20000229000000");
        assert_eq!(at(1_735_689_599), "20241231235959");
    }

    #[test]
    fn times_and_lengths_add_up() {
        let now = SystemTime::now();
        let later = time("now+1d+2h").unwrap().duration_since(now).unwrap();
        assert_eq!(later.as_secs(), 26 * 3600);
        let today = time("today").unwrap().duration_since(UNIX_EPOCH).unwrap();
        assert_eq!(today.as_secs() % 86400, 0);
        assert!(time("nowhere").is_none() && time("now+3w").is_none());
        assert_eq!(length("90s"), Some(Duration::from_secs(90)));
    }
}
