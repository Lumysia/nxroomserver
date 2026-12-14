use log::info;

use super::gathering::{
    self, FLAG_ALLOW_NO_PARTICIPANT, FLAG_MIGRATE_OWNER, FLAG_NOTIFY_ALL,
    FLAG_NOTIFY_ALL_REPRODUCIBLY, FLAG_PERSISTENT, Gathering, Kind, SearchCriteria, Session, Store,
};
use super::{Caller, Handled, State, protocol};
use crate::nex::result;
use crate::nex::stream::{Reader, Writer};
use crate::nex::types::datetime_now;
use crate::server::{Hub, Push};

#[derive(Default)]
pub struct Gatherings {
    store: Store,
    next_id: u32,
}

mod event {
    pub const PARTICIPATE: u32 = 3001;
    pub const DISCONNECT: u32 = 3007;
    pub const END_PARTICIPATION: u32 = 3008;
    pub const OWNERSHIP_CHANGED: u32 = 4000;
    pub const UNREGISTERED: u32 = 109000;
    pub const HOST_CHANGED: u32 = 110000;
    pub const SYSTEM_PASSWORD_SET: u32 = 120000;
    pub const SYSTEM_PASSWORD_CLEARED: u32 = 121000;
    pub const ADDED_TO_GATHERING: u32 = 122000;
}

struct Event<'a> {
    source: u64,
    kind: u32,
    param1: u64,
    param2: u64,
    text: &'a str,
    param3: u64,
}

fn notify(state: &State, targets: &[u64], e: &Event) {
    let mut body = Writer::new();
    body.structure(0, |w| {
        w.pid(e.source)
            .u32(e.kind)
            .u64(e.param1)
            .u64(e.param2)
            .string(e.text)
            .u64(e.param3);
    });
    for pid in dedup(targets) {
        if let Some(client) = state.clients.values().find(|c| c.pid == pid) {
            let _ = client.push.send(Push::Call {
                protocol: protocol::NOTIFICATIONS,
                method: 1,
                body: body.bytes.clone(),
            });
        }
    }
}

fn dedup(pids: &[u64]) -> Vec<u64> {
    let mut out: Vec<u64> = Vec::new();
    for p in pids {
        if !out.contains(p) {
            out.push(*p);
        }
    }
    out
}

impl Gatherings {
    pub fn sessions(&self) -> impl Iterator<Item = &[u64]> {
        self.store
            .values()
            .filter(|g| g.session().is_some())
            .map(|g| g.participants.as_slice())
    }

    fn register(&mut self, mut g: Gathering, owner: u64) -> u32 {
        self.next_id += 1;
        g.id = self.next_id;
        g.owner = owner;
        g.host = owner;
        g.participants.clear();
        if let Some(s) = g.session_mut() {
            s.session_key = rand::random::<[u8; 32]>().to_vec();
            s.started_time = datetime_now();
        }
        self.store.insert(g.id, g);
        self.next_id
    }

    fn sessions_in(&self, community: u32) -> u32 {
        self.store
            .values()
            .filter(|g| g.session().is_some_and(|s| s.refer_gid == community))
            .count() as u32
    }

    fn write(&self, g: &Gathering, w: &mut Writer) {
        g.write(w, self.sessions_in(g.id));
    }

    fn write_any(&self, g: &Gathering, w: &mut Writer) {
        g.write_any(w, self.sessions_in(g.id));
    }
}

