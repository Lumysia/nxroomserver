use std::collections::HashMap;
use std::time::{Duration, SystemTime};

use prost_reflect::{
    DynamicMessage, FieldDescriptor, Kind, MapKey, MessageDescriptor, ReflectMessage, Value,
};
use toml::Table;

use super::maps;
use super::words::{Scope, Word, fit, length, time};

const DIGEST: &str = "digest";
const SLOTS: &str = "slots";

pub fn get(message: &DynamicMessage, path: &str) -> Option<Value> {
    let (head, rest) = path
        .split_once('.')
        .map_or((path, None), |(h, r)| (h, Some(r)));
    let field = message.descriptor().get_field_by_name(head)?;
    match rest {
        None => Some(message.get_field(&field).into_owned()),
        Some(rest) if message.has_field(&field) => {
            let inner = message.get_field(&field);
            let inner = inner.as_message()?;
            match maps::is_map(&inner.descriptor()) {
                true => maps::entry(inner, rest),
                false => get(inner, rest),
            }
        }
        Some(_) => None,
    }
}

pub fn text(message: &DynamicMessage, path: &str) -> String {
    get(message, path)
        .and_then(|v| v.as_str().map(str::to_string))
        .unwrap_or_default()
}

pub fn name(message: &DynamicMessage) -> String {
    text(message, "name")
}

pub fn check<'a>(
    message: Option<&MessageDescriptor>,
    paths: impl IntoIterator<Item = &'a String>,
    what: &str,
) -> Result<(), String> {
    for path in paths {
        let mut at = message.cloned();
        for part in path.split('.') {
            if at.as_ref().is_some_and(maps::is_map) {
                break;
            }
            let field = at.as_ref().and_then(|m| m.get_field_by_name(part));
            let field = field.ok_or_else(|| format!("{what}: no field {path}"))?;
            at = field.kind().as_message().cloned();
        }
    }
    Ok(())
}

pub fn put(message: &mut DynamicMessage, path: &str, value: Value) -> Result<(), String> {
    let Some((head, rest)) = path.split_once('.') else {
        let set = message.try_set_field_by_name(path, value);
        return set.map_err(|e| format!("{path}: {e}"));
    };
    let inner = message
        .get_field_by_name_mut(head)
        .and_then(Value::as_message_mut)
        .ok_or_else(|| format!("no field {path}"))?;
    if !maps::is_map(&inner.descriptor()) {
        return put(inner, rest, value);
    }
    let mut map = maps::typed(inner);
    let table = Scope::default().with("value", Some(Word::Value(value)));
    let one = Table::from_iter([(rest.to_string(), "value".into())]);
    maps::merge(&mut map, &maps::build(&table, &one)?);
    *inner = maps::dynamic(&inner.descriptor(), &map);
    Ok(())
}

pub fn span(kind: &Kind, name: &str, since: Duration) -> Option<Value> {
    let kind = kind.as_message().filter(|m| m.full_name() == name)?;
    let mut message = DynamicMessage::new(kind.clone());
    message.set_field_by_name("seconds", Value::I64(since.as_secs() as i64));
    message.set_field_by_name("nanos", Value::I32(since.subsec_nanos() as i32));
    Some(Value::Message(message))
}

pub fn now(message: &DynamicMessage, field: &str) -> Option<Value> {
    let kind = message.descriptor().get_field_by_name(field)?.kind();
    fit(&kind, Word::Time(SystemTime::now()))
}

enum Wrong {
    Kind,
    Told(String),
}

type Built = Result<Option<Value>, Wrong>;

fn literal(scope: &Scope, kind: &Kind, value: &toml::Value) -> Built {
    let told = Wrong::Told;
    let found = match (kind, value) {
        (Kind::String, toml::Value::String(s)) => Some(Value::String(scope.text(s).map_err(told)?)),
        (Kind::Bytes, toml::Value::String(s)) => {
            Some(Value::Bytes(scope.text(s).map_err(told)?.into()))
        }
        (Kind::Enum(e), toml::Value::String(s)) => e
            .get_value_by_name(s)
            .map(|named| Value::EnumNumber(named.number())),
        (Kind::Message(_), toml::Value::String(s)) => match (time(s), length(s)) {
            (Some(at), _) => fit(kind, Word::Time(at)),
            (None, Some(long)) => span(kind, "google.protobuf.Duration", long),
            (None, None) => None,
        },
        (Kind::Message(m), toml::Value::Table(t)) if maps::is_map(m) => {
            let map = maps::build(scope, t).map_err(told)?;
            Some(Value::Message(maps::dynamic(m, &map)))
        }
        (Kind::Message(m), toml::Value::Table(t)) => {
            let mut message = DynamicMessage::new(m.clone());
            assign(scope, &mut message, t).map_err(told)?;
            Some(Value::Message(message))
        }
        (_, toml::Value::Boolean(b)) => fit(kind, Word::Value(Value::Bool(*b))),
        (Kind::Enum(_), _) => None,
        (_, toml::Value::Integer(n)) if *kind != Kind::String => {
            fit(kind, Word::Value(Value::I64(*n)))
        }
        (_, toml::Value::Float(n)) => fit(kind, Word::Value(Value::F64(*n))),
        _ => None,
    };
    found.map(Some).ok_or(Wrong::Kind)
}

