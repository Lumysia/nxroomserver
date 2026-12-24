use prost_reflect::{DynamicMessage, MessageDescriptor, MethodDescriptor, Value};
use toml::Table;

use super::description::{Block, Call, Described, Kind};
use super::documents::{DOCUMENT, named, place};
use super::words::{Scope, Word};
use super::{fields, maps};

fn needs(ok: bool, what: &str) -> Result<(), String> {
    ok.then_some(()).ok_or(what.to_string())
}

fn example(message: &MessageDescriptor) -> Option<Word> {
    Some(Word::message(&DynamicMessage::new(message.clone())))
}

impl Described {
    pub(super) fn check(&self) -> Result<(), String> {
        let d = &self.description;
        for (name, meeting) in &d.matching {
            meeting.check().map_err(|e| format!("{name}: {e}"))?;
        }
        for (name, search) in &d.search {
            let of = &search.of;
            needs(
                d.matching.contains_key(of),
                &format!("{name}: no matching {of}"),
            )?;
        }
        for (name, clock) in &d.clocks {
            clock.check().map_err(|e| format!("clocks.{name}: {e}"))?;
        }
        for (name, letters) in &d.codes {
            letters.check().map_err(|e| format!("codes.{name}: {e}"))?;
        }
        for (name, feed) in &d.feeds {
            let at = |e: String| format!("feeds.{name}: {e}");
            feed.check().map_err(at)?;
            let known = self.message_named(&feed.message).is_some();
            needs(known, "unknown message").map_err(at)?;
        }
        for (name, kind) in &d.records {
            self.check_kind(kind)
                .map_err(|e| format!("records.{name}: {e}"))?;
        }
        for (service, calls) in &d.calls {
            let find = |package: &str| {
                let full = format!("{package}.{service}");
                self.pool.get_service_by_name(&full)
            };
            let Some(found) = find(&self.package) else {
                let elsewhere = d.packages.iter().any(|package| find(package).is_some());
                needs(elsewhere, &format!("calls.{service}: no such service"))?;
                continue;
            };
            for method in found.methods() {
                let at = |what: &str| format!("calls.{service}.{}: {what}", method.name());
                let call = calls
                    .get(method.name())
                    .ok_or_else(|| at("not described"))?;
                self.check_call(&method, call).map_err(|e| at(&e))?;
            }
            if let Some(extra) = calls
                .keys()
                .find(|c| found.methods().all(|m| m.name() != *c))
            {
                return Err(format!("calls.{service}.{extra}: no such method"));
            }
        }
        Ok(())
    }

    fn check_kind(&self, kind: &Kind) -> Result<(), String> {
        let d = &self.description;
        let message = self
            .message_named(&kind.message)
            .ok_or_else(|| format!("no message {}", kind.message))?;
        needs(
            message.get_field_by_name("name").is_some(),
            "its message has no name field",
        )?;
        needs(
            kind.collection.is_some() != kind.singleton.is_some(),
            "needs either collection or singleton",
        )?;
        if let Some(parent) = &kind.parent
            && !["tenant", "user"].contains(&parent.as_str())
        {
            let parent = d.records.get(parent).ok_or("unknown parent")?;
            if let Some(count) = &kind.count {
                let parent = self.message_named(&parent.message);
                fields::check(parent.as_ref(), [count], "count")?;
            }
        }
        needs(
            kind.id.as_deref().is_none_or(|id| id == "caller"),
            "id can only be \"caller\"",
        )?;
        let named = kind.stamp.create.iter().chain(&kind.stamp.update);
        let named = named
            .chain(&kind.fixed)
            .chain(kind.mutable.iter().flatten());
        let named = named.chain(kind.code.iter().map(|c| &c.field));
        let named = named.chain(&kind.version);
        let named = named.chain(kind.standing.iter().map(|s| &s.field));
        let named = named.chain(kind.exchange.iter().flat_map(|e| &e.swap));
        let named = named.chain(kind.finish.iter().flat_map(|f| f.flags.keys()));
        fields::check(Some(&message), named, "field")?;
        let none = Scope::default();
        let tables = [Some(&kind.defaults)].into_iter();
        let tables = tables.chain([kind.standing.as_ref().map(|s| &s.set)]);
        let tables = tables.chain([kind.exchange.as_ref().map(|e| &e.set)]);
        for table in tables.flatten() {
            fields::check_table(&none, &message, table, "value")?;
        }
        let whens = [
            kind.exchange.as_ref().map(|e| &e.when),
            kind.pair.as_ref().map(|p| &p.when),
        ];
        for table in whens.into_iter().flatten() {
            fields::check_match(&none, &message, table, "value")?;
        }
        if let Some(standing) = &kind.standing {
            for value in &standing.values {
                let table = Table::from_iter([(standing.field.clone(), value.clone().into())]);
                fields::check_table(&none, &message, &table, "standing")?;
            }
        }
        if let Some(pair) = &kind.pair {
            let key = d.records.get(&pair.key.record);
            let key = key.filter(|k| k.singleton.is_some() && k.on_demand);
            let key = key.ok_or("pair.key.record must be an on_demand singleton")?;
            let key = self.message_named(&key.message);
            fields::check(key.as_ref(), [&pair.key.field], "pair.key")?;
            needs(pair.size >= 2, "pair.size is at least 2")?;
        }
        if let Some(finish) = &kind.finish {
            let tally = d.records.get(&finish.tally).ok_or("unknown tally")?;
            let tally = self.message_named(&tally.message);
            let counters = [&finish.count].into_iter().chain(finish.flags.values());
            fields::check(tally.as_ref(), counters, "finish")?;
        }
        Ok(())
    }

