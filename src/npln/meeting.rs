use std::collections::BTreeMap;

use serde::Deserialize;

use super::proto::nn::npln::common::MapValue;
use super::proto::nn::npln::common::value::ValueType;
use super::values;

#[derive(Deserialize, Clone, Default, Debug)]
#[serde(deny_unknown_fields)]
pub struct Meeting {
    pub players: Option<Players>,
    #[serde(default)]
    pub teams: BTreeMap<String, Size>,
    #[serde(default)]
    pub shown: bool,
    #[serde(flatten)]
    pub asks: Asks,
}

#[derive(Deserialize, Clone, Copy, Debug)]
#[serde(untagged)]
pub enum Players {
    All(usize),
    Between(Size),
}

impl Players {
    fn size(self) -> Size {
        match self {
            Self::All(n) => Size { min: n, max: n },
            Self::Between(size) => size,
        }
    }
}

#[derive(Deserialize, Clone, Copy, Debug)]
#[serde(deny_unknown_fields)]
pub struct Size {
    pub min: usize,
    pub max: usize,
}

#[derive(Deserialize, Clone, Default, Debug)]
pub struct Asks {
    #[serde(default)]
    pub same: Vec<String>,
    #[serde(default)]
    pub fit: Vec<String>,
    #[serde(default)]
    pub most: Vec<String>,
}

#[derive(Deserialize, Clone, Debug)]
#[serde(deny_unknown_fields)]
pub struct Search {
    pub of: String,
    #[serde(flatten)]
    pub asks: Asks,
}

impl Asks {
    pub fn met(&self, asker: Option<&MapValue>, host: Option<&MapValue>) -> bool {
        self.same.iter().all(|k| given(asker, k) == given(host, k))
            && self
                .fit
                .iter()
                .all(|k| given(asker, k).is_none_or(|v| given(host, k) == Some(v)))
            && self.most.iter().all(|k| {
                let (Some(limit), Some(value)) = (given(asker, k), given(host, k)) else {
                    return true;
                };
                values::order(value, limit).is_some_and(std::cmp::Ordering::is_le)
            })
    }
}

fn given<'a>(map: Option<&'a MapValue>, key: &str) -> Option<&'a ValueType> {
    values::get(map, key).filter(|v| !matches!(v, ValueType::StringValue(s) if s.is_empty()))
}

impl Meeting {
    pub fn check(&self) -> Result<(), String> {
        if self.players.is_some() != self.teams.is_empty() {
            return Err("a meeting has either players or teams".into());
        }
        let players = self.players.map(Players::size);
        if self.capacity() == 0
            || players.is_some_and(|p| p.min == 0)
            || self.teams.values().chain(&players).any(|t| t.min > t.max)
        {
            return Err("a meeting's sizes leave no place".into());
        }
        Ok(())
    }

    pub fn capacity(&self) -> usize {
        match self.players {
            Some(players) => players.size().max,
            None => self.teams.values().map(|t| t.max).sum(),
        }
    }

    pub fn seat<'a>(
        &self,
        held: impl Iterator<Item = &'a str>,
        asked: impl Iterator<Item = &'a str>,
    ) -> Option<Vec<String>> {
        let mut taken: Vec<String> = held.map(str::to_string).collect();
        let before = taken.len();
        for team in asked {
            let free = |name: &str, size: &Size| {
                taken.iter().filter(|t| t.as_str() == name).count() < size.max
            };
            let place = if self.players.is_some() {
                (taken.len() < self.capacity()).then(|| team.to_string())
            } else if team.is_empty() {
                self.teams
                    .iter()
                    .find(|(name, size)| free(name, size))
                    .map(|(name, _)| name.clone())
            } else {
                self.teams
                    .get(team)
                    .filter(|size| free(team, size))
                    .map(|_| team.to_string())
            };
            taken.push(place?);
        }
        Some(taken.split_off(before))
    }

    pub fn ready<'a>(&self, held: impl Iterator<Item = &'a str>) -> bool {
        let held: Vec<&str> = held.collect();
        match self.players {
            Some(players) => held.len() >= players.size().min,
            None => self
                .teams
                .iter()
                .all(|(name, size)| held.iter().filter(|t| *t == name).count() >= size.min),
        }
    }

    pub fn starts<'a>(&self, mut teams: impl Iterator<Item = &'a str>) -> bool {
        self.players.is_some() || teams.any(|t| self.teams.get(t).is_some_and(|size| size.min > 0))
    }

    pub fn refills(&self) -> bool {
        let players = self.players.map(Players::size);
        self.teams
            .values()
            .chain(&players)
            .any(|size| size.min < size.max)
    }

    pub fn open<'a>(&self, held: impl Iterator<Item = &'a str>) -> bool {
        self.players.is_some() || self.ready(held)
    }
}

