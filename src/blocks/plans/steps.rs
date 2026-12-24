use prost_reflect::{DynamicMessage, FieldDescriptor, ReflectMessage, Value};

use super::run::{Bound, Run};
use super::shelf::{Key, Part};
use super::values::{fit, holds, number, one, order, same, whole};
use super::{Code, Edit, How, Kind, Put, Step, Target, Verb};

const TRIES: usize = 64;
const LONGEST: usize = 4096;

impl<'a> Run<'a> {
    pub fn steps(&mut self, steps: &'a [Step]) -> Result<(), u32> {
        steps.iter().try_for_each(|step| self.step(step))
    }

    fn step(&mut self, step: &'a Step) -> Result<(), u32> {
        if step.when.as_ref().is_some_and(|when| !self.is(when)) {
            return Ok(());
        }
        let missing = step.refusal.map_or(Ok(()), Err);
        match &step.verb {
            Verb::Refuse => return missing,
            Verb::Let(named) => {
                for (name, value) in named {
                    let bound = self.eval(value).map_or(Bound::Nothing, Bound::Value);
                    self.bind(name, bound);
                }
            }
            Verb::To(method, with) => {
                let mut request = DynamicMessage::new(method.input());
                self.fill(&mut request, with);
                let answer = self.world.ask(method, request);
                let answer = answer.map_err(|code| step.refusal.unwrap_or(code))?;
                self.bind("answer", Bound::Value(Value::Message(answer)));
            }
            Verb::Do(steps) => self.steps(steps)?,
            Verb::For(select, steps) => {
                let mark = self.mark();
                let (found, _) = self.select(select);
                for picked in found {
                    self.bind(&select.name, picked.bound);
                    self.steps(steps)?;
                    self.back_to(mark);
                }
            }
            Verb::Find(put) => match self.one(put)? {
                Some(key) => self.bind(&put.kind, Bound::Row(put.kind.clone(), key)),
                None => {
                    self.bind(&put.kind, Bound::Nothing);
                    return missing;
                }
            },
            Verb::Make(put) => {
                let key = match &put.target {
                    Target::At(at) => self.key_of(&put.kind, at),
                    _ => self.fresh(&put.kind),
                };
                let Some(key) = key else {
                    return missing;
                };
                self.make(put, key);
            }
            Verb::Change(put, made) => {
                if let Some(key) = self.one(put)? {
                    self.change(put, &key);
                    self.bind(&put.kind, Bound::Row(put.kind.clone(), key));
                    return Ok(());
                }
                let key = match (&put.target, made) {
                    (Target::At(at), true) => self.key_of(&put.kind, at),
                    _ => None,
                };
                let Some(key) = key else {
                    return missing;
                };
                self.make(put, key);
            }
            Verb::Drop(put) => {
                let keys = match &put.target {
                    Target::Selected(select) => {
                        let picked = self.select(select).0.into_iter();
                        let keys = picked.filter_map(|p| match p.bound {
                            Bound::Row(_, key) => Some(key),
                            _ => None,
                        });
                        keys.collect()
                    }
                    _ => Vec::from_iter(self.one(put)?),
                };
                if keys.is_empty() {
                    return missing;
                }
                for key in keys {
                    self.owned(put, &key)?;
                    self.drop(&put.kind, &key);
                }
            }
        }
        Ok(())
    }

    fn one(&mut self, put: &'a Put) -> Result<Option<Key>, u32> {
        let key = match &put.target {
            Target::Bound => self.bound_key(&put.kind),
            Target::At(at) => self.key_of(&put.kind, at),
            Target::Selected(select) => {
                match self.select(select).0.into_iter().next().map(|p| p.bound) {
                    Some(Bound::Row(_, key)) => Some(key),
                    _ => None,
                }
            }
        };
        let key = key.filter(|key| self.shelf.get(&put.kind, key).is_some());
        if let Some(key) = &key {
            self.owned(put, key)?;
        }
        Ok(key)
    }

