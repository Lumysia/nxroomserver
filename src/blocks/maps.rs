use prost_reflect::{DynamicMessage, MapKey, MessageDescriptor, ReflectMessage, Value};
use sha1_smol::Sha1;
use toml::Table;

use super::words::{Scope, Word, time, whole};
use crate::npln::proto::nn::npln::common::value::ValueType;
use crate::npln::proto::nn::npln::common::{MapValue, Value as Held};
use crate::npln::values;

pub fn is_map(message: &MessageDescriptor) -> bool {
    message.full_name() == "nn.npln.common.MapValue"
}

pub fn typed(message: &DynamicMessage) -> MapValue {
    message.transcode_to().unwrap_or_default()
}

pub fn dynamic(message: &MessageDescriptor, map: &MapValue) -> DynamicMessage {
    let mut out = DynamicMessage::new(message.clone());
    let _ = out.transcode_from(map);
    out
}

fn plain(value: &Value) -> Option<Value> {
    let held = value.as_message()?;
    let (field, inner) = held.fields().next()?;
    match field.name() {
        "null_value" => None,
        "array_value" => {
            let array = inner.as_message()?.get_field_by_name("values")?;
            Some(Value::List(
                array.as_list()?.iter().filter_map(plain).collect(),
            ))
        }
        _ => Some(inner.clone()),
    }
}

pub fn entry(map: &DynamicMessage, key: &str) -> Option<Value> {
    let fields = map.get_field_by_name("fields")?;
    let held = fields.as_map()?.get(&MapKey::String(key.into()))?;
    plain(held)
}

fn hold(value: &Value) -> Option<Held> {
    Some(match value {
        Value::Bool(b) => values::boolean(*b),
        Value::String(s) => values::string(s.clone()),
        Value::Bytes(b) => values::bytes(b.to_vec()),
        Value::F64(n) => Held {
            value_type: Some(ValueType::DoubleValue(*n)),
        },
        Value::F32(n) => Held {
            value_type: Some(ValueType::FloatValue(*n)),
        },
        Value::List(items) => values::array(items.iter().filter_map(hold).collect()),
        Value::Message(m) if is_map(&m.descriptor()) => Held {
            value_type: Some(ValueType::MapValue(typed(m))),
        },
        Value::Message(m) if m.descriptor().full_name() == "google.protobuf.Timestamp" => Held {
            value_type: Some(ValueType::TimestampValue(m.transcode_to().ok()?)),
        },
        other => values::integer(whole(other)?),
    })
}

fn held(scope: &Scope, wanted: &toml::Value) -> Result<Option<Held>, String> {
    let odd = || format!("a map cannot hold {wanted}");
    Ok(Some(match wanted {
        toml::Value::Integer(n) => values::integer(*n),
        toml::Value::Boolean(b) => values::boolean(*b),
        toml::Value::Float(n) => Held {
            value_type: Some(ValueType::DoubleValue(*n)),
        },
        toml::Value::Array(items) => {
            let items = items.iter().map(|i| held(scope, i));
            let items: Vec<Option<Held>> = items.collect::<Result<_, _>>()?;
            values::array(items.into_iter().flatten().collect())
        }
        toml::Value::Table(table) => Held {
            value_type: Some(ValueType::MapValue(build(scope, table)?)),
        },
        toml::Value::String(text) => match scope.word(text) {
            Some(found) => match found? {
                Some(Word::Value(value)) => hold(&value).ok_or_else(odd)?,
                Some(Word::Time(at)) => values::time(at),
                Some(Word::Table(_)) => return Err(odd()),
                None => return Ok(None),
            },
            None => match time(text) {
                Some(at) => values::time(at),
                None => values::string(scope.text(text)?),
            },
        },
        toml::Value::Datetime(_) => return Err(odd()),
    }))
}

pub fn build(scope: &Scope, table: &Table) -> Result<MapValue, String> {
    let mut map = MapValue::default();
    for (key, wanted) in table {
        if let Some(value) = held(scope, wanted)? {
            map.fields.insert(key.clone(), value);
        }
    }
    Ok(map)
}

fn stored(value: &Held) -> Held {
    match &value.value_type {
        Some(ValueType::ArrayValue(array)) if array.values.is_empty() => Held {
            value_type: Some(ValueType::NullValue(0)),
        },
        Some(ValueType::ArrayValue(array)) => {
            values::array(array.values.iter().map(stored).collect())
        }
        Some(ValueType::MapValue(map)) => {
            let fields = map.fields.iter().map(|(k, v)| (k.clone(), stored(v)));
            values::map(fields.collect())
        }
        _ => value.clone(),
    }
}

pub fn merge(into: &mut MapValue, from: &MapValue) {
    for (key, value) in &from.fields {
        if let Some(ValueType::MapValue(more)) = &value.value_type
            && let Some(ValueType::MapValue(have)) =
                into.fields.get_mut(key).and_then(|v| v.value_type.as_mut())
        {
            merge(have, more);
            continue;
        }
        into.fields.insert(key.clone(), stored(value));
    }
}

pub fn fill(into: &mut MapValue, defaults: &MapValue) {
    for (key, value) in &defaults.fields {
        match into.fields.get_mut(key) {
            None => {
                into.fields.insert(key.clone(), value.clone());
            }
            Some(Held {
                value_type: Some(ValueType::MapValue(have)),
            }) => {
                if let Some(ValueType::MapValue(more)) = &value.value_type {
                    fill(have, more);
                }
            }
            Some(_) => {}
        }
    }
}

pub fn raise(into: &mut MapValue, floor: &MapValue) {
    for (key, value) in &floor.fields {
        let least = value.value_type.as_ref().and_then(values::number);
        let have = into.fields.get_mut(key);
        let is = have.as_ref().and_then(|v| v.value_type.as_ref());
        let is = is.and_then(values::number);
        if least.is_some_and(|least| is.is_none_or(|is| is < least)) {
            into.fields.insert(key.clone(), value.clone());
        }
    }
}

fn spell(value: &Value, out: &mut String) {
    match value {
        Value::Message(message) => {
            out.push('{');
            for (field, value) in message.fields() {
                out.push_str(&format!("{}:", field.number()));
                spell(value, out);
            }
            out.push('}');
        }
        Value::List(items) => {
            out.push('[');
            items.iter().for_each(|item| spell(item, out));
            out.push(']');
        }
        Value::Map(entries) => {
            let mut pairs: Vec<String> = Vec::new();
            for (key, value) in entries {
                let mut pair = format!("{key:?}=");
                spell(value, &mut pair);
                pairs.push(pair);
            }
            pairs.sort();
            pairs.iter().for_each(|pair| out.push_str(pair));
        }
        other => out.push_str(&format!("{other:?},")),
    }
}

pub fn digest(message: &DynamicMessage) -> String {
    let mut text = String::new();
    spell(&Value::Message(message.clone()), &mut text);
    Sha1::from(text).digest().to_string()[..16].to_string()
}
