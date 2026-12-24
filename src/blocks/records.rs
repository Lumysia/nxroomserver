use std::collections::BTreeMap;

use prost_reflect::{DynamicMessage, Value};

use super::description::{Described, Kind};
use super::feeds::Feeds;
use super::fields;

#[derive(Clone)]
pub struct Record {
    pub message: DynamicMessage,
    pub maker: Option<String>,
}

#[derive(Default)]
pub struct Store {
    kinds: BTreeMap<String, BTreeMap<String, Record>>,
    version: u64,
    pub standing: BTreeMap<(String, String, String), String>,
    pub feeds: Feeds,
}

pub fn parent_of<'a>(kind: &Kind, name: &'a str) -> &'a str {
    let parts = if kind.singleton.is_some() { 1 } else { 2 };
    let mut end = name.len();
    for _ in 0..parts {
        end = name[..end].rfind('/').unwrap_or(0);
    }
    &name[..end]
}

impl Store {
    pub fn get(&self, kind: &str, name: &str) -> Option<&Record> {
        self.kinds.get(kind)?.get(name)
    }

    pub fn get_mut(&mut self, kind: &str, name: &str) -> Option<&mut Record> {
        self.kinds.get_mut(kind)?.get_mut(name)
    }

    pub fn all(&self, kind: &str) -> impl Iterator<Item = &Record> {
        self.kinds.get(kind).into_iter().flat_map(BTreeMap::values)
    }

    pub fn names(&self, kind: &str, keep: impl Fn(&str, &Record) -> bool) -> Vec<String> {
        let all = self.kinds.get(kind).into_iter().flatten();
        all.filter(|(name, record)| keep(name, record))
            .map(|(name, _)| name.clone())
            .collect()
    }

    pub fn insert(&mut self, kind: &str, record: Record) {
        let name = fields::name(&record.message);
        self.kinds
            .entry(kind.to_string())
            .or_default()
            .insert(name, record);
    }

    pub fn remove(&mut self, kind: &str, name: &str) -> Option<Record> {
        self.kinds.get_mut(kind)?.remove(name)
    }

    pub fn remove_under(&mut self, kind: &str, parent: &str) {
        let prefix = format!("{parent}/");
        if let Some(records) = self.kinds.get_mut(kind) {
            records.retain(|name, _| !name.starts_with(&prefix));
        }
    }

    pub fn touch(&mut self, kind: &Kind, message: &mut DynamicMessage) {
        if let Some(field) = &kind.version {
            self.version += 1;
            message.set_field_by_name(field, Value::String(self.version.to_string()));
        }
    }

    pub fn stamp(message: &mut DynamicMessage, stamps: &[String]) {
        let at = stamps.first().and_then(|field| fields::now(message, field));
        for field in stamps {
            if let Some(at) = at.clone() {
                message.set_field_by_name(field, at);
            }
        }
    }

    pub fn bare(&mut self, title: &Described, kind_name: &str, name: &str) {
        let kind = title.kind(kind_name);
        let mut message = DynamicMessage::new(title.message(kind_name));
        message.set_field_by_name("name", Value::String(name.to_string()));
        Self::stamp(&mut message, &kind.stamp.update);
        self.touch(kind, &mut message);
        self.insert(
            kind_name,
            Record {
                message,
                maker: None,
            },
        );
    }

    pub fn has(&mut self, title: &Described, kind_name: &str, name: &str) -> bool {
        if self.get(kind_name, name).is_none() && title.kind(kind_name).on_demand {
            self.bare(title, kind_name, name);
        }
        self.get(kind_name, name).is_some()
    }

    pub fn edit(
        &mut self,
        kind: &Kind,
        kind_name: &str,
        name: &str,
        quiet: bool,
        change: impl FnOnce(&mut DynamicMessage) -> Result<(), String>,
    ) -> Result<Option<DynamicMessage>, String> {
        let Some(mut record) = self.get(kind_name, name).cloned() else {
            return Ok(None);
        };
        change(&mut record.message)?;
        if !quiet {
            self.touch(kind, &mut record.message);
        }
        let message = record.message.clone();
        self.insert(kind_name, record);
        Ok(Some(message))
    }
}
