use std::collections::{BTreeMap, BTreeSet};
use std::time::{SystemTime, UNIX_EPOCH};

use prost_reflect::DynamicMessage;

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum Part {
    Number(u64),
    Text(String),
}

pub type Key = Vec<Part>;

pub struct Row {
    pub message: DynamicMessage,
    pub maker: u64,
    pub order: u64,
}

type Rows = BTreeMap<Key, Row>;

#[derive(Default)]
pub struct Shelf {
    kinds: BTreeMap<String, Rows>,
    changed: BTreeSet<String>,
    last: u64,
    ids: BTreeMap<String, u64>,
}

const ORDERS_IN_A_SECOND: u64 = 1 << 20;

impl Shelf {
    pub fn get(&self, kind: &str, key: &Key) -> Option<&Row> {
        self.kinds.get(kind)?.get(key)
    }

    pub fn edit(&mut self, kind: &str, key: &Key) -> Option<&mut Row> {
        let row = self.kinds.get_mut(kind)?.get_mut(key)?;
        self.changed.insert(kind.to_string());
        Some(row)
    }

    pub fn put(&mut self, kind: &str, key: Key, message: DynamicMessage, maker: u64) {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_secs() * ORDERS_IN_A_SECOND);
        let order = now.max(self.last + 1);
        self.changed.insert(kind.to_string());
        let row = Row {
            message,
            maker,
            order,
        };
        self.restore(kind, key, row);
    }

    pub fn restore(&mut self, kind: &str, key: Key, row: Row) {
        self.last = self.last.max(row.order);
        self.kinds
            .entry(kind.to_string())
            .or_default()
            .insert(key, row);
    }

    pub fn forget(&mut self, kind: &str, key: &Key) {
        if let Some(rows) = self.kinds.get_mut(kind) {
            rows.remove(key);
        }
    }

    pub fn remove_under(&mut self, kind: &str, prefix: &[Part]) {
        let keys: Vec<Key> = self.under(kind, prefix).map(|(k, _)| k.clone()).collect();
        for key in &keys {
            self.forget(kind, key);
        }
        if !keys.is_empty() {
            self.changed.insert(kind.to_string());
        }
    }

    pub fn under<'a>(
        &'a self,
        kind: &str,
        prefix: &'a [Part],
    ) -> impl Iterator<Item = (&'a Key, &'a Row)> {
        self.kinds
            .get(kind)
            .into_iter()
            .flat_map(move |rows| rows.range(prefix.to_vec()..))
            .take_while(move |(key, _)| key.starts_with(prefix))
    }

    pub fn next_id(&mut self, kind: &str) -> u64 {
        let last = self.ids.entry(kind.to_string()).or_default();
        *last += 1;
        *last
    }

    pub fn take_changed(&mut self) -> BTreeSet<String> {
        std::mem::take(&mut self.changed)
    }
}

pub fn spell(key: &[Part]) -> String {
    let parts = key.iter().map(|part| match part {
        Part::Number(number) => number.to_string(),
        Part::Text(text) => {
            let bytes = text.bytes().map(|b| format!("{b:02x}"));
            std::iter::once("~".to_string()).chain(bytes).collect()
        }
    });
    parts.collect::<Vec<String>>().join("/")
}

pub fn parse(text: &str) -> Option<Key> {
    let part = |text: &str| match text.strip_prefix('~') {
        None => text.parse().ok().map(Part::Number),
        Some(hex) => {
            let pairs = (0..hex.len()).step_by(2);
            let bytes: Option<Vec<u8>> = pairs
                .map(|at| u8::from_str_radix(hex.get(at..at + 2)?, 16).ok())
                .collect();
            String::from_utf8(bytes?).ok().map(Part::Text)
        }
    };
    text.split('/').map(part).collect()
}
