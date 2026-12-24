use std::collections::BTreeMap;

use prost_reflect::{DescriptorPool, MessageDescriptor, MethodDescriptor};
use serde::Deserialize;
use toml::Table;

use super::fields;
use crate::npln::meeting::{Meeting, Search};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Description {
    pub package: String,
    pub title: Option<String>,
    #[serde(default)]
    pub matching: BTreeMap<String, Meeting>,
    #[serde(default)]
    pub search: BTreeMap<String, Search>,
    pub records: BTreeMap<String, Kind>,
    pub calls: BTreeMap<String, BTreeMap<String, Call>>,
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct Kind {
    pub message: String,
    pub collection: Option<String>,
    pub singleton: Option<String>,
    pub parent: Option<String>,
    pub count: Option<String>,
    pub id: Option<String>,
    #[serde(default)]
    pub given_name: bool,
    #[serde(default)]
    pub stamp: Stamp,
    #[serde(default)]
    pub defaults: Table,
    #[serde(default)]
    pub fixed: Vec<String>,
    pub mutable: Option<Vec<String>>,
    pub code: Option<Code>,
    pub version: Option<String>,
    #[serde(default)]
    pub on_demand: bool,
    pub standing: Option<Standing>,
    pub pair: Option<Pair>,
    pub exchange: Option<Exchange>,
    pub finish: Option<Finish>,
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct Stamp {
    #[serde(default)]
    pub create: Vec<String>,
    #[serde(default)]
    pub update: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Code {
    pub field: String,
    pub digits: usize,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Standing {
    pub field: String,
    pub values: Vec<String>,
    #[serde(default)]
    pub set: Table,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Pair {
    pub when: Table,
    pub size: usize,
    pub key: KeyAt,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct KeyAt {
    pub record: String,
    pub field: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Exchange {
    pub when: Table,
    pub swap: Vec<String>,
    #[serde(default)]
    pub set: Table,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Finish {
    pub tally: String,
    pub count: String,
    #[serde(default)]
    pub flags: BTreeMap<String, String>,
}

#[derive(Deserialize, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(rename_all = "lowercase")]
pub enum Block {
    Get,
    Create,
    Update,
    Set,
    Delete,
    List,
    Code,
    Host,
    Finish,
    Watch,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Call {
    #[serde(rename = "do")]
    pub block: Block,
    pub record: String,
    pub name: Option<String>,
    pub from: Option<String>,
    pub parent: Option<String>,
    pub id: Option<String>,
    pub mask: Option<String>,
    pub etag: Option<String>,
    pub each: Option<String>,
    #[serde(default)]
    pub upsert: bool,
    #[serde(default)]
    pub strict: bool,
    #[serde(default)]
    pub set: Table,
    #[serde(default)]
    pub children: BTreeMap<String, Table>,
    #[serde(default)]
    pub with: Vec<String>,
    #[serde(default)]
    pub unless: Table,
    #[serde(default, rename = "where")]
    pub filter: Table,
    pub member: Option<String>,
    pub member_from: Option<String>,
    pub owner: Option<String>,
    pub reply: Option<Table>,
    pub change: Option<Table>,
    #[serde(default)]
    pub until: Table,
    pub start: Option<Table>,
    pub done: Option<Table>,
    pub absent: Option<Table>,
    pub idle: Option<Table>,
}

pub struct Described {
    pub description: Description,
    pub pool: DescriptorPool,
}

pub fn label(kind: &str) -> String {
    kind.replace('_', " ")
}

impl Described {
    pub fn new(text: &str, pool: DescriptorPool) -> Result<Self, String> {
        let description: Description = toml::from_str(text).map_err(|e| e.to_string())?;
        let described = Self { description, pool };
        described.check()?;
        Ok(described)
    }

    pub fn kind(&self, name: &str) -> &Kind {
        &self.description.records[name]
    }

    pub fn owned(&self, collection: &str) -> bool {
        let mut kinds = self.description.records.values();
        kinds.any(|k| k.id.is_some() && k.collection.as_deref() == Some(collection))
    }

    pub fn message(&self, kind: &str) -> MessageDescriptor {
        self.message_named(&self.kind(kind).message)
            .expect("checked when the description was read")
    }

    fn message_named(&self, name: &str) -> Option<MessageDescriptor> {
        let package = &self.description.package;
        self.pool.get_message_by_name(&format!("{package}.{name}"))
    }

    pub fn method(&self, service: &str, method: &str) -> Option<(MethodDescriptor, &Call)> {
        let short = service.strip_prefix(&format!("{}.", self.description.package))?;
        let call = self.description.calls.get(short)?.get(method)?;
        let found = self.pool.get_service_by_name(service)?;
        let method = found.methods().find(|m| m.name() == method)?;
        Some((method, call))
    }

    fn check(&self) -> Result<(), String> {
        let d = &self.description;
        for (name, meeting) in &d.matching {
            meeting.check().map_err(|e| format!("{name}: {e}"))?;
        }
        if let Some((name, search)) = d
            .search
            .iter()
            .find(|(_, s)| !d.matching.contains_key(&s.of))
        {
            return Err(format!("{name}: no matching {}", search.of));
        }
        for (name, kind) in &d.records {
            let at = |what: &str| format!("records.{name}: {what}");
            let message = self
                .message_named(&kind.message)
                .ok_or_else(|| at(&format!("no message {}", kind.message)))?;
            if message.get_field_by_name("name").is_none() {
                return Err(at("its message has no name field"));
            }
            if kind.collection.is_some() == kind.singleton.is_some() {
                return Err(at("needs either collection or singleton"));
            }
            if let Some(parent) = &kind.parent
                && !["tenant", "user"].contains(&parent.as_str())
            {
                let parent = d.records.get(parent).ok_or_else(|| at("unknown parent"))?;
                if let Some(count) = &kind.count {
                    let parent = self.message_named(&parent.message);
                    fields::check(parent.as_ref(), [count], &at("count"))?;
                }
            }
            if kind.id.as_deref().is_some_and(|id| id != "caller") {
                return Err(at("id can only be \"caller\""));
            }
            let named = kind.stamp.create.iter().chain(&kind.stamp.update);
            let named = named
                .chain(&kind.fixed)
                .chain(kind.mutable.iter().flatten());
            let named = named.chain(kind.code.iter().map(|c| &c.field));
            let named = named.chain(&kind.version);
            let named = named.chain(kind.standing.iter().map(|s| &s.field));
            let named = named.chain(kind.exchange.iter().flat_map(|e| &e.swap));
            let named = named.chain(kind.finish.iter().flat_map(|f| f.flags.keys()));
            fields::check(Some(&message), named, &at("field"))?;
            let tables = [Some(&kind.defaults)].into_iter();
            let tables = tables.chain([kind.standing.as_ref().map(|s| &s.set)]);
            let tables = tables.chain([kind.pair.as_ref().map(|p| &p.when)]);
            let tables = tables.chain(
                kind.exchange
                    .iter()
                    .flat_map(|e| [Some(&e.when), Some(&e.set)]),
            );
            for table in tables.flatten() {
                fields::check_table(&message, table, None, &at("value"))?;
            }
            if let Some(standing) = &kind.standing {
                for value in &standing.values {
                    let table = Table::from_iter([(standing.field.clone(), value.clone().into())]);
                    fields::check_table(&message, &table, None, &at("standing"))?;
                }
            }
            if let Some(pair) = &kind.pair {
                let key = d.records.get(&pair.key.record);
                let key = key.filter(|k| k.singleton.is_some() && k.on_demand);
                let key =
                    key.ok_or_else(|| at("pair.key.record must be an on_demand singleton"))?;
                let key = self.message_named(&key.message);
                fields::check(key.as_ref(), [&pair.key.field], &at("pair.key"))?;
                if pair.size < 2 {
                    return Err(at("pair.size is at least 2"));
                }
            }
            if let Some(finish) = &kind.finish {
                let tally = d
                    .records
                    .get(&finish.tally)
                    .ok_or_else(|| at("unknown tally"))?;
                let tally = self.message_named(&tally.message);
                let counters = [&finish.count].into_iter().chain(finish.flags.values());
                fields::check(tally.as_ref(), counters, &at("finish"))?;
            }
        }
        for (service, calls) in &d.calls {
            let full = format!("{}.{service}", d.package);
            let found = self
                .pool
                .get_service_by_name(&full)
                .ok_or_else(|| format!("calls.{service}: no such service"))?;
            for method in found.methods() {
                let at = |what: &str| format!("calls.{service}.{}: {what}", method.name());
                let call = calls
                    .get(method.name())
                    .ok_or_else(|| at("not described"))?;
                self.check_call(&method, call).map_err(|e| at(&e))?;
            }
            if let Some(extra) = calls
                .keys()
                .find(|c| found.methods().all(|m| m.name() != *c))
            {
                return Err(format!("calls.{service}.{extra}: no such method"));
            }
        }
        Ok(())
    }

    fn check_call(&self, method: &MethodDescriptor, call: &Call) -> Result<(), String> {
        let d = &self.description;
        let kind = d.records.get(&call.record).ok_or("unknown record")?;
        let message = self.message(&call.record);
        let (input, output) = (method.input(), method.output());
        if method.is_client_streaming()
            || method.is_server_streaming() != (call.block == Block::Watch)
        {
            return Err("only watch calls stream, and only from the server".into());
        }
        let name = (call.name.is_none() && input.get_field_by_name("name").is_some())
            .then_some("name".to_string());
        let asked = [&call.name, &call.from, &call.parent, &call.id, &call.mask];
        let asked = asked
            .into_iter()
            .chain([&call.etag, &call.member_from, &name])
            .flatten();
        let item = match &call.each {
            Some(each) => {
                let field = input.get_field_by_name(each).ok_or("unknown each")?;
                let kind = field.kind();
                Some(
                    kind.as_message()
                        .ok_or("each is not a list of messages")?
                        .clone(),
                )
            }
            None => None,
        };
        for path in asked {
            let here = fields::check(Some(&input), [path], "request field");
            let there = fields::check(item.as_ref(), [path], "request field");
            here.or(there)?;
        }
        fields::check_table(&message, &call.set, Some(&input), "set")?;
        fields::check_table(&message, &call.unless, Some(&input), "unless")?;
        fields::check_table(&message, &call.filter, Some(&input), "where")?;
        fields::check_table(&message, &call.until, Some(&input), "until")?;
        fields::check(Some(&message), &call.owner, "owner")?;
        for (child, table) in &call.children {
            let child = d.records.get(child).ok_or("unknown child record")?;
            let child = self
                .message_named(&child.message)
                .ok_or("unknown child message")?;
            fields::check_table(&child, table, Some(&input), "children")?;
        }
        for other in call.with.iter().chain(&call.member) {
            d.records
                .get(other)
                .ok_or("unknown record in with or member")?;
        }
        for reply in [
            &call.reply,
            &call.change,
            &call.start,
            &call.done,
            &call.absent,
            &call.idle,
        ]
        .into_iter()
        .flatten()
        {
            fields::check_reply(&output, reply, &input)?;
        }
        let needs = |ok: bool, what: &str| ok.then_some(()).ok_or(what.to_string());
        match call.block {
            Block::Code => needs(kind.code.is_some(), "the record has no code")?,
            Block::Finish => needs(kind.finish.is_some(), "the record has no finish rule")?,
            Block::Host => needs(
                call.member.is_some() && call.owner.is_some(),
                "host needs member and owner",
            )?,
            Block::Update => needs(call.from.is_some(), "update needs from")?,
            Block::Watch => needs(
                call.change.is_some() != call.done.is_some()
                    && (call.change.is_none() || kind.version.is_some()),
                "watch needs change (on a versioned record) or until and done",
            )
            .and(needs(
                call.done.is_some() || (call.start.is_none() && call.absent.is_none()),
                "start and absent go with until and done",
            ))?,
            _ => {}
        }
        if call.reply.is_none()
            && call.block != Block::Watch
            && output != message
            && output.fields().len() > 0
        {
            return Err("the reply is neither the record nor empty, so it needs reply".into());
        }
        Ok(())
    }
}
