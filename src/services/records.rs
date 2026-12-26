use super::State;
use crate::kept::{Entries, Entry, Record};
use crate::nex::proto;
use crate::server::Hub;

pub struct Part {
    pub prefix: &'static str,
    pub protocols: &'static [u16],
    pub entries: fn(&State, &mut Listing),
    pub take: fn(&mut State, &str, Option<&[u8]>) -> Option<()>,
    pub owner: fn(&State, &str) -> Option<u64>,
}

pub struct Listing<'a> {
    state: &'a State,
    prefix: &'static str,
    entries: Entries,
}

impl Listing<'_> {
    pub fn add(&mut self, key: String, pid: u64, value: Vec<u8>) {
        let entry = Entry {
            owner: self.state.account_of(pid),
            value,
        };
        self.entries.insert(format!("{}{key}", self.prefix), entry);
    }
}

fn named_in(key: &str, kinds: &[(&str, usize)]) -> Option<u64> {
    let mut parts = key.split('/');
    let kind = parts.next()?;
    let (_, at) = kinds.iter().find(|(known, _)| *known == kind)?;
    hex_u64(parts.nth(*at)?)
}

const PARTS: &[Part] = &[
    Part {
        prefix: "nex/ranking2/",
        protocols: &[proto::ranking2::ranking2::ID],
        entries: |state, listing| state.ranking2.list(listing),
        take: |state, key, value| state.ranking2.take(key, value),
        owner: |_, key| named_in(key, &[("scores", 1), ("common", 0)]),
    },
    Part {
        prefix: "nex/ranking/",
        protocols: &[proto::ranking::ranking::ID],
        entries: |state, listing| state.ranking.list(listing),
        take: |state, key, value| state.ranking.take(key, value),
        owner: |_, key| named_in(key, &[("scores", 1), ("common", 0)]),
    },
    Part {
        prefix: "nex/datastore/",
        protocols: &[proto::datastore::data_store::ID],
        entries: |state, listing| state.datastore.list(listing),
        take: |state, key, value| state.datastore.take(key, value),
        owner: |state, key| state.datastore.owner_of(key),
    },
    Part {
        prefix: "nex/utility/",
        protocols: &[proto::utility::utility::ID],
        entries: |state, listing| state.utility.list(listing),
        take: |state, key, value| state.utility.take(key, value),
        owner: |_, _| None,
    },
    Part {
        prefix: "nex/referee/",
        protocols: &[proto::matchmaking::matchmake_referee::ID],
        entries: |state, listing| state.referee.list(listing),
        take: |state, key, value| state.referee.take(key, value),
        owner: |_, _| None,
    },
];

fn settle_part(hub: &Hub, state: &State, prefix: &str, writer: u64) {
    for part in PARTS.iter().filter(|p| p.prefix == prefix) {
        let mut listing = Listing {
            state,
            prefix: part.prefix,
            entries: Entries::new(),
        };
        (part.entries)(state, &mut listing);
        hub.npln
            .keeper
            .settle(part.prefix, listing.entries, state.account_of(writer));
    }
}

pub fn settle(hub: &Hub, state: &State, protocol: u16, writer: u64) {
    for part in PARTS.iter().filter(|p| p.protocols.contains(&protocol)) {
        settle_part(hub, state, part.prefix, writer);
    }
}

pub fn take(hub: &Hub, record: &Record) -> bool {
    let mut state = crate::sync::lock(&hub.state);
    let taken = PARTS.iter().find_map(|part| {
        let rest = record.key.strip_prefix(part.prefix)?;
        (part.take)(&mut state, rest, record.value.as_deref())?;
        if let Some(pid) = (part.owner)(&state, rest) {
            state.accounts.entry(pid).or_insert(record.account);
        }
        Some(())
    });
    let own = record.key.strip_prefix(super::described::PREFIX);
    let taken = taken.or_else(|| {
        let described = &hub.title.described;
        let maker = described.take(&mut state, own?, record.value.as_deref())?;
        if let Some(pid) = maker {
            state.accounts.entry(pid).or_insert(record.account);
        }
        Some(())
    });
    if taken.is_some() {
        hub.npln.keeper.remember(record);
    }
    taken.is_some()
}

pub fn hex_u64(text: &str) -> Option<u64> {
    u64::from_str_radix(text, 16).ok()
}

pub fn hex_u32(text: &str) -> Option<u32> {
    u32::from_str_radix(text, 16).ok()
}