fn join(state: &mut State, gid: u32, caller: u64, extra: &[u64], message: &str) -> Result<(), u32> {
    let g = state
        .gatherings
        .store
        .get_mut(&gid)
        .ok_or(result::SESSION_VOID)?;
    let mut new = Vec::new();
    if !g.participants.contains(&caller) {
        new.push(caller);
    }
    new.extend(
        extra
            .iter()
            .copied()
            .filter(|p| !g.participants.contains(p)),
    );
    if g.max_participants != 0 && g.participants.len() + new.len() > g.max_participants as usize {
        return Err(result::SESSION_FULL);
    }
    let old = g.participants.clone();
    g.participants.extend(&new);
    let (owner, flags, participants) = (g.owner, g.flags, g.participants.clone());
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
        notify(
            state,
            &[*p],
            &Event {
                source: caller,
                kind: event::ADDED_TO_GATHERING,
                param1: gid as u64,
                param2: *p,
                text: "",
                param3: 0,
            },
        );
    }
    for p in &new {
        if all || caller != owner {
            notify(
                state,
                &targets,
                &Event {
                    source: caller,
                    kind: event::PARTICIPATE,
                    param1: gid as u64,
                    param2: *p,
                    text: message,
                    param3: participants.len() as u64,
                },
            );
        }
        if flags & FLAG_NOTIFY_ALL_REPRODUCIBLY != 0 {
            for o in dedup(&old) {
                notify(
                    state,
                    &[*p],
                    &Event {
                        source: caller,
                        kind: event::PARTICIPATE,
                        param1: gid as u64,
                        param2: o,
                        text: message,
                        param3: participants.len() as u64,
                    },
                );
            }
        }
    }
    Ok(())
}

fn unregister(state: &mut State, gid: u32, by: u64) {
    if let Some(g) = state.gatherings.store.remove(&gid) {
        info!("gathering {gid} closed");
        let others: Vec<u64> = g
            .participants
            .iter()
            .copied()
            .filter(|p| *p != by)
            .collect();
        notify(
            state,
            &others,
            &Event {
                source: by,
                kind: event::UNREGISTERED,
                param1: gid as u64,
                param2: 0,
                text: "",
                param3: 0,
            },
        );
    }
}

fn leave(state: &mut State, gid: u32, pid: u64, kind: u32, message: &str) {
    let Some(g) = state.gatherings.store.get_mut(&gid) else {
        return;
    };
    if !g.participants.contains(&pid) {
        return;
    }
    g.participants.retain(|p| *p != pid);
    let (owner, host, flags, participants) = (g.owner, g.host, g.flags, g.participants.clone());
    info!(
        "player {pid:#x} left gathering {gid} ({} left)",
        participants.len()
    );
    if flags & (FLAG_PERSISTENT | FLAG_ALLOW_NO_PARTICIPANT) != 0
        || matches!(g.kind, Kind::Community(_))
    {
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
        state.gatherings.store.get_mut(&gid).unwrap().owner = owner;
        let stamp = crate::nex::types::now_unix()
            .saturating_mul(1_000_000)
            .to_string();
        notify(
            state,
            &participants,
            &Event {
                source: pid,
                kind: event::OWNERSHIP_CHANGED,
                param1: gid as u64,
                param2: owner,
                text: &stamp,
                param3: 0,
            },
        );
    }
    if pid == host {
        state.gatherings.store.get_mut(&gid).unwrap().host = owner;
        notify(
            state,
            &participants,
            &Event {
                source: pid,
                kind: event::HOST_CHANGED,
                param1: gid as u64,
                param2: 0,
                text: "",
                param3: 0,
            },
        );
    }
    let all = flags & (FLAG_NOTIFY_ALL | FLAG_NOTIFY_ALL_REPRODUCIBLY) != 0;
    let targets = if all { participants } else { vec![owner] };
    notify(
        state,
        &targets,
        &Event {
            source: pid,
            kind,
            param1: gid as u64,
            param2: pid,
            text: message,
            param3: 0,
        },
    );
}

pub fn leave_all(_hub: &Hub, state: &mut State, pid: u64) {
    let gids: Vec<u32> = state
        .gatherings
        .store
        .values()
        .filter(|g| g.participants.contains(&pid))
        .map(|g| g.id)
        .collect();
    for gid in gids {
        leave(state, gid, pid, event::DISCONNECT, "");
    }
}

