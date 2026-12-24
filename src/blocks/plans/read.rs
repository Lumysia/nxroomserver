use std::collections::{BTreeMap, BTreeSet, HashMap};

use prost_reflect::{DescriptorPool, MessageDescriptor};
use toml::{Table, Value as Toml};

use super::words::{Read, Taken, Words, field};
use super::{Code, Dictionary, Edit, Expr, How, Kind, Plan, Plans, Put, Step, Target, Verb};

const HOWS: [(&str, How); 7] = [
    ("set", How::Set),
    ("init", How::Init),
    ("add", How::Add),
    ("least", How::Least),
    ("most", How::Most),
    ("push", How::Push),
    ("pull", How::Pull),
];

fn at<T>(place: &str, read: Read<T>) -> Read<T> {
    read.map_err(|error| format!("{place}: {error}"))
}

fn code(message: &MessageDescriptor, table: Table) -> Read<Code> {
    let mut from = Taken::new(Toml::Table(table))?;
    let name = from.text("field")?.ok_or("a code needs its field")?;
    let letters = from.text("letters")?.unwrap_or("0123456789".into());
    let length = match from.take("length") {
        Some(Toml::Integer(length)) if length > 0 => length as usize,
        _ => return Err("a code needs its length".into()),
    };
    from.done()?;
    Ok(Code {
        field: field(message, &name)?,
        letters: letters.chars().collect(),
        length,
    })
}

fn kind(words: &mut Words, name: &str, table: Table) -> Read<Kind> {
    let message = words.kinds[name].clone();
    let mut from = Taken::new(Toml::Table(table))?;
    from.take("message");
    let mut named = |key: &str| match from.text(key)? {
        Some(name) => field(&message, &name).map(Some),
        None => Ok::<_, String>(None),
    };
    let (id, owner) = (named("id")?, named("owner")?);
    let (made, changed) = (named("made")?, named("changed")?);
    let parts = match from.take("parts") {
        None => 1,
        Some(Toml::Integer(parts)) if parts > 0 => parts as usize,
        Some(other) => return Err(format!("parts = {other}")),
    };
    let kind = Kind {
        kept: from.flag("kept")?,
        under: from.text("under")?.map(|n| words.kind(&n)).transpose()?,
        parts,
        id,
        owner,
        code: match from.take("code") {
            Some(Toml::Table(table)) => Some(code(&message, table)?),
            _ => None,
        },
        made,
        changed,
        start: edits(words, &message, How::Set, from.table("start")?)?,
        message,
    };
    from.done()?;
    Ok(kind)
}

fn edits(
    words: &mut Words,
    message: &MessageDescriptor,
    how: How,
    table: Table,
) -> Read<Vec<Edit>> {
    let mut edits = Vec::new();
    for (name, value) in table {
        let field = field(message, &name)?;
        let mut place = None;
        let value = match value {
            Toml::Table(mut slot) if slot.len() == 2 && slot.contains_key("by") => {
                let at = slot.remove("at").ok_or("a part of a list needs at")?;
                place = Some(words.expr(at, None)?);
                slot.remove("by").ok_or("a part of a list needs by")?
            }
            value => value,
        };
        edits.push(Edit {
            how,
            at: place,
            value: words.expr(value, Some(&field.kind()))?,
            field,
        });
    }
    Ok(edits)
}

fn put(words: &mut Words, kind: &str, from: &mut Taken) -> Read<Put> {
    let kind = words.kind(kind)?;
    let message = words.kinds[&kind].clone();
    let shape = prost_reflect::Kind::Message(message.clone());
    let target = match from.take("at") {
        Some(at) => Target::At(words.many(at)?),
        None => Target::Bound,
    };
    let own = from.take("own").map(|v| refusal(words, v)).transpose()?;
    let whole = from.take("from");
    let whole = whole.map(|v| words.expr(v, Some(&shape))).transpose()?;
    let mut all = Vec::new();
    for (name, how) in HOWS {
        all.extend(edits(words, &message, how, from.table(name)?)?);
    }
    Ok(Put {
        kind,
        target,
        own,
        from: whole,
        edits: all,
    })
}

fn chosen(words: &mut Words, kind: &str, from: &mut Taken) -> Read<Put> {
    let mut put = put(words, kind, from)?;
    if matches!(put.target, Target::Bound) {
        let select = words.select(Toml::String(kind.to_string()), from)?;
        if select.filter.is_some() || select.under_kind.is_some() || !select.under.is_empty() {
            put.target = Target::Selected(Box::new(select));
        }
    }
    Ok(put)
}

fn refusal(words: &Words, value: Toml) -> Read<u32> {
    let known = match &value {
        Toml::Integer(code) => u32::try_from(*code).ok(),
        Toml::String(name) => words.dictionary.refusal(name),
        _ => None,
    };
    known.ok_or_else(|| format!("{value} is not a refusal"))
}