#[cfg(test)]
mod tests {
    use super::super::values::{fields, integer, string};
    use super::*;

    fn raid() -> Meeting {
        toml::from_str(
            r#"
            teams = { host = { min = 1, max = 1 }, guest = { min = 0, max = 3 } }
            fit = ["boss"]
            most = ["level"]
            shown = true
            "#,
        )
        .unwrap()
    }

    #[test]
    fn a_word_given_by_one_side_only_keeps_two_players_apart() {
        let asks: Asks = toml::from_str(r#"same = ["word"]"#).unwrap();
        let word = |w: &str| fields([("word", string(w)), ("score", integer(w.len() as i64))]);
        let none = fields([("score", integer(9))]);
        assert!(asks.met(Some(&word("a")), Some(&word("a"))));
        assert!(!asks.met(Some(&word("a")), Some(&word("b"))));
        assert!(!asks.met(Some(&word("a")), Some(&none)));
        assert!(!asks.met(Some(&none), Some(&word("a"))));
        assert!(asks.met(Some(&none), Some(&word(""))));
        assert!(asks.met(None, None));
    }

    #[test]
    fn a_guest_asks_for_a_boss_or_for_any_up_to_a_level() {
        let asks = raid().asks;
        let host = fields([("boss", integer(25)), ("level", integer(5))]);
        let ask = |pairs: &[(&str, i64)]| {
            let map = MapValue {
                fields: pairs
                    .iter()
                    .map(|(k, v)| (k.to_string(), integer(*v)))
                    .collect(),
            };
            asks.met(Some(&map), Some(&host))
        };
        assert!(ask(&[("boss", 25), ("level", 5)]));
        assert!(ask(&[("level", 6)]));
        assert!(!ask(&[("level", 4)]));
        assert!(!ask(&[("boss", 26), ("level", 5)]));
        assert!(!ask(&[("boss", 25), ("level", 3)]));
    }

    #[test]
    fn seats_follow_the_teams() {
        let raid = raid();
        assert_eq!(raid.capacity(), 4);
        assert!(raid.starts(["host"].into_iter()) && !raid.starts(["guest"].into_iter()));
        assert!(raid.ready(["host"].into_iter()) && !raid.ready(["guest"].into_iter()));
        let held = ["host", "guest", "guest"];
        let seat = |team: &'static str| raid.seat(held.into_iter(), [team].into_iter());
        assert_eq!(seat("guest"), Some(vec!["guest".to_string()]));
        assert_eq!(seat(""), Some(vec!["guest".to_string()]));
        assert_eq!(seat("host"), None);
        assert_eq!(seat("other"), None);
        let full = held.into_iter().chain(["guest"]);
        assert_eq!(raid.seat(full, ["guest"].into_iter()), None);
        let duel: Meeting = toml::from_str("players = 2").unwrap();
        assert!(!duel.refills() && raid.refills());
        assert!(!duel.ready([""].into_iter()) && duel.ready(["", "x"].into_iter()));
        assert_eq!(duel.seat(["", ""].into_iter(), [""].into_iter()), None);
    }

    #[test]
    fn a_misspelled_key_is_refused() {
        assert!(toml::from_str::<Meeting>("players = 2\nsmae = [\"password\"]").is_err());
        assert!(toml::from_str::<Search>("of = \"Raid\"\nmots = [\"level\"]").is_err());
    }

    #[test]
    fn a_meeting_without_a_size_is_refused() {
        let check = |text: &str| toml::from_str::<Meeting>(text).unwrap().check();
        assert!(check("same = []").is_err());
        assert!(check("players = 0").is_err());
        assert!(check("players = 2\nteams = { a = { min = 1, max = 1 } }").is_err());
        assert!(check("teams = { a = { min = 2, max = 1 } }").is_err());
        assert!(check("players = { min = 3, max = 2 }").is_err());
        assert!(check("players = { min = 0, max = 2 }").is_err());
        assert!(check("players = { min = 2, max = 8 }").is_ok());
        assert!(raid().check().is_ok());
    }
}