    fn owned(&self, put: &Put, key: &Key) -> Result<(), u32> {
        let row = self.shelf.get(&put.kind, key);
        let theirs = row.is_some_and(|row| row.maker != self.world.caller());
        match put.own {
            Some(refusal) if theirs => Err(refusal),
            _ => Ok(()),
        }
    }

    fn drop(&mut self, kind: &str, key: &Key) {
        self.shelf.remove_under(kind, key);
        let children = self.plans.kinds.iter();
        let children = children.filter(|(_, held)| held.under.as_deref() == Some(kind));
        for (child, _) in children {
            self.drop(child, key);
        }
    }

    fn fresh(&mut self, name: &str) -> Option<Key> {
        let kind = self.plans.kinds.get(name)?;
        let id = kind.id.as_ref()?;
        let mut key = match &kind.under {
            Some(parent) => self.bound_key(parent)?,
            None => Key::new(),
        };
        key.push(Part::Number(0));
        let last = key.len() - 1;
        if !kind.kept {
            key[last] = Part::Number(self.shelf.next_id(name));
            return Some(key);
        }
        let most = match id.kind() {
            prost_reflect::Kind::Uint64 => (1 << 44) - 1,
            _ => i32::MAX as u64,
        };
        for _ in 0..TRIES {
            key[last] = Part::Number(rand::random::<u64>() % most + 1);
            if self.shelf.get(name, &key).is_none() {
                return Some(key);
            }
        }
        None
    }

    fn code(&self, name: &str, code: &Code) -> Option<Value> {
        for _ in 0..TRIES {
            let letter = |_| code.letters[rand::random::<u32>() as usize % code.letters.len()];
            let text = Value::String((0..code.length).map(letter).collect());
            let mut rows = self.shelf.under(name, &[]);
            if !rows.any(|(_, row)| *row.message.get_field(&code.field) == text) {
                return Some(text);
            }
        }
        None
    }

    fn make(&mut self, put: &'a Put, key: Key) {
        let Some(kind) = self.plans.kinds.get(&put.kind) else {
            return;
        };
        let mut message = DynamicMessage::new(kind.message.clone());
        self.edit(&mut message, &kind.start);
        self.replace(&mut message, put);
        let caller = self.world.caller();
        let mut mark = |field: &Option<FieldDescriptor>, value: Value| {
            if let Some((field, value)) = field.as_ref().and_then(|f| Some((f, fit(value, f)?))) {
                message.set_field(field, value);
            }
        };
        if let Some(Part::Number(id)) = key.last() {
            mark(&kind.id, Value::U64(*id));
        }
        mark(&kind.owner, Value::U64(caller));
        let now = Value::U64(self.world.time(0));
        mark(&kind.made, now.clone());
        mark(&kind.changed, now);
        if let Some(code) = &kind.code
            && !holds(&message.get_field(&code.field))
            && let Some(text) = self.code(&put.kind, code)
        {
            message.set_field(&code.field, text);
        }
        self.shelf.put(&put.kind, key.clone(), message, caller);
        self.bind(&put.kind, Bound::Row(put.kind.clone(), key));
    }

    fn change(&mut self, put: &'a Put, key: &Key) {
        if put.from.is_none() && put.edits.is_empty() {
            return;
        }
        let mark = self.mark();
        self.bind(&put.kind, Bound::Row(put.kind.clone(), key.clone()));
        let kind = &self.plans.kinds[&put.kind];
        if let Some(row) = self.shelf.get(&put.kind, key) {
            let before = row.message.clone();
            let mut message = before.clone();
            self.replace(&mut message, put);
            if put.from.is_some() {
                keep(kind, &before, &mut message);
            }
            if let Some(field) = &kind.changed
                && let Some(now) = fit(Value::U64(self.world.time(0)), field)
            {
                message.set_field(field, now);
            }
            if message != before
                && let Some(row) = self.shelf.edit(&put.kind, key)
            {
                row.message = message;
            }
        }
        self.back_to(mark);
    }

    fn replace(&mut self, message: &mut DynamicMessage, put: &'a Put) {
        let whole = put.from.as_ref().and_then(|from| self.eval(from));
        if let Some(Value::Message(whole)) = whole {
            let wanted = prost_reflect::Kind::Message(message.descriptor());
            if let Some(Value::Message(whole)) = one(Value::Message(whole), &wanted) {
                *message = whole;
            }
        }
        self.edit(message, &put.edits);
    }

