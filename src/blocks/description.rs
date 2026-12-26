use std::collections::BTreeMap;

use prost_reflect::{DescriptorPool, MessageDescriptor, MethodDescriptor};
use serde::Deserialize;
use toml::Table;

use super::clocks::Clock;
use super::documents::{Folder, Given, Letters};
use super::feeds::FeedKind;
use crate::npln::meeting::{Meeting, Search};
use crate::npln::services::gamesync::Outcome;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Description {
    pub packages: Vec<String>,
    pub title: Option<String>,
    pub referee: Option<Outcome>,
    #[serde(default)]
    pub matching: BTreeMap<String, Meeting>,
    #[serde(default)]
    pub search: BTreeMap<String, Search>,
    #[serde(default)]
    pub records: BTreeMap<String, Kind>,
    #[serde(default)]
    pub documents: BTreeMap<String, Folder>,
    #[serde(default)]
    pub tables: BTreeMap<String, Table>,
    #[serde(default)]
    pub clocks: BTreeMap<String, Clock>,
    #[serde(default)]
    pub codes: BTreeMap<String, Letters>,
    #[serde(default)]
    pub feeds: BTreeMap<String, FeedKind>,
    pub calls: BTreeMap<String, BTreeMap<String, Call>>,
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct Kind {
    pub message: String,
    pub collection: Option<String>,
    pub singleton: Option<String>,
    pub parent: Option<String>,
    pub count: Option<String>,
    pub id: Option<String>,
    #[serde(default)]
    pub given_name: bool,
    #[serde(default)]
    pub stamp: Stamp,
    #[serde(default)]
    pub defaults: Table,
    #[serde(default)]
    pub fixed: Vec<String>,
    pub mutable: Option<Vec<String>>,
    pub code: Option<Code>,
    pub version: Option<String>,
    #[serde(default)]
    pub on_demand: bool,
    #[serde(default)]
    pub kept: bool,
    pub standing: Option<Standing>,
    pub pair: Option<Pair>,
    pub exchange: Option<Exchange>,
    pub finish: Option<Finish>,
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct Stamp {
    #[serde(default)]
    pub create: Vec<String>,
    #[serde(default)]
    pub update: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Code {
    pub field: String,
    pub digits: usize,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Standing {
    pub field: String,
    pub values: Vec<String>,
    #[serde(default)]
    pub set: Table,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Pair {
    pub when: Table,
    pub size: usize,
    pub key: KeyAt,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct KeyAt {
    pub record: String,
    pub field: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Exchange {
    pub when: Table,
    pub swap: Vec<String>,
    #[serde(default)]
    pub set: Table,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Finish {
    pub tally: String,
    pub count: String,
    #[serde(default)]
    pub flags: BTreeMap<String, String>,
}

#[derive(Deserialize, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(rename_all = "lowercase")]
pub enum Block {
    Get,
    Create,
    Update,
    Set,
    Delete,
    List,
    Code,
    Host,
    Finish,
    Watch,
    Answer,
    Refuse,
    Open,
    Find,
    Select,
    Share,
    Resolve,
    Vote,
    Send,
    Receive,
}

impl Block {
    pub fn streams(self) -> bool {
        matches!(self, Self::Watch | Self::Receive)
    }

    pub fn reads(self) -> bool {
        use Block::*;
        matches!(
            self,
            Get | List | Code | Answer | Refuse | Find | Select | Share | Resolve
        )
    }

    pub fn documents(self) -> bool {
        matches!(self, Self::Open | Self::Vote)
    }
}

#[derive(Deserialize, Clone, Copy)]
#[serde(rename_all = "snake_case")]
pub enum Refusal {
    NotFound,
    FailedPrecondition,
    PermissionDenied,
    Unimplemented,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Call {
    #[serde(rename = "do")]
    pub block: Block,
    #[serde(default)]
    pub record: String,
    pub name: Option<String>,
    pub from: Option<String>,
    pub parent: Option<String>,
    pub id: Option<String>,
    pub mask: Option<String>,
    pub etag: Option<String>,
    pub each: Option<String>,
    #[serde(default)]
    pub key: Vec<String>,
    #[serde(default)]
    pub assume: Table,
    #[serde(default)]
    pub floor: Table,
    pub clock: Option<String>,
    pub status: Option<Refusal>,
    pub document: Option<String>,
    #[serde(default)]
    pub given: BTreeMap<String, Given>,
    #[serde(default)]
    pub steps: BTreeMap<String, Vec<i64>>,
    #[serde(default)]
    pub folders: BTreeMap<String, String>,
    pub by: Option<String>,
    #[serde(default)]
    pub limit: Vec<String>,
    pub most: Option<usize>,
    pub code: Option<String>,
    pub tally: Option<String>,
    pub feed: Option<String>,
    #[serde(default)]
    pub to: Vec<String>,
    #[serde(default)]
    pub hear: Vec<String>,
    pub after: Option<String>,
    #[serde(default)]
    pub upsert: bool,
    #[serde(default)]
    pub strict: bool,
    #[serde(default)]
    pub set: Table,
    #[serde(default)]
    pub children: BTreeMap<String, Table>,
    #[serde(default)]
    pub with: Vec<String>,
    #[serde(default)]
    pub unless: Table,
    #[serde(default, rename = "where")]
    pub filter: Table,
    pub member: Option<String>,
    pub member_from: Option<String>,
    pub owner: Option<String>,
    pub reply: Option<Table>,
    pub change: Option<Table>,
    #[serde(default)]
    pub until: Table,
    pub start: Option<Table>,
    pub done: Option<Table>,
    pub absent: Option<Table>,
    pub idle: Option<Table>,
}

pub struct Described {
    pub package: String,
    pub description: Description,
    pub pool: DescriptorPool,
}

pub fn label(kind: &str) -> String {
    kind.replace('_', " ")
}

impl Described {
    pub fn read(text: &str, pool: &DescriptorPool) -> Result<Vec<Self>, String> {
        let read = || toml::from_str::<Description>(text).map_err(|e| e.to_string());
        let packages = read()?.packages;
        let mut all = Vec::new();
        for package in &packages {
            let described = Self {
                package: package.clone(),
                description: read()?,
                pool: pool.clone(),
            };
            described.check()?;
            all.push(described);
        }
        Ok(all)
    }

    pub fn kind(&self, name: &str) -> &Kind {
        &self.description.records[name]
    }

    pub fn owned(&self, collection: &str) -> bool {
        let mut kinds = self.description.records.values();
        kinds.any(|k| k.id.is_some() && k.collection.as_deref() == Some(collection))
    }

    pub fn message(&self, kind: &str) -> MessageDescriptor {
        self.named(&self.kind(kind).message)
    }

    pub fn named(&self, message: &str) -> MessageDescriptor {
        self.message_named(message)
            .expect("checked when the description was read")
    }

    pub(super) fn message_named(&self, name: &str) -> Option<MessageDescriptor> {
        let find = |package: &String| self.pool.get_message_by_name(&format!("{package}.{name}"));
        find(&self.package).or_else(|| self.description.packages.iter().find_map(find))
    }

    pub fn method(&self, service: &str, method: &str) -> Option<(MethodDescriptor, &Call)> {
        let short = service.strip_prefix(&format!("{}.", self.package))?;
        let call = self.description.calls.get(short)?.get(method)?;
        let found = self.pool.get_service_by_name(service)?;
        let method = found.methods().find(|m| m.name() == method)?;
        Some((method, call))
    }
}
