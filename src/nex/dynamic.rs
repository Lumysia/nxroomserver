use std::collections::HashMap;
use std::sync::LazyLock;

use prost_reflect::{
    DescriptorPool, DynamicMessage, FieldDescriptor, Kind, MessageDescriptor, MethodDescriptor,
    ReflectMessage, Value,
};

use super::stream::{DecodeError, Decoded, Reader, Writer};
use super::wire::Variant;

#[derive(Debug)]
pub enum Wire {
    U8,
    U16,
    U32,
    U64,
    Pid,
    I8,
    I16,
    I32,
    I64,
    F32,
    F64,
    Bool,
    Text,
    Buffer,
    QBuffer,
    AnyData,
    Variant,
    Structure,
    List(&'static Wire),
    Map(&'static Wire, &'static Wire),
}

pub struct Protocol {
    pub file: &'static str,
    pub name: &'static str,
    pub id: u16,
    pub methods: &'static [(u32, &'static str)],
}

include!(concat!(env!("OUT_DIR"), "/nex_wires.rs"));

type Fields = &'static [(&'static str, Wire, u8)];

static FIELDS: LazyLock<HashMap<&'static str, Fields>> =
    LazyLock::new(|| STRUCTURES.iter().copied().collect());

static POOL: LazyLock<DescriptorPool> = LazyLock::new(|| {
    DescriptorPool::decode(&include_bytes!(concat!(env!("OUT_DIR"), "/nex.bin"))[..])
        .expect("the build wrote valid descriptors")
});

pub fn pool() -> &'static DescriptorPool {
    &POOL
}

impl Protocol {
    pub fn named(name: &str) -> Option<&'static Self> {
        PROTOCOLS.iter().find(|p| p.name == name)
    }

    pub fn method(&self, name: &str) -> Option<MethodDescriptor> {
        let service = pool().get_service_by_name(&format!("nex.{}.{}", self.file, self.name))?;
        service.methods().find(|m| m.name() == name)
    }

    pub fn method_name(&self, id: u32) -> Option<&'static str> {
        let found = self.methods.iter().find(|(number, _)| *number == id);
        found.map(|(_, name)| *name)
    }

    pub fn method_id(&self, name: &str) -> Option<u32> {
        let found = self.methods.iter().find(|(_, known)| *known == name);
        found.map(|(id, _)| *id)
    }
}

fn fields(message: &MessageDescriptor) -> Fields {
    FIELDS.get(message.full_name()).copied().unwrap_or_default()
}

fn inner(kind: &Kind) -> Decoded<MessageDescriptor> {
    let message = kind.as_message().cloned();
    message.ok_or(DecodeError("a structure without a definition"))
}

fn read_value(r: &mut Reader, wire: &Wire, kind: &Kind) -> Decoded<Value> {
    Ok(match wire {
        Wire::U8 => Value::U32(r.u8()? as u32),
        Wire::U16 => Value::U32(r.u16()? as u32),
        Wire::U32 => Value::U32(r.u32()?),
        Wire::U64 => Value::U64(r.u64()?),
        Wire::Pid => Value::U64(r.pid()?),
        Wire::I8 => Value::I32(r.u8()? as i8 as i32),
        Wire::I16 => Value::I32(r.u16()? as i16 as i32),
        Wire::I32 => Value::I32(r.i32()?),
        Wire::I64 => Value::I64(r.i64()?),
        Wire::F32 => Value::F32(f32::from_bits(r.u32()?)),
        Wire::F64 => Value::F64(r.f64()?),
        Wire::Bool => Value::Bool(r.bool()?),
        Wire::Text => Value::String(r.string()?),
        Wire::Buffer => Value::Bytes(r.buffer()?.to_vec().into()),
        Wire::QBuffer => Value::Bytes(r.qbuffer()?.to_vec().into()),
        Wire::Variant => {
            let mut w = Writer::new();
            Variant::read(r)?.write(&mut w);
            Value::Bytes(w.into_bytes().into())
        }
        Wire::AnyData => {
            let (name, body) = r.any_data()?;
            let mut message = DynamicMessage::new(inner(kind)?);
            message.set_field_by_name("name", Value::String(name));
            message.set_field_by_name("body", Value::Bytes(body.to_vec().into()));
            Value::Message(message)
        }
        Wire::Structure => Value::Message(read_structure(r, inner(kind)?)?),
        Wire::List(_) | Wire::Map(..) => {
            let mut held = DynamicMessage::new(inner(kind)?);
            let items = held.descriptor().get_field_by_name("items");
            let items = items.ok_or(DecodeError("a list without items"))?;
            let list = read_field(r, wire, &items)?;
            held.set_field(&items, list);
            Value::Message(held)
        }
    })
}

