use prost_reflect::{DynamicMessage, MessageDescriptor, MethodDescriptor};
use toml::Table;

use super::{Call, Handled, State};
use crate::blocks::plans::{Dictionary, Plans, Row, World, parse, spell};
use crate::kept::{Entries, Entry};
use crate::nex::dynamic::{PROTOCOLS, Protocol, pool, read_body, write_body};
use crate::nex::result;
use crate::nex::stream::{Decoded, Reader, Writer};
use crate::nex::types::{datetime_from_unix, now_unix};
use crate::server::Hub;

pub const PREFIX: &str = "nex/own/";
const SECTIONS: usize = 2;

#[derive(Default)]
pub struct Described {
    plans: Plans,
    protocols: Vec<&'static Protocol>,
    pass: Vec<(&'static Protocol, String)>,
}

struct Nex;

impl Dictionary for Nex {
    fn message(&self, name: &str) -> Option<MessageDescriptor> {
        pool().get_message_by_name(&format!("nex.{name}"))
    }

    fn method(&self, name: &str) -> Option<MethodDescriptor> {
        let (file, method) = name.split_once('.')?;
        let mut found = in_file(file).filter_map(|p| p.method(method));
        found.next().filter(|_| found.next().is_none())
    }

    fn refusal(&self, name: &str) -> Option<u32> {
        Some(match name {
            "not implemented" => result::NOT_IMPLEMENTED,
            "access denied" => result::ACCESS_DENIED,
            "invalid argument" => result::INVALID_ARGUMENT,
            "object not found" => super::datastore::error::NOT_FOUND,
            _ => return None,
        })
    }
}

fn names(value: &toml::Value) -> Vec<&str> {
    let named = value.as_array().into_iter().flatten();
    named.map(|name| name.as_str().unwrap_or("")).collect()
}

fn fill(own: &mut Table, shared: Table, depth: usize) {
    for (name, value) in shared {
        match (own.get_mut(&name), value) {
            (Some(toml::Value::Table(own)), toml::Value::Table(shared)) if depth > 0 => {
                fill(own, shared, depth - 1);
            }
            (None, value) => {
                own.insert(name, value);
            }
            _ => {}
        }
    }
}

fn in_file(file: &str) -> impl Iterator<Item = &'static Protocol> {
    PROTOCOLS.iter().filter(move |p| p.file == file)
}

impl Described {
    pub fn read(mut from: Table) -> Result<Self, String> {
        for name in from.remove("uses").iter().flat_map(names) {
            let shared = crate::titles::NEX_SHARED.iter().find(|(n, _)| *n == name);
            let (_, text) = shared.ok_or_else(|| format!("nothing shared is called {name}"))?;
            let shared: Table = toml::from_str(text).map_err(|e| e.message().to_string())?;
            fill(&mut from, shared, SECTIONS);
        }
        let mut table = |key: &str| match from.remove(key) {
            None => Ok(Table::new()),
            Some(toml::Value::Table(table)) => Ok(table),
            Some(other) => Err(format!("{key} = {other} is not a table")),
        };
        let (records, views) = (table("records")?, table("views")?);
        let (shared, calls, pass) = (table("steps")?, table("calls")?, table("pass")?);
        if let Some(key) = from.keys().next() {
            return Err(format!("{key} means nothing here"));
        }
        let files: Vec<String> = calls.keys().chain(pass.keys()).cloned().collect();
        let mut described = Self {
            plans: Plans::read(&Nex, records, views, shared, calls)?,
            protocols: files.iter().flat_map(|file| in_file(file)).collect(),
            pass: Vec::new(),
        };
        for (file, general) in pass {
            let general = general.as_str().ok_or("pass names a protocol file")?;
            let to = in_file(general).next();
            to.ok_or_else(|| format!("no protocol file is called {general}"))?;
            let protocols = in_file(&file).map(|p| (p, general.to_string()));
            described.pass.extend(protocols);
        }
        Ok(described)
    }

    pub fn method_name(&self, protocol: u16, method: u32) -> Option<String> {
        let mut known = self.protocols.iter().filter(|p| p.id == protocol);
        known.find_map(|p| Some(format!("{}.{}", p.name, p.method_name(method)?)))
    }

    fn passed(&self, protocol: u16, method: u32) -> Option<(u16, u32)> {
        let mut known = self.pass.iter().filter(|(p, _)| p.id == protocol);
        known.find_map(|(own, general)| {
            let name = own.method_name(method)?;
            in_file(general).find_map(|p| Some((p.id, p.method_id(name)?)))
        })
    }

