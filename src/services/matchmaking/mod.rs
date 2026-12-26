mod extension;
mod gatherings;
mod search;

use std::collections::BTreeMap;

use log::info;

use super::State;
use super::notify::{self, event};
use crate::nex::proto::matchmaking::{Gathering, MatchmakeSession, PersistentGathering};
use crate::nex::result;
use crate::nex::types::{datetime_now, now_unix};
use crate::nex::wire::{AnyData, Variant};

pub const FLAG_PERSISTENT: u32 = 0x1;
pub const FLAG_MIGRATE_OWNER: u32 = 0x10;
pub const FLAG_ALLOW_NO_PARTICIPANT: u32 = 0x80;
pub const FLAG_NOTIFY_ALL: u32 = 0x400;
pub const FLAG_NOTIFY_ALL_REPRODUCIBLY: u32 = 0x800;

#[derive(Debug, Clone)]
pub enum Kind {
    Plain,
    Session(Box<MatchmakeSession>),
    Community(Box<PersistentGathering>),
}

#[derive(Debug, Clone)]
pub struct Invited {
    pub guest: u64,
    pub message: String,
}

#[derive(Debug, Clone)]
pub struct Held {
    pub base: Gathering,
    pub kind: Kind,
    pub participants: Vec<u64>,
    pub urls: Vec<String>,
    pub system_password: String,
    pub awaiting_open: bool,
    pub invited: Vec<Invited>,
    pub stats: BTreeMap<u64, (u32, Vec<f32>)>,
}

impl Held {
    pub fn of(data: &AnyData) -> Result<Self, u32> {
        let kind = if let Some(session) = data.get::<MatchmakeSession>() {
            Kind::Session(Box::new(session))
        } else if let Some(community) = data.get::<PersistentGathering>() {
            Kind::Community(Box::new(community))
        } else if data.get::<Gathering>().is_some() {
            Kind::Plain
        } else {
            return Err(result::INVALID_ARGUMENT);
        };
        Ok(Self::new(kind, data.get::<Gathering>()))
    }

    pub fn session(session: MatchmakeSession) -> Self {
        Self::new(Kind::Session(Box::new(session)), None)
    }

    pub fn community(community: PersistentGathering) -> Self {
        Self::new(Kind::Community(Box::new(community)), None)
    }

    fn new(mut kind: Kind, plain: Option<Gathering>) -> Self {
        let base = match &mut kind {
            Kind::Plain => plain.unwrap_or_default(),
            Kind::Session(s) => std::mem::take(&mut s.base),
            Kind::Community(c) => std::mem::take(&mut c.base),
        };
        Self {
            base,
            kind,
            participants: Vec::new(),
            urls: Vec::new(),
            system_password: String::new(),
            awaiting_open: false,
            invited: Vec::new(),
            stats: BTreeMap::new(),
        }
    }

    pub fn as_session(&self) -> Option<&MatchmakeSession> {
        match &self.kind {
            Kind::Session(s) => Some(s),
            _ => None,
        }
    }

    pub fn as_session_mut(&mut self) -> Option<&mut MatchmakeSession> {
        match &mut self.kind {
            Kind::Session(s) => Some(s),
            _ => None,
        }
    }

    pub fn is_community(&self) -> bool {
        matches!(self.kind, Kind::Community(_))
    }

    pub fn has_room_for(&self, joining: usize) -> bool {
        self.base.max_participants == 0
            || self.participants.len() + joining <= self.base.max_participants as usize
    }

    pub fn open_to_searches(&self) -> bool {
        self.as_session()
            .is_some_and(|s| s.open_participation || self.awaiting_open)
    }

    pub fn set_participation(&mut self, open: bool) {
        if let Some(s) = self.as_session_mut() {
            s.open_participation = open;
        }
        self.awaiting_open = false;
    }

    pub fn to_session(&self) -> Option<MatchmakeSession> {
        let mut s = self.as_session()?.clone();
        s.base = self.base.clone();
        s.num_participants = self.participants.len() as u32;
        s.system_password_enabled = !self.system_password.is_empty();
        Some(s)
    }

