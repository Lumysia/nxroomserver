use std::collections::BTreeMap;

use crate::nex::stream::{Decoded, Reader, Writer};

pub const FLAG_PERSISTENT: u32 = 0x1;
pub const FLAG_MIGRATE_OWNER: u32 = 0x10;
pub const FLAG_ALLOW_NO_PARTICIPANT: u32 = 0x80;
pub const FLAG_NOTIFY_ALL: u32 = 0x400;
pub const FLAG_NOTIFY_ALL_REPRODUCIBLY: u32 = 0x800;

#[derive(Debug, Clone, Default)]
pub struct Gathering {
    pub id: u32,
    pub owner: u64,
    pub host: u64,
    pub min_participants: u16,
    pub max_participants: u16,
    pub participation_policy: u32,
    pub policy_argument: u32,
    pub flags: u32,
    pub state: u32,
    pub description: String,
    pub participants: Vec<u64>,
    pub urls: Vec<String>,
    pub kind: Kind,
}

#[derive(Debug, Clone)]
pub enum Kind {
    Session(Session),
    Community(Community),
}

impl Default for Kind {
    fn default() -> Self {
        Kind::Session(Session::default())
    }
}

#[derive(Debug, Clone, Default)]
pub struct Session {
    pub game_mode: u32,
    pub attribs: Vec<u32>,
    pub open_participation: bool,
    pub matchmake_system: u32,
    pub application_buffer: Vec<u8>,
    pub progress_score: u8,
    pub session_key: Vec<u8>,
    pub option: u32,
    pub param: Vec<u8>,
    pub started_time: u64,
    pub user_password: String,
    pub refer_gid: u32,
    pub user_password_enabled: bool,
    pub system_password: String,
    pub codeword: String,
    pub awaiting_open: bool,
}

impl Session {
    pub fn open_to_automatch(&self) -> bool {
        self.open_participation || self.awaiting_open
    }

    pub fn set_participation(&mut self, open: bool) {
        self.open_participation = open;
        self.awaiting_open = false;
    }
}

#[derive(Debug, Clone, Default)]
pub struct Community {
    pub community_type: u32,
    pub password: String,
    pub attribs: Vec<u32>,
    pub application_buffer: Vec<u8>,
    pub participation_start: u64,
    pub participation_end: u64,
}

pub const EMPTY_PARAM: [u8; 9] = [0, 4, 0, 0, 0, 0, 0, 0, 0];

impl Gathering {
    pub fn read_base(r: &mut Reader) -> Decoded<Self> {
        r.structure(|r, _| {
            Ok(Gathering {
                id: r.u32()?,
                owner: r.pid()?,
                host: r.pid()?,
                min_participants: r.u16()?,
                max_participants: r.u16()?,
                participation_policy: r.u32()?,
                policy_argument: r.u32()?,
                flags: r.u32()?,
                state: r.u32()?,
                description: r.string()?,
                ..Gathering::default()
            })
        })
    }

    pub fn read_session(r: &mut Reader) -> Decoded<Self> {
        let mut g = Self::read_base(r)?;
        let session = r.structure(|r, _| {
            let mut s = Session {
                game_mode: r.u32()?,
                attribs: r.list(|r| r.u32())?,
                open_participation: r.bool()?,
                matchmake_system: r.u32()?,
                application_buffer: r.buffer()?.to_vec(),
                ..Session::default()
            };
            r.u32()?;
            s.progress_score = r.u8()?;
            s.session_key = r.buffer()?.to_vec();
            s.option = r.u32()?;
            let (version, param) = r.structure_raw()?;
            let mut raw = Writer::new();
            raw.u8(version).buffer(param);
            s.param = raw.into_bytes();
            s.started_time = r.u64()?;
            s.user_password = r.string()?;
            s.refer_gid = r.u32()?;
            s.user_password_enabled = r.bool()?;
            r.bool()?;
            s.codeword = r.string()?;
            Ok(s)
        })?;
        g.kind = Kind::Session(session);
        Ok(g)
    }

    pub fn read_community(r: &mut Reader) -> Decoded<Self> {
        let mut g = Self::read_base(r)?;
        let community = r.structure(|r, _| {
            let c = Community {
                community_type: r.u32()?,
                password: r.string()?,
                attribs: r.list(|r| r.u32())?,
                application_buffer: r.buffer()?.to_vec(),
                participation_start: r.u64()?,
                participation_end: r.u64()?,
            };
            Ok(c)
        })?;
        g.kind = Kind::Community(community);
        Ok(g)
    }

