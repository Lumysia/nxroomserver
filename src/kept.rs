use std::collections::BTreeMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::Mutex;

use log::info;
use tokio::sync::mpsc;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Record {
    pub account: u64,
    pub key: String,
    pub value: Option<Vec<u8>>,
}

pub struct Entry {
    pub owner: Option<u64>,
    pub value: Vec<u8>,
}

pub type Entries = BTreeMap<String, Entry>;

struct Held {
    owner: u64,
    print: u64,
}

pub struct Keeper {
    held: Mutex<BTreeMap<String, Held>>,
    sender: mpsc::UnboundedSender<Record>,
    receiver: Mutex<Option<mpsc::UnboundedReceiver<Record>>>,
}

impl Default for Keeper {
    fn default() -> Self {
        let (sender, receiver) = mpsc::unbounded_channel();
        Self {
            held: Mutex::default(),
            sender,
            receiver: Mutex::new(Some(receiver)),
        }
    }
}

fn print(value: &[u8]) -> u64 {
    let mut hasher = DefaultHasher::new();
    value.hash(&mut hasher);
    hasher.finish()
}

impl Keeper {
    pub fn changes(&self) -> Option<mpsc::UnboundedReceiver<Record>> {
        crate::sync::lock(&self.receiver).take()
    }

    pub fn remember(&self, record: &Record) {
        let mut held = crate::sync::lock(&self.held);
        match &record.value {
            Some(value) => {
                held.insert(
                    record.key.clone(),
                    Held {
                        owner: record.account,
                        print: print(value),
                    },
                );
            }
            None => {
                held.remove(&record.key);
            }
        }
    }

    pub fn settle(&self, part: &str, current: Entries, writer: Option<u64>) {
        let mut changed = Vec::new();
        {
            let mut held = crate::sync::lock(&self.held);
            let gone: Vec<String> = held
                .range(part.to_string()..)
                .take_while(|(key, _)| key.starts_with(part))
                .filter(|(key, _)| !current.contains_key(*key))
                .map(|(key, _)| key.clone())
                .collect();
            for key in gone {
                if let Some(old) = held.remove(&key) {
                    changed.push(Record {
                        account: old.owner,
                        key,
                        value: None,
                    });
                }
            }
            for (key, entry) in current {
                let print = print(&entry.value);
                let known = held.get(&key);
                if known.is_some_and(|k| k.print == print) {
                    continue;
                }
                let Some(owner) = known.map(|k| k.owner).or(entry.owner).or(writer) else {
                    info!("a record without an owner is not kept ({part})");
                    continue;
                };
                held.insert(key.clone(), Held { owner, print });
                changed.push(Record {
                    account: owner,
                    key,
                    value: Some(entry.value),
                });
            }
        }
        if changed.is_empty() {
            return;
        }
        info!("{} kept records changed ({part})", changed.len());
        for record in changed {
            let _ = self.sender.send(record);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entries(items: &[(&str, Option<u64>, &[u8])]) -> Entries {
        items
            .iter()
            .map(|(key, owner, value)| {
                (
                    key.to_string(),
                    Entry {
                        owner: *owner,
                        value: value.to_vec(),
                    },
                )
            })
            .collect()
    }

    fn drain(receiver: &mut mpsc::UnboundedReceiver<Record>) -> Vec<Record> {
        std::iter::from_fn(|| receiver.try_recv().ok()).collect()
    }

    #[test]
    fn a_change_is_told_once_to_its_owner() {
        let keeper = Keeper::default();
        let mut changes = keeper.changes().unwrap();
        keeper.settle("a/", entries(&[("a/1", None, b"x")]), Some(7));
        keeper.settle("a/", entries(&[("a/1", None, b"x")]), Some(8));
        assert_eq!(
            drain(&mut changes),
            vec![Record {
                account: 7,
                key: "a/1".into(),
                value: Some(b"x".to_vec())
            }]
        );
        keeper.settle("a/", entries(&[("a/1", None, b"y")]), Some(8));
        assert_eq!(drain(&mut changes)[0].account, 7);
    }

    #[test]
    fn a_remembered_record_is_not_told_back_and_keeps_its_owner() {
        let keeper = Keeper::default();
        let mut changes = keeper.changes().unwrap();
        keeper.remember(&Record {
            account: 3,
            key: "a/1".into(),
            value: Some(b"x".to_vec()),
        });
        keeper.settle("a/", entries(&[("a/1", Some(9), b"x")]), Some(8));
        assert!(drain(&mut changes).is_empty());
        keeper.settle("a/", entries(&[]), Some(8));
        assert_eq!(
            drain(&mut changes),
            vec![Record {
                account: 3,
                key: "a/1".into(),
                value: None
            }]
        );
    }

    #[test]
    fn one_part_leaves_the_others_alone() {
        let keeper = Keeper::default();
        let mut changes = keeper.changes().unwrap();
        keeper.settle("a/", entries(&[("a/1", Some(1), b"x")]), None);
        keeper.settle("b/", entries(&[]), None);
        assert_eq!(drain(&mut changes).len(), 1);
    }

    #[test]
    fn a_record_nobody_owns_is_left_out() {
        let keeper = Keeper::default();
        let mut changes = keeper.changes().unwrap();
        keeper.settle("a/", entries(&[("a/1", None, b"x")]), None);
        assert!(drain(&mut changes).is_empty());
    }
}
