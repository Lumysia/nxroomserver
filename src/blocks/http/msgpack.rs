use rmpv::Value;
use serde_json::{Map, Value as Json};

pub const MIME: &str = "application/x-msgpack";

pub fn read(body: &[u8]) -> Option<Value> {
    let mut rest = body;
    let value = rmpv::decode::read_value(&mut rest).ok()?;
    (rest.is_empty() && value.is_map()).then_some(value)
}

pub fn write(value: &Json) -> Vec<u8> {
    let mut body = Vec::new();
    rmpv::encode::write_value(&mut body, &packed(value)).expect("a Vec takes every write");
    body
}

pub fn json(value: &Value) -> Json {
    match value {
        Value::Boolean(b) => (*b).into(),
        Value::Integer(n) => n
            .as_u64()
            .map(Json::from)
            .or(n.as_i64().map(Json::from))
            .unwrap_or_default(),
        Value::F32(n) => (*n).into(),
        Value::F64(n) => (*n).into(),
        Value::String(text) => text.as_str().into(),
        Value::Array(items) => items.iter().map(json).collect(),
        Value::Map(fields) => fields
            .iter()
            .filter_map(|(name, value)| Some((name.as_str()?.to_string(), json(value))))
            .collect::<Map<_, _>>()
            .into(),
        Value::Nil | Value::Binary(_) | Value::Ext(..) => Json::Null,
    }
}

fn packed(value: &Json) -> Value {
    match value {
        Json::Null => Value::Nil,
        Json::Bool(b) => (*b).into(),
        Json::Number(n) => n
            .as_u64()
            .map(Value::from)
            .or(n.as_i64().map(Value::from))
            .or(n.as_f64().map(Value::from))
            .unwrap_or(Value::Nil),
        Json::String(text) => text.as_str().into(),
        Json::Array(items) => Value::Array(items.iter().map(packed).collect()),
        Json::Object(fields) => Value::Map(
            fields
                .iter()
                .map(|(name, value)| (name.as_str().into(), packed(value)))
                .collect(),
        ),
    }
}
