use std::cmp::Ordering;

use prost_reflect::Value;

use super::run::{Bound, Run, part};
use super::shelf::Key;
use super::values::{number, order};
use super::{Select, Source};

pub struct Picked {
    pub bound: Bound,
    place: u64,
    rank: u64,
}

const FROM_THE_START: u64 = u32::MAX as u64;

impl<'a> Run<'a> {
    fn rows(&mut self, select: &'a Select, kind: &str) -> Vec<Bound> {
        let prefix = match &select.under_kind {
            Some(parent) => self.bound_key(parent),
            None => self.key(&select.under),
        };
        let Some(prefix) = prefix else {
            return Vec::new();
        };
        let row = |key: Key| Bound::Row(kind.to_string(), key);
        if let Some(ids) = &select.ids {
            let Some(Value::List(ids)) = self.eval(ids) else {
                return Vec::new();
            };
            let keys = ids.iter().filter_map(|id| {
                let mut key = prefix.clone();
                key.push(part(id)?);
                self.shelf.get(kind, &key).map(|_| key)
            });
            return keys.map(row).collect();
        }
        let mut found: Vec<(u64, Key)> = self
            .shelf
            .under(kind, &prefix)
            .map(|(key, held)| (held.order, key.clone()))
            .collect();
        found.sort_unstable();
        found.into_iter().map(|(_, key)| row(key)).collect()
    }

    pub fn pick(&mut self, select: &Select, picked: &Picked) {
        self.bind(&select.name, picked.bound.clone());
        self.bind("place", Bound::Value(Value::U64(picked.place)));
        self.bind("rank", Bound::Value(Value::U64(picked.rank)));
    }

    fn with<T>(
        &mut self,
        select: &Select,
        picked: &Picked,
        then: impl FnOnce(&mut Self) -> T,
    ) -> T {
        let mark = self.mark();
        self.pick(select, picked);
        let result = then(self);
        self.back_to(mark);
        result
    }

    pub fn select(&mut self, select: &'a Select) -> (Vec<Picked>, usize) {
        let bounds = match &select.source {
            Source::Kind(kind) => self.rows(select, kind),
            Source::Items(list) => match self.eval(list) {
                Some(Value::List(items)) => items.into_iter().map(Bound::Value).collect(),
                _ => Vec::new(),
            },
        };
        let mut found: Vec<Picked> = (0..)
            .zip(bounds)
            .map(|(place, bound)| Picked {
                bound,
                place,
                rank: 0,
            })
            .collect();
        if let Some(filter) = &select.filter {
            found.retain(|picked| self.with(select, picked, |run| run.is(filter)));
        }
        if !select.sort.is_empty() {
            found = self.sorted(select, found);
        }
        if select.reverse.as_ref().is_some_and(|cond| self.is(cond)) {
            found.reverse();
        }
        for (rank, picked) in (1..).zip(&mut found) {
            picked.rank = rank;
        }
        let total = found.len();
        if let Some(range) = &select.range {
            let range = self.eval(range);
            let part = |name: &str| {
                let message = range.as_ref()?.as_message()?;
                let value = message.get_field_by_name(name)?;
                u64::try_from(number(&value)?).ok()
            };
            let offset = part("offset").filter(|o| *o < FROM_THE_START).unwrap_or(0);
            let size = part("size").filter(|size| *size != 0);
            found.drain(..(offset as usize).min(total));
            found.truncate(size.map_or(total, |size| size as usize));
        }
        if let Some(limit) = &select.limit {
            let limit = self.eval(limit).as_ref().and_then(number);
            found.truncate(limit.map_or(total, |most| most.max(0) as usize));
        }
        (found, total)
    }

    fn sorted(&mut self, select: &'a Select, found: Vec<Picked>) -> Vec<Picked> {
        let mut keyed: Vec<(Vec<Option<Value>>, Picked)> = Vec::new();
        for picked in found {
            let by = select.sort.iter();
            let keys = self.with(select, &picked, |run| {
                by.map(|(by, _)| run.eval(by)).collect()
            });
            keyed.push((keys, picked));
        }
        keyed.sort_by(|(a, _), (b, _)| {
            let pairs = a.iter().zip(b).zip(&select.sort);
            let mut orders = pairs.map(|((a, b), (_, down))| {
                let order = match (a, b) {
                    (Some(a), Some(b)) => order(a, b),
                    (a, b) => a.is_some().cmp(&b.is_some()),
                };
                if *down { order.reverse() } else { order }
            });
            orders
                .find(|o| *o != Ordering::Equal)
                .unwrap_or(Ordering::Equal)
        });
        keyed.into_iter().map(|(_, picked)| picked).collect()
    }

    pub fn each<T>(
        &mut self,
        select: &'a Select,
        mut show: impl FnMut(&mut Self) -> Option<T>,
    ) -> Vec<T> {
        let (found, total) = self.select(select);
        let mark = self.mark();
        self.bind("total", Bound::Value(Value::U64(total as u64)));
        let shown = found
            .iter()
            .filter_map(|picked| self.with(select, picked, &mut show))
            .collect();
        self.back_to(mark);
        shown
    }
}