fn one(scope: &Scope, kind: &Kind, wanted: &toml::Value) -> Built {
    match wanted.as_str().and_then(|text| scope.word(text)) {
        Some(found) => match found.map_err(Wrong::Told)? {
            Some(word) => fit(kind, word).map(Some).ok_or(Wrong::Kind),
            None => Ok(None),
        },
        None => literal(scope, kind, wanted),
    }
}

fn each(scope: &Scope, kind: &Kind, items: &[toml::Value]) -> Result<Vec<Value>, Wrong> {
    let mut out = Vec::new();
    for item in items {
        out.extend(one(scope, kind, item)?);
    }
    Ok(out)
}

fn list(scope: &Scope, kind: &Kind, wanted: &toml::Value) -> Built {
    if let Some(items) = wanted.as_array() {
        return Ok(Some(Value::List(each(scope, kind, items)?)));
    }
    let text = wanted.as_str().ok_or(Wrong::Kind)?;
    if let (SLOTS, Some((clock, at))) = (text, scope.clock) {
        let mut out = Vec::new();
        for slot in clock.slots(at) {
            let mut here = scope.clone();
            here.slot = Some(slot);
            let template = toml::Value::Table(clock.slot.clone());
            out.extend(one(&here, kind, &template)?);
        }
        return Ok(Some(Value::List(out)));
    }
    match scope.word(text).ok_or(Wrong::Kind)?.map_err(Wrong::Told)? {
        Some(Word::Value(Value::List(items))) => {
            let items = items.into_iter().map(|i| fit(kind, Word::Value(i)));
            let items: Option<Vec<Value>> = items.collect();
            Ok(Some(Value::List(items.ok_or(Wrong::Kind)?)))
        }
        Some(word) => Ok(Some(Value::List(vec![fit(kind, word).ok_or(Wrong::Kind)?]))),
        None => Ok(None),
    }
}

fn pairs(scope: &Scope, field: &FieldDescriptor, wanted: &toml::Value) -> Built {
    let entry = field.kind();
    let kind = entry
        .as_message()
        .ok_or(Wrong::Kind)?
        .map_entry_value_field();
    let mut out = HashMap::new();
    for (key, wanted) in wanted.as_table().ok_or(Wrong::Kind)? {
        if let Some(value) = one(scope, &kind.kind(), wanted)? {
            out.insert(MapKey::String(key.clone()), value);
        }
    }
    Ok(Some(Value::Map(out)))
}

pub fn value(
    scope: &Scope,
    field: &FieldDescriptor,
    wanted: &toml::Value,
) -> Result<Option<Value>, String> {
    let built = if field.is_map() {
        pairs(scope, field, wanted)
    } else if field.is_list() {
        list(scope, &field.kind(), wanted)
    } else {
        one(scope, &field.kind(), wanted)
    };
    built.map_err(|wrong| match wrong {
        Wrong::Kind => format!("{} cannot be {wanted}", field.name()),
        Wrong::Told(what) => what,
    })
}

fn field(message: &DynamicMessage, key: &str) -> Result<FieldDescriptor, String> {
    let found = message.descriptor().get_field_by_name(key);
    found.ok_or_else(|| format!("no field {key}"))
}

pub fn assign(scope: &Scope, message: &mut DynamicMessage, table: &Table) -> Result<(), String> {
    let last = |wanted: &toml::Value| wanted.as_str() == Some(DIGEST);
    for (key, wanted) in table.iter().filter(|(_, w)| !last(w)) {
        let field = field(message, key)?;
        let Some(mut found) = value(scope, &field, wanted)? else {
            continue;
        };
        if let Value::Message(more) = &found
            && maps::is_map(&more.descriptor())
            && message.has_field(&field)
        {
            let mut map = maps::typed(message.get_field(&field).as_message().unwrap_or(more));
            maps::merge(&mut map, &maps::typed(more));
            found = Value::Message(maps::dynamic(&more.descriptor(), &map));
        }
        put(message, key, found)?;
    }
    for (key, _) in table.iter().filter(|(_, w)| last(w)) {
        field(message, key)?;
        put(message, key, Value::String(maps::digest(message)))?;
    }
    Ok(())
}

