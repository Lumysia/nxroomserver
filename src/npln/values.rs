use std::collections::HashMap;
use std::time::SystemTime;

use serde_json::{Value as Json, json};

use super::proto::nn::npln::common::value::ValueType;
use super::proto::nn::npln::common::{ArrayValue, MapValue, Value};

pub fn string(s: impl Into<String>) -> Value {
    Value {
        value_type: Some(ValueType::StringValue(s.into())),
    }
}

pub fn integer(n: i64) -> Value {
    Value {
        value_type: Some(ValueType::IntegerValue(n)),
    }
}

pub fn boolean(b: bool) -> Value {
    Value {
        value_type: Some(ValueType::BooleanValue(b)),
    }
}

pub fn bytes(b: Vec<u8>) -> Value {
    Value {
        value_type: Some(ValueType::BytesValue(b)),
    }
}

pub fn time(t: SystemTime) -> Value {
    Value {
        value_type: Some(ValueType::TimestampValue(super::timestamp(t))),
    }
}

pub fn map(fields: HashMap<String, Value>) -> Value {
    Value {
        value_type: Some(ValueType::MapValue(MapValue { fields })),
    }
}

pub fn fields<const N: usize>(pairs: [(&str, Value); N]) -> MapValue {
    MapValue {
        fields: pairs.into_iter().map(|(k, v)| (k.to_string(), v)).collect(),
    }
}

pub fn get<'a>(map: Option<&'a MapValue>, key: &str) -> Option<&'a ValueType> {
    map?.fields.get(key)?.value_type.as_ref()
}

pub fn get_str<'a>(map: Option<&'a MapValue>, key: &str) -> Option<&'a str> {
    match get(map, key)? {
        ValueType::StringValue(s) => Some(s),
        _ => None,
    }
}

pub fn get_int(map: Option<&MapValue>, key: &str) -> Option<i64> {
    match get(map, key)? {
        ValueType::IntegerValue(n) => Some(*n),
        ValueType::DoubleValue(d) => Some(*d as i64),
        ValueType::FloatValue(f) => Some(*f as i64),
        _ => None,
    }
}

pub fn wanted(have: Option<&MapValue>, want: Option<&MapValue>) -> bool {
    let Some(want) = want else { return true };
    want.fields.iter().all(
        |(k, v)| match (&v.value_type, have.and_then(|h| h.fields.get(k))) {
            (None, _) => true,
            (Some(_), Some(h)) => h == v,
            (Some(w), None) => is_zero(w),
        },
    )
}

fn is_zero(v: &ValueType) -> bool {
    match v {
        ValueType::NullValue(_) => true,
        ValueType::BooleanValue(b) => !b,
        ValueType::IntegerValue(n) => *n == 0,
        ValueType::FloatValue(f) => *f == 0.0,
        ValueType::DoubleValue(d) => *d == 0.0,
        ValueType::StringValue(s) => s.is_empty(),
        ValueType::BytesValue(b) => b.is_empty(),
        _ => false,
    }
}

pub fn agree(a: Option<&MapValue>, b: Option<&MapValue>) -> bool {
    let (Some(a), Some(b)) = (a, b) else {
        return true;
    };
    a.fields
        .iter()
        .all(|(k, v)| b.fields.get(k).is_none_or(|w| w == v))
}

pub fn merge(base: &mut MapValue, update: &MapValue) {
    for (k, v) in &update.fields {
        base.fields.insert(k.clone(), v.clone());
    }
}

pub fn order(a: &ValueType, b: &ValueType) -> Option<std::cmp::Ordering> {
    use ValueType::*;
    match (a, b) {
        (IntegerValue(x), IntegerValue(y)) => Some(x.cmp(y)),
        (StringValue(x), StringValue(y)) => Some(x.cmp(y)),
        (TimestampValue(x), TimestampValue(y)) => {
            Some((x.seconds, x.nanos).cmp(&(y.seconds, y.nanos)))
        }
        (BooleanValue(x), BooleanValue(y)) => Some(x.cmp(y)),
        _ => number(a)?.partial_cmp(&number(b)?),
    }
}

pub fn number(v: &ValueType) -> Option<f64> {
    match v {
        ValueType::IntegerValue(n) => Some(*n as f64),
        ValueType::FloatValue(f) => Some(*f as f64),
        ValueType::DoubleValue(d) => Some(*d),
        _ => None,
    }
}

pub fn add(a: Option<&ValueType>, b: &ValueType) -> ValueType {
    match (a, b) {
        (Some(ValueType::IntegerValue(x)), ValueType::IntegerValue(y)) => {
            ValueType::IntegerValue(x.saturating_add(*y))
        }
        (None, v) => v.clone(),
        (Some(x), y) => match (number(x), number(y)) {
            (Some(x), Some(y)) => ValueType::DoubleValue(x + y),
            _ => y.clone(),
        },
    }
}

pub fn typed_json(map: Option<&MapValue>) -> String {
    let mut out = serde_json::Map::new();
    for (k, v) in map.map(|m| &m.fields).into_iter().flatten() {
        let typed = match &v.value_type {
            Some(ValueType::StringValue(s)) => json!({"type": "string", "value": s}),
            Some(ValueType::IntegerValue(n)) => json!({"type": "integer", "value": n}),
            Some(ValueType::DoubleValue(d)) => json!({"type": "double", "value": d}),
            Some(ValueType::FloatValue(f)) => json!({"type": "double", "value": f}),
            Some(ValueType::BooleanValue(b)) => json!({"type": "boolean", "value": b}),
            _ => continue,
        };
        out.insert(k.clone(), typed);
    }
    Json::Object(out).to_string()
}

pub fn array(values: Vec<Value>) -> Value {
    Value {
        value_type: Some(ValueType::ArrayValue(ArrayValue { values })),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wanted_ignores_unset_values_and_needs_the_rest() {
        let have = fields([("mode", string("raid")), ("code", integer(1234))]);
        let any = fields([("mode", Value { value_type: None })]);
        assert!(wanted(Some(&have), Some(&any)));
        assert!(wanted(
            Some(&have),
            Some(&fields([("code", integer(1234))]))
        ));
        assert!(!wanted(Some(&have), Some(&fields([("code", integer(1))]))));
        assert!(!wanted(None, Some(&fields([("code", integer(1))]))));
    }

    #[test]
    fn a_property_the_session_never_set_reads_as_its_zero_value() {
        let session = fields([("gameMode", integer(1279))]);
        let all_words = fields([("gameMode", integer(1279)), ("searchWord", string(""))]);
        assert!(wanted(Some(&session), Some(&all_words)));
        let one_word = fields([("gameMode", integer(1279)), ("searchWord", string("kart"))]);
        assert!(!wanted(Some(&session), Some(&one_word)));
        assert!(!wanted(
            Some(&session),
            Some(&fields([("gameMode", integer(1))]))
        ));
    }

    #[test]
    fn typed_json_names_each_type() {
        let text = typed_json(Some(&fields([("n", integer(3))])));
        assert_eq!(text, r#"{"n":{"type":"integer","value":3}}"#);
    }
}