    pub fn to_community(&self, sessions: u32) -> Option<PersistentGathering> {
        let Kind::Community(c) = &self.kind else {
            return None;
        };
        let mut c = (**c).clone();
        c.base = self.base.clone();
        c.matchmake_session_count = sessions;
        c.num_participants = self.participants.len() as u32;
        Some(c)
    }
}

#[derive(Default)]
pub struct Gatherings {
    pub store: BTreeMap<u32, Held>,
    next_id: u32,
    pub notification_data: BTreeMap<(u64, u32), crate::nex::proto::notification::NotificationEvent>,
    pub block_lists: BTreeMap<u64, Vec<u64>>,
    pub deletions: Vec<crate::nex::proto::matchmaking::DeletionEntry>,
}

impl Gatherings {
    pub fn sessions(&self) -> impl Iterator<Item = &[u64]> {
        self.store
            .values()
            .filter(|g| g.as_session().is_some())
            .map(|g| g.participants.as_slice())
    }

    pub fn register(&mut self, mut g: Held, owner: u64) -> u32 {
        self.next_id += 1;
        g.base.id = self.next_id;
        g.base.owner = owner;
        g.base.host = owner;
        g.participants.clear();
        if let Some(s) = g.as_session_mut() {
            s.session_key = rand::random::<[u8; 32]>().to_vec();
            s.started_time = datetime_now();
            info!(
                "opens gathering {}: mode {} attributes {:?}",
                self.next_id, s.game_mode, s.attribs
            );
        }
        self.store.insert(self.next_id, g);
        self.next_id
    }

    pub fn sessions_in(&self, community: u32) -> u32 {
        self.store
            .values()
            .filter(|g| g.as_session().is_some_and(|s| s.refer_gid == community))
            .count() as u32
    }

    pub fn get(&self, gid: u32) -> Result<&Held, u32> {
        self.store.get(&gid).ok_or(result::SESSION_VOID)
    }

    pub fn member_mut(&mut self, gid: u32, caller: u64) -> Result<&mut Held, u32> {
        let g = self.store.get_mut(&gid).ok_or(result::SESSION_VOID)?;
        if g.base.owner != caller && !g.participants.contains(&caller) {
            return Err(result::NOT_PARTICIPATED);
        }
        Ok(g)
    }

    pub fn session(&self, gid: u32) -> Result<MatchmakeSession, u32> {
        self.get(gid)?.to_session().ok_or(result::SESSION_VOID)
    }

    pub fn any(&self, g: &Held) -> AnyData {
        match &g.kind {
            Kind::Plain => AnyData::of(&g.base),
            Kind::Session(_) => AnyData::of(&g.to_session().unwrap_or_default()),
            Kind::Community(_) => AnyData::of(
                &g.to_community(self.sessions_in(g.base.id))
                    .unwrap_or_default(),
            ),
        }
    }

    pub fn session_key(&self, gid: u32) -> Vec<u8> {
        self.store
            .get(&gid)
            .and_then(|g| g.as_session())
            .map(|s| s.session_key.clone())
            .unwrap_or_default()
    }
}

fn stamp() -> String {
    now_unix().saturating_mul(1_000_000).to_string()
}