    pub fn read_any(r: &mut Reader) -> Decoded<Self> {
        let (name, body) = r.any_data()?;
        let mut body = Reader::new(body);
        match name.as_str() {
            "PersistentGathering" => Self::read_community(&mut body),
            _ => Self::read_session(&mut body),
        }
    }

    pub fn session(&self) -> Option<&Session> {
        match &self.kind {
            Kind::Session(s) => Some(s),
            Kind::Community(_) => None,
        }
    }

    pub fn session_mut(&mut self) -> Option<&mut Session> {
        match &mut self.kind {
            Kind::Session(s) => Some(s),
            Kind::Community(_) => None,
        }
    }

    pub fn class_name(&self) -> &'static str {
        match self.kind {
            Kind::Session(_) => "MatchmakeSession",
            Kind::Community(_) => "PersistentGathering",
        }
    }

    pub fn is_full(&self) -> bool {
        self.max_participants != 0 && self.participants.len() >= self.max_participants as usize
    }

    pub fn write(&self, w: &mut Writer, sessions_in_community: u32) {
        w.structure(0, |w| {
            w.u32(self.id)
                .pid(self.owner)
                .pid(self.host)
                .u16(self.min_participants)
                .u16(self.max_participants);
            w.u32(self.participation_policy)
                .u32(self.policy_argument)
                .u32(self.flags)
                .u32(self.state)
                .string(&self.description);
        });
        let count = self.participants.len() as u32;
        match &self.kind {
            Kind::Session(s) => {
                w.structure(0, |w| {
                    w.u32(s.game_mode).list(&s.attribs, |w, a| {
                        w.u32(*a);
                    });
                    w.bool(s.open_participation)
                        .u32(s.matchmake_system)
                        .buffer(&s.application_buffer)
                        .u32(count);
                    w.u8(s.progress_score)
                        .buffer(&s.session_key)
                        .u32(s.option)
                        .raw(if s.param.is_empty() {
                            &EMPTY_PARAM
                        } else {
                            &s.param
                        });
                    w.u64(s.started_time)
                        .string(&s.user_password)
                        .u32(s.refer_gid)
                        .bool(s.user_password_enabled);
                    w.bool(!s.system_password.is_empty()).string(&s.codeword);
                });
            }
            Kind::Community(c) => {
                w.structure(0, |w| {
                    w.u32(c.community_type)
                        .string(&c.password)
                        .list(&c.attribs, |w, a| {
                            w.u32(*a);
                        });
                    w.buffer(&c.application_buffer)
                        .u64(c.participation_start)
                        .u64(c.participation_end)
                        .u32(sessions_in_community)
                        .u32(count);
                });
            }
        }
    }

    pub fn write_any(&self, w: &mut Writer, sessions_in_community: u32) {
        w.any_data(self.class_name(), |w| self.write(w, sessions_in_community));
    }
}

#[derive(Debug, Clone, Default)]
pub struct SearchCriteria {
    pub attribs: Vec<String>,
    pub game_mode: String,
    pub min_participants: String,
    pub max_participants: String,
    pub matchmake_system: String,
    pub vacant_only: bool,
    pub exclude_locked: bool,
    pub automatch: bool,
    pub exclude_non_host: bool,
    pub selection_method: u32,
    pub vacant_participants: u16,
    pub exclude_user_password: bool,
    pub exclude_system_password: bool,
    pub refer_gid: u32,
    pub codeword: String,
    pub range: (u32, u32),
}

impl SearchCriteria {
    pub fn read(r: &mut Reader) -> Decoded<Self> {
        r.structure(|r, _| {
            let mut c = SearchCriteria {
                attribs: r.list(|r| r.string())?,
                game_mode: r.string()?,
                min_participants: r.string()?,
                max_participants: r.string()?,
                matchmake_system: r.string()?,
                vacant_only: r.bool()?,
                exclude_locked: r.bool()?,
                exclude_non_host: r.bool()?,
                selection_method: r.u32()?,
                vacant_participants: r.u16()?,
                ..SearchCriteria::default()
            };
            r.structure_raw()?;
            c.exclude_user_password = r.bool()?;
            c.exclude_system_password = r.bool()?;
            c.refer_gid = r.u32()?;
            c.codeword = r.string()?;
            c.range = read_range(r)?;
            Ok(c)
        })
    }