fn read_field(r: &mut Reader, wire: &Wire, field: &FieldDescriptor) -> Decoded<Value> {
    let kind = field.kind();
    match wire {
        Wire::List(item) => Ok(Value::List(r.list(|r| read_value(r, item, &kind))?)),
        Wire::Map(key, value) => {
            let entry = inner(&kind)?;
            let both = entry
                .get_field_by_name("key")
                .zip(entry.get_field_by_name("value"));
            let (at, held) = both.ok_or(DecodeError("a map without entries"))?;
            Ok(Value::List(r.list(|r| {
                let mut pair = DynamicMessage::new(entry.clone());
                pair.set_field(&at, read_field(r, key, &at)?);
                pair.set_field(&held, read_field(r, value, &held)?);
                Ok(Value::Message(pair))
            })?))
        }
        _ => read_value(r, wire, &kind),
    }
}

fn read_into(r: &mut Reader, message: &mut DynamicMessage, revision: u8) -> Decoded<()> {
    let descriptor = message.descriptor();
    for (name, wire, since) in fields(&descriptor) {
        if *since > revision || r.is_empty() {
            continue;
        }
        let field = descriptor.get_field_by_name(name);
        let field = field.ok_or(DecodeError("a field without a definition"))?;
        let value = read_field(r, wire, &field)?;
        message.set_field(&field, value);
    }
    Ok(())
}

pub fn read_structure(r: &mut Reader, descriptor: MessageDescriptor) -> Decoded<DynamicMessage> {
    let mut message = DynamicMessage::new(descriptor.clone());
    if let Some(base) = descriptor.get_field_by_name("base") {
        let held = read_structure(r, inner(&base.kind())?)?;
        message.set_field(&base, Value::Message(held));
    }
    r.structure(|r, revision| {
        message.set_field_by_name("revision", Value::U32(revision as u32));
        read_into(r, &mut message, revision)?;
        Ok(())
    })?;
    Ok(message)
}

pub fn read_body(r: &mut Reader, descriptor: MessageDescriptor) -> Decoded<DynamicMessage> {
    let mut message = DynamicMessage::new(descriptor);
    read_into(r, &mut message, 0)?;
    Ok(message)
}

fn write_value(w: &mut Writer, wire: &Wire, value: &Value) {
    match (wire, value) {
        (Wire::U8, Value::U32(v)) => w.u8(*v as u8),
        (Wire::U16, Value::U32(v)) => w.u16(*v as u16),
        (Wire::U32, Value::U32(v)) => w.u32(*v),
        (Wire::U64 | Wire::Pid, Value::U64(v)) => w.u64(*v),
        (Wire::I8, Value::I32(v)) => w.u8(*v as i8 as u8),
        (Wire::I16, Value::I32(v)) => w.u16(*v as i16 as u16),
        (Wire::I32, Value::I32(v)) => w.i32(*v),
        (Wire::I64, Value::I64(v)) => w.i64(*v),
        (Wire::F32, Value::F32(v)) => w.u32(v.to_bits()),
        (Wire::F64, Value::F64(v)) => w.f64(*v),
        (Wire::Bool, Value::Bool(v)) => w.bool(*v),
        (Wire::Text, Value::String(v)) => w.string(v),
        (Wire::Buffer, Value::Bytes(v)) => w.buffer(v),
        (Wire::QBuffer, Value::Bytes(v)) => w.qbuffer(v),
        (Wire::Variant, Value::Bytes(v)) if v.is_empty() => w.u8(0),
        (Wire::Variant, Value::Bytes(v)) => w.raw(v),
        (Wire::AnyData, Value::Message(v)) => {
            let part = |name: &str| v.get_field_by_name(name).map(|f| f.into_owned());
            let (name, body) = (part("name"), part("body"));
            let name = name.as_ref().and_then(Value::as_str).unwrap_or_default();
            let body = body.as_ref().and_then(Value::as_bytes);
            w.any_data(name, |w| {
                w.raw(body.map(|b| &b[..]).unwrap_or_default());
            })
        }
        (Wire::Structure, Value::Message(v)) => write_structure(w, v),
        (Wire::List(item), Value::List(items)) => {
            w.list(items, |w, value| write_value(w, item, value))
        }
        (Wire::Map(key, held), Value::List(items)) => w.list(items, |w, pair| {
            let Some(pair) = pair.as_message() else {
                return;
            };
            write_named(w, pair, "key", key);
            write_named(w, pair, "value", held);
        }),
        (Wire::List(_) | Wire::Map(..), Value::Message(held)) => {
            write_named(w, held, "items", wire);
            w
        }
        _ => unreachable!("{wire:?} holds {value:?}"),
    };
}

