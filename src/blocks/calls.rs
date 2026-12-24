use prost_reflect::{DynamicMessage, MessageDescriptor, MethodDescriptor, ReflectMessage, Value};
use toml::Table;
use tonic::Status;

use super::description::{Block, Call, Described, label};
use super::records::Store;
use super::{Names, fields};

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
}

pub(super) struct Run<'a> {
    pub(super) title: &'a Described,
    pub(super) store: &'a mut Store,
    pub(super) who: &'a dyn Names,
    pub(super) call: &'a Call,
    pub(super) request: &'a DynamicMessage,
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

const STARTED: &str = "started";
const ABSENT: &str = "absent";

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
    let record = match run.store.has(title, &call.record, &name) {
        true => run.current(&call.record, &name),
        false => None,
    };
    let output = method.output();
    let once = |state: &str, table: &Table, outcome: &Outcome| {
        if seen == Some(state) {
            return Ok(Look::Same(state.into()));
        }
        let told = run.reply(&output, Some(table), outcome)?;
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
        && fields::matches(&record, &call.until, Some(request))
    {
        return Ok(Look::Done(run.reply(&output, Some(done), &outcome)?));
    }
    if let Some(start) = &call.start {
        return once(STARTED, start, &outcome);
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
    pub(super) fn target(&self) -> String {
        let path = self.call.name.as_deref().unwrap_or("name");
        self.full(&fields::text(self.request, path))
    }

    pub(super) fn full(&self, name: &str) -> String {
        let name = self.who.resolve(name);
        let Some(me) = self.who.user() else {
            return name;
        };
        let mut own = false;
        let parts = name.split('/').map(|part| {
            let mine = own && part == "current";
            own = !mine && self.title.owned(part);
            if mine { me.as_str() } else { part }
        });
        parts.collect::<Vec<_>>().join("/")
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
                        Some(Value::String(self.full(&s)))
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