fn find_or_create(
    state: &mut State,
    caller: u64,
    wanted: Gathering,
    criteria: &[SearchCriteria],
    message: &str,
    extra: &[u64],
) -> Result<u32, u32> {
    let template = wanted.session().cloned().unwrap_or_default();
    let found = state.gatherings.store.values().find(|g| {
        let vacancy = 1 + extra.len();
        let fits = g.max_participants == 0
            || g.participants.len() + vacancy <= g.max_participants as usize;
        fits && if criteria.is_empty() {
            g.session().is_some_and(|s| {
                s.game_mode == template.game_mode
                    && s.matchmake_system == template.matchmake_system
                    && s.open_to_automatch()
                    && s.system_password.is_empty()
                    && !s.user_password_enabled
            })
        } else {
            criteria.iter().any(|c| c.clone().auto().matches(g))
        }
    });
    let gid = match found {
        Some(g) => g.id,
        None => {
            let mut wanted = wanted;
            if let Some(s) = wanted.session_mut() {
                s.awaiting_open = !s.open_participation;
            }
            state.gatherings.register(wanted, caller)
        }
    };
    join(state, gid, caller, extra, message)?;
    Ok(gid)
}

fn session_key(state: &State, gid: u32) -> Vec<u8> {
    state
        .gatherings
        .store
        .get(&gid)
        .and_then(|g| g.session())
        .map(|s| s.session_key.clone())
        .unwrap_or_default()
}

fn get(state: &State, gid: u32) -> Result<&Gathering, u32> {
    state.gatherings.store.get(&gid).ok_or(result::SESSION_VOID)
}

fn owned_mut(state: &mut State, gid: u32, caller: u64) -> Result<&mut Gathering, u32> {
    let g = state
        .gatherings
        .store
        .get_mut(&gid)
        .ok_or(result::SESSION_VOID)?;
    if g.owner != caller && !g.participants.contains(&caller) {
        return Err(result::NOT_PARTICIPATED);
    }
    Ok(g)
}

fn write_list<'a>(
    state: &State,
    w: &mut Writer,
    items: impl IntoIterator<Item = &'a Gathering>,
    any: bool,
) {
    let items: Vec<&Gathering> = items.into_iter().collect();
    w.u32(items.len() as u32);
    for g in items {
        if any {
            state.gatherings.write_any(g, w);
        } else {
            state.gatherings.write(g, w);
        }
    }
}

fn pids(r: &mut Reader) -> Result<Vec<u64>, u32> {
    Ok(r.list(|r| r.pid())?)
}

fn read_join_param(r: &mut Reader) -> Result<(u32, Vec<u64>, String, String, String), u32> {
    Ok(r.structure(|r, _| {
        let gid = r.u32()?;
        let participants = r.list(|r| r.pid())?;
        r.u32()?;
        r.u32()?;
        r.u8()?;
        let user_password = r.string()?;
        let system_password = r.string()?;
        let message = r.string()?;
        Ok((gid, participants, user_password, system_password, message))
    })?)
}

fn check_passwords(g: &Gathering, user: &str, system: &str) -> Handled {
    let Some(s) = g.session() else { return Ok(()) };
    if s.user_password_enabled && s.user_password != user {
        return Err(result::INVALID_PASSWORD);
    }
    if !s.system_password.is_empty() && s.system_password != system {
        return Err(result::INVALID_PASSWORD);
    }
    Ok(())
}