    fn check_call(&self, method: &MethodDescriptor, call: &Call) -> Result<(), String> {
        let d = &self.description;
        let (input, output) = (method.input(), method.output());
        needs(
            !method.is_client_streaming() && method.is_server_streaming() == call.block.streams(),
            "only watch and receive calls stream, and only from the server",
        )?;
        let name = (call.name.is_none() && input.get_field_by_name("name").is_some())
            .then_some("name".to_string());
        let asked = [&call.name, &call.from, &call.parent, &call.id, &call.mask];
        let asked = asked
            .into_iter()
            .chain([&call.etag, &call.member_from, &call.by, &call.after, &name])
            .flatten();
        let asked = asked
            .chain(&call.key)
            .chain(&call.limit)
            .chain(&call.to)
            .chain(&call.hear)
            .chain(call.given.keys());
        let item = match &call.each {
            Some(each) => {
                let field = input.get_field_by_name(each).ok_or("unknown each")?;
                let kind = field.kind();
                let item = kind.as_message().ok_or("each is not a list of messages")?;
                Some(item.clone())
            }
            None => None,
        };
        for path in asked {
            let here = fields::check(Some(&input), [path], "request field");
            let there = fields::check(item.as_ref(), [path], "request field");
            here.or(there)?;
        }
        let mut scope = Scope::example(&DynamicMessage::new(input.clone()));
        fields::check_table(&scope, &input, &call.assume, "assume")?;
        if let Some(clock) = &call.clock {
            let clock = d.clocks.get(clock).ok_or("unknown clock")?;
            fields::check(Some(&input), &clock.at, "clock")?;
            scope = scope.on(clock);
        }
        let records = matches!(
            call.block,
            Block::Get
                | Block::Create
                | Block::Update
                | Block::Set
                | Block::Delete
                | Block::List
                | Block::Code
                | Block::Host
                | Block::Finish
                | Block::Watch
        );
        let message = match records {
            true => Some(self.check_record_call(&scope, call)?),
            false => {
                self.check_other_call(&scope, call)?;
                needs(call.record.is_empty(), "this block takes no record")?;
                None
            }
        };
        let document = self.pool.get_message_by_name(DOCUMENT);
        let member = call.member.as_ref().map(|m| self.message(m));
        let mut scope = scope
            .with("record", message.as_ref().and_then(example))
            .with("records", Some(Word::Value(Value::List(Vec::new()))))
            .with("member", member.as_ref().and_then(example))
            .with("next", Some(Word::text("")))
            .with("document", document.as_ref().and_then(example))
            .with("documents", Some(Word::Value(Value::List(Vec::new()))))
            .with("code", Some(Word::text("")))
            .with("token", Some(Word::text("")));
        if let Some(feed) = call.feed.as_ref().and_then(|f| d.feeds.get(f)) {
            let post = self.named(&feed.message);
            if call.block == Block::Send {
                fields::check_table(&scope, &post, &feed.post, "post")?;
            }
            scope = scope.with("post", example(&post));
        }
        let replies = [&call.reply, &call.change, &call.start];
        for reply in replies
            .into_iter()
            .chain([&call.done, &call.absent, &call.idle])
            .flatten()
        {
            fields::check_table(&scope, &output, reply, "reply")?;
        }
        let whole = message.as_ref() == Some(&output) || output.fields().len() == 0;
        needs(
            call.reply.is_some() || whole || call.block.streams() || call.block == Block::Refuse,
            "the reply is neither the record nor empty, so it needs reply",
        )
    }

