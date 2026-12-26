use std::collections::HashSet;

use super::{
    Caller, Event, Npln, Room, Sessions, UserDefinition, last, ticket, user_id_of, values,
};
use crate::npln::meeting::{Meeting, Search};

struct Group {
    room: Option<String>,
    tickets: Vec<String>,
}

impl Sessions {
    fn searching(&self) -> Vec<String> {
        let mut found: Vec<_> = self
            .tickets
            .iter()
            .filter(|(_, t)| t.ticket.state == ticket::State::Searching as i32)
            .collect();
        found.sort_by_key(|(_, t)| t.created);
        found.into_iter().map(|(k, _)| k.clone()).collect()
    }

    fn agreeing(&self, id: &str) -> Option<Group> {
        let t = self.tickets.get(id)?;
        let users = &t.ticket.user_definitions;
        let attributes = users.first().and_then(|u| u.attributes.as_ref());
        let config = &t.ticket.matchmaking_config;
        let backfill = t
            .ticket
            .backfill
            .as_ref()
            .map(|b| last(&b.game_session).to_string())
            .filter(|gs| self.rooms.contains_key(gs));
        let room = backfill.or_else(|| {
            let open = |r: &Room| {
                r.matched
                    && r.config == *config
                    && r.session.can_participate
                    && r.vacancy() >= users.len() as i32
                    && values::agree(
                        attributes,
                        r.members.first().and_then(|m| m.attributes.as_ref()),
                    )
            };
            let found = self.rooms.iter().find(|(_, r)| open(r));
            found.map(|(k, _)| k.clone())
        });
        let mut tickets = vec![id.to_string()];
        if room.is_none() {
            tickets.extend(self.searching().into_iter().filter(|k| {
                let o = &self.tickets[k];
                k != id
                    && o.owner != t.owner
                    && o.ticket.matchmaking_config == *config
                    && o.ticket.backfill.is_none()
                    && values::agree(
                        attributes,
                        o.ticket
                            .user_definitions
                            .first()
                            .and_then(|u| u.attributes.as_ref()),
                    )
            }));
            if tickets.len() < 2 {
                return None;
            }
            tickets.sort_by_key(|k| self.tickets[k].created);
        }
        Some(Group { room, tickets })
    }

    fn meeting(&mut self, id: &str, rule: &Meeting) -> Option<Group> {
        let t = self.tickets.get(id)?;
        let users = &t.ticket.user_definitions;
        let config = &t.ticket.matchmaking_config;
        let asked = users.first().and_then(|u| u.attributes.as_ref());
        let teams = || users.iter().map(|u| u.team.as_str());
        if rule.refills() {
            let found = self.rooms.iter().find_map(|(k, r)| {
                let host = r.members.first().and_then(|m| m.attributes.as_ref());
                if r.config != *config
                    || !r.joinable()
                    || users.iter().any(|u| r.has(user_id_of(&u.user)))
                    || !rule.asks.met(asked, host)
                {
                    return None;
                }
                let seats = rule.seat(r.members.iter().map(|m| m.team.as_str()), teams())?;
                Some((k.clone(), seats))
            });
            if let Some((room, seats)) = found {
                self.seated(id, seats);
                return Some(Group {
                    room: Some(room),
                    tickets: vec![id.to_string()],
                });
            }
        }
        if !rule.starts(teams()) {
            return None;
        }
        let others = self.searching().into_iter().filter(|k| k != id);
        let mut held: Vec<String> = Vec::new();
        let mut here: HashSet<&str> = HashSet::new();
        let mut chosen = Vec::new();
        for key in std::iter::once(id.to_string()).chain(others) {
            let o = &self.tickets[&key].ticket;
            let theirs = o
                .user_definitions
                .first()
                .and_then(|u| u.attributes.as_ref());
            if o.matchmaking_config != *config
                || o.user_definitions
                    .iter()
                    .any(|u| here.contains(user_id_of(&u.user)))
                || (key != id && !rule.asks.met(theirs, asked))
            {
                continue;
            }
            let teams = o.user_definitions.iter().map(|u| u.team.as_str());
            let Some(seats) = rule.seat(held.iter().map(String::as_str), teams) else {
                continue;
            };
            here.extend(o.user_definitions.iter().map(|u| user_id_of(&u.user)));
            held.extend(seats.iter().cloned());
            chosen.push((key, seats));
        }
        if !rule.ready(held.iter().map(String::as_str)) {
            return None;
        }
        let tickets = chosen.iter().map(|(k, _)| k.clone()).collect();
        for (key, seats) in chosen {
            self.seated(&key, seats);
        }
        Some(Group {
            room: None,
            tickets,
        })
    }

