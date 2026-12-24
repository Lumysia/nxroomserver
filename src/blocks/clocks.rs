use std::cell::RefCell;
use std::collections::BTreeMap;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use prost_reflect::Value;
use serde::Deserialize;
use sha1_smol::Sha1;
use toml::Table;

use super::words::{Scope, Word, length};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Clock {
    pub every: String,
    #[serde(default)]
    pub before: u64,
    #[serde(default = "one")]
    pub count: u64,
    pub at: Option<String>,
    #[serde(default)]
    pub deal: BTreeMap<String, Vec<i64>>,
    #[serde(default)]
    pub slot: Table,
}

fn one() -> u64 {
    1
}

#[derive(Clone)]
pub struct Slot<'a> {
    clock: &'a Clock,
    number: u64,
    drawn: RefCell<BTreeMap<String, usize>>,
}

impl Clock {
    pub fn check(&self) -> Result<(), String> {
        let every = length(&self.every).filter(|e| !e.is_zero());
        every.ok_or(format!("every cannot be {:?}", self.every))?;
        match self.deal.iter().find(|(_, cards)| cards.is_empty()) {
            Some((deck, _)) => Err(format!("the deck {deck} is empty")),
            None => Ok(()),
        }
    }

    fn step(&self) -> Duration {
        length(&self.every).unwrap_or(Duration::from_secs(1))
    }

    pub fn slot(&self, at: SystemTime) -> Slot<'_> {
        let since = at.duration_since(UNIX_EPOCH).unwrap_or_default();
        self.numbered(since.as_secs() / self.step().as_secs())
    }

    fn numbered(&self, number: u64) -> Slot<'_> {
        Slot {
            clock: self,
            number,
            drawn: RefCell::default(),
        }
    }

    pub fn slots(&self, at: SystemTime) -> impl Iterator<Item = Slot<'_>> {
        let first = self.slot(at).number.saturating_sub(self.before);
        (first..first + self.count).map(|number| self.numbered(number))
    }
}

impl Slot<'_> {
    pub fn draw(&self, deck: &str) -> Option<i64> {
        let mut cards = self.clock.deal.get(deck)?.clone();
        cards.sort_by_cached_key(|card| {
            let place = format!("{}/{deck}/{card}", self.number);
            Sha1::from(place).digest().bytes()
        });
        let mut drawn = self.drawn.borrow_mut();
        let next = drawn.entry(deck.to_string()).or_default();
        let card = cards[*next % cards.len()];
        *next += 1;
        Some(card)
    }

    pub fn word(&self) -> Word {
        let step = self.clock.step();
        let start = UNIX_EPOCH + step * u32::try_from(self.number).unwrap_or(u32::MAX);
        Word::Table(BTreeMap::from([
            ("number", Word::Value(Value::U64(self.number))),
            ("start", Word::Time(start)),
            ("end", Word::Time(start + step)),
        ]))
    }
}

impl<'a> Scope<'a> {
    pub fn on(mut self, clock: &'a Clock) -> Self {
        let asked = clock.at.as_ref().and_then(|path| self.moment(path));
        let at = asked.unwrap_or_else(SystemTime::now);
        self.clock = Some((clock, at));
        self.slot = Some(clock.slot(at));
        self
    }

    fn moment(&self, path: &str) -> Option<SystemTime> {
        let found = self.word(&format!("request.{path}.seconds"))?.ok()??;
        let Word::Value(Value::I64(seconds)) = found else {
            return None;
        };
        let seconds = u64::try_from(seconds).ok().filter(|s| *s > 0)?;
        UNIX_EPOCH.checked_add(Duration::from_secs(seconds))
    }
}
