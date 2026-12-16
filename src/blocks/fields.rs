use std::time::{Duration, SystemTime, UNIX_EPOCH};

use prost_reflect::{DynamicMessage, Kind, MessageDescriptor, ReflectMessage, Value};
use toml::Table;

pub const REQUEST: &str = "request.";
const NOW: &str = "now";
const REPLY_WORDS: [&str; 5] = ["record", "record.name", "records", "member", "next"];

pub fn get(message: &DynamicMessage, path: &str) -> Option<Value> {
    let (head, rest) = path
        .split_once('.')
        .map_or((path, None), |(h, r)| (h, Some(r)));
    let field = message.descriptor().get_field_by_name(head)?;
    match rest {
        None => Some(message.get_field(&field).into_owned()),
        Some(rest) if message.has_field(&field) => {
            get(message.get_field(&field).as_message()?, rest)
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
            let field = at.as_ref().and_then(|m| m.get_field_by_name(part));
            let field = field.ok_or_else(|| format!("{what}: no field {path}"))?;
            at = field.kind().as_message().cloned();
        }
    }
    Ok(())
}

fn stamp(kind: &Kind, word: &str) -> Option<Value> {
    let days: u64 = match word.strip_prefix(NOW)? {
        "" => 0,
        more => more.strip_prefix('+')?.strip_suffix('d')?.parse().ok()?,
    };
    let at = SystemTime::now() + Duration::from_secs(days * 24 * 3600);
    let since = at.duration_since(UNIX_EPOCH).unwrap_or_default();
    let mut message = DynamicMessage::new(kind.as_message()?.clone());
    message
        .try_set_field_by_name("seconds", Value::I64(since.as_secs() as i64))
        .ok()?;
    message
        .try_set_field_by_name("nanos", Value::I32(since.subsec_nanos() as i32))
        .ok()?;
    Some(Value::Message(message))
}

pub fn now(message: &DynamicMessage, field: &str) -> Option<Value> {
    stamp(&message.descriptor().get_field_by_name(field)?.kind(), NOW)
}

fn literal(kind: &Kind, value: &toml::Value) -> Option<Value> {
    Some(match (kind, value) {
        (Kind::Bool, toml::Value::Boolean(b)) => Value::Bool(*b),
        (Kind::String, toml::Value::String(s)) => Value::String(s.clone()),
        (Kind::Bytes, toml::Value::String(s)) => Value::Bytes(s.clone().into_bytes().into()),
        (Kind::Enum(e), toml::Value::String(s)) => {
            Value::EnumNumber(e.get_value_by_name(s)?.number())
        }
        (Kind::Message(_), toml::Value::String(s)) => stamp(kind, s)?,
        (Kind::Message(m), toml::Value::Table(t)) => {
            let mut message = DynamicMessage::new(m.clone());
            assign(&mut message, t, None).ok()?;
            Value::Message(message)
        }
        (Kind::Int32 | Kind::Sint32 | Kind::Sfixed32, toml::Value::Integer(n)) => {
            Value::I32(i32::try_from(*n).ok()?)
        }
        (Kind::Int64 | Kind::Sint64 | Kind::Sfixed64, toml::Value::Integer(n)) => Value::I64(*n),
        (Kind::Uint32 | Kind::Fixed32, toml::Value::Integer(n)) => {
            Value::U32(u32::try_from(*n).ok()?)
        }
        (Kind::Uint64 | Kind::Fixed64, toml::Value::Integer(n)) => {
            Value::U64(u64::try_from(*n).ok()?)
        }
        _ => return None,
    })
}

fn asked(value: &toml::Value) -> Option<&str> {
    value.as_str()?.strip_prefix(REQUEST)
}

pub fn check_table(
    message: &MessageDescriptor,
    table: &Table,
    request: Option<&MessageDescriptor>,
    what: &str,
) -> Result<(), String> {
    for (key, value) in table {
        let field = message.get_field_by_name(key);
        let field = field.ok_or_else(|| format!("{what}: no field {key}"))?;
        match asked(value) {
            Some(path) => check(request, [&path.to_string()], what)?,
            None => {
                literal(&field.kind(), value)
                    .ok_or_else(|| format!("{what}: {key} cannot be {value}"))?;
            }
        }
    }
    Ok(())
}

pub fn check_reply(
    output: &MessageDescriptor,
    table: &Table,
    request: &MessageDescriptor,
) -> Result<(), String> {
    for (key, value) in table {
        let field = output.get_field_by_name(key);
        let field = field.ok_or_else(|| format!("reply: no field {key}"))?;
        let word = value.as_str().is_some_and(|w| REPLY_WORDS.contains(&w));
        match asked(value) {
            Some(path) => check(Some(request), [&path.to_string()], "reply")?,
            None if word => {}
            None => {
                literal(&field.kind(), value)
                    .ok_or_else(|| format!("reply: {key} cannot be {value}"))?;
            }
        }
    }
    Ok(())
}

pub fn value(
    message: &DynamicMessage,
    key: &str,
    wanted: &toml::Value,
    request: Option<&DynamicMessage>,
) -> Option<Value> {
    let field = message.descriptor().get_field_by_name(key)?;
    match asked(wanted) {
        Some(path) => get(request?, path),
        None => literal(&field.kind(), wanted),
    }
}

pub fn assign(
    message: &mut DynamicMessage,
    table: &Table,
    request: Option<&DynamicMessage>,
) -> Result<(), String> {
    for (key, wanted) in table {
        if let Some(found) = value(message, key, wanted, request) {
            message
                .try_set_field_by_name(key, found)
                .map_err(|e| format!("{key}: {e}"))?;
        }
    }
    Ok(())
}

pub fn fill(message: &mut DynamicMessage, defaults: &Table) -> Result<(), String> {
    let unset: Table = defaults
        .iter()
        .filter(|(key, _)| !message.has_field_by_name(key))
        .map(|(key, value)| (key.clone(), value.clone()))
        .collect();
    assign(message, &unset, None)
}

pub fn matches(message: &DynamicMessage, table: &Table, request: Option<&DynamicMessage>) -> bool {
    table.iter().all(|(key, wanted)| {
        let Some(have) = get(message, key) else {
            return false;
        };
        match value(message, key, wanted, request) {
            Some(Value::List(any)) => any.is_empty() || any.contains(&have),
            Some(one) => one == have,
            None => asked(wanted).is_some(),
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