    fn seated(&mut self, id: &str, seats: Vec<String>) {
        if let Some(t) = self.tickets.get_mut(id) {
            for (user, team) in t.ticket.user_definitions.iter_mut().zip(seats) {
                user.team = team;
            }
        }
    }
}

impl Npln {
    pub(super) fn meeting(&self, caller: &Caller, config: &str) -> Option<&Meeting> {
        self.described_here(caller)
            .find_map(|d| d.matching.get(last(config)))
    }

    pub(super) fn search(&self, caller: &Caller, config: &str) -> Option<&Search> {
        self.described_here(caller)
            .find_map(|d| d.search.get(last(config)))
    }

    fn described_here(&self, caller: &Caller) -> impl Iterator<Item = &crate::blocks::Description> {
        let title = self.title_for(&caller.tenant).name.as_str();
        self.described
            .iter()
            .map(|d| &d.description)
            .filter(move |d| d.title.as_deref() == Some(title))
    }

    pub(super) fn try_match(&self, caller: &Caller) {
        let mut changed = Vec::new();
        {
            let mut state = self.state();
            let sessions = &mut state.sessions;
            for id in sessions.searching() {
                let Some(t) = sessions.tickets.get(&id) else {
                    continue;
                };
                if t.ticket.state != ticket::State::Searching as i32 {
                    continue;
                }
                let config = t.ticket.matchmaking_config.clone();
                let rule = self.meeting(caller, &config);
                let group = match rule {
                    Some(rule) if t.ticket.backfill.is_none() => sessions.meeting(&id, rule),
                    _ => sessions.agreeing(&id),
                };
                let Some(group) = group else { continue };
                let gsid = group.room.unwrap_or_else(|| {
                    let room = self.new_room(caller, &config, None, true);
                    let gsid = last(&room.session.name).to_string();
                    if rule.is_some() {
                        let hosts = sessions.tickets[&group.tickets[0]].ticket.clone();
                        sessions.rooms.retain(|_, r| {
                            !(r.config == config
                                && hosts
                                    .user_definitions
                                    .iter()
                                    .any(|u| r.host() == Some(user_id_of(&u.user))))
                        });
                    }
                    sessions.rooms.insert(gsid.clone(), room);
                    gsid
                });
                let Some(room) = sessions.rooms.get_mut(&gsid) else {
                    continue;
                };
                let mut joined = Vec::new();
                for key in group.tickets {
                    let Some(t) = sessions.tickets.get_mut(&key) else {
                        continue;
                    };
                    if room.vacancy() < t.ticket.user_definitions.len().max(1) as i32 {
                        continue;
                    }
                    let users: Vec<UserDefinition> = t.ticket.user_definitions.clone();
                    t.ticket.matched_user_sessions = users
                        .into_iter()
                        .map(|user| {
                            let us = Self::admit(room, &user);
                            self.matched(caller, user, &room.session.name, &us)
                        })
                        .collect();
                    t.ticket.state = ticket::State::Succeeded as i32;
                    sessions.journal.room(&t.owner, "is matched into", room);
                    joined.push(key);
                }
                let view = room.view();
                for key in joined {
                    if let Some(t) = sessions.tickets.get_mut(&key) {
                        t.ticket.game_session = Some(view.clone());
                    }
                    changed.push(Event::Ticket(key));
                }
                changed.push(Event::Session(gsid));
            }
        }
        for event in changed {
            self.emit(event);
        }
    }
}