fn step(words: &mut Words, from: &mut Taken) -> Read<Option<Step>> {
    let when = from.take("when").map(|v| words.cond(v)).transpose()?;
    let mut other = from.take("else").map(|v| refusal(words, v)).transpose()?;
    let verb = if let Some(name) = from.text("find")? {
        Verb::Find(chosen(words, &name, from)?)
    } else if let Some(name) = from.text("make")? {
        Verb::Make(put(words, &name, from)?)
    } else if let Some(name) = from.text("change")? {
        let made = from.flag("missing")?;
        Verb::Change(put(words, &name, from)?, made)
    } else if let Some(name) = from.text("drop")? {
        Verb::Drop(chosen(words, &name, from)?)
    } else if let Some(source) = from.take("for") {
        let select = words.select(source, from)?;
        Verb::For(Box::new(select), steps(words, from.take("do"))?)
    } else if let Some(block) = from.take("do") {
        Verb::Do(steps(words, Some(block))?)
    } else if let Some(name) = from.text("to")? {
        let method = words.method(&name)?;
        let with = words.fields(&method.input(), from.table("with")?)?;
        words.answer = Some(method.output());
        Verb::To(method, with)
    } else if let Some(Toml::Table(table)) = from.take("let") {
        let mut named = Vec::new();
        for (name, value) in table {
            named.push((name.clone(), words.expr(value, None)?));
            words.names.insert(name);
        }
        Verb::Let(named)
    } else if let Some(value) = from.take("refuse") {
        other = Some(refusal(words, value)?);
        Verb::Refuse
    } else if when.is_some() || other.is_some() {
        return Err("a step needs something to do".into());
    } else {
        return Ok(None);
    };
    Ok(Some(Step {
        when,
        refusal: other,
        verb,
    }))
}

fn steps(words: &mut Words, value: Option<Toml>) -> Read<Vec<Step>> {
    let items = match value {
        Some(Toml::Array(items)) => items,
        Some(Toml::String(name)) => {
            let shared = words.shared.remove(&name);
            let shared = shared.ok_or_else(|| format!("no steps are called {name} here"))?;
            let read = at(&name, steps(words, Some(shared.clone())));
            words.shared.insert(name, shared);
            return read;
        }
        _ => return Err("steps are a list".into()),
    };
    let mut steps = Vec::new();
    for (index, item) in items.into_iter().enumerate() {
        let place = format!("step {}", index + 1);
        let mut from = at(&place, Taken::new(item))?;
        let read = at(&place, step(words, &mut from))?;
        at(&place, from.done())?;
        steps.push(read.ok_or_else(|| format!("{place} does nothing"))?);
    }
    Ok(steps)
}

fn plan(words: &mut Words, value: Toml, reply: &MessageDescriptor) -> Read<Plan> {
    let mut from = Taken::new(value)?;
    let steps = match from.take("steps") {
        Some(listed) => steps(words, Some(listed))?,
        None => step(words, &mut from)?.into_iter().collect(),
    };
    let reply = words.fields(reply, from.table("reply")?)?;
    from.done()?;
    Ok(Plan { steps, reply })
}

fn view(words: &mut Words, value: Toml) -> Read<Expr> {
    let mut from = Taken::new(value)?;
    if let Some(value) = from.take("value") {
        from.done()?;
        return words.expr(value, None);
    }
    let name = from.text("message")?.ok_or("a view needs its message")?;
    let message = words.message(&name)?;
    let copied = from.take("copy").map(|value| words.expr(value, None));
    let copied = copied.transpose()?.map(Box::new);
    let fields = words.fields(&message, from.table("fields")?)?;
    from.done()?;
    Ok(Expr::Message(message, copied, fields))
}

fn blank() -> Read<MessageDescriptor> {
    let empty = DescriptorPool::global().get_message_by_name("google.protobuf.Empty");
    empty.ok_or("there is no empty message".into())
}

impl Plans {
    pub fn read(
        dictionary: &dyn Dictionary,
        records: Table,
        views: Table,
        shared: Table,
        calls: Table,
    ) -> Read<Self> {
        let mut words = Words {
            dictionary,
            kinds: BTreeMap::new(),
            views: views.keys().cloned().collect(),
            shared: shared.into_iter().collect(),
            names: BTreeSet::new(),
            request: None,
            answer: None,
        };
        for (name, table) in &records {
            let message = match table.get("message").and_then(Toml::as_str) {
                Some(message) => at(name, words.message(message))?,
                None => blank()?,
            };
            words.kinds.insert(name.clone(), message);
        }
        let mut plans = Self::default();
        for (name, table) in records {
            let Toml::Table(table) = table else {
                return Err(format!("{name} is not a table"));
            };
            let read = at(&name, kind(&mut words, &name, table))?;
            plans.kinds.insert(name, read);
        }
        plans.calls = Self::read_calls(&mut words, calls)?;
        (words.request, words.answer) = (None, None);
        for (name, value) in views {
            let read = at(&name, view(&mut words, value))?;
            plans.views.insert(name, read);
        }
        Ok(plans)
    }

    fn read_calls(words: &mut Words, calls: Table) -> Read<HashMap<String, Plan>> {
        let mut plans = HashMap::new();
        for (file, methods) in calls {
            let Toml::Table(methods) = methods else {
                return Err(format!("{file} is not a table"));
            };
            for (name, value) in methods {
                let name = format!("{file}.{name}");
                let method = words.method(&name)?;
                words.request = Some(method.input());
                words.answer = None;
                let read = at(&name, plan(words, value, &method.output()))?;
                plans.insert(method.full_name().to_string(), read);
            }
        }
        Ok(plans)
    }
}