pub fn call(
    hub: &Hub,
    caller: &Caller,
    protocol: u16,
    method: u32,
    r: &mut Reader,
    w: &mut Writer,
) -> Handled {
    let mut state = crate::sync::lock(&hub.state);
    let state = &mut *state;
    let me = caller.pid;
    match (protocol, method) {
        (protocol::MATCHMAKE_EXTENSION, 1 | 2) => {
            let gid = r.u32()?;
            let g = owned_mut(state, gid, me)?;
            if let Some(s) = g.session_mut() {
                s.set_participation(method == 2);
            }
        }
        (protocol::MATCHMAKE_EXTENSION, 3) => {
            let wanted = Gathering::read_any(r)?;
            let message = r.string()?;
            let gid = find_or_create(state, me, wanted, &[], &message, &[])?;
            state.gatherings.write_any(get(state, gid)?, w);
        }
        (protocol::MATCHMAKE_EXTENSION, 4 | 42 | 52) => {
            let criteria = SearchCriteria::read(r)?;
            let range = if method == 52 {
                criteria.range
            } else {
                gathering::read_range(r)?
            };
            let found = gathering::apply_range(
                state
                    .gatherings
                    .store
                    .values()
                    .filter(|g| criteria.matches(g))
                    .collect(),
                range,
            );
            write_list(state, w, found, method == 4);
        }
        (protocol::MATCHMAKE_EXTENSION, 6) => {
            let wanted = Gathering::read_any(r)?;
            let message = r.string()?;
            let gid = state.gatherings.register(wanted, me);
            join(state, gid, me, &[], &message)?;
            w.u32(gid).buffer(&session_key(state, gid));
        }
        (protocol::MATCHMAKE_EXTENSION, 7 | 30) => {
            let gid = r.u32()?;
            let message = r.string()?;
            check_passwords(get(state, gid)?, "", "")?;
            join(state, gid, me, &[], &message)?;
            w.buffer(&session_key(state, gid));
        }
        (protocol::MATCHMAKE_EXTENSION, 8) => {
            let gid = r.u32()?;
            let index = r.u32()? as usize;
            let value = r.u32()?;
            if let Some(s) = owned_mut(state, gid, me)?.session_mut()
                && index < s.attribs.len()
            {
                s.attribs[index] = value;
            }
        }
        (protocol::MATCHMAKE_EXTENSION, 9 | 23 | 25 | 26 | 27 | 28) => {}
        (protocol::MATCHMAKE_EXTENSION, 10 | 13 | 21 | 24) => {
            w.u32(0);
        }
        (protocol::MATCHMAKE_EXTENSION, 29) => {
            w.bool(false);
        }
        (protocol::MATCHMAKE_EXTENSION, 11) => {
            let gid = r.u32()?;
            let buffer = r.buffer()?.to_vec();
            match &mut owned_mut(state, gid, me)?.kind {
                Kind::Session(s) => s.application_buffer = buffer,
                Kind::Community(c) => c.application_buffer = buffer,
            }
        }
        (protocol::MATCHMAKE_EXTENSION, 12) => {
            let gid = r.u32()?;
            let attribs = r.list(|r| r.u32())?;
            if let Some(s) = owned_mut(state, gid, me)?.session_mut() {
                s.attribs = attribs;
            }
        }
        (protocol::MATCHMAKE_EXTENSION, 14) => {
            let updated = Gathering::read_any(r)?;
            let g = owned_mut(state, updated.id, me)?;
            if let (Some(s), Some(new)) = (g.session_mut(), updated.session()) {
                let key = std::mem::take(&mut s.session_key);
                let system_password = std::mem::take(&mut s.system_password);
                *s = Session {
                    session_key: key,
                    system_password,
                    ..new.clone()
                };
            }
        }
        (protocol::MATCHMAKE_EXTENSION, 15) => {
            let criteria = r.list(SearchCriteria::read)?;
            let wanted = Gathering::read_any(r)?;
            let message = r.string()?;
            let gid = find_or_create(state, me, wanted, &criteria, &message, &[])?;
            state.gatherings.write_any(get(state, gid)?, w);
        }
        (protocol::MATCHMAKE_EXTENSION, 16) => {
            let wanted = pids(r)?;
            let playing: Vec<(u64, &Gathering)> = wanted
                .iter()
                .filter_map(|p| {
                    state
                        .gatherings
                        .store
                        .values()
                        .find(|g| g.session().is_some() && g.participants.contains(p))
                        .map(|g| (*p, g))
                })
                .collect();
            w.u32(playing.len() as u32);
            for (pid, g) in playing {
                w.structure(0, |w| {
                    w.pid(pid);
                    state.gatherings.write_any(g, w);
                });
            }
        }
        (protocol::MATCHMAKE_EXTENSION, 17) => {
            let wanted = Gathering::read_community(r)?;
            let message = r.string()?;
            let gid = state.gatherings.register(wanted, me);
            join(state, gid, me, &[], &message)?;
            w.u32(gid);
        }
        (protocol::MATCHMAKE_EXTENSION, 18) => {
            let updated = Gathering::read_community(r)?;
            let g = owned_mut(state, updated.id, me)?;
            if let Kind::Community(c) = updated.kind {
                g.kind = Kind::Community(c);
            }
        }
        (protocol::MATCHMAKE_EXTENSION, 19) => {
            let gid = r.u32()?;
            let message = r.string()?;
            let password = r.string()?;
            if let Kind::Community(c) = &get(state, gid)?.kind
                && !c.password.is_empty()
                && c.password != password
            {
                return Err(result::INVALID_PASSWORD);
            }
            join(state, gid, me, &[], &message)?;
        }
        (protocol::MATCHMAKE_EXTENSION, 20 | 32) => {
            let gids = r.list(|r| r.u32())?;
            let found: Vec<&Gathering> = gids
                .iter()
                .filter_map(|g| state.gatherings.store.get(g))
                .filter(|g| matches!(g.kind, Kind::Community(_)))
                .collect();
            if method == 20 {
                write_list(state, w, found, false);
            } else {
                w.list(&found, |w, g| {
                    w.structure(0, |w| {
                        w.u32(g.id).u32(state.gatherings.sessions_in(g.id));
                    });
                });
            }
        }
        (protocol::MATCHMAKE_EXTENSION, 22) => {
            let pid = r.pid()?;
            let range = gathering::read_range(r)?;
            let found = gathering::apply_range(
                state
                    .gatherings
                    .store
                    .values()
                    .filter(|g| {
                        matches!(g.kind, Kind::Community(_)) && g.participants.contains(&pid)
                    })
                    .collect(),
                range,
            );
            write_list(state, w, found, false);
        }
        (protocol::MATCHMAKE_EXTENSION, 31) => {
            let wanted = pids(r)?;
            let include_me = r.bool()?;
            let mut list: Vec<(u64, u32, u32, u32)> = Vec::new();
            for pid in wanted.iter().copied().chain(include_me.then_some(me)) {
                if let Some((g, s)) = state
                    .gatherings
                    .store
                    .values()
                    .filter(|g| g.participants.contains(&pid))
                    .find_map(|g| g.session().map(|s| (g, s)))
                {
                    list.push((
                        pid,
                        g.id,
                        s.game_mode,
                        s.attribs.first().copied().unwrap_or(0),
                    ));
                }
            }
            w.list(&list, |w, (pid, gid, mode, attribute)| {
                w.structure(0, |w| {
                    w.pid(*pid).u32(*gid).u32(*mode).u32(*attribute);
                });
            });
        }
        (protocol::MATCHMAKE_EXTENSION, 33) => {
            let gids = r.list(|r| r.u32())?;
            let wanted = Gathering::read_any(r)?;
            let message = r.string()?;
            let gid = match gids
                .iter()
                .find(|g| state.gatherings.store.get(g).is_some_and(|g| !g.is_full()))
            {
                Some(gid) => {
                    join(state, *gid, me, &[], &message)?;
                    *gid
                }
                None => find_or_create(state, me, wanted, &[], &message, &[])?,
            };
            state.gatherings.write_any(get(state, gid)?, w);
        }
        (protocol::MATCHMAKE_EXTENSION, 34) => {
            let gid = r.u32()?;
            let score = r.u8()?;
            if let Some(s) = owned_mut(state, gid, me)?.session_mut() {
                s.progress_score = score;
            }
        }
        (protocol::MATCHMAKE_EXTENSION, 36) => {
            let gid = r.u32()?;
            let password = format!("{:016x}", rand::random::<u64>());
            let g = owned_mut(state, gid, me)?;
            if let Some(s) = g.session_mut() {
                s.system_password = password.clone();
            }
            let others: Vec<u64> = g
                .participants
                .iter()
                .copied()
                .filter(|p| *p != me)
                .collect();
            notify(
                state,
                &others,
                &Event {
                    source: me,
                    kind: event::SYSTEM_PASSWORD_SET,
                    param1: gid as u64,
                    param2: 0,
                    text: &password,
                    param3: 0,
                },
            );
            w.string(&password);
        }
        (protocol::MATCHMAKE_EXTENSION, 37) => {
            let gid = r.u32()?;
            let g = owned_mut(state, gid, me)?;
            if let Some(s) = g.session_mut() {
                s.system_password.clear();
            }
            let others: Vec<u64> = g
                .participants
                .iter()
                .copied()
                .filter(|p| *p != me)
                .collect();
            notify(
                state,
                &others,
                &Event {
                    source: me,
                    kind: event::SYSTEM_PASSWORD_CLEARED,
                    param1: gid as u64,
                    param2: 0,
                    text: "",
                    param3: 0,
                },
            );
        }
        (protocol::MATCHMAKE_EXTENSION, 38) => {
            let (wanted, extra, message) = r.structure(|r, _| {
                let wanted = Gathering::read_session(r)?;
                let extra = r.list(|r| r.pid())?;
                r.u32()?;
                r.u32()?;
                let message = r.string()?;
                Ok((wanted, extra, message))
            })?;
            let gid = state.gatherings.register(wanted, me);
            join(state, gid, me, &extra, &message)?;
            state.gatherings.write(get(state, gid)?, w);
        }
        (protocol::MATCHMAKE_EXTENSION, 39) => {
            let (gid, extra, user, system, message) = read_join_param(r)?;
            check_passwords(get(state, gid)?, &user, &system)?;
            join(state, gid, me, &extra, &message)?;
            state.gatherings.write(get(state, gid)?, w);
        }
        (protocol::MATCHMAKE_EXTENSION, 40) => {
            let (wanted, extra, message, criteria) = r.structure(|r, _| {
                let wanted = Gathering::read_session(r)?;
                let extra = r.list(|r| r.pid())?;
                r.u32()?;
                r.u32()?;
                let message = r.string()?;
                r.u16()?;
                let criteria = r.list(SearchCriteria::read)?;
                Ok((wanted, extra, message, criteria))
            })?;
            let gid = find_or_create(state, me, wanted, &criteria, &message, &extra)?;
            state.gatherings.write(get(state, gid)?, w);
        }
        (protocol::MATCHMAKE_EXTENSION, 41 | 49) => {
            let gid = r.u32()?;
            state.gatherings.write(get(state, gid)?, w);
        }
        (protocol::MATCHMAKE_EXTENSION, 44) => {
            let (gid, flags, attribs, open, buffer, score) = r.structure(|r, _| {
                Ok((
                    r.u32()?,
                    r.u32()?,
                    r.list(|r| r.u32())?,
                    r.bool()?,
                    r.buffer()?.to_vec(),
                    r.u8()?,
                ))
            })?;
            if let Some(s) = owned_mut(state, gid, me)?.session_mut() {
                if flags & 0x1 != 0 {
                    s.attribs = attribs;
                }
                if flags & 0x2 != 0 {
                    s.set_participation(open);
                }
                if flags & 0x4 != 0 {
                    s.application_buffer = buffer;
                }
                if flags & 0x8 != 0 {
                    s.progress_score = score;
                }
            }
        }
        (protocol::MATCHMAKE_EXTENSION, 48) => {
            let gids = r.list(|r| r.u32())?;
            let found: Vec<&Gathering> = gids
                .iter()
                .filter_map(|g| state.gatherings.store.get(g))
                .filter(|g| g.session().is_some())
                .collect();
            write_list(state, w, found, false);
        }
        (protocol::MATCHMAKE_EXTENSION, 50) => {
            let owner = r.pid()?;
            let range = gathering::read_range(r)?;
            let found = gathering::apply_range(
                state
                    .gatherings
                    .store
                    .values()
                    .filter(|g| g.session().is_some() && g.owner == owner)
                    .collect(),
                range,
            );
            write_list(state, w, found, false);
        }
        (protocol::MATCHMAKE_EXTENSION, 51) => {
            let wanted = r.structure(|r, _| r.list(|r| r.pid()))?;
            let found: Vec<(u64, &Gathering)> = wanted
                .iter()
                .flat_map(|p| {
                    state
                        .gatherings
                        .store
                        .values()
                        .filter(move |g| g.session().is_some() && g.participants.contains(p))
                        .map(move |g| (*p, g))
                })
                .collect();
            w.u32(found.len() as u32);
            for (pid, g) in found {
                w.structure(0, |w| {
                    w.pid(pid);
                    state.gatherings.write(g, w);
                });
            }
        }
        (protocol::MATCH_MAKING, 2) => {
            let gid = r.u32()?;
            owned_mut(state, gid, me)?;
            unregister(state, gid, me);
            w.bool(true);
        }
        (protocol::MATCH_MAKING, 13) | (protocol::MATCH_MAKING_EXT, 2) => {
            let gid = r.u32()?;
            w.list(&get(state, gid)?.participants, |w, p| {
                w.pid(*p);
            });
        }
        (protocol::MATCH_MAKING, 15) | (protocol::MATCH_MAKING_EXT, 3) => {
            let gid = r.u32()?;
            let names: Vec<u64> = get(state, gid)?.participants.clone();
            w.list(&names, |w, p| {
                w.structure(0, |w| {
                    w.pid(*p).string("").string("").u16(1);
                });
            });
        }
        (protocol::MATCH_MAKING, 21) => {
            let gid = r.u32()?;
            match state.gatherings.store.get(&gid) {
                Some(g) => {
                    w.bool(true);
                    state.gatherings.write_any(g, w);
                }
                None => {
                    w.bool(false).any_data("Gathering", |w| {
                        Gathering::default().write(w, 0);
                    });
                }
            }
        }
        (protocol::MATCH_MAKING, 27) => {
            let gid = r.u32()?;
            let url = r.string()?;
            owned_mut(state, gid, me)?.urls = vec![url];
            w.bool(true);
        }
        (protocol::MATCH_MAKING, 28) => {
            let gid = r.u32()?;
            let url = host_urls(state, gid)?.into_iter().next();
            w.bool(url.is_some()).string(&url.unwrap_or_default());
        }
        (protocol::MATCH_MAKING, 41) => {
            let gid = r.u32()?;
            let urls = host_urls(state, gid)?;
            w.list(&urls, |w, u| {
                w.string(u);
            });
        }
        (protocol::MATCH_MAKING, 40 | 42) => {
            let gid = r.u32()?;
            let claim = method == 42 && r.bool()?;
            let g = owned_mut(state, gid, me)?;
            g.host = me;
            let previous_owner = g.owner;
            if claim {
                g.owner = me;
            }
            let participants = g.participants.clone();
            notify(
                state,
                &participants,
                &Event {
                    source: me,
                    kind: event::HOST_CHANGED,
                    param1: gid as u64,
                    param2: 0,
                    text: "",
                    param3: 0,
                },
            );
            if claim && previous_owner != me {
                let stamp = crate::nex::types::now_unix()
                    .saturating_mul(1_000_000)
                    .to_string();
                notify(
                    state,
                    &participants,
                    &Event {
                        source: previous_owner,
                        kind: event::OWNERSHIP_CHANGED,
                        param1: gid as u64,
                        param2: me,
                        text: &stamp,
                        param3: 0,
                    },
                );
            }
        }
        (protocol::MATCH_MAKING, 44) => {
            let gid = r.u32()?;
            let candidates = pids(r)?;
            r.bool()?;
            let g = owned_mut(state, gid, me)?;
            let previous = g.owner;
            if let Some(next) = candidates
                .iter()
                .copied()
                .find(|p| g.participants.contains(p))
                .or_else(|| g.participants.iter().copied().find(|p| *p != previous))
            {
                g.owner = next;
                let participants = g.participants.clone();
                let stamp = crate::nex::types::now_unix()
                    .saturating_mul(1_000_000)
                    .to_string();
                notify(
                    state,
                    &participants,
                    &Event {
                        source: previous,
                        kind: event::OWNERSHIP_CHANGED,
                        param1: gid as u64,
                        param2: next,
                        text: &stamp,
                        param3: 0,
                    },
                );
            }
        }
        (protocol::MATCH_MAKING_EXT, 1) => {
            let gid = r.u32()?;
            let message = r.string()?;
            get(state, gid)?;
            leave(state, gid, me, event::END_PARTICIPATION, &message);
            w.bool(true);
        }
        _ => return Err(result::NOT_IMPLEMENTED),
    }
    Ok(())
}

