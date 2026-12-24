use prost_reflect::{DynamicMessage, ReflectMessage, Value};
use sha1_smol::Sha1;
use toml::Table;
use tonic::Status;

use super::calls::{Outcome, Run, asked, bad, missing};
use super::description::label;
use super::records::{Record, Store, parent_of};
use super::words::Word;
use super::{fields, matching};

fn digits(count: usize) -> String {
    (0..count)
        .map(|_| char::from(b'0' + rand::random::<u8>() % 10))
        .collect()
}

impl Run<'_> {
    fn edit(
        &mut self,
        kind: &str,
        name: &str,
        change: impl FnOnce(&mut DynamicMessage) -> Result<(), String>,
    ) -> Result<(), Status> {
        let edited = self
            .store
            .edit(self.title.kind(kind), kind, name, false, change);
        edited.map(|_| ()).map_err(bad)
    }

    fn create(
        &mut self,
        kind_name: &str,
        mut message: DynamicMessage,
        parent: &str,
        id: String,
        set: &Table,
    ) -> Result<String, Status> {
        let kind = self.title.kind(kind_name);
        let scope = self.scope();
        let user = self.who.user();
        let signed = || self.signed();
        let parent = match (parent, kind.parent.as_deref()) {
            ("", Some("tenant")) => self.who.tenant(),
            ("", Some("user")) => self.who.user_name(&signed()?),
            ("", _) => return Err(Status::invalid_argument("parent is missing")),
            (given, _) => self.full(given),
        };
        let given = fields::name(&message);
        let name = match (&kind.singleton, &kind.collection) {
            _ if kind.given_name && !given.is_empty() => self.full(&given),
            (Some(part), _) => format!("{parent}/{part}"),
            (None, collection) => {
                let id = match id {
                    _ if kind.id.is_some() => signed()?,
                    id if id.is_empty() => self.who.fresh_id(),
                    id => id,
                };
                format!(
                    "{parent}/{}/{id}",
                    collection.as_deref().unwrap_or_default()
                )
            }
        };
        let holder = kind
            .parent
            .as_deref()
            .filter(|p| !["tenant", "user"].contains(p));
        if let Some(holder) = holder
            && self.store.get(holder, &parent).is_none()
        {
            return Err(missing(holder));
        }
        let fresh = self.store.get(kind_name, &name).is_none();
        if !fresh && self.call.strict {
            let what = label(kind_name);
            return Err(Status::already_exists(format!("the {what} exists")));
        }
        message.set_field_by_name("name", Value::String(name.clone()));
        fields::fill(&scope, &mut message, &kind.defaults).map_err(bad)?;
        fields::assign(&scope, &mut message, set).map_err(bad)?;
        fields::raise(&scope, &mut message, &self.call.floor).map_err(bad)?;
        if let Some(code) = &kind.code
            && fields::text(&message, &code.field).is_empty()
        {
            let unused = std::iter::repeat_with(|| digits(code.digits)).find(|made| {
                let mut all = self.store.all(kind_name);
                !all.any(|r| fields::text(&r.message, &code.field) == *made)
            });
            let made = unused.unwrap_or_default();
            fields::put(&mut message, &code.field, Value::String(made)).map_err(bad)?;
        }
        Store::stamp(&mut message, &kind.stamp.create);
        self.store.touch(kind, &mut message);
        self.store.insert(
            kind_name,
            Record {
                message,
                maker: user,
            },
        );
        if fresh && let (Some(holder), Some(count)) = (holder, &kind.count) {
            self.edit(holder, &parent, |m| {
                fields::bump(m, count);
                Ok(())
            })?;
        }
        Ok(name)
    }

    fn keyed(&self) -> String {
        let scope = self.scope();
        let parts = self
            .call
            .key
            .iter()
            .map(|path| match scope.word(&format!("request.{path}")) {
                Some(Ok(Some(Word::Value(Value::List(items))))) => {
                    let mut names: Vec<_> = items.iter().map(|i| format!("{i:?}")).collect();
                    names.sort();
                    names.join(",")
                }
                _ => scope.string(path),
            });
        let key: Vec<String> = parts.collect();
        Sha1::from(key.join("|")).digest().to_string()[..16].to_string()
    }

    pub(super) fn create_each(&mut self) -> Result<Outcome, Status> {
        let call = self.call;
        let sources: Vec<DynamicMessage> = match &call.each {
            Some(each) => match fields::get(self.request, each) {
                Some(Value::List(items)) => items
                    .iter()
                    .filter_map(|v| v.as_message().cloned())
                    .collect(),
                _ => Vec::new(),
            },
            None => vec![self.request.clone()],
        };
        let mut names = Vec::new();
        for source in &sources {
            let message = self.input(source, &call.record, call.from.as_deref());
            let own = |path: Option<&str>| match asked(source, path) {
                empty if empty.is_empty() => asked(self.request, path),
                given => given,
            };
            let parent = own(Some(call.parent.as_deref().unwrap_or("parent")));
            let id = match call.key.is_empty() {
                true => own(call.id.as_deref()),
                false => self.keyed(),
            };
            names.push(self.create(
                &call.record,
                message,
                parent.trim_end_matches('/'),
                id,
                &call.set,
            )?);
        }
        for name in &names {
            matching::settle(self.title, self.store, self.who, &call.record, name);
        }
        let records: Vec<_> = names
            .iter()
            .filter_map(|n| self.current(&call.record, n))
            .collect();
        Ok(Outcome {
            record: records.first().cloned(),
            records,
            ..Outcome::default()
        })
    }

    pub(super) fn host(&mut self) -> Result<Outcome, Status> {
        let call = self.call;
        let member_kind = call.member.as_deref().unwrap_or_default();
        let owner = call.owner.as_deref().unwrap_or_default();
        let group = self.input(self.request, &call.record, call.from.as_deref());
        let parent = asked(
            self.request,
            Some(call.parent.as_deref().unwrap_or("parent")),
        );
        let id = asked(self.request, call.id.as_deref());
        let group = self.create(&call.record, group, &parent, id, &call.set)?;
        let member = self.input(self.request, member_kind, call.member_from.as_deref());
        let member = self.create(member_kind, member, &group, String::new(), &Table::new())?;
        self.edit(&call.record, &group, |m| {
            m.try_set_field_by_name(owner, Value::String(member.clone()))
                .map_err(|e| e.to_string())
        })?;
        matching::settle(self.title, self.store, self.who, member_kind, &member);
        Ok(Outcome {
            record: self.current(&call.record, &group),
            member: self.current(member_kind, &member),
            ..Outcome::default()
        })
    }

    pub(super) fn update(&mut self) -> Result<Outcome, Status> {
        let call = self.call;
        let kind = self.title.kind(&call.record);
        let input = self.input(self.request, &call.record, call.from.as_deref());
        let name = self.full(&fields::name(&input));
        if !self.store.has(self.title, &call.record, &name) {
            if !call.upsert {
                return Err(missing(&call.record));
            }
            self.store.bare(self.title, &call.record, &name);
        }
        let mask = call
            .mask
            .as_deref()
            .and_then(|m| fields::get(self.request, m));
        let paths: Vec<String> = match mask
            .as_ref()
            .and_then(|m| fields::get(m.as_message()?, "paths"))
        {
            Some(Value::List(paths)) => paths
                .iter()
                .filter_map(|p| p.as_str().map(str::to_string))
                .collect(),
            _ => Vec::new(),
        };
        self.edit(&call.record, &name, |m| {
            let fields_of = m.descriptor();
            let copy = |to: &mut DynamicMessage, from: &DynamicMessage, path: &str| {
                let Some(field) = fields_of.get_field_by_name(path) else {
                    return;
                };
                match from.has_field(&field) {
                    true => to.set_field(&field, from.get_field(&field).into_owned()),
                    false => to.clear_field(&field),
                }
            };
            if paths.is_empty() {
                let old = std::mem::replace(m, input.clone());
                m.set_field_by_name("name", Value::String(name.clone()));
                kind.fixed.iter().for_each(|path| copy(m, &old, path));
            } else {
                let open =
                    |path: &String| kind.mutable.as_ref().is_none_or(|all| all.contains(path));
                paths
                    .iter()
                    .filter(|p| open(p))
                    .for_each(|path| copy(m, &input, path));
            }
            Store::stamp(m, &kind.stamp.update);
            Ok(())
        })?;
        matching::settle(self.title, self.store, self.who, &call.record, &name);
        Ok(Outcome {
            record: self.current(&call.record, &name),
            ..Outcome::default()
        })
    }

    pub(super) fn set(&mut self) -> Result<Outcome, Status> {
        let call = self.call;
        let name = self.target();
        if !self.store.has(self.title, &call.record, &name) {
            return Err(missing(&call.record));
        }
        let version = self.title.kind(&call.record).version.as_deref();
        let given = asked(self.request, call.etag.as_deref());
        let held = self.current(&call.record, &name);
        let held = held.zip(version).map(|(m, field)| fields::text(&m, field));
        if !given.is_empty() && held.is_some_and(|held| held != given) {
            return Err(Status::aborted(format!(
                "the {} changed",
                label(&call.record)
            )));
        }
        let scope = self.scope();
        self.edit(&call.record, &name, |m| {
            fields::assign(&scope, m, &call.set)?;
            fields::raise(&scope, m, &call.floor)
        })?;
        for (child, table) in &call.children {
            let kind = self.title.kind(child);
            let under = self
                .store
                .names(child, |member, _| parent_of(kind, member) == name);
            for member in under {
                self.edit(child, &member, |m| fields::assign(&scope, m, table))?;
            }
        }
        matching::settle(self.title, self.store, self.who, &call.record, &name);
        Ok(Outcome {
            record: self.current(&call.record, &name),
            ..Outcome::default()
        })
    }

    pub(super) fn delete(&mut self) -> Result<Outcome, Status> {
        let call = self.call;
        let name = self.target();
        match self.store.get(&call.record, &name) {
            None if call.strict => return Err(missing(&call.record)),
            None => return Ok(Outcome::default()),
            Some(held)
                if !call.unless.is_empty()
                    && fields::matches(&self.scope(), &held.message, &call.unless) =>
            {
                let what = label(&call.record);
                return Err(Status::failed_precondition(format!(
                    "the {what} is past that"
                )));
            }
            Some(_) => {}
        }
        self.store.remove(&call.record, &name);
        call.with
            .iter()
            .for_each(|kind| self.store.remove_under(kind, &name));
        Ok(Outcome::default())
    }

    pub(super) fn finish(&mut self) -> Result<Outcome, Status> {
        let call = self.call;
        let name = self.target();
        let done = self
            .store
            .remove(&call.record, &name)
            .ok_or_else(|| missing(&call.record))?;
        if let Some(rule) = &self.title.kind(&call.record).finish {
            let tallies = self
                .store
                .names(&rule.tally, |n, _| name.starts_with(&format!("{n}/")));
            for tally in tallies {
                self.edit(&rule.tally, &tally, |m| {
                    fields::bump(m, &rule.count);
                    let raised =
                        |flag: &str| fields::get(&done.message, flag) == Some(Value::Bool(true));
                    let counters = rule.flags.iter().filter(|(flag, _)| raised(flag));
                    counters.for_each(|(_, counter)| fields::bump(m, counter));
                    Ok(())
                })?;
            }
        }
        Ok(Outcome {
            record: Some(done.message),
            ..Outcome::default()
        })
    }
}
