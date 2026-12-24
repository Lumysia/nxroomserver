use std::collections::BTreeMap;

use prost_reflect::DynamicMessage;
use serde::Deserialize;
use sha1_smol::Sha1;
use toml::Table;
use tonic::Status;

use super::calls::{Outcome, Run, asked, bad};
use super::description::Described;
use super::maps;
use super::words::{Scope, Word, last};
use crate::npln::proto::nn::npln::common::MapValue;
use crate::npln::proto::nn::npln::ugcstore::v1::Document;
use crate::npln::values;

pub const DOCUMENT: &str = "nn.npln.ugcstore.v1.Document";
const MOST: usize = 32;

pub trait Documents {
    fn read(&self, name: &str) -> Option<Document>;
    fn write(&mut self, name: &str, fields: MapValue) -> Document;
    fn under(&self, folder: &str) -> Vec<Document>;
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Folder {
    pub folder: String,
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub defaults: Table,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Given {
    pub document: Option<String>,
    pub table: Option<String>,
    #[serde(default)]
    pub named: String,
    #[serde(default)]
    pub defaults: Table,
    #[serde(default)]
    pub set: Table,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Letters {
    #[serde(default)]
    pub start: String,
    pub letters: String,
    pub length: usize,
}

impl Letters {
    pub fn check(&self) -> Result<(), String> {
        let drawn = self.length.saturating_sub(self.start.len());
        match self.letters.is_empty() || drawn == 0 || drawn > 20 {
            true => Err("needs letters and 1 to 20 of them after its start".into()),
            false => Ok(()),
        }
    }

    pub fn of(&self, name: &str) -> String {
        let letters: Vec<char> = self.letters.chars().collect();
        let sum = Sha1::from(format!("{}{name}", self.start)).digest().bytes();
        let drawn = sum.iter().map(|b| letters[*b as usize % letters.len()]);
        let drawn = drawn.take(self.length.saturating_sub(self.start.len()));
        self.start.chars().chain(drawn).collect()
    }
}

pub fn named(table: &Table, name: &str) -> Table {
    table
        .iter()
        .map(|(key, value)| (key.replace("{}", name), value.clone()))
        .collect()
}

impl Described {
    pub fn show(&self, document: &Document) -> Option<Word> {
        let mut out = DynamicMessage::new(self.pool.get_message_by_name(DOCUMENT)?);
        out.transcode_from(document).ok()?;
        Some(Word::message(&out))
    }

    fn show_all(&self, documents: &[Document]) -> Option<Word> {
        let shown = documents.iter().filter_map(|d| self.show(d));
        let shown = shown.filter_map(|word| match word {
            Word::Value(value) => Some(value),
            _ => None,
        });
        Some(Word::Value(prost_reflect::Value::List(shown.collect())))
    }
}

fn none(what: &str) -> Status {
    Status::not_found(format!("no such {what}"))
}

pub fn place(scope: &Scope, folder: &Folder, fresh: &str) -> Result<String, String> {
    let id = scope.text(&folder.id)?;
    let id = if id.is_empty() { fresh } else { &id };
    Ok(format!("{}/{id}", scope.text(&folder.folder)?))
}

fn step(fields: &mut MapValue, steps: &BTreeMap<String, Vec<i64>>) {
    for (key, ladder) in steps {
        let have = values::get_int(Some(fields), key).unwrap_or_default();
        let at = usize::try_from(have).unwrap_or(0);
        if let Some(next) = ladder.get(at).or(ladder.last()) {
            fields.fields.insert(key.clone(), values::integer(*next));
        }
    }
}

impl Run<'_> {
    fn asked_for(&self) -> Result<Document, Status> {
        let found = self.documents.read(&self.target());
        found.ok_or_else(|| none("document"))
    }

    pub(super) fn open(&mut self) -> Result<Outcome, Status> {
        self.signed()?;
        let call = self.call;
        let d = &self.title.description;
        let scope = self.scope();
        let here = |path: &str| {
            let word = scope.word(&format!("request.{path}"));
            matches!(word, Some(Ok(Some(_))))
        };
        let given: Vec<_> = call.given.iter().filter(|(path, _)| here(path)).collect();
        let kind = given.iter().find_map(|(_, given)| given.document.as_ref());
        let kind = &d.documents[kind.or(call.document.as_ref()).map_or("", |k| k.as_str())];
        let name = place(&scope, kind, &self.who.fresh_id()).map_err(bad)?;
        let held = self.documents.read(&name);
        let mut fields = held
            .as_ref()
            .and_then(|d| d.fields.clone())
            .unwrap_or_default();
        let build = |table: &Table| maps::build(&scope, table).map_err(bad);
        if let Some(from) = &call.from
            && let Some(Ok(Some(Word::Value(value)))) = scope.word(&format!("request.{from}"))
            && let Some(more) = value.as_message()
        {
            maps::merge(&mut fields, &maps::typed(more));
        }
        for (_, given) in &given {
            maps::fill(&mut fields, &build(&given.defaults)?);
            if let Some(table) = &given.table {
                let table = named(&d.tables[table], &given.named);
                maps::fill(&mut fields, &build(&table)?);
            }
        }
        maps::fill(&mut fields, &build(&kind.defaults)?);
        step(&mut fields, &call.steps);
        maps::merge(&mut fields, &build(&call.set)?);
        for (_, given) in &given {
            maps::merge(&mut fields, &build(&given.set)?);
        }
        maps::raise(&mut fields, &build(&call.floor)?);
        let document = match held {
            Some(held) if held.fields.as_ref() == Some(&fields) => held,
            _ => self.documents.write(&name, fields),
        };
        Ok(Outcome::told("document", self.title.show(&document)))
    }

    pub(super) fn find(&mut self) -> Result<Outcome, Status> {
        let document = self.asked_for()?;
        Ok(Outcome::told("document", self.title.show(&document)))
    }

    pub(super) fn select(&mut self) -> Result<Outcome, Status> {
        let call = self.call;
        let scope = self.scope();
        let kind = asked(self.request, call.by.as_deref()).to_lowercase();
        let folder = call.folders.iter().rev().find(|(k, _)| kind.contains(*k));
        let folder = folder.map_or("", |(_, folder)| folder.as_str());
        let mut found = self.documents.under(&scope.text(folder).map_err(bad)?);
        found.sort_by_key(|d| {
            let at = d.update_time.unwrap_or_default();
            std::cmp::Reverse((at.seconds, at.nanos))
        });
        let limits = call.limit.iter().filter_map(|path| {
            let count: usize = scope.string(path).parse().ok()?;
            Some(count).filter(|n| *n > 0)
        });
        found.truncate(
            limits
                .chain([call.most.unwrap_or(MOST)])
                .min()
                .unwrap_or(MOST),
        );
        if found.is_empty() && call.strict {
            return Err(none("document"));
        }
        let first = found.first().and_then(|d| self.title.show(d));
        let mut outcome = Outcome::told("documents", self.title.show_all(&found));
        outcome.words.push(("document", first));
        Ok(outcome)
    }

    fn letters(&self) -> &Letters {
        let code = self.call.code.as_deref().unwrap_or_default();
        &self.title.description.codes[code]
    }

    pub(super) fn share(&mut self) -> Result<Outcome, Status> {
        self.signed()?;
        let document = self.asked_for()?;
        let code = self.letters().of(&document.name);
        let mut outcome = Outcome::told("document", self.title.show(&document));
        outcome.words.push(("code", Some(Word::text(code))));
        Ok(outcome)
    }

    pub(super) fn resolve(&mut self) -> Result<Outcome, Status> {
        let asked = self.target();
        let code = last(&asked).trim().replace('-', "").to_uppercase();
        let letters = self.letters();
        let mut all = self.documents.under(&self.who.tenant()).into_iter();
        let found = all.find(|d| letters.of(&d.name) == code);
        let found = found.ok_or_else(|| none("code"))?;
        Ok(Outcome::told("document", self.title.show(&found)))
    }

    pub(super) fn vote(&mut self) -> Result<Outcome, Status> {
        let user = self.signed()?;
        let document = self.asked_for()?;
        let tally = self.call.tally.as_deref().unwrap_or_default();
        let ballot = format!("{}/votes/{}", self.who.user_name(&user), document.name);
        if self.documents.read(&ballot).is_some() {
            return Ok(Outcome::told("document", self.title.show(&document)));
        }
        self.documents.write(&ballot, MapValue::default());
        let mut fields = document.fields.unwrap_or_default();
        let count = values::get_int(Some(&fields), tally).unwrap_or_default();
        let more = values::integer(count.saturating_add(1));
        fields.fields.insert(tally.to_string(), more);
        let document = self.documents.write(&document.name, fields);
        Ok(Outcome::told("document", self.title.show(&document)))
    }
}