    pub fn entries(&self, state: &State, kind: &str) -> Entries {
        let rows = state.own.under(kind, &[]);
        let entries = rows.map(|(key, row)| {
            let mut w = Writer::new();
            w.u64(row.order).u64(row.maker);
            w.raw(&prost::Message::encode_to_vec(&row.message));
            let entry = Entry {
                owner: state.account_of(row.maker),
                value: w.into_bytes(),
            };
            (format!("{PREFIX}{kind}/{}", spell(key)), entry)
        });
        entries.collect()
    }

    pub fn take(&self, state: &mut State, key: &str, value: Option<&[u8]>) -> Option<Option<u64>> {
        let (name, key) = key.split_once('/')?;
        let kind = self.plans.kinds.get(name).filter(|kind| kind.kept)?;
        let key = parse(key)?;
        let Some(value) = value else {
            state.own.forget(name, &key);
            return Some(None);
        };
        let row = row(value, kind.message.clone()).ok().flatten()?;
        let maker = Some(row.maker).filter(|maker| *maker != 0);
        state.own.restore(name, key, row);
        Some(maker)
    }
}

fn row(value: &[u8], message: MessageDescriptor) -> Decoded<Option<Row>> {
    let mut r = Reader::new(value);
    let (order, maker) = (r.u64()?, r.u64()?);
    let message = DynamicMessage::decode(message, &value[16..]).ok();
    Ok(message.map(|message| Row {
        message,
        maker,
        order,
    }))
}

impl World for Call<'_> {
    fn caller(&self) -> u64 {
        self.me
    }

    fn players(&self) -> Vec<u64> {
        let mut players = self.state.players();
        players.retain(|player| *player != self.me);
        players
    }

    fn online(&self, player: u64) -> bool {
        self.state.cid_of(player).is_some()
    }

    fn time(&self, seconds_from_now: i64) -> u64 {
        datetime_from_unix(now_unix().saturating_add_signed(seconds_from_now))
    }

    fn ask(
        &mut self,
        method: &MethodDescriptor,
        with: DynamicMessage,
    ) -> Result<DynamicMessage, u32> {
        let protocol = PROTOCOLS.iter().find(|p| {
            let service = method.parent_service();
            service.name() == p.name && service.package_name().ends_with(&format!(".{}", p.file))
        });
        let ids = protocol.and_then(|p| Some((p.id, p.method_id(method.name())?)));
        let (protocol, id) = ids.ok_or(result::NOT_IMPLEMENTED)?;
        let mut w = Writer::new();
        write_body(&mut w, &with);
        let body = w.into_bytes();
        let mut answer = Writer::new();
        super::general(self, protocol, id, &mut Reader::new(&body), &mut answer)?;
        super::records::settle(self.hub, self.state, protocol, self.me);
        let answer = answer.into_bytes();
        Ok(read_body(&mut Reader::new(&answer), method.output())?)
    }
}

pub fn answer(
    call: &mut Call,
    protocol: u16,
    method: u32,
    r: &mut Reader,
    w: &mut Writer,
) -> Option<Handled> {
    let hub: &Hub = call.hub;
    let described = &hub.title.described;
    let known = described.protocols.iter().filter(|p| p.id == protocol);
    let mut named = known.filter_map(|p| p.method(p.method_name(method)?));
    let Some(plan) = named.find(|m| described.plans.describes(m)) else {
        let (protocol, method) = described.passed(protocol, method)?;
        let handled = super::general(call, protocol, method, r, w);
        super::records::settle(hub, call.state, protocol, call.me);
        return Some(handled);
    };
    let request = match read_body(r, plan.input()) {
        Ok(request) => request,
        Err(error) => return Some(Err(error.into())),
    };
    let mut shelf = std::mem::take(&mut call.state.own);
    let reply = described.plans.run(&mut shelf, call, &plan, request);
    call.state.own = shelf;
    let changed = call.state.own.take_changed();
    for name in changed {
        if described.plans.kinds.get(&name).is_some_and(|k| k.kept) {
            hub.npln.keeper.settle(
                &format!("{PREFIX}{name}/"),
                described.entries(call.state, &name),
                call.state.account_of(call.me),
            );
        }
    }
    Some(reply?.map(|reply| write_body(w, &reply)))
}
