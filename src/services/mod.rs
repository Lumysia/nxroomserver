mod auth;
mod datastore;
mod described;
mod house;
pub mod matchmaking;
mod messaging;
mod misc;
mod nat;
mod notify;
mod ranking;
mod ranking2;
mod records;
mod referee;
mod secure;
mod subscriber;
#[cfg(test)]
mod tests;
mod title;
mod utility;

use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::Arc;

use log::info;
use tokio::sync::mpsc;

use crate::nex::proto;
use crate::nex::result;
use crate::nex::stream::{DecodeError, Names, Reader, Writer};
use crate::nex::types::StationUrl;
use crate::server::{AUTH_PORT, Hub, Push};

pub use auth::player_id;
pub use datastore::OBJECT_PATH;
pub use matchmaking::Gatherings;
pub use ranking::Score as RankingScore;
pub use records::take;
pub use title::Title;

pub const RANKING_SCORES: &str = "nex/ranking/scores/";
pub const RANKING2_SCORES: &str = "nex/ranking2/scores/";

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
    pub accounts: HashMap<u64, u64>,
    pub friends: HashMap<u64, HashSet<u64>>,
    pub ranking: ranking::Boards,
    pub ranking2: ranking2::Boards,
    pub datastore: datastore::Store,
    pub messaging: messaging::Mailboxes,
    pub referee: referee::Rounds,
    pub utility: utility::UniqueIds,
    pub misc: misc::Misc,
    pub subscriber: subscriber::Board,
    pub own: crate::blocks::plans::Shelf,
    pub eagle: crate::eagle::Rooms,
}

impl State {
    pub fn cid_of(&self, pid: u64) -> Option<u32> {
        self.clients
            .iter()
            .find(|(_, c)| c.pid == pid)
            .map(|(cid, _)| *cid)
    }

    pub fn account_of(&self, pid: u64) -> Option<u64> {
        self.accounts.get(&pid).copied()
    }

    pub fn person(&self, id: u64) -> u64 {
        self.account_of(id).unwrap_or(id)
    }

    pub fn names(&self, me: u64) -> Names {
        let mut names = Names::new();
        let here: HashSet<u64> = self.clients.values().map(|c| c.pid).collect();
        let rank = |pid: u64| (pid == me, here.contains(&pid), pid);
        for (&pid, account) in &self.accounts {
            if self.accounts.contains_key(account) {
                continue;
            }
            let named = names.entry(*account).or_insert(pid);
            *named = std::cmp::max_by_key(*named, pid, |pid| rank(*pid));
        }
        names
    }

    pub fn players(&self) -> Vec<u64> {
        let mut pids: Vec<u64> = self.clients.values().map(|c| c.pid).collect();
        pids.sort_unstable();
        pids.dedup();
        pids
    }

    pub fn push(&self, pid: u64, protocol: u16, method: u32, body: &[u8]) {
        for client in self.clients.values().filter(|c| c.pid == pid) {
            let _ = client.push.send(Push::Call {
                protocol,
                method,
                body: body.to_vec(),
            });
        }
    }

    pub fn matched_accounts(&self) -> BTreeSet<u64> {
        self.gatherings
            .sessions()
            .filter(|players| players.len() > 1)
            .flatten()
            .filter_map(|pid| self.account_of(*pid))
            .collect()
    }
}

pub struct Call<'a> {
    pub hub: &'a Hub,
    pub state: &'a mut State,
    pub me: u64,
    pub cid: u32,
}

impl Call<'_> {
    fn holder_among(&self, id: u64, holders: impl IntoIterator<Item = u64>) -> u64 {
        if id == 0 || id == self.me {
            return self.me;
        }
        let person = self.state.person(id);
        let mut other = None;
        for holder in holders {
            if holder == id {
                return id;
            }
            if other.is_none() && self.state.person(holder) == person {
                other = Some(holder);
            }
        }
        other.unwrap_or(id)
    }

    fn only(&self) -> Option<u64> {
        let account = self.state.account_of(self.me);
        self.hub.npln.own_only.contains(account).then_some(self.me)
    }
}

pub type Outcome = Result<Vec<u8>, u32>;
pub type Handled = Result<(), u32>;

impl From<DecodeError> for u32 {
    fn from(_: DecodeError) -> u32 {
        result::INVALID_ARGUMENT
    }
}

pub struct Served {
    pub id: u16,
    pub name: &'static str,
    pub method_name: fn(u32) -> Option<&'static str>,
    pub dispatch: fn(&mut Call, u32, &mut Reader, &mut Writer) -> Option<Handled>,
}

