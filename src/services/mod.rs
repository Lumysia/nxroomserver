mod auth;
mod gathering;
mod matchmaking;
mod nat;
mod records;
mod secure;
mod utility;

use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;

use log::info;
use tokio::sync::mpsc;

use crate::nex::result;
use crate::nex::stream::{DecodeError, Reader, Writer};
use crate::nex::types::StationUrl;
use crate::server::{AUTH_PORT, Hub, Push};

pub use auth::player_id;
pub use matchmaking::Gatherings;
pub use records::take;

pub mod protocol {
    pub const NAT_TRAVERSAL: u16 = 3;
    pub const TICKET_GRANTING: u16 = 10;
    pub const SECURE_CONNECTION: u16 = 11;
    pub const NOTIFICATIONS: u16 = 14;
    pub const HEALTH: u16 = 18;
    pub const MATCH_MAKING: u16 = 21;
    pub const MESSAGING: u16 = 23;
    pub const ACCOUNT_MANAGEMENT: u16 = 25;
    pub const MATCH_MAKING_EXT: u16 = 50;
    pub const MATCHMAKE_EXTENSION: u16 = 109;
    pub const UTILITY: u16 = 110;
    pub const RANKING: u16 = 112;
    pub const DATA_STORE: u16 = 115;
    pub const SUBSCRIBER: u16 = 121;
    pub const RANKING2: u16 = 122;
}

pub struct Caller {
    pub pid: u64,
    pub cid: u32,
}

pub struct Client {
    pub pid: u64,
    pub push: mpsc::UnboundedSender<Push>,
    pub urls: Vec<StationUrl>,
}

#[derive(Default)]
pub struct State {
    pub clients: HashMap<u32, Client>,
    pub gatherings: Gatherings,
    pub records: records::Records,
    pub accounts: HashMap<u64, u64>,
}

impl State {
    pub fn cid_of(&self, pid: u64) -> Option<u32> {
        self.clients
            .iter()
            .find(|(_, c)| c.pid == pid)
            .map(|(cid, _)| *cid)
    }

    pub fn matched_accounts(&self) -> BTreeSet<u64> {
        let account_of: HashMap<u64, u64> = self.accounts.iter().map(|(a, p)| (*p, *a)).collect();
        self.gatherings
            .sessions()
            .filter(|players| players.len() > 1)
            .flatten()
            .filter_map(|pid| account_of.get(pid).copied())
            .collect()
    }
}

pub type Outcome = Result<Vec<u8>, u32>;

impl From<DecodeError> for u32 {
    fn from(_: DecodeError) -> u32 {
        result::INVALID_ARGUMENT
    }
}

pub fn call(
    hub: &Arc<Hub>,
    caller: &Caller,
    port: u8,
    protocol: u16,
    method: u32,
    body: &[u8],
) -> Outcome {
    let mut r = Reader::new(body);
    let mut w = Writer::new();
    let outcome = if port == AUTH_PORT {
        match protocol {
            protocol::TICKET_GRANTING => auth::call(hub, method, &mut r, &mut w),
            _ => Err(result::ACCESS_DENIED),
        }
    } else {
        match protocol {
            protocol::SECURE_CONNECTION => secure::call(hub, caller, method, &mut r, &mut w),
            protocol::NAT_TRAVERSAL => nat::call(hub, caller, method, &mut r, &mut w),
            protocol::MATCH_MAKING | protocol::MATCH_MAKING_EXT | protocol::MATCHMAKE_EXTENSION => {
                matchmaking::call(hub, caller, protocol, method, &mut r, &mut w)
            }
            protocol::UTILITY => utility::call(hub, caller, method, &mut r, &mut w),
            protocol::RANKING | protocol::RANKING2 | protocol::DATA_STORE | protocol::HEALTH => {
                records::call(hub, caller, protocol, method, &mut r, &mut w)
            }
            _ => Err(result::NOT_IMPLEMENTED),
        }
    };
    match &outcome {
        Ok(()) => info!("{:#x} {protocol}.{method} ok", caller.pid),
        Err(code) => info!(
            "{:#x} {protocol}.{method} -> {code:#x} ({} bytes in)",
            caller.pid,
            body.len()
        ),
    }
    outcome.map(|()| w.into_bytes())
}

pub fn connected(hub: &Hub, cid: u32, pid: u64, push: mpsc::UnboundedSender<Push>) {
    let mut state = crate::sync::lock(&hub.state);
    let stale: Vec<u32> = state
        .clients
        .iter()
        .filter(|(_, c)| c.pid == pid)
        .map(|(cid, _)| *cid)
        .collect();
    for old in stale {
        if let Some(client) = state.clients.remove(&old) {
            let _ = client.push.send(Push::Close);
        }
        matchmaking::leave_all(hub, &mut state, pid);
    }
    state.clients.insert(
        cid,
        Client {
            pid,
            push,
            urls: Vec::new(),
        },
    );
}

pub fn disconnected(hub: &Hub, cid: u32) {
    let mut state = crate::sync::lock(&hub.state);
    if let Some(client) = state.clients.remove(&cid) {
        info!("player {:#x} disconnected", client.pid);
        matchmaking::leave_all(hub, &mut state, client.pid);
    }
}

pub type Handled = Result<(), u32>;