pub fn fill(scope: &Scope, message: &mut DynamicMessage, defaults: &Table) -> Result<(), String> {
    for (key, wanted) in defaults {
        let field = field(message, key)?;
        let set = message.has_field(&field);
        match (wanted, message.get_field(&field).as_message()) {
            (toml::Value::Table(table), Some(have)) if set && maps::is_map(&have.descriptor()) => {
                let mut map = maps::typed(have);
                maps::fill(&mut map, &maps::build(scope, table)?);
                let filled = maps::dynamic(&have.descriptor(), &map);
                put(message, key, Value::Message(filled))?;
            }
            _ if set => {}
            _ => {
                let one = Table::from_iter([(key.clone(), wanted.clone())]);
                assign(scope, message, &one)?;
            }
        }
    }
    Ok(())
}

pub fn raise(scope: &Scope, message: &mut DynamicMessage, floor: &Table) -> Result<(), String> {
    for (key, wanted) in floor {
        let kind = field(message, key)?.kind();
        let kind = kind.as_message().filter(|m| maps::is_map(m));
        let (kind, least) = kind
            .zip(wanted.as_table())
            .ok_or_else(|| format!("{key} is not a map"))?;
        let mut map = message
            .get_field_by_name(key)
            .and_then(|held| held.as_message().map(maps::typed))
            .unwrap_or_default();
        maps::raise(&mut map, &maps::build(scope, least)?);
        let raised = maps::dynamic(kind, &map);
        put(message, key, Value::Message(raised))?;
    }
    Ok(())
}

pub fn check_table(
    scope: &Scope,
    message: &MessageDescriptor,
    table: &Table,
    what: &str,
) -> Result<(), String> {
    let mut probe = DynamicMessage::new(message.clone());
    assign(scope, &mut probe, table).map_err(|e| format!("{what}: {e}"))
}

pub fn raw(scope: &Scope, field: &FieldDescriptor, wanted: &toml::Value) -> Option<Value> {
    match wanted.as_str().and_then(|text| scope.word(text)) {
        Some(found) => match found.ok()?? {
            Word::Value(value) => Some(value),
            word => fit(&field.kind(), word),
        },
        None => one(scope, &field.kind(), wanted).ok().flatten(),
    }
}

pub fn check_match(
    scope: &Scope,
    message: &MessageDescriptor,
    table: &Table,
    what: &str,
) -> Result<(), String> {
    for (key, wanted) in table {
        let field = message.get_field_by_name(key);
        let field = field.ok_or_else(|| format!("{what}: no field {key}"))?;
        match wanted.as_str().and_then(|text| scope.word(text)) {
            Some(found) => found.map(|_| ()),
            None => value(scope, &field, wanted).map(|_| ()),
        }
        .map_err(|e| format!("{what}: {e}"))?;
    }
    Ok(())
}

pub fn matches(scope: &Scope, message: &DynamicMessage, table: &Table) -> bool {
    table.iter().all(|(key, wanted)| {
        let Some(field) = message.descriptor().get_field_by_name(key) else {
            return false;
        };
        let have = message.get_field(&field).into_owned();
        match raw(scope, &field, wanted) {
            Some(Value::List(any)) => any.is_empty() || any.contains(&have),
            Some(one) => one == have,
            None => true,
        }
    })
}

pub fn bump(message: &mut DynamicMessage, path: &str) {
    let (head, rest) = path
        .split_once('.')
        .map_or((path, None), |(h, r)| (h, Some(r)));
    let Some(slot) = message.get_field_by_name_mut(head) else {
        return;
    };
    match (rest, slot) {
        (Some(rest), Value::Message(inner)) => bump(inner, rest),
        (None, Value::I32(n)) => *n += 1,
        (None, Value::I64(n)) => *n += 1,
        (None, Value::U32(n)) => *n += 1,
        (None, Value::U64(n)) => *n += 1,
        _ => {}
    }
}

pub fn clear_choice(message: &mut DynamicMessage, field: &str) {
    let Some(field) = message.descriptor().get_field_by_name(field) else {
        return;
    };
    match field.containing_oneof() {
        Some(choice) => choice.fields().for_each(|f| message.clear_field(&f)),
        None => message.clear_field(&field),
    }
}