macro_rules! serve {
    ($($file:ident :: $protocol:ident),* $(,)?) => {
        &[$(crate::services::Served {
            id: crate::nex::proto::$file::$protocol::ID,
            name: crate::nex::proto::$file::$protocol::NAME,
            method_name: crate::nex::proto::$file::$protocol::method_name,
            dispatch: |call, method, r, w| {
                crate::nex::proto::$file::$protocol::dispatch(call, method, r, w)
            },
        }),*]
    };
}

const COMMON: &[Served] = serve![
    secure::secure_connection,
    nattraversal::nat_traversal,
    health::health,
    monitoring::monitoring,
    matchmaking::match_making,
    matchmaking::match_making_ext,
    matchmaking::matchmake_extension,
    matchmaking::matchmake_referee,
    messaging::messaging,
    messaging::message_delivery,
    account::account,
    utility::utility,
    ranking::ranking,
    ranking2::ranking2,
    datastore::data_store,
    debug::debug,
    remotelog::remote_log_device,
    screening::screening,
    aauser::aa_user,
    subscriber::subscriber,
];

const HOUSE: &[Served] = serve![house::house];

fn served(protocol: u16) -> impl Iterator<Item = &'static Served> {
    COMMON.iter().filter(move |s| s.id == protocol)
}

fn describe(title: &Title, port: u8, protocol: u16, method: u32) -> String {
    use proto::authentication::authentication_nx as login;
    if port == AUTH_PORT && protocol == login::ID {
        return match login::method_name(method) {
            Some(name) => format!("Authentication.{name}"),
            None => format!("Authentication.{method}"),
        };
    }
    let served = served(protocol).next();
    let own = title.described.method_name(protocol, method);
    own.or_else(|| served.map(|s| spoken(s, method)))
        .unwrap_or_else(|| format!("{protocol}.{method}"))
}

fn spoken(served: &Served, method: u32) -> String {
    let name = (served.method_name)(method).map(str::to_string);
    let name = name.unwrap_or_else(|| method.to_string());
    format!("{}.{name}", served.name)
}

fn general(call: &mut Call, protocol: u16, method: u32, r: &mut Reader, w: &mut Writer) -> Handled {
    served(protocol)
        .chain(HOUSE.iter().filter(|s| s.id == protocol))
        .find_map(|s| (s.dispatch)(call, method, r, w))
        .unwrap_or(Err(result::NOT_IMPLEMENTED))
}

fn answer(call: &mut Call, protocol: u16, method: u32, r: &mut Reader, w: &mut Writer) -> Handled {
    if HOUSE.iter().any(|s| s.id == protocol) {
        return Err(result::NOT_IMPLEMENTED);
    }
    described::answer(call, protocol, method, r, w)
        .unwrap_or_else(|| general(call, protocol, method, r, w))
}

pub fn call(
    hub: &Arc<Hub>,
    caller: &Caller,
    port: u8,
    protocol: u16,
    method: u32,
    body: &[u8],
) -> Outcome {
    let mut w = Writer::new();
    let outcome = if port == AUTH_PORT {
        proto::authentication::authentication_nx::dispatch(
            &mut auth::Login { hub },
            method,
            &mut Reader::new(body),
            &mut w,
        )
        .filter(|_| protocol == proto::authentication::authentication_nx::ID)
        .unwrap_or(Err(result::ACCESS_DENIED))
    } else {
        let mut state = crate::sync::lock(&hub.state);
        let names = state.names(caller.pid);
        let mut r = Reader::naming(body, &names);
        let mut call = Call {
            hub,
            state: &mut state,
            me: caller.pid,
            cid: caller.cid,
        };
        let outcome = answer(&mut call, protocol, method, &mut r, &mut w);
        records::settle(hub, &state, protocol, caller.pid);
        outcome
    };
    let name = describe(&hub.title, port, protocol, method);
    match &outcome {
        Ok(()) => {
            info!("{:#x} {name} ok", caller.pid);
            hub.calls.note(&name, "ok");
        }
        Err(code) => {
            info!(
                "{:#x} {name} -> {code:#x} ({} bytes in)",
                caller.pid,
                body.len()
            );
            hub.calls.note(&name, &format!("{code:#x}"));
        }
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
        matchmaking::leave_all(&mut state, pid);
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
        matchmaking::leave_all(&mut state, client.pid);
    }
}
