use std::collections::{BTreeMap, BTreeSet};

use serde::Deserialize;

use super::{Doc, Npln, State, Store, last, now, values};
use crate::npln::proto::nn::npln::common::value::ValueType;
use crate::npln::proto::nn::npln::common::{MapValue, Value};

const REQUEST: &str = "@@RefereeRequest";
const PROFILE: &str = "@@Profile";
const REPORT: &str = "@@RefereeReport";
const RESULT: &str = "@@RefereeResult";

#[derive(Deserialize, Clone, Copy, Debug)]
#[serde(deny_unknown_fields)]
pub struct Outcome {
    won: i64,
    lost: i64,
    drawn: i64,
}

#[derive(Clone, Copy, PartialEq)]
enum Stage {
    Accepted = -1,
    Started = 0,
    Decided = 1,
}

impl Stage {
    fn word(self) -> &'static str {
        match self {
            Self::Accepted => "accepted",
            Self::Started => "started",
            Self::Decided => "decided",
        }
    }
}

pub struct Battle {
    result: String,
    users: BTreeSet<String>,
    ready: BTreeSet<String>,
    reported: BTreeSet<String>,
    stage: Stage,
}

fn part<'a>(name: &'a str, kind: &str) -> Option<(&'a str, &'a str)> {
    let (root, rest) = name.split_once(kind)?;
    let id = rest.strip_prefix('/')?.split('/').next()?;
    (!id.is_empty()).then_some((root, id))
}

fn users(request: &MapValue) -> BTreeSet<String> {
    match values::get(Some(request), "users") {
        Some(ValueType::ArrayValue(a)) => a
            .values
            .iter()
            .filter_map(|v| match &v.value_type {
                Some(ValueType::StringValue(s)) => Some(last(s).to_string()),
                _ => None,
            })
            .collect(),
        _ => BTreeSet::new(),
    }
}

fn judge(report: &mut MapValue, outcome: Outcome) {
    let winner = match values::get(Some(report), "team_result") {
        Some(ValueType::MapValue(team)) => values::get_int(Some(team), "winner"),
        _ => None,
    };
    let entries: Vec<&mut Value> = match report
        .fields
        .get_mut("personal_result")
        .and_then(|v| v.value_type.as_mut())
    {
        Some(ValueType::MapValue(m)) => m.fields.values_mut().collect(),
        Some(ValueType::ArrayValue(a)) => a.values.iter_mut().collect(),
        _ => return,
    };
    let teams: BTreeSet<i64> = entries
        .iter()
        .filter_map(|e| match &e.value_type {
            Some(ValueType::MapValue(m)) => values::get_int(Some(m), "team"),
            _ => None,
        })
        .collect();
    for entry in entries {
        let Some(ValueType::MapValue(player)) = &mut entry.value_type else {
            continue;
        };
        let Some(team) = values::get_int(Some(player), "team") else {
            continue;
        };
        let result = match winner {
            Some(w) if w == team => outcome.won,
            Some(w) if teams.contains(&w) => outcome.lost,
            _ => outcome.drawn,
        };
        player
            .fields
            .entry("deemed_result".into())
            .or_insert_with(|| values::integer(result));
    }
}

impl Store {
    fn all_in(&self, gsid: &str, battle: &Battle, seen: &BTreeSet<String>) -> bool {
        let present = self.ranked(gsid);
        let playing: Vec<_> = present
            .iter()
            .filter(|(_, m)| battle.users.contains(last(&m.uid)))
            .collect();
        let awaited = if playing.is_empty() {
            present.iter().collect()
        } else {
            playing
        };
        !seen.is_empty() && awaited.iter().all(|(uss, _)| seen.contains(*uss))
    }

