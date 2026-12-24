use std::time::{Duration, SystemTime, UNIX_EPOCH};

use prost::Message;

use super::call::Caller;
use super::proto::nn::npln::leaderboard::v1::{Holder, Score};
use super::proto::nn::npln::ugcstore::v1::{Document, DocumentShortAlias, SetAttachmentRequest};
use super::services::State;
use super::services::ugcstore::Attachment;
use super::{Npln, timestamp};
use crate::kept::{Entries, Entry, Record};

pub const PART: &str = "npln/";
const LEADERBOARDS: &str = "npln/leaderboard/";
const HOLDERS: &str = "npln/leaderboard/holders/";
pub const SCORES: &str = "npln/leaderboard/scores/";
const UGC: &str = "npln/ugc/";
const DOCUMENTS: &str = "npln/ugc/documents/";
const ALIASES: &str = "npln/ugc/aliases/";
const ATTACHMENTS: &str = "npln/ugc/attachments/";

pub fn named_user(name: &str) -> Option<&str> {
    name.split('/').skip_while(|s| *s != "users").nth(1)
}

fn system_time(stamp: Option<prost_types::Timestamp>) -> SystemTime {
    stamp
        .map(|t| UNIX_EPOCH + Duration::new(t.seconds.max(0) as u64, t.nanos.max(0) as u32))
        .unwrap_or(UNIX_EPOCH)
}

impl State {
    pub fn account_of(&self, user: Option<&str>) -> Option<u64> {
        u64::from_str_radix(&self.users.get(user?)?.nsa, 16).ok()
    }

    fn kept_leaderboards(&self) -> Entries {
        let boards = &self.leaderboards;
        let holders = boards.holders.iter().map(|(name, holder)| {
            let entry = Entry {
                owner: self.account_of(named_user(&holder.owner)),
                value: holder.encode_to_vec(),
            };
            (format!("{HOLDERS}{name}"), entry)
        });
        let scores = boards.scores.iter().map(|(name, score)| {
            let entry = Entry {
                owner: self.account_of(named_user(boards.owner(score))),
                value: score.encode_to_vec(),
            };
            (format!("{SCORES}{name}"), entry)
        });
        holders.chain(scores).collect()
    }

    fn kept_ugc(&self) -> Entries {
        let documents = self.ugc.documents.iter().map(|(name, entry)| {
            let document = Document {
                name: name.clone(),
                fields: Some(entry.0.clone()),
                create_time: Some(timestamp(entry.1)),
                update_time: Some(timestamp(entry.2)),
            };
            let entry = Entry {
                owner: self.account_of(named_user(name)),
                value: document.encode_to_vec(),
            };
            (format!("{DOCUMENTS}{name}"), entry)
        });
        let attachments = self.ugc.attachments.iter().map(|(name, attachment)| {
            let request = SetAttachmentRequest {
                parent: name.clone(),
                mime_type: attachment.mime.clone(),
                body: attachment.body.clone(),
                ..SetAttachmentRequest::default()
            };
            let entry = Entry {
                owner: self.account_of(named_user(name)),
                value: request.encode_to_vec(),
            };
            (format!("{ATTACHMENTS}{name}"), entry)
        });
        let aliases = self.ugc.aliases.iter().map(|(code, alias)| {
            let entry = Entry {
                owner: self.account_of(named_user(&alias.document)),
                value: alias.encode_to_vec(),
            };
            (format!("{ALIASES}{code}"), entry)
        });
        documents.chain(attachments).chain(aliases).collect()
    }

    fn take(&mut self, key: &str, value: Option<&[u8]>) -> Option<()> {
        if let Some(name) = key.strip_prefix(HOLDERS) {
            match value {
                Some(bytes) => {
                    let holder = Holder::decode(bytes).ok()?;
                    self.leaderboards.holders.insert(name.to_string(), holder);
                }
                None => {
                    self.leaderboards.holders.remove(name);
                }
            }
        } else if let Some(name) = key.strip_prefix(SCORES) {
            match value {
                Some(bytes) => {
                    let score = Score::decode(bytes).ok()?;
                    self.leaderboards.scores.insert(name.to_string(), score);
                }
                None => {
                    self.leaderboards.scores.remove(name);
                }
            }
        } else if let Some(name) = key.strip_prefix(DOCUMENTS) {
            match value {
                Some(bytes) => {
                    let document = Document::decode(bytes).ok()?;
                    let entry = (
                        document.fields.unwrap_or_default(),
                        system_time(document.create_time),
                        system_time(document.update_time),
                    );
                    self.ugc.documents.insert(name.to_string(), entry);
                }
                None => {
                    self.ugc.documents.remove(name);
                }
            }
        } else if let Some(code) = key.strip_prefix(ALIASES) {
            match value {
                Some(bytes) => {
                    let alias = DocumentShortAlias::decode(bytes).ok()?;
                    self.ugc.aliases.insert(code.to_string(), alias);
                }
                None => {
                    self.ugc.aliases.remove(code);
                }
            }
        } else {
            let name = key.strip_prefix(ATTACHMENTS)?;
            match value {
                Some(bytes) => {
                    let request = SetAttachmentRequest::decode(bytes).ok()?;
                    let attachment = Attachment {
                        mime: request.mime_type,
                        body: request.body,
                    };
                    self.ugc.attachments.insert(name.to_string(), attachment);
                }
                None => {
                    self.ugc.attachments.remove(name);
                }
            }
        }
        Some(())
    }
}

impl Npln {
    pub fn keep_leaderboards(&self, caller: &Caller) {
        let state = self.state();
        let writer = state.account_of(caller.user_id().ok());
        self.keeper
            .settle(LEADERBOARDS, state.kept_leaderboards(), writer);
    }

    pub fn keep_ugc(&self, caller: &Caller) {
        let state = self.state();
        let writer = state.account_of(caller.user_id().ok());
        self.keeper.settle(UGC, state.kept_ugc(), writer);
    }

    pub fn take(&self, record: &Record) -> bool {
        let mut state = self.state();
        let taken = state.take(&record.key, record.value.as_deref()).is_some();
        if taken {
            self.keeper.remember(record);
        }
        taken
    }
}
