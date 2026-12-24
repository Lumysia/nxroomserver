use std::borrow::Cow;

use prost_reflect::{DynamicMessage, Value};

use super::shelf::{Key, Part, Row, Shelf};
use super::values::{fit, holds, number, one, order, text, whole};
use super::{Expr, Fields, Plans, Sums, World};

#[derive(Clone)]
pub enum Bound {
    Row(String, Key),
    Value(Value),
    Nothing,
}

pub struct Run<'a> {
    pub plans: &'a Plans,
    pub shelf: &'a mut Shelf,
    pub world: &'a mut dyn World,
    request: Value,
    names: Vec<(String, Bound)>,
}

pub fn part(value: &Value) -> Option<Part> {
    match value {
        Value::String(text) => Some(Part::Text(text.clone())),
        other => u64::try_from(number(other)?).ok().map(Part::Number),
    }
}

fn spoken(part: &Part) -> Value {
    match part {
        Part::Number(number) => Value::U64(*number),
        Part::Text(text) => Value::String(text.clone()),
    }
}

fn within<'v>(value: &'v Value, path: &[String]) -> Option<Cow<'v, Value>> {
    let Some((name, rest)) = path.split_first() else {
        return Some(Cow::Borrowed(value));
    };
    match value {
        Value::Message(message) => match message.get_field_by_name(name)? {
            Cow::Borrowed(value) => within(value, rest),
            Cow::Owned(value) => within(&value, rest).map(|v| Cow::Owned(v.into_owned())),
        },
        Value::List(items) => within(items.get(name.parse::<usize>().ok()?)?, rest),
        _ => None,
    }
}

fn row_part(key: &Key, row: &Row, path: &[String]) -> Option<Value> {
    match path[0].as_str() {
        "@order" => Some(Value::U64(row.order)),
        "@maker" => Some(Value::U64(row.maker)),
        "@key" => {
            let at = path.get(1).map_or(Some(0), |at| at.parse::<usize>().ok())?;
            key.get(at).map(spoken)
        }
        name => {
            let value = row.message.get_field_by_name(name)?;
            within(&value, &path[1..]).map(Cow::into_owned)
        }
    }
}

impl<'a> Run<'a> {
    pub fn new(
        plans: &'a Plans,
        shelf: &'a mut Shelf,
        world: &'a mut dyn World,
        request: DynamicMessage,
    ) -> Self {
        Self {
            plans,
            shelf,
            world,
            request: Value::Message(request),
            names: Vec::new(),
        }
    }

    pub fn bind(&mut self, name: &str, bound: Bound) {
        self.names.push((name.to_string(), bound));
    }

    pub fn mark(&self) -> usize {
        self.names.len()
    }

    pub fn back_to(&mut self, mark: usize) {
        self.names.truncate(mark);
    }

    pub fn bound(&self, name: &str) -> Option<&Bound> {
        let found = self.names.iter().rev().find(|(known, _)| known == name);
        found.map(|(_, bound)| bound)
    }

    pub fn bound_key(&self, kind: &str) -> Option<Key> {
        match self.bound(kind)? {
            Bound::Row(_, key) => Some(key.clone()),
            _ => None,
        }
    }

    pub fn key(&mut self, parts: &'a [Expr]) -> Option<Key> {
        parts.iter().map(|p| part(&self.eval(p)?)).collect()
    }

    pub fn key_of(&mut self, kind: &str, at: &'a [Expr]) -> Option<Key> {
        let own = self.key(at)?;
        let known = self.plans.kinds.get(kind)?;
        match &known.under {
            Some(parent) if own.len() == known.parts => {
                let mut key = self.bound_key(parent)?;
                key.extend(own);
                Some(key)
            }
            _ => Some(own),
        }
    }

    fn path(&self, path: &[String]) -> Option<Value> {
        let (root, rest) = path.split_first()?;
        match self.bound(root) {
            Some(Bound::Value(value)) => return within(value, rest).map(Cow::into_owned),
            Some(Bound::Row(kind, key)) => {
                let row = self.shelf.get(kind, key)?;
                return match rest.is_empty() {
                    true => Some(Value::Message(row.message.clone())),
                    false => row_part(key, row, rest),
                };
            }
            Some(Bound::Nothing) => return None,
            None => {}
        }
        Some(match root.as_str() {
            "request" => return within(&self.request, rest).map(Cow::into_owned),
            "caller" => Value::U64(self.world.caller()),
            "now" => Value::U64(self.world.time(0)),
            "random" => Value::U64(rand::random()),
            "players" => Value::List(self.world.players().into_iter().map(Value::U64).collect()),
            _ => return None,
        })
    }