    fn rule(&mut self, gsid: &str, id: &str, news: MapValue) {
        let Some(battle) = self.battles.get(gsid).and_then(|b| b.get(id)) else {
            return;
        };
        let (name, status) = (battle.result.clone(), battle.stage as i64);
        self.version += 1;
        let time = now();
        let docs = self.docs.entry(gsid.to_string()).or_default();
        let doc = docs.entry(name).or_insert(Doc {
            fields: MapValue::default(),
            created: time,
            updated: time,
            version: 0,
        });
        doc.fields.fields.extend(news.fields);
        let own = [
            ("request_id", values::string(id)),
            ("status", values::integer(status)),
        ];
        doc.fields
            .fields
            .extend(own.map(|(k, v)| (k.to_string(), v)));
        doc.updated = time;
        doc.version = self.version;
    }

    fn step(&mut self, gsid: &str, id: &str) -> Option<Stage> {
        let battle = self.battles.get(gsid)?.get(id)?;
        let next = match battle.stage {
            Stage::Accepted if self.all_in(gsid, battle, &battle.ready) => Stage::Started,
            Stage::Started if self.all_in(gsid, battle, &battle.reported) => Stage::Decided,
            _ => return None,
        };
        self.battles.get_mut(gsid)?.get_mut(id)?.stage = next;
        Some(next)
    }
}

impl Npln {
    fn outcome(&self, tenant: &str) -> Option<Outcome> {
        let title = self.title_for(tenant).name.as_str();
        self.described
            .iter()
            .map(|d| &d.description)
            .filter(|d| d.title.as_deref() == Some(title))
            .find_map(|d| d.referee)
    }

    pub(super) fn referee_reads(&self, state: &mut State, at: (&str, &str, &str), name: &str) {
        let (tenant, gsid, uss) = at;
        let Some(outcome) = self.outcome(tenant) else {
            return;
        };
        let store = &mut state.gamesync;
        let written = store
            .docs
            .get(gsid)
            .and_then(|d| d.get(name))
            .map(|d| d.fields.clone());
        let Some(mut written) = written else {
            return;
        };
        let battles = store.battles.entry(gsid.to_string()).or_default();
        let mut news = MapValue::default();
        let id = if let Some((root, id)) = part(name, REQUEST) {
            if !battles.contains_key(id) {
                battles.retain(|_, b| b.stage != Stage::Decided);
                battles.insert(
                    id.to_string(),
                    Battle {
                        result: format!("{root}{RESULT}/{id}"),
                        users: users(&written),
                        ready: BTreeSet::new(),
                        reported: BTreeSet::new(),
                        stage: Stage::Accepted,
                    },
                );
                news = written;
                Self::tell(state, gsid, Stage::Accepted);
            }
            id
        } else if let Some((_, id)) = part(name, PROFILE) {
            if let Some(battle) = battles.get_mut(id) {
                battle.ready.insert(uss.to_string());
            }
            id
        } else if let Some((_, id)) = part(name, REPORT) {
            if let Some(battle) = battles.get_mut(id) {
                if battle.reported.is_empty() {
                    judge(&mut written, outcome);
                    news = written;
                }
                battle.reported.insert(uss.to_string());
            }
            id
        } else {
            return;
        };
        let stage = state.gamesync.step(gsid, id);
        state.gamesync.rule(gsid, id, news);
        if let Some(stage) = stage {
            Self::tell(state, gsid, stage);
        }
    }

    pub(super) fn referee_misses(state: &mut State, gsid: &str) {
        if state.gamesync.ranked(gsid).is_empty() {
            state.gamesync.battles.remove(gsid);
            return;
        }
        let ids: Vec<String> = state
            .gamesync
            .battles
            .get(gsid)
            .into_iter()
            .flat_map(BTreeMap::keys)
            .cloned()
            .collect();
        for id in ids {
            if let Some(stage) = state.gamesync.step(gsid, &id) {
                state.gamesync.rule(gsid, &id, MapValue::default());
                Self::tell(state, gsid, stage);
            }
        }
    }

    fn tell(state: &mut State, gsid: &str, stage: Stage) {
        let sessions = &mut state.sessions;
        if let Some(room) = sessions.rooms.get(gsid) {
            sessions.journal.battle(room, stage.word());
        }
    }
}