pub fn join(
    state: &mut State,
    gid: u32,
    caller: u64,
    extra: &[u64],
    message: &str,
) -> Result<(), u32> {
    let g = state
        .gatherings
        .store
        .get_mut(&gid)
        .ok_or(result::SESSION_VOID)?;
    let mut new = Vec::new();
    for pid in std::iter::once(&caller).chain(extra) {
        if !g.participants.contains(pid) && !new.contains(pid) {
            new.push(*pid);
        }
    }
    if !g.has_room_for(new.len()) {
        return Err(result::SESSION_FULL);
    }
    let old = g.participants.clone();
    g.participants.extend(&new);
    g.invited.retain(|i| !new.contains(&i.guest));
    let (owner, flags, participants) = (g.base.owner, g.base.flags, g.participants.clone());
    let is_session = g.as_session().is_some();
    info!(
        "player {caller:#x} joined gathering {gid} ({} players)",
        participants.len()
    );
    let all = flags & (FLAG_NOTIFY_ALL | FLAG_NOTIFY_ALL_REPRODUCIBLY) != 0;
    let targets = if all {
        participants.clone()
    } else {
        vec![owner]
    };
    for p in new.iter().filter(|p| **p != caller) {
        let added = notify::event(caller, event::ADDED_TO_GATHERING, gid as u64, *p, "");
        notify::send(state, &[*p], &added);
    }
    let count = participants.len() as u64;
    if is_session {
        for p in &new {
            hand_over(state, gid, *p);
        }
    }
    for p in &new {
        if all || caller != owner {
            let mut joined = notify::event(caller, event::PARTICIPATE, gid as u64, *p, message);
            joined.param3 = count;
            notify::send(state, &targets, &joined);
        }
        if flags & FLAG_NOTIFY_ALL_REPRODUCIBLY != 0 {
            for o in &old {
                let mut there = notify::event(caller, event::PARTICIPATE, gid as u64, *o, message);
                there.param3 = count;
                notify::send(state, &[*p], &there);
            }
        }
    }
    Ok(())
}

fn hand_over(state: &mut State, gid: u32, pid: u64) {
    if let Some((url, token)) = state.eagle.ticket(gid, pid) {
        let mut ready = notify::event(notify::RENDEZ_VOUS, event::RELAY_READY, gid as u64, 0, "");
        ready.revision = 1;
        ready.map = vec![
            ("url".into(), Variant::Text(url)),
            ("token".into(), Variant::Text(token)),
        ];
        notify::send(state, &[pid], &ready);
    }
}

pub fn unregister(state: &mut State, gid: u32, by: u64) {
    if let Some(g) = state.gatherings.store.remove(&gid) {
        info!("gathering {gid} closed");
        state.eagle.closed(gid);
        let others: Vec<u64> = g
            .participants
            .iter()
            .copied()
            .filter(|p| *p != by)
            .collect();
        let gone = notify::event(by, event::GATHERING_UNREGISTERED, gid as u64, 0, "");
        notify::send(state, &others, &gone);
    }
}

pub fn change_owner(state: &mut State, gid: u32, from: u64, to: u64) {
    let Some(g) = state.gatherings.store.get_mut(&gid) else {
        return;
    };
    g.base.owner = to;
    let participants = g.participants.clone();
    let changed = notify::event(from, event::OWNERSHIP_CHANGED, gid as u64, to, &stamp());
    notify::send(state, &participants, &changed);
}

pub fn change_host(state: &mut State, gid: u32, by: u64, to: u64) {
    let Some(g) = state.gatherings.store.get_mut(&gid) else {
        return;
    };
    g.base.host = to;
    let participants = g.participants.clone();
    let changed = notify::event(by, event::HOST_CHANGED, gid as u64, 0, "");
    notify::send(state, &participants, &changed);
}

pub fn leave(state: &mut State, gid: u32, pid: u64, kind: u32, message: &str) {
    let Some(g) = state.gatherings.store.get_mut(&gid) else {
        return;
    };
    if !g.participants.contains(&pid) {
        return;
    }
    g.participants.retain(|p| *p != pid);
    let (owner, host, flags) = (g.base.owner, g.base.host, g.base.flags);
    let participants = g.participants.clone();
    info!(
        "player {pid:#x} left gathering {gid} ({} left)",
        participants.len()
    );
    let is_community = g.is_community();
    state.eagle.left(gid, pid);
    if flags & (FLAG_PERSISTENT | FLAG_ALLOW_NO_PARTICIPANT) != 0 || is_community {
        return;
    }
    if participants.is_empty() {
        unregister(state, gid, pid);
        return;
    }
    let mut owner = owner;
    if pid == owner {
        if flags & FLAG_MIGRATE_OWNER == 0 {
            unregister(state, gid, pid);
            return;
        }
        owner = participants[0];
        change_owner(state, gid, pid, owner);
    }
    if pid == host {
        change_host(state, gid, pid, owner);
    }
    let all = flags & (FLAG_NOTIFY_ALL | FLAG_NOTIFY_ALL_REPRODUCIBLY) != 0;
    let targets = if all { participants } else { vec![owner] };
    let left = notify::event(pid, kind, gid as u64, pid, message);
    notify::send(state, &targets, &left);
}

