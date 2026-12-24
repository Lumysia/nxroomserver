use prost_reflect::{DynamicMessage, MessageDescriptor, MethodDescriptor, ReflectMessage, Value};
use toml::Table;
use tonic::{Code, Status};

use super::description::{Block, Call, Described, Refusal, label};
use super::documents::Documents;
use super::records::Store;
use super::words::{Scope, Word, full};
use super::{Names, feeds, fields};

pub enum Look {
    Done(DynamicMessage),
    Changed(String, DynamicMessage),
    Same(String),
}

#[derive(Default)]
pub(super) struct Outcome {
    pub(super) record: Option<DynamicMessage>,
    pub(super) records: Vec<DynamicMessage>,
    pub(super) member: Option<DynamicMessage>,
    pub(super) next: String,
    pub(super) words: Vec<(&'static str, Option<Word>)>,
}

impl Outcome {
    pub(super) fn told(name: &'static str, word: Option<Word>) -> Self {
        Self {
            words: vec![(name, word)],
            ..Self::default()
        }
    }
}

pub struct Asked<'a> {
    pub title: &'a Described,
    pub who: &'a dyn Names,
    pub method: &'a MethodDescriptor,
    pub call: &'a Call,
    pub request: &'a DynamicMessage,
}

pub(super) struct Run<'a> {
    pub(super) title: &'a Described,
    pub(super) store: &'a mut Store,
    pub(super) documents: &'a mut dyn Documents,
    pub(super) who: &'a dyn Names,
    pub(super) call: &'a Call,
    pub(super) request: &'a DynamicMessage,
    output: MessageDescriptor,
}

pub(super) fn bad(error: String) -> Status {
    Status::internal(error)
}

pub(super) fn missing(kind: &str) -> Status {
    Status::not_found(format!("{} not found", label(kind)))
}

pub(super) fn asked(source: &DynamicMessage, path: Option<&str>) -> String {
    path.map(|p| fields::text(source, p)).unwrap_or_default()
}

fn refused(status: Refusal) -> Status {
    match status {
        Refusal::NotFound => Status::not_found("not found"),
        Refusal::FailedPrecondition => Status::failed_precondition("not now"),
        Refusal::PermissionDenied => Status::permission_denied("not allowed"),
        Refusal::Unimplemented => Status::new(Code::Unimplemented, "not served"),
    }
}

impl<'a> Asked<'a> {
    pub fn assumed(&self) -> Result<DynamicMessage, Status> {
        let mut request = self.request.clone();
        let scope = Scope::new(self.title, self.who, self.request);
        for (key, wanted) in &self.call.assume {
            if !request.has_field_by_name(key) {
                let one = Table::from_iter([(key.clone(), wanted.clone())]);
                fields::assign(&scope, &mut request, &one).map_err(bad)?;
            }
        }
        Ok(request)
    }

    fn run<'b>(
        &'b self,
        store: &'b mut Store,
        documents: &'b mut dyn Documents,
        request: &'b DynamicMessage,
    ) -> Run<'b> {
        Run {
            title: self.title,
            store,
            documents,
            who: self.who,
            call: self.call,
            request,
            output: self.method.output(),
        }
    }
}

pub fn run(
    asked: &Asked,
    store: &mut Store,
    documents: &mut dyn Documents,
) -> Result<DynamicMessage, Status> {
    let request = asked.assumed()?;
    let call = asked.call;
    let mut run = asked.run(store, documents, &request);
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
        Block::Answer => Outcome::default(),
        Block::Open => run.open()?,
        Block::Find => run.find()?,
        Block::Select => run.select()?,
        Block::Share => run.share()?,
        Block::Resolve => run.resolve()?,
        Block::Vote => run.vote()?,
        Block::Send => run.send()?,
        Block::Refuse => return Err(refused(call.status.unwrap_or(Refusal::NotFound))),
        Block::Watch | Block::Receive => {
            return Err(Status::unimplemented("this call is a stream"));
        }
    };
    run.reply(call.reply.as_ref(), &outcome)
}

const STARTED: &str = "started";
const ABSENT: &str = "absent";

pub fn look(
    asked: &Asked,
    store: &mut Store,
    documents: &mut dyn Documents,
    seen: Option<&str>,
) -> Result<Look, Status> {
    let request = asked.assumed()?;
    let mut run = asked.run(store, documents, &request);
    match asked.call.block {
        Block::Receive => run.receive(seen),
        _ => run.watch(seen),
    }
}

