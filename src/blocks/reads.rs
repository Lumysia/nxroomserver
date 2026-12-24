use prost_reflect::{DynamicMessage, ReflectMessage, Value};
use toml::Table;
use tonic::Status;

use super::calls::{Outcome, Run, bad, missing};
use super::description::label;
use super::fields;
use super::records::{Record, Store, parent_of};

impl Run<'_> {
    pub(super) fn get(&mut self) -> Result<Outcome, Status> {
        let name = self.target();
        if !self.store.has(self.title, &self.call.record, &name) {
            return Err(missing(&self.call.record));
        }
        Ok(Outcome {
            record: self.current(&self.call.record, &name),
            ..Outcome::default()
        })
    }

    fn stand(&mut self) -> Result<(), Status> {
        let call = self.call;
        let kind = self.title.kind(&call.record);
        let Some(standing) = &kind.standing else {
            return Ok(());
        };
        let probe = DynamicMessage::new(self.title.message(&call.record));
        let wanted = call.filter.get(&standing.field);
        let scope = self.scope();
        let field = probe.descriptor().get_field_by_name(&standing.field);
        let wanted = wanted.zip(field);
        let wanted = wanted.and_then(|(w, field)| fields::raw(&scope, &field, w));
        for value in &standing.values {
            let mut message = probe.clone();
            let own = Table::from_iter([(standing.field.clone(), value.clone().into())]);
            fields::assign(&scope, &mut message, &own).map_err(bad)?;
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
            fields::assign(&scope, &mut message, &standing.set).map_err(bad)?;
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

    pub(super) fn list(&mut self) -> Result<Outcome, Status> {
        self.stand()?;
        let call = self.call;
        let kind = self.title.kind(&call.record);
        let parent = call
            .parent
            .as_deref()
            .map(|p| self.full(&fields::text(self.request, p)));
        let scope = self.scope();
        let found: Vec<DynamicMessage> = self
            .store
            .all(&call.record)
            .filter(|r| {
                let under = parent
                    .as_deref()
                    .is_none_or(|p| parent_of(kind, &fields::name(&r.message)) == p);
                under && fields::matches(&scope, &r.message, &call.filter)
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

    pub(super) fn code(&mut self) -> Result<Outcome, Status> {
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
}