    fn edit(&mut self, message: &mut DynamicMessage, edits: &'a [Edit]) {
        let mut ready = Vec::new();
        for edit in edits {
            let at = edit.at.as_ref().map(|at| self.eval(at));
            ready.push((edit, at, self.eval(&edit.value)));
        }
        for (edit, at, value) in ready {
            let Some(value) = value else { continue };
            match at {
                None => apply(message, &edit.field, edit.how, value),
                Some(Some(at)) => apply_at(message, &edit.field, edit.how, &at, value),
                Some(None) => {}
            }
        }
    }
}

fn keep(kind: &Kind, before: &DynamicMessage, message: &mut DynamicMessage) {
    let code = kind.code.as_ref().map(|code| &code.field);
    let ours = [&kind.id, &kind.owner, &kind.made].map(|field| field.as_ref());
    for field in ours.into_iter().chain([code]).flatten() {
        message.set_field(field, before.get_field(field).into_owned());
    }
}

fn joined(how: How, old: &Value, new: Value) -> Value {
    let both = || number(old).zip(number(&new));
    match how {
        How::Init if holds(old) => old.clone(),
        How::Add => both().map_or(new.clone(), |(a, b)| whole(a + b)),
        How::Least if holds(old) && order(old, &new).is_le() => old.clone(),
        How::Most if order(old, &new).is_ge() => old.clone(),
        _ => new,
    }
}

fn apply(message: &mut DynamicMessage, field: &FieldDescriptor, how: How, value: Value) {
    let value = match (how, &mut *message.get_field_mut(field)) {
        (How::Push | How::Pull, Value::List(items)) => {
            let given = match value {
                Value::List(given) => given,
                one => vec![one],
            };
            if let Some(Value::List(given)) = fit(Value::List(given), field) {
                items.retain(|held| how == How::Push || !given.iter().any(|g| same(g, held)));
                for item in given.into_iter().filter(|_| how == How::Push) {
                    if !items.iter().any(|held| same(held, &item)) {
                        items.push(item);
                    }
                }
            }
            return;
        }
        (_, old) => fit(joined(how, old, value), field),
    };
    if let Some(value) = value {
        message.set_field(field, value);
    }
}

fn apply_at(
    message: &mut DynamicMessage,
    field: &FieldDescriptor,
    how: How,
    at: &Value,
    value: Value,
) {
    let kind = field.kind();
    let Value::List(items) = message.get_field_mut(field) else {
        return;
    };
    let pair = kind
        .as_message()
        .filter(|m| m.get_field_by_name("key").is_some());
    if let Some(entry) = pair {
        let held = items.iter().position(|item| {
            let key = item.as_message().and_then(|m| m.get_field_by_name("key"));
            key.is_some_and(|key| same(&key, at))
        });
        let index = held.unwrap_or_else(|| {
            let mut made = DynamicMessage::new(entry.clone());
            if let Some(key) = entry.get_field_by_name("key")
                && let Some(at) = fit(at.clone(), &key)
            {
                made.set_field(&key, at);
            }
            items.push(Value::Message(made));
            items.len() - 1
        });
        if let Some(Value::Message(pair)) = items.get_mut(index)
            && let Some(field) = entry.get_field_by_name("value")
        {
            apply(pair, &field, how, value);
        }
        return;
    }
    let Some(index) = number(at).and_then(|at| usize::try_from(at).ok()) else {
        return;
    };
    if index >= LONGEST {
        return;
    }
    let empty = match &kind {
        prost_reflect::Kind::Message(message) => {
            Some(Value::Message(DynamicMessage::new(message.clone())))
        }
        plain => one(Value::U32(0), plain),
    };
    while let Some(empty) = empty.as_ref().filter(|_| items.len() <= index) {
        items.push(empty.clone());
    }
    if let Some(slot) = items.get_mut(index)
        && let Some(value) = one(joined(how, slot, value), &kind)
    {
        *slot = value;
    }
}
