use std::collections::{BTreeMap, BTreeSet};

use prost_reflect::{FieldDescriptor, Kind as Shape, MessageDescriptor, Value};
use toml::{Table, Value as Toml};

use super::{Check, Cond, Dictionary, Expr, Fields, Select, Source, Sums};

pub type Read<T> = Result<T, String>;

pub struct Words<'a> {
    pub dictionary: &'a dyn Dictionary,
    pub kinds: BTreeMap<String, MessageDescriptor>,
    pub views: BTreeSet<String>,
    pub shared: BTreeMap<String, Toml>,
    pub names: BTreeSet<String>,
    pub request: Option<MessageDescriptor>,
    pub answer: Option<MessageDescriptor>,
}

pub struct Taken(Table);

impl Taken {
    pub fn new(value: Toml) -> Read<Self> {
        match value {
            Toml::Table(table) => Ok(Self(table)),
            other => Err(format!("{other} is not a table")),
        }
    }

    pub fn take(&mut self, key: &str) -> Option<Toml> {
        self.0.remove(key)
    }

    pub fn text(&mut self, key: &str) -> Read<Option<String>> {
        match self.take(key) {
            None => Ok(None),
            Some(Toml::String(text)) => Ok(Some(text)),
            Some(other) => Err(format!("{key} = {other} is not a text")),
        }
    }

    pub fn flag(&mut self, key: &str) -> Read<bool> {
        match self.take(key) {
            None => Ok(false),
            Some(Toml::Boolean(flag)) => Ok(flag),
            Some(other) => Err(format!("{key} = {other} is not true or false")),
        }
    }

    pub fn table(&mut self, key: &str) -> Read<Table> {
        match self.take(key) {
            None => Ok(Table::new()),
            Some(Toml::Table(table)) => Ok(table),
            Some(other) => Err(format!("{key} = {other} is not a table")),
        }
    }

    pub fn done(self) -> Read<()> {
        match self.0.keys().next() {
            None => Ok(()),
            Some(key) => Err(format!("{key} means nothing here")),
        }
    }
}

const BUILT_IN: [&str; 8] = [
    "caller", "players", "now", "random", "rank", "total", "place", "item",
];
const OPERATORS: [&str; 21] = [
    "text", "view", "copy", "look", "each", "count", "sum", "if", "first", "pick", "nth", "plus",
    "minus", "times", "over", "least", "most", "join", "online", "time", "ask",
];

pub fn seconds(text: &str) -> Read<i64> {
    let refused = || format!("{text} is not a time such as -7d");
    let unit = match text.chars().last() {
        Some('s') => 1,
        Some('m') => 60,
        Some('h') => 3600,
        Some('d') => 86400,
        _ => return Err(refused()),
    };
    let count: i64 = text[..text.len() - 1].parse().map_err(|_| refused())?;
    Ok(count * unit)
}

fn walk(message: &MessageDescriptor, path: &[&str]) -> Read<()> {
    let mut message = Some(message.clone());
    let mut rest = path;
    while let Some((name, after)) = rest.split_first() {
        let held = message.ok_or_else(|| format!("{name} is asked of a plain value"))?;
        let field = field(&held, name)?;
        let indexed = field.is_list() && after.first().is_some_and(|n| n.parse::<u32>().is_ok());
        rest = if indexed { &after[1..] } else { after };
        message = field.kind().as_message().cloned();
    }
    Ok(())
}

pub fn field(message: &MessageDescriptor, name: &str) -> Read<FieldDescriptor> {
    let field = message.get_field_by_name(name);
    field.ok_or_else(|| format!("{} has no {name}", message.full_name()))
}

