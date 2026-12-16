use prost_reflect::{DynamicMessage, MessageDescriptor, MethodDescriptor, ReflectMessage, Value};
use toml::Table;
use tonic::Status;

use super::description::{Block, Call, Described, label};
use super::records::{Record, Store, parent_of};
use super::{Names, fields, matching};

pub enum Look {
    Done(DynamicMessage),
    Changed(String, DynamicMessage),
    Same(String),
}

#[derive(Default)]
struct Outcome {
    record: Option<DynamicMessage>,
    records: Vec<DynamicMessage>,
    member: Option<DynamicMessage>,
    next: String,
}

struct Run<'a> {
    title: &'a Described,
    store: &'a mut Store,
    who: &'a dyn Names,
    call: &'a Call,
    request: &'a DynamicMessage,
}

fn bad(error: String) -> Status {
    Status::internal(error)
}

fn missing(kind: &str) -> Status {
    Status::not_found(format!("{} not found", label(kind)))
}

fn asked(source: &DynamicMessage, path: Option<&str>) -> String {
    path.map(|p| fields::text(source, p)).unwrap_or_default()
}

fn digits(count: usize) -> String {
    (0..count)
        .map(|_| char::from(b'0' + rand::random::<u8>() % 10))
        .collect()
}

pub fn run(
    title: &Described,
    store: &mut Store,
    who: &dyn Names,
    method: &MethodDescriptor,
    call: &Call,
    request: &DynamicMessage,
) -> Result<DynamicMessage, Status> {
    let mut run = Run {
        title,
        store,
        who,
        call,
        request,
    };
    let outcome = match call.block {
        Block::Get => run.get()?,
        Block::Create => run.create_each()?,
        Block::Update => run.update()?,
        Block::Set => run.set()?,
        Block::Delete => run.delete()?,
        Block::List => run.list()?,
        Block::Code => run.code()?,
        Block::Host => run.host()?,
        Block::Finish => run.finish()?,
        Block::Watch => return Err(Status::unimplemented("a watch is a stream")),
    };
    run.reply(&method.output(), call.reply.as_ref(), &outcome)
}

pub fn look(
    title: &Described,
    store: &mut Store,
    who: &dyn Names,
    method: &MethodDescriptor,
    call: &Call,
    request: &DynamicMessage,
    seen: Option<&str>,
) -> Result<Look, Status> {
    let run = Run {
        title,
        store,
        who,
        call,
        request,
    };
    let name = run.target();
    if !run.store.has(title, &call.record, &name) {
        return Err(missing(&call.record));
    }
    let record = run.current(&call.record, &name);
    let outcome = Outcome {
        record: record.clone(),
        ..Outcome::default()
    };
    let record = record.ok_or_else(|| missing(&call.record))?;
    let output = method.output();
    if let Some(done) = &call.done
        && fields::matches(&record, &call.until, Some(request))
    {
        return Ok(Look::Done(run.reply(&output, Some(done), &outcome)?));
    }
    let version = title.kind(&call.record).version.as_deref();
    let version = version
        .map(|f| fields::text(&record, f))
        .unwrap_or_default();
    match &call.change {
        Some(change) if seen != Some(version.as_str()) => Ok(Look::Changed(
            version,
            run.reply(&output, Some(change), &outcome)?,
        )),
        _ => Ok(Look::Same(version)),
    }
}

pub fn idle(method: &MethodDescriptor, call: &Call) -> Option<DynamicMessage> {
    let mut message = DynamicMessage::new(method.output());
    fields::assign(&mut message, call.idle.as_ref()?, None).ok()?;
    Some(message)
}