fn host_urls(state: &State, gid: u32) -> Result<Vec<String>, u32> {
    let g = get(state, gid)?;
    if !g.urls.is_empty() {
        return Ok(g.urls.clone());
    }
    Ok(state
        .clients
        .values()
        .find(|c| c.pid == g.host)
        .map(|c| c.urls.iter().map(ToString::to_string).collect())
        .unwrap_or_default())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::gathering::Community;

    #[test]
    fn players_sharing_a_session_are_matched_by_account() {
        let mut state = State::default();
        state.accounts.extend([(0xa1, 11), (0xb2, 22), (0xc3, 33)]);
        let community = state.gatherings.register(
            Gathering {
                kind: Kind::Community(Community::default()),
                ..Default::default()
            },
            11,
        );
        let session = state.gatherings.register(Gathering::default(), 11);
        let alone = state.gatherings.register(Gathering::default(), 33);
        for (gid, pid) in [(community, 11), (community, 33), (session, 11), (alone, 33)] {
            join(&mut state, gid, pid, &[], "").unwrap();
        }
        assert!(state.matched_accounts().is_empty());
        join(&mut state, session, 22, &[], "").unwrap();
        assert_eq!(
            state.matched_accounts().into_iter().collect::<Vec<_>>(),
            [0xa1, 0xb2]
        );
    }

    #[test]
    fn a_search_finds_a_session_another_search_made_before_its_owner_opens_it() {
        let mut state = State::default();
        let search = || Gathering {
            max_participants: 2,
            ..Gathering::default()
        };
        let criteria = [SearchCriteria::default()];
        let first = find_or_create(&mut state, 11, search(), &criteria, "", &[]).unwrap();
        let browse = SearchCriteria {
            exclude_locked: true,
            ..SearchCriteria::default()
        };
        assert!(!browse.matches(get(&state, first).unwrap()));
        let second = find_or_create(&mut state, 22, search(), &criteria, "", &[]).unwrap();
        assert_eq!(first, second);

        let third = find_or_create(&mut state, 33, search(), &[], "", &[]).unwrap();
        assert_ne!(third, first);
        owned_mut(&mut state, third, 33)
            .unwrap()
            .session_mut()
            .unwrap()
            .set_participation(false);
        let fourth = find_or_create(&mut state, 44, search(), &[], "", &[]).unwrap();
        assert_ne!(fourth, third);
    }
}