fn write_named(w: &mut Writer, message: &DynamicMessage, name: &str, wire: &Wire) {
    if let Some(value) = message.get_field_by_name(name) {
        write_value(w, wire, &value);
    }
}

fn write_fields(w: &mut Writer, message: &DynamicMessage, revision: u8) {
    for (name, wire, _) in fields(&message.descriptor())
        .iter()
        .filter(|(_, _, since)| *since <= revision)
    {
        write_named(w, message, name, wire);
    }
}

pub fn write_structure<'a>(w: &'a mut Writer, message: &DynamicMessage) -> &'a mut Writer {
    if let Some(base) = message.get_field_by_name("base")
        && let Some(base) = base.as_message()
    {
        write_structure(w, base);
    }
    let revision = message
        .get_field_by_name("revision")
        .and_then(|v| v.as_u32());
    let revision = revision.unwrap_or_default() as u8;
    w.structure(revision, |w| write_fields(w, message, revision))
}

pub fn write_body(w: &mut Writer, message: &DynamicMessage) {
    write_fields(w, message, 0);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::nex::proto::datastore_smm2 as smm2;
    use crate::nex::proto::matchmaking as mm;
    use crate::nex::wire::{AnyData, Structure};

    fn again(bytes: &[u8], name: &str) -> Vec<u8> {
        let descriptor = pool().get_message_by_name(name).unwrap();
        let read = read_structure(&mut Reader::new(bytes), descriptor).unwrap();
        let mut w = Writer::new();
        write_structure(&mut w, &read);
        w.into_bytes()
    }

    #[test]
    fn a_structure_comes_out_as_it_went_in() {
        let user = smm2::UserInfo {
            revision: 3,
            pid: 7,
            code: "ABC".into(),
            play_stats: vec![(0, 4), (3, 9)],
            badges: vec![smm2::BadgeInfo {
                unk1: 2,
                unk2: 1,
                ..Default::default()
            }],
            unk14: "world".into(),
            ..Default::default()
        }
        .bytes();
        assert_eq!(again(&user, "nex.datastore_smm2.UserInfo"), user);
        let mut session = mm::MatchmakeSession {
            attribs: vec![1, 2, 3],
            user_password_enabled: true,
            ..Default::default()
        };
        session.base.owner = 5;
        let session = session.bytes();
        assert_eq!(again(&session, "nex.matchmaking.MatchmakeSession"), session);
    }

    #[test]
    fn every_method_has_messages_for_its_bodies() {
        for protocol in PROTOCOLS {
            for (_, name) in protocol.methods {
                let Some(method) = protocol.method(name) else {
                    continue;
                };
                let mut w = Writer::new();
                write_body(&mut w, &DynamicMessage::new(method.output()));
                let bytes = w.into_bytes();
                let read = read_body(&mut Reader::new(&bytes), method.output()).unwrap();
                let mut w = Writer::new();
                write_body(&mut w, &read);
                assert_eq!(w.into_bytes(), bytes, "{}.{name}", protocol.name);
            }
        }
    }

    #[test]
    fn data_of_any_kind_and_cut_bodies_are_read() {
        let method = Protocol::named("MatchmakeExtension")
            .and_then(|p| p.method("create_matchmake_session"))
            .unwrap();
        let mut w = Writer::new();
        AnyData::of(&mm::MatchmakeSession::default()).write(&mut w);
        let bytes = w.into_bytes();
        let read = read_body(&mut Reader::new(&bytes), method.input()).unwrap();
        let mut w = Writer::new();
        write_body(&mut w, &read);
        assert!(w.into_bytes().starts_with(&bytes));
        assert!(read_body(&mut Reader::new(&bytes[..9]), method.input()).is_err());
    }
}