impl Run<'_> {
    fn target(&self) -> String {
        let path = self.call.name.as_deref().unwrap_or("name");
        self.who.resolve(&fields::text(self.request, path))
    }

    fn current(&self, kind: &str, name: &str) -> Option<DynamicMessage> {
        self.store.get(kind, name).map(|r| r.message.clone())
    }

    fn input(&self, source: &DynamicMessage, kind: &str, from: Option<&str>) -> DynamicMessage {
        let wanted = self.title.message(kind);
        from.and_then(|f| fields::get(source, f))
            .and_then(|v| v.as_message().cloned())
            .filter(|m| m.descriptor() == wanted)
            .unwrap_or_else(|| DynamicMessage::new(wanted))
    }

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
        let user = self.who.user();
        let signed = || {
            user.clone()
                .ok_or_else(|| Status::unauthenticated("no valid access token"))
        };
        let parent = match (parent, kind.parent.as_deref()) {
            ("", Some("tenant")) => self.who.tenant(),
            ("", Some("user")) => self.who.user_name(&signed()?),
            ("", _) => return Err(Status::invalid_argument("parent is missing")),
            (given, _) => self.who.resolve(given),
        };
        let given = fields::name(&message);
        let name = match (&kind.singleton, &kind.collection) {
            _ if kind.given_name && !given.is_empty() => self.who.resolve(&given),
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
        message.set_field_by_name("name", Value::String(name.clone()));
        fields::fill(&mut message, &kind.defaults).map_err(bad)?;
        fields::assign(&mut message, set, Some(self.request)).map_err(bad)?;
        if let Some(code) = &kind.code
            && fields::text(&message, &code.field).is_empty()
        {
            let unused = std::iter::repeat_with(|| digits(code.digits)).find(|made| {
                let mut all = self.store.all(kind_name);
                !all.any(|r| fields::text(&r.message, &code.field) == *made)
            });
            let made = unused.unwrap_or_default();
            message.set_field_by_name(&code.field, Value::String(made));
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

    fn get(&mut self) -> Result<Outcome, Status> {
        let name = self.target();
        if !self.store.has(self.title, &self.call.record, &name) {
            return Err(missing(&self.call.record));
        }
        Ok(Outcome {
            record: self.current(&self.call.record, &name),
            ..Outcome::default()
        })
    }

    fn create_each(&mut self) -> Result<Outcome, Status> {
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
            let id = own(call.id.as_deref());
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

    fn host(&mut self) -> Result<Outcome, Status> {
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

    fn update(&mut self) -> Result<Outcome, Status> {
        let call = self.call;
        let kind = self.title.kind(&call.record);
        let input = self.input(self.request, &call.record, call.from.as_deref());
        let name = self.who.resolve(&fields::name(&input));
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

    fn set(&mut self) -> Result<Outcome, Status> {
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
        let request = self.request;
        self.edit(&call.record, &name, |m| {
            fields::assign(m, &call.set, Some(request))
        })?;
        for (child, table) in &call.children {
            let kind = self.title.kind(child);
            let under = self
                .store
                .names(child, |member, _| parent_of(kind, member) == name);
            for member in under {
                self.edit(child, &member, |m| fields::assign(m, table, Some(request)))?;
            }
        }
        matching::settle(self.title, self.store, self.who, &call.record, &name);
        Ok(Outcome {
            record: self.current(&call.record, &name),
            ..Outcome::default()
        })
    }

    fn delete(&mut self) -> Result<Outcome, Status> {
        let call = self.call;
        let name = self.target();
        match self.store.get(&call.record, &name) {
            None if call.strict => return Err(missing(&call.record)),
            None => return Ok(Outcome::default()),
            Some(held)
                if !call.unless.is_empty()
                    && fields::matches(&held.message, &call.unless, Some(self.request)) =>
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

    fn stand(&mut self) -> Result<(), Status> {
        let call = self.call;
        let kind = self.title.kind(&call.record);
        let Some(standing) = &kind.standing else {
            return Ok(());
        };
        let probe = DynamicMessage::new(self.title.message(&call.record));
        let wanted = call.filter.get(&standing.field);
        let wanted =
            wanted.and_then(|w| fields::value(&probe, &standing.field, w, Some(self.request)));
        for value in &standing.values {
            let mut message = probe.clone();
            let own = Table::from_iter([(standing.field.clone(), value.clone().into())]);
            fields::assign(&mut message, &own, None).map_err(bad)?;
            let held = fields::get(&message, &standing.field);
            let asked_for = match &wanted {
                Some(Value::List(any)) => held.is_some_and(|v| any.contains(&v)),
                Some(one) => Some(one) == held.as_ref(),
                None => false,
            };
            let key = (call.record.clone(), self.who.tenant(), value.clone());
            let stands = self.store.standing.get(&key);
            if !asked_for || stands.is_some_and(|name| self.store.get(&call.record, name).is_some())
            {
                continue;
            }
            fields::assign(&mut message, &standing.set, None).map_err(bad)?;
            let collection = kind.collection.as_deref().unwrap_or_default();
            let name = format!("{}/{collection}/{}", key.1, self.who.fresh_id());
            message.set_field_by_name("name", Value::String(name.clone()));
            Store::stamp(&mut message, &kind.stamp.create);
            self.store.touch(kind, &mut message);
            self.store.insert(
                &call.record,
                Record {
                    message,
                    maker: None,
                },
            );
            self.store.standing.insert(key, name);
        }
        Ok(())
    }

    fn list(&mut self) -> Result<Outcome, Status> {
        self.stand()?;
        let call = self.call;
        let kind = self.title.kind(&call.record);
        let parent = call
            .parent
            .as_deref()
            .map(|p| self.who.resolve(&fields::text(self.request, p)));
        let found: Vec<DynamicMessage> = self
            .store
            .all(&call.record)
            .filter(|r| {
                let under = parent
                    .as_deref()
                    .is_none_or(|p| parent_of(kind, &fields::name(&r.message)) == p);
                under && fields::matches(&r.message, &call.filter, Some(self.request))
            })
            .map(|r| r.message.clone())
            .collect();
        let size = fields::get(self.request, "page_size").and_then(|v| v.as_i32());
        let size = size.filter(|n| *n > 0).map_or(100, |n| n as usize);
        let token = fields::text(self.request, "page_token");
        let start = token.parse::<usize>().unwrap_or(0).min(found.len());
        let end = (start + size).min(found.len());
        let next = if end < found.len() {
            end.to_string()
        } else {
            String::new()
        };
        Ok(Outcome {
            records: found[start..end].to_vec(),
            next,
            ..Outcome::default()
        })
    }

    fn code(&mut self) -> Result<Outcome, Status> {
        let call = self.call;
        let asked = self.target();
        let code = asked.rsplit('/').next().unwrap_or_default();
        let field = self
            .title
            .kind(&call.record)
            .code
            .as_ref()
            .map(|c| c.field.as_str());
        let field = field.unwrap_or_default();
        let mut all = self.store.all(&call.record);
        let found = all.find(|r| !code.is_empty() && fields::text(&r.message, field) == code);
        let found = found.map(|r| r.message.clone());
        let none = || Status::not_found(format!("no {} has this code", label(&call.record)));
        Ok(Outcome {
            record: Some(found.ok_or_else(none)?),
            ..Outcome::default()
        })
    }

    fn finish(&mut self) -> Result<Outcome, Status> {
        let call = self.call;
        let name = self.target();
        let done = self
            .store
            .remove(&call.record, &name)
            .ok_or_else(|| missing(&call.record))?;
        if let Some(rule) = &self.title.kind(&call.record).finish {
            let user = self.who.user_in(&name);
            let tallies = self
                .store
                .names(&rule.tally, |n, _| self.who.user_in(n) == user);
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

    fn reply(
        &self,
        output: &MessageDescriptor,
        table: Option<&Table>,
        outcome: &Outcome,
    ) -> Result<DynamicMessage, Status> {
        let Some(table) = table else {
            let record = outcome.record.clone().filter(|r| r.descriptor() == *output);
            return Ok(record.unwrap_or_else(|| DynamicMessage::new(output.clone())));
        };
        let mut out = DynamicMessage::new(output.clone());
        for (key, wanted) in table {
            let value = match wanted.as_str() {
                Some("record") => outcome.record.clone().map(Value::Message),
                Some("record.name") => outcome
                    .record
                    .as_ref()
                    .map(|r| Value::String(fields::name(r))),
                Some("records") => Some(Value::List(
                    outcome
                        .records
                        .iter()
                        .cloned()
                        .map(Value::Message)
                        .collect(),
                )),
                Some("member") => outcome.member.clone().map(Value::Message),
                Some("next") => Some(Value::String(outcome.next.clone())),
                _ => match fields::value(&out, key, wanted, Some(self.request)) {
                    Some(Value::String(s))
                        if wanted
                            .as_str()
                            .is_some_and(|w| w.starts_with(fields::REQUEST)) =>
                    {
                        Some(Value::String(self.who.resolve(&s)))
                    }
                    other => other,
                },
            };
            if let Some(value) = value {
                out.try_set_field_by_name(key, value)
                    .map_err(|e| bad(format!("{key}: {e}")))?;
            }
        }
        Ok(out)
    }
}