    fn check_record_call(&self, scope: &Scope, call: &Call) -> Result<MessageDescriptor, String> {
        let d = &self.description;
        let kind = d.records.get(&call.record).ok_or("unknown record")?;
        let message = self.message(&call.record);
        fields::check_table(scope, &message, &call.set, "set")?;
        fields::check_match(scope, &message, &call.unless, "unless")?;
        fields::check_match(scope, &message, &call.filter, "where")?;
        fields::check_match(scope, &message, &call.until, "until")?;
        fields::check(Some(&message), &call.owner, "owner")?;
        let mut probe = DynamicMessage::new(message.clone());
        fields::raise(scope, &mut probe, &call.floor).map_err(|e| format!("floor: {e}"))?;
        for (child, table) in &call.children {
            let child = d.records.get(child).ok_or("unknown child record")?;
            let child = self
                .message_named(&child.message)
                .ok_or("unknown child message")?;
            fields::check_table(scope, &child, table, "children")?;
        }
        for other in call.with.iter().chain(&call.member) {
            d.records
                .get(other)
                .ok_or("unknown record in with or member")?;
        }
        match call.block {
            Block::Code => needs(kind.code.is_some(), "the record has no code")?,
            Block::Finish => needs(kind.finish.is_some(), "the record has no finish rule")?,
            Block::Host => needs(
                call.member.is_some() && call.owner.is_some(),
                "host needs member and owner",
            )?,
            Block::Update => needs(call.from.is_some(), "update needs from")?,
            Block::Watch => {
                needs(
                    call.change.is_some() != call.done.is_some()
                        && (call.change.is_none() || kind.version.is_some()),
                    "watch needs change (on a versioned record) or until and done",
                )?;
                needs(
                    call.done.is_some() || (call.start.is_none() && call.absent.is_none()),
                    "start and absent go with until and done",
                )?;
            }
            _ => {}
        }
        Ok(message)
    }

    fn check_other_call(&self, scope: &Scope, call: &Call) -> Result<(), String> {
        let d = &self.description;
        match call.block {
            Block::Refuse => needs(call.status.is_some(), "refuse needs status"),
            Block::Open => {
                needs(
                    call.document.is_some() || call.given.values().any(|g| g.document.is_some()),
                    "open needs document",
                )?;
                let given = call.given.values();
                let kinds = given.clone().filter_map(|g| g.document.as_ref());
                for kind in kinds.chain(&call.document) {
                    let kind = d.documents.get(kind).ok_or("unknown document")?;
                    place(scope, kind, "a").map_err(|e| format!("document: {e}"))?;
                    maps::build(scope, &kind.defaults).map_err(|e| format!("defaults: {e}"))?;
                }
                let mut tables = vec![&call.set, &call.floor];
                for given in given {
                    tables.extend([&given.defaults, &given.set]);
                    if let Some(table) = &given.table {
                        let table = d.tables.get(table).ok_or("unknown table")?;
                        maps::build(scope, &named(table, &given.named))?;
                    }
                }
                for table in tables {
                    maps::build(scope, table).map_err(|e| format!("set: {e}"))?;
                }
                needs(
                    call.steps.values().all(|ladder| !ladder.is_empty()),
                    "a step needs values",
                )
            }
            Block::Select => {
                needs(!call.folders.is_empty(), "select needs folders")?;
                for folder in call.folders.values() {
                    scope.text(folder).map_err(|e| format!("folders: {e}"))?;
                }
                Ok(())
            }
            Block::Share | Block::Resolve => {
                let known = call.code.as_ref().is_some_and(|c| d.codes.contains_key(c));
                needs(known, "unknown code")
            }
            Block::Vote => needs(call.tally.is_some(), "vote needs tally"),
            Block::Send | Block::Receive => {
                let known = call.feed.as_ref().is_some_and(|f| d.feeds.contains_key(f));
                needs(known, "unknown feed")?;
                match call.block {
                    Block::Send => needs(!call.to.is_empty(), "send needs to"),
                    _ => needs(
                        call.start.is_some() && call.change.is_some(),
                        "receive needs start and change",
                    ),
                }
            }
            _ => Ok(()),
        }
    }
}