pub fn idle(asked: &Asked, seen: Option<&str>) -> Option<DynamicMessage> {
    let table = asked.call.idle.as_ref()?;
    let feed = asked.call.feed.as_ref();
    let feed = feed.and_then(|f| asked.title.description.feeds.get(f));
    let scope = Scope::new(asked.title, asked.who, asked.request);
    let mut message = DynamicMessage::new(asked.method.output());
    fields::assign(&feeds::seen(scope, feed, seen), &mut message, table).ok()?;
    Some(message)
}

impl<'a> Run<'a> {
    fn watch(&mut self, seen: Option<&str>) -> Result<Look, Status> {
        let call = self.call;
        let name = self.target();
        let record = match self.store.has(self.title, &call.record, &name) {
            true => self.current(&call.record, &name),
            false => None,
        };
        let once = |state: &str, table: &Table, outcome: &Outcome| {
            if seen == Some(state) {
                return Ok(Look::Same(state.into()));
            }
            let told = self.reply(Some(table), outcome)?;
            Ok(Look::Changed(state.into(), told))
        };
        let outcome = Outcome {
            record: record.clone(),
            ..Outcome::default()
        };
        let Some(record) = record else {
            return match &call.absent {
                Some(absent) => once(ABSENT, absent, &outcome),
                None => Err(missing(&call.record)),
            };
        };
        if let Some(done) = &call.done
            && fields::matches(&self.scope(), &record, &call.until)
        {
            return Ok(Look::Done(self.reply(Some(done), &outcome)?));
        }
        if let Some(start) = &call.start {
            return once(STARTED, start, &outcome);
        }
        let version = self.title.kind(&call.record).version.as_deref();
        let version = version
            .map(|f| fields::text(&record, f))
            .unwrap_or_default();
        match &call.change {
            Some(change) if seen != Some(version.as_str()) => {
                let told = self.reply(Some(change), &outcome)?;
                Ok(Look::Changed(version, told))
            }
            _ => Ok(Look::Same(version)),
        }
    }

    pub(super) fn scope(&self) -> Scope<'a> {
        let scope = Scope::new(self.title, self.who, self.request);
        let clock = self.call.clock.as_ref();
        match clock.and_then(|c| self.title.description.clocks.get(c)) {
            Some(clock) => scope.on(clock),
            None => scope,
        }
    }

    pub(super) fn signed(&self) -> Result<String, Status> {
        let user = self.who.user();
        user.ok_or_else(|| Status::unauthenticated("no valid access token"))
    }

    pub(super) fn target(&self) -> String {
        let path = self.call.name.as_deref().unwrap_or("name");
        self.full(&fields::text(self.request, path))
    }

    pub(super) fn full(&self, name: &str) -> String {
        full(self.title, self.who, name)
    }

    pub(super) fn current(&self, kind: &str, name: &str) -> Option<DynamicMessage> {
        self.store.get(kind, name).map(|r| r.message.clone())
    }

    pub(super) fn input(
        &self,
        source: &DynamicMessage,
        kind: &str,
        from: Option<&str>,
    ) -> DynamicMessage {
        let wanted = self.title.message(kind);
        from.and_then(|f| fields::get(source, f))
            .and_then(|v| v.as_message().cloned())
            .filter(|m| m.descriptor() == wanted)
            .unwrap_or_else(|| DynamicMessage::new(wanted))
    }

    pub(super) fn reply(
        &self,
        table: Option<&Table>,
        outcome: &Outcome,
    ) -> Result<DynamicMessage, Status> {
        let output = &self.output;
        let Some(table) = table else {
            let record = outcome.record.clone().filter(|r| r.descriptor() == *output);
            return Ok(record.unwrap_or_else(|| DynamicMessage::new(output.clone())));
        };
        let records = outcome.records.iter().cloned().map(Value::Message);
        let mut scope = self
            .scope()
            .with("record", outcome.record.as_ref().map(Word::message))
            .with("records", Some(Word::Value(Value::List(records.collect()))))
            .with("member", outcome.member.as_ref().map(Word::message))
            .with("next", Some(Word::text(&outcome.next)));
        for (name, word) in &outcome.words {
            scope = scope.with(name, word.clone());
        }
        let mut out = DynamicMessage::new(output.clone());
        fields::assign(&scope, &mut out, table).map_err(bad)?;
        Ok(out)
    }
}