    pub fn eval(&mut self, expr: &'a Expr) -> Option<Value> {
        match expr {
            Expr::Fixed(value) => Some(value.clone()),
            Expr::Path(path) => self.path(path),
            Expr::List(items) => {
                let items = items.iter().filter_map(|item| self.eval(item));
                Some(Value::List(items.collect()))
            }
            Expr::Message(wanted, copied, fields) => {
                let mut message = DynamicMessage::new(wanted.clone());
                if let Some(copied) = copied {
                    let shape = prost_reflect::Kind::Message(wanted.clone());
                    if let Value::Message(copied) = one(self.eval(copied)?, &shape)? {
                        message = copied;
                    }
                }
                self.fill(&mut message, fields);
                Some(Value::Message(message))
            }
            Expr::View(name) => self.eval(self.plans.views.get(name)?),
            Expr::Look {
                kind,
                at,
                show,
                other,
            } => {
                let key = self.key_of(kind, at);
                let key = key.filter(|key| self.shelf.get(kind, key).is_some());
                let Some(key) = key else {
                    return self.maybe(other);
                };
                let mark = self.mark();
                self.bind(kind, Bound::Row(kind.clone(), key));
                let shown = match show {
                    Some(show) => self.eval(show),
                    None => self.path(std::slice::from_ref(kind)),
                };
                self.back_to(mark);
                shown
            }
            Expr::Each(select, show) => {
                let shown = self.each(select, |run| match show {
                    Some(show) => run.eval(show),
                    None => run.path(std::slice::from_ref(&select.name)),
                });
                Some(Value::List(shown))
            }
            Expr::Count(select) => Some(Value::U64(self.select(select).0.len() as u64)),
            Expr::Sum(select, of) => {
                let parts = self.each(select, |run| run.eval(of));
                Some(whole(parts.iter().filter_map(number).sum()))
            }
            Expr::If { when, then, other } => match self.is(when) {
                true => self.eval(then),
                false => self.maybe(other),
            },
            Expr::First(items) => {
                let mut found = items.iter().filter_map(|item| self.eval(item));
                found.find(holds)
            }
            Expr::Pick { from, among, other } => {
                let from = self.eval(from).as_ref().and_then(text);
                let found = among.iter().find(|(key, _)| Some(key) == from.as_ref());
                match found {
                    Some((_, value)) => self.eval(value),
                    None => self.maybe(other),
                }
            }
            Expr::Nth(list, at) => {
                let at = usize::try_from(number(&self.eval(at)?)?).ok()?;
                match self.eval(list)? {
                    Value::List(items) => items.into_iter().nth(at),
                    _ => None,
                }
            }
            Expr::Sums(how, parts) => self.sums(*how, parts),
            Expr::Join(parts) => {
                let parts = parts.iter().filter_map(|part| text(&self.eval(part)?));
                Some(Value::String(parts.collect()))
            }
            Expr::Online(player) => {
                let player = u64::try_from(number(&self.eval(player)?)?).ok()?;
                Some(Value::Bool(self.world.online(player)))
            }
            Expr::Time(seconds) => Some(Value::U64(self.world.time(*seconds))),
            Expr::Ask {
                method,
                with,
                show,
                other,
            } => {
                let mut request = DynamicMessage::new(method.input());
                self.fill(&mut request, with);
                let Ok(answer) = self.world.ask(method, request) else {
                    return self.maybe(other);
                };
                let answer = Value::Message(answer);
                let Some(show) = show else {
                    return Some(answer);
                };
                let mark = self.mark();
                self.bind("answer", Bound::Value(answer));
                let shown = self.eval(show);
                self.back_to(mark);
                shown
            }
        }
    }

    fn maybe(&mut self, expr: &'a Option<Box<Expr>>) -> Option<Value> {
        self.eval(expr.as_ref()?)
    }

    fn sums(&mut self, how: Sums, parts: &'a [Expr]) -> Option<Value> {
        let mut values: Vec<Value> = Vec::new();
        for part in parts {
            match self.eval(part) {
                Some(Value::List(items)) => values.extend(items),
                Some(value) => values.push(value),
                None => {}
            }
        }
        match how {
            Sums::Least => return values.into_iter().min_by(order),
            Sums::Most => return values.into_iter().max_by(order),
            _ => {}
        }
        let mut numbers = values.iter().filter_map(number);
        let first = numbers.next().unwrap_or(0);
        let total = numbers.try_fold(first, |all, next| match how {
            Sums::Plus => all.checked_add(next),
            Sums::Minus => all.checked_sub(next),
            Sums::Times => all.checked_mul(next),
            _ => all.checked_div(next),
        });
        total.map(whole)
    }

    pub fn fill(&mut self, message: &mut DynamicMessage, fields: &'a Fields) {
        for (field, value) in fields {
            if let Some(value) = self.eval(value).and_then(|value| fit(value, field)) {
                message.set_field(field, value);
            }
        }
    }
}
