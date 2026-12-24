use std::cmp::Ordering;

use prost_reflect::{DynamicMessage, FieldDescriptor, Kind, ReflectMessage, Value};

pub fn number(value: &Value) -> Option<i128> {
    Some(match value {
        Value::Bool(v) => *v as i128,
        Value::I32(v) | Value::EnumNumber(v) => *v as i128,
        Value::I64(v) => *v as i128,
        Value::U32(v) => *v as i128,
        Value::U64(v) => *v as i128,
        Value::F32(v) => *v as i128,
        Value::F64(v) => *v as i128,
        _ => return None,
    })
}

pub fn whole(number: i128) -> Value {
    match u64::try_from(number) {
        Ok(number) => Value::U64(number),
        Err(_) => Value::I64(number as i64),
    }
}

pub fn text(value: &Value) -> Option<String> {
    match value {
        Value::String(text) => Some(text.clone()),
        other => number(other).map(|n| n.to_string()),
    }
}

pub fn holds(value: &Value) -> bool {
    match value {
        Value::Bool(v) => *v,
        Value::String(v) => !v.is_empty(),
        Value::Bytes(v) => !v.is_empty(),
        Value::List(v) => !v.is_empty(),
        Value::Map(v) => !v.is_empty(),
        Value::Message(_) => true,
        Value::F32(v) => *v != 0.0,
        Value::F64(v) => *v != 0.0,
        other => number(other) != Some(0),
    }
}

pub fn same(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Bool(want), other) | (other, Value::Bool(want)) => holds(other) == *want,
        _ => match (number(a), number(b)) {
            (Some(a), Some(b)) => a == b,
            _ => a == b,
        },
    }
}

pub fn order(a: &Value, b: &Value) -> Ordering {
    match (a, b) {
        (Value::String(a), Value::String(b)) => a.cmp(b),
        (Value::Bytes(a), Value::Bytes(b)) => a.cmp(b),
        (Value::F64(a), Value::F64(b)) => a.total_cmp(b),
        (Value::F32(a), Value::F32(b)) => a.total_cmp(b),
        _ => number(a).cmp(&number(b)),
    }
}

pub fn fit(value: Value, field: &FieldDescriptor) -> Option<Value> {
    if !field.is_list() {
        return one(value, &field.kind());
    }
    let Value::List(items) = value else {
        return None;
    };
    let kind = field.kind();
    let items = items.into_iter().filter_map(|item| one(item, &kind));
    Some(Value::List(items.collect()))
}

fn within<T: TryFrom<i128>>(number: i128, most: T, least: T) -> T {
    let end = if number < 0 { least } else { most };
    T::try_from(number).unwrap_or(end)
}

pub fn one(value: Value, kind: &Kind) -> Option<Value> {
    Some(match kind {
        Kind::Bool => Value::Bool(holds(&value)),
        Kind::String => Value::String(text(&value)?),
        Kind::Bytes => match value {
            Value::Bytes(_) => value,
            Value::String(text) => Value::Bytes(text.into_bytes().into()),
            _ => return None,
        },
        Kind::Uint32 | Kind::Fixed32 => Value::U32(within(number(&value)?, u32::MAX, u32::MIN)),
        Kind::Uint64 | Kind::Fixed64 => Value::U64(within(number(&value)?, u64::MAX, u64::MIN)),
        Kind::Int32 | Kind::Sint32 | Kind::Sfixed32 => {
            Value::I32(within(number(&value)?, i32::MAX, i32::MIN))
        }
        Kind::Int64 | Kind::Sint64 | Kind::Sfixed64 => {
            Value::I64(within(number(&value)?, i64::MAX, i64::MIN))
        }
        Kind::Enum(_) => Value::EnumNumber(within(number(&value)?, i32::MAX, i32::MIN)),
        Kind::Double => Value::F64(real(&value)?),
        Kind::Float => Value::F32(real(&value)? as f32),
        Kind::Message(wanted) => match value {
            Value::Message(held) if held.descriptor() == *wanted => Value::Message(held),
            Value::Message(held) => {
                let mut message = DynamicMessage::new(wanted.clone());
                copy(&held, &mut message);
                Value::Message(message)
            }
            _ => return None,
        },
    })
}

fn real(value: &Value) -> Option<f64> {
    match value {
        Value::F32(v) => Some(*v as f64),
        Value::F64(v) => Some(*v),
        other => number(other).map(|n| n as f64),
    }
}

fn copy(from: &DynamicMessage, into: &mut DynamicMessage) {
    for field in into.descriptor().fields() {
        let held = from.get_field_by_name(field.name());
        if let Some(value) = held.and_then(|v| fit(v.into_owned(), &field)) {
            into.set_field(&field, value);
        }
    }
}