impl Words<'_> {
    pub fn message(&self, name: &str) -> Read<MessageDescriptor> {
        let found = self.dictionary.message(name);
        found.ok_or_else(|| format!("no message is called {name}"))
    }

    fn path(&self, text: &str) -> Read<Expr> {
        let parts: Vec<&str> = text.split('.').collect();
        let (root, rest) = (parts[0], &parts[1..]);
        let checked = match (root, &self.request, &self.answer) {
            ("request", Some(message), _) | ("answer", _, Some(message)) => walk(message, rest),
            _ if BUILT_IN.contains(&root) || self.names.contains(root) => Ok(()),
            _ => match (self.kinds.get(root), rest.first()) {
                (Some(_), Some(&("@key" | "@order" | "@maker"))) => Ok(()),
                (Some(message), _) => walk(message, rest),
                (None, _) => Err(format!("{root} is not a word")),
            },
        };
        checked.map_err(|error| format!("{text}: {error}"))?;
        Ok(Expr::Path(parts.into_iter().map(str::to_string).collect()))
    }

    pub fn expr(&mut self, value: Toml, shape: Option<&Shape>) -> Read<Expr> {
        Ok(match value {
            Toml::String(text) if text.is_empty() => Expr::Fixed(Value::String(text)),
            Toml::String(text) => self.path(&text)?,
            Toml::Integer(number) => Expr::Fixed(Value::I64(number)),
            Toml::Float(number) => Expr::Fixed(Value::F64(number)),
            Toml::Boolean(flag) => Expr::Fixed(Value::Bool(flag)),
            Toml::Array(items) => Expr::List(self.exprs(items, shape)?),
            Toml::Table(table) => {
                if OPERATORS.iter().any(|name| table.contains_key(*name)) {
                    return self.operator(Taken(table), shape);
                }
                let message = shape.and_then(Shape::as_message).cloned();
                let message = message.ok_or_else(|| format!("{table} has no message to fill"))?;
                let table = match (table.get("fields"), table.len()) {
                    (Some(Toml::Table(fields)), 1) => fields.clone(),
                    _ => table,
                };
                let fields = self.fields(&message, table)?;
                Expr::Message(message, None, fields)
            }
            Toml::Datetime(date) => return Err(format!("{date} is not a value")),
        })
    }

    pub fn exprs(&mut self, items: Vec<Toml>, shape: Option<&Shape>) -> Read<Vec<Expr>> {
        items.into_iter().map(|v| self.expr(v, shape)).collect()
    }

    pub fn many(&mut self, value: Toml) -> Read<Vec<Expr>> {
        match value {
            Toml::Array(items) => self.exprs(items, None),
            one => Ok(vec![self.expr(one, None)?]),
        }
    }

    pub fn fields(&mut self, message: &MessageDescriptor, table: Table) -> Read<Fields> {
        let mut fields = Fields::new();
        for (name, value) in table {
            let field = field(message, &name)?;
            let value = self.expr(value, Some(&field.kind()))?;
            fields.push((field, value));
        }
        Ok(fields)
    }

    pub fn kind(&self, name: &str) -> Read<String> {
        match self.kinds.contains_key(name) {
            true => Ok(name.to_string()),
            false => Err(format!("no record is called {name}")),
        }
    }

    fn maybe(
        &mut self,
        from: &mut Taken,
        key: &str,
        shape: Option<&Shape>,
    ) -> Read<Option<Box<Expr>>> {
        let value = from.take(key).map(|v| self.expr(v, shape)).transpose()?;
        Ok(value.map(Box::new))
    }

    fn operator(&mut self, mut from: Taken, shape: Option<&Shape>) -> Read<Expr> {
        let held = |key: &&&str| from.0.contains_key(**key);
        let word = *OPERATORS.iter().rfind(held).unwrap_or(&"");
        let value = from.take(word).ok_or("an empty operator")?;
        let expr = match word {
            "text" => Expr::Fixed(Value::String(said(value)?)),
            "view" => {
                let name = said(value)?;
                if !self.views.contains(&name) {
                    return Err(format!("no view is called {name}"));
                }
                Expr::View(name)
            }
            "copy" => {
                let message = shape.and_then(Shape::as_message).cloned();
                let message = message.ok_or("copy has no message to fill")?;
                let copied = self.expr(value, Some(&Shape::Message(message.clone())))?;
                let fields = self.fields(&message, from.table("fields")?)?;
                Expr::Message(message, Some(Box::new(copied)), fields)
            }
            "look" => Expr::Look {
                kind: self.kind(&said(value)?)?,
                at: self.many(from.take("at").ok_or("look needs at")?)?,
                show: self.maybe(&mut from, "show", shape)?,
                other: self.maybe(&mut from, "other", shape)?,
            },
            "each" => {
                let select = self.select(value, &mut from)?;
                Expr::Each(Box::new(select), self.maybe(&mut from, "show", shape)?)
            }
            "count" => Expr::Count(Box::new(self.select(value, &mut from)?)),
            "sum" => {
                let select = self.select(value, &mut from)?;
                let of = self.maybe(&mut from, "of", None)?.ok_or("sum needs of")?;
                Expr::Sum(Box::new(select), of)
            }
            "if" => Expr::If {
                when: Box::new(self.cond(value)?),
                then: self
                    .maybe(&mut from, "then", shape)?
                    .ok_or("if needs then")?,
                other: self.maybe(&mut from, "other", shape)?,
            },
            "first" => match value {
                Toml::Array(items) => Expr::First(self.exprs(items, shape)?),
                other => return Err(format!("first = {other} is not a list")),
            },
            "pick" => Expr::Pick {
                from: Box::new(self.expr(value, None)?),
                among: from
                    .table("among")?
                    .into_iter()
                    .map(|(key, value)| Ok((key, self.expr(value, shape)?)))
                    .collect::<Read<_>>()?,
                other: self.maybe(&mut from, "other", shape)?,
            },
            "nth" => Expr::Nth(
                Box::new(self.expr(value, None)?),
                self.maybe(&mut from, "at", None)?.ok_or("nth needs at")?,
            ),
            "plus" => Expr::Sums(Sums::Plus, self.many(value)?),
            "minus" => Expr::Sums(Sums::Minus, self.many(value)?),
            "times" => Expr::Sums(Sums::Times, self.many(value)?),
            "over" => Expr::Sums(Sums::Over, self.many(value)?),
            "least" => Expr::Sums(Sums::Least, self.many(value)?),
            "most" => Expr::Sums(Sums::Most, self.many(value)?),
            "join" => Expr::Join(self.many(value)?),
            "online" => Expr::Online(Box::new(self.expr(value, None)?)),
            "time" => Expr::Time(seconds(&said(value)?)?),
            _ => {
                let method = self.method(&said(value)?)?;
                let with = from.table("with")?;
                let with = self.fields(&method.input(), with)?;
                let before = self.answer.replace(method.output());
                let show = self.maybe(&mut from, "show", shape)?;
                self.answer = before;
                let other = self.maybe(&mut from, "other", shape)?;
                Expr::Ask {
                    method,
                    with,
                    show,
                    other,
                }
            }
        };
        from.done().map_err(|error| format!("{word}: {error}"))?;
        Ok(expr)
    }

    pub fn method(&self, name: &str) -> Read<prost_reflect::MethodDescriptor> {
        let found = self.dictionary.method(name);
        found.ok_or_else(|| format!("no method is called {name}"))
    }

    pub fn select(&mut self, source: Toml, from: &mut Taken) -> Read<Select> {
        let named = from.text("as")?;
        self.names.extend(named.clone());
        let (source, own_name) = match source {
            Toml::String(name) if self.kinds.contains_key(&name) => {
                (Source::Kind(name.clone()), name)
            }
            other => (Source::Items(self.expr(other, None)?), "item".into()),
        };
        let under_kind = match (&source, from.0.get("under")) {
            (Source::Kind(_), Some(Toml::String(name))) if self.kinds.contains_key(name) => {
                Some(name.clone())
            }
            _ => None,
        };
        let under = from
            .take("under")
            .filter(|_| under_kind.is_none())
            .map(|v| self.many(v))
            .transpose()?
            .unwrap_or_default();
        let sort = match from.take("sort") {
            None => Vec::new(),
            Some(Toml::Array(items)) => items
                .into_iter()
                .map(|item| self.sorted(item))
                .collect::<Read<_>>()?,
            Some(one) => vec![self.sorted(one)?],
        };
        let mut expr = |key: &str| from.take(key).map(|v| self.expr(v, None)).transpose();
        let (ids, range, limit) = (expr("ids")?, expr("range")?, expr("limit")?);
        let mut cond = |key: &str| from.take(key).map(|v| self.cond(v)).transpose();
        Ok(Select {
            filter: cond("where")?,
            reverse: cond("reverse")?,
            source,
            name: named.unwrap_or(own_name),
            ids,
            under,
            under_kind,
            sort,
            range,
            limit,
        })
    }

    fn sorted(&mut self, value: Toml) -> Read<(Expr, bool)> {
        match value {
            Toml::Table(mut table) if table.contains_key("down") => {
                let by = table.remove("down").ok_or("sort needs a value")?;
                Taken(table).done()?;
                Ok((self.expr(by, None)?, true))
            }
            up => Ok((self.expr(up, None)?, false)),
        }
    }

    pub fn cond(&mut self, value: Toml) -> Read<Cond> {
        let table = match value {
            Toml::Array(items) => {
                let all = items.into_iter().map(|item| self.cond(item));
                return Ok(Cond::All(all.collect::<Read<_>>()?));
            }
            Toml::Table(table) => table,
            other => return Err(format!("{other} is not a condition")),
        };
        if table.contains_key("every") {
            let mut from = Taken(table);
            let source = from.take("every").ok_or("every needs a list")?;
            let select = self.select(source, &mut from)?;
            let holds = self.cond(from.take("holds").ok_or("every needs holds")?)?;
            from.done()?;
            return Ok(Cond::Every(Box::new(select), Box::new(holds)));
        }
        if let Some(of) = table.get("of").cloned() {
            let mut table = table;
            table.remove("of");
            let left = self.expr(of, None)?;
            return Ok(Cond::Test(left, self.checks(table)?));
        }
        let mut all = Vec::new();
        for (name, value) in table {
            all.push(match (name.as_str(), value) {
                ("any", Toml::Array(items)) => {
                    let any = items.into_iter().map(|item| self.cond(item));
                    Cond::Any(any.collect::<Read<_>>()?)
                }
                ("none", value) => Cond::Not(Box::new(self.cond(value)?)),
                (path, Toml::Table(table)) if checked(&table) => {
                    Cond::Test(self.path(path)?, self.checks(table)?)
                }
                (path, value) => {
                    let value = self.expr(value, None)?;
                    Cond::Test(self.path(path)?, vec![(Check::Is, value)])
                }
            });
        }
        Ok(Cond::All(all))
    }

    fn checks(&mut self, table: Table) -> Read<Vec<(Check, Expr)>> {
        let mut checks = Vec::new();
        for (name, value) in table {
            let check = check(&name).ok_or_else(|| format!("{name} is not a check"))?;
            checks.push((check, self.expr(value, None)?));
        }
        Ok(checks)
    }
}

fn said(value: Toml) -> Read<String> {
    match value {
        Toml::String(text) => Ok(text),
        other => Err(format!("{other} is not a text")),
    }
}

fn checked(table: &Table) -> bool {
    table.keys().all(|name| check(name).is_some())
}

fn check(name: &str) -> Option<Check> {
    Some(match name {
        "is" => Check::Is,
        "not" => Check::Not,
        "above" => Check::Above,
        "below" => Check::Below,
        "from" => Check::From,
        "upto" => Check::Upto,
        "in" => Check::In,
        "has" => Check::Has,
        "bits" => Check::Bits,
        "asked" => Check::Asked,
        _ => return None,
    })
}