    pub fn auto(mut self) -> Self {
        self.vacant_only = true;
        self.exclude_locked = false;
        self.automatch = true;
        self.exclude_non_host = true;
        self.exclude_user_password = true;
        self.exclude_system_password = true;
        self
    }

    pub fn matches(&self, g: &Gathering) -> bool {
        let Some(s) = g.session() else { return false };
        let vacancy = self.vacant_participants.max(1) as usize;
        s.refer_gid == self.refer_gid
            && s.codeword == self.codeword
            && s.attribs.len() == self.attribs.len()
            && self
                .attribs
                .iter()
                .zip(&s.attribs)
                .enumerate()
                .all(|(i, (want, have))| {
                    i == 1 && self.selection_method != 0 || in_range(want, *have)
                })
            && in_range(&self.game_mode, s.game_mode)
            && in_range(&self.matchmake_system, s.matchmake_system)
            && in_range(&self.min_participants, g.min_participants as u32)
            && in_range(&self.max_participants, g.max_participants as u32)
            && (!self.vacant_only
                || g.max_participants == 0
                || g.participants.len() + vacancy <= g.max_participants as usize)
            && (!self.exclude_locked || s.open_participation)
            && (!self.automatch || s.open_to_automatch())
            && (!self.exclude_non_host || g.host != 0)
            && (!self.exclude_user_password || !s.user_password_enabled)
            && (!self.exclude_system_password || s.system_password.is_empty())
    }
}

fn in_range(want: &str, have: u32) -> bool {
    if want.is_empty() {
        return true;
    }
    match want.split_once(',') {
        Some((lo, hi)) => match (lo.trim().parse::<u32>(), hi.trim().parse::<u32>()) {
            (Ok(lo), Ok(hi)) => (lo..=hi).contains(&have),
            _ => false,
        },
        None => want.trim().parse::<u32>().is_ok_and(|v| v == have),
    }
}

pub fn read_range(r: &mut Reader) -> Decoded<(u32, u32)> {
    r.structure(|r, _| Ok((r.u32()?, r.u32()?)))
}

pub fn apply_range<T>(items: Vec<T>, range: (u32, u32)) -> Vec<T> {
    let offset = if range.0 == u32::MAX {
        0
    } else {
        range.0 as usize
    };
    let length = if range.1 == 0 {
        usize::MAX
    } else {
        range.1 as usize
    };
    items.into_iter().skip(offset).take(length).collect()
}

pub type Store = BTreeMap<u32, Gathering>;

#[cfg(test)]
mod tests {
    use super::*;

    fn session(attribs: Vec<u32>) -> Gathering {
        Gathering {
            id: 7,
            owner: 1,
            host: 1,
            max_participants: 4,
            participants: vec![1],
            kind: Kind::Session(Session {
                game_mode: 2,
                attribs,
                open_participation: true,
                session_key: vec![1; 32],
                ..Session::default()
            }),
            ..Gathering::default()
        }
    }

    #[test]
    fn session_round_trip() {
        let g = session(vec![5, 9]);
        let mut w = Writer::new();
        g.write(&mut w, 0);
        let bytes = w.into_bytes();
        let back = Gathering::read_session(&mut Reader::new(&bytes)).unwrap();
        assert_eq!(back.id, 7);
        assert_eq!(back.session().unwrap().attribs, vec![5, 9]);
        assert_eq!(back.session().unwrap().param, EMPTY_PARAM);
    }

    #[test]
    fn criteria() {
        let g = session(vec![5, 9, 1]);
        let c = |attribs: &[&str]| {
            SearchCriteria {
                attribs: attribs.iter().map(|s| s.to_string()).collect(),
                game_mode: "2".into(),
                ..SearchCriteria::default()
            }
            .auto()
        };
        assert!(c(&["5", "", ""]).matches(&g));
        assert!(c(&["1,6", "9", "1"]).matches(&g));
        assert!(!c(&["6", "", ""]).matches(&g));
        assert!(!c(&["5", ""]).matches(&g));
    }
}
