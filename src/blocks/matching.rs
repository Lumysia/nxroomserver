use log::info;
use prost_reflect::Value;

use super::description::Described;
use super::records::{Store, parent_of};
use super::words::Scope;
use super::{Names, fields};

pub fn settle(title: &Described, store: &mut Store, who: &dyn Names, kind_name: &str, name: &str) {
    pair(title, store, who, kind_name, name);
    exchange(title, store, kind_name);
}

fn key_name(title: &Described, key_kind: &str, member: &str) -> String {
    let part = title
        .kind(key_kind)
        .singleton
        .as_deref()
        .unwrap_or_default();
    format!("{member}/{part}")
}

fn pair(title: &Described, store: &mut Store, who: &dyn Names, kind_name: &str, name: &str) {
    let kind = title.kind(kind_name);
    let Some(rule) = &kind.pair else {
        return;
    };
    let none = Scope::default();
    let key_kind = title.kind(&rule.key.record);
    let waits = |store: &Store, member: &str| {
        let record = store.get(kind_name, member);
        record.is_some_and(|r| fields::matches(&none, &r.message, &rule.when))
    };
    if store.get(kind_name, name).is_some() && !waits(store, name) {
        let key = key_name(title, &rule.key.record, name);
        let _ = store.edit(key_kind, &rule.key.record, &key, true, |m| {
            fields::clear_choice(m, &rule.key.field);
            Ok(())
        });
    }
    let group = parent_of(kind, name);
    let waiting = store.names(kind_name, |member, record| {
        parent_of(kind, member) == group
            && fields::matches(&none, &record.message, &rule.when)
            && !store
                .get(&rule.key.record, &key_name(title, &rule.key.record, member))
                .is_some_and(|k| k.message.has_field_by_name(&rule.key.field))
    });
    for met in waiting.chunks(rule.size).filter(|c| c.len() == rule.size) {
        let shared = who.fresh_id();
        for member in met {
            let key = key_name(title, &rule.key.record, member);
            store.has(title, &rule.key.record, &key);
            let _ = store.edit(key_kind, &rule.key.record, &key, false, |m| {
                m.try_set_field_by_name(&rule.key.field, Value::String(shared.clone()))
                    .map_err(|e| e.to_string())?;
                Store::stamp(m, &key_kind.stamp.update);
                Ok(())
            });
        }
        info!(
            "{} {kind_name} records under {group} share a key",
            met.len()
        );
    }
}

fn exchange(title: &Described, store: &mut Store, kind_name: &str) {
    let kind = title.kind(kind_name);
    let Some(rule) = &kind.exchange else {
        return;
    };
    let none = Scope::default();
    let mut open = store.names(kind_name, |_, r| {
        fields::matches(&none, &r.message, &rule.when)
    });
    while !open.is_empty() {
        let first = open.remove(0);
        let maker =
            |store: &Store, name: &str| store.get(kind_name, name).and_then(|r| r.maker.clone());
        let mine = maker(store, &first);
        let Some(at) = open.iter().position(|other| maker(store, other) != mine) else {
            continue;
        };
        let second = open.remove(at);
        let held = |store: &Store, name: &str| -> Vec<Option<Value>> {
            let record = store.get(kind_name, name);
            rule.swap
                .iter()
                .map(|f| record.and_then(|r| fields::get(&r.message, f)))
                .collect()
        };
        let (a, b) = (held(store, &first), held(store, &second));
        for (name, given) in [(&first, b), (&second, a)] {
            let _ = store.edit(kind, kind_name, name, false, |m| {
                for (field, value) in rule.swap.iter().zip(given) {
                    if let Some(value) = value {
                        m.try_set_field_by_name(field, value)
                            .map_err(|e| e.to_string())?;
                    }
                }
                fields::assign(&none, m, &rule.set)
            });
        }
        info!("two {kind_name} records exchanged");
    }
}