pub fn leave_all(state: &mut State, pid: u64) {
    let gids: Vec<u32> = state
        .gatherings
        .store
        .values()
        .filter(|g| g.participants.contains(&pid))
        .map(|g| g.base.id)
        .collect();
    for gid in gids {
        leave(state, gid, pid, event::DISCONNECT, "");
    }
}

pub fn host_urls(state: &State, gid: u32) -> Result<Vec<String>, u32> {
    let g = state.gatherings.get(gid)?;
    if !g.urls.is_empty() {
        return Ok(g.urls.clone());
    }
    Ok(urls_of(state, g.base.host))
}

pub fn urls_of(state: &State, pid: u64) -> Vec<String> {
    state
        .clients
        .values()
        .find(|c| c.pid == pid)
        .map(|c| c.urls.iter().map(ToString::to_string).collect())
        .unwrap_or_default()
}

pub fn check_passwords(g: &Held, user: &str, system: &str) -> Result<(), u32> {
    let Some(s) = g.as_session() else {
        return Ok(());
    };
    if s.user_password_enabled && s.user_password != user {
        return Err(result::INVALID_PASSWORD);
    }
    if !g.system_password.is_empty() && g.system_password != system {
        return Err(result::INVALID_PASSWORD);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::search::find_or_create;
    use super::*;
    use crate::nex::proto::matchmaking::MatchmakeSessionSearchCriteria;

    fn session(max: u16) -> Held {
        let mut s = MatchmakeSession::default();
        s.base.max_participants = max;
        Held::session(s)
    }

    #[test]
    fn players_sharing_a_session_are_matched_by_account() {
        let mut state = State::default();
        state.accounts.extend([(11, 0xa1), (22, 0xb2), (33, 0xc3)]);
        let community = state
            .gatherings
            .register(Held::community(PersistentGathering::default()), 11);
        let shared = state.gatherings.register(session(0), 11);
        let alone = state.gatherings.register(session(0), 33);
        for (gid, pid) in [(community, 11), (community, 33), (shared, 11), (alone, 33)] {
            join(&mut state, gid, pid, &[], "").unwrap();
        }
        assert!(state.matched_accounts().is_empty());
        join(&mut state, shared, 22, &[], "").unwrap();
        assert_eq!(
            state.matched_accounts().into_iter().collect::<Vec<_>>(),
            [0xa1, 0xb2]
        );
    }

    #[test]
    fn a_search_finds_a_session_another_search_made_before_its_owner_opens_it() {
        let mut state = State::default();
        let closed = || {
            let mut g = session(2);
            g.set_participation(false);
            g
        };
        let criteria = [MatchmakeSessionSearchCriteria::default()];
        let first = find_or_create(&mut state, 11, closed(), &criteria, "", &[]).unwrap();
        let browse = MatchmakeSessionSearchCriteria {
            exclude_locked: true,
            ..Default::default()
        };
        assert!(search::matches(
            &browse,
            false,
            state.gatherings.get(first).unwrap()
        ));
        let second = find_or_create(&mut state, 22, closed(), &criteria, "", &[]).unwrap();
        assert_eq!(first, second);

        let third = find_or_create(&mut state, 33, closed(), &[], "", &[]).unwrap();
        assert_ne!(third, first);
        state
            .gatherings
            .member_mut(third, 33)
            .unwrap()
            .set_participation(false);
        assert!(!search::matches(
            &browse,
            false,
            state.gatherings.get(third).unwrap()
        ));
        let fourth = find_or_create(&mut state, 44, closed(), &[], "", &[]).unwrap();
        assert_ne!(fourth, third);
    }
}
