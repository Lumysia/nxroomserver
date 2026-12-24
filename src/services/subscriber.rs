use std::collections::BTreeMap;

use super::Call;
use crate::nex::proto::subscriber::{
    SubscriberContent, SubscriberGetContentParam, SubscriberPostContentParam,
    SubscriberUserStatusInfo, SubscriberUserStatusParam, subscriber,
};
use crate::nex::result;
use crate::nex::types::datetime_now;

const STATUS_KEYS: usize = 8;
const KEPT_CONTENTS: usize = 1000;

#[derive(Default)]
pub struct Board {
    contents: BTreeMap<u64, SubscriberContent>,
    last_id: u64,
    statuses: BTreeMap<u64, [Vec<u8>; STATUS_KEYS]>,
}

impl Board {
    fn find(&self, param: &SubscriberGetContentParam) -> Vec<SubscriberContent> {
        self.contents
            .range(param.minimum_content_id..)
            .rev()
            .map(|(_, content)| content)
            .filter(|content| content.topics.contains(&param.topic))
            .skip(param.offset as usize)
            .take(param.size as usize)
            .cloned()
            .collect()
    }

    fn statuses(&self, pids: &[u64], keys: &[u8]) -> Vec<SubscriberUserStatusInfo> {
        pids.iter()
            .filter_map(|pid| {
                let held = self.statuses.get(pid)?;
                let value = |key: &u8| held.get(*key as usize).cloned().unwrap_or_default();
                Some(SubscriberUserStatusInfo {
                    revision: 0,
                    pid: *pid,
                    values: keys.iter().map(value).collect(),
                })
            })
            .collect()
    }
}

impl subscriber::Handler for Call<'_> {
    fn hello(&mut self, _message: String) -> Result<(), u32> {
        Ok(())
    }

    fn post_content(&mut self, param: SubscriberPostContentParam) -> Result<u64, u32> {
        let board = &mut self.state.subscriber;
        board.last_id += 1;
        let content = SubscriberContent {
            revision: 0,
            content_id: board.last_id,
            message: param.message,
            binary: param.binary,
            pid: self.me,
            topics: param.topics,
            post_time: datetime_now(),
        };
        board.contents.insert(content.content_id, content);
        if board.contents.len() > KEPT_CONTENTS {
            board.contents.pop_first();
        }
        Ok(board.last_id)
    }

    fn get_content(
        &mut self,
        param: SubscriberGetContentParam,
    ) -> Result<Vec<SubscriberContent>, u32> {
        Ok(self.state.subscriber.find(&param))
    }

    fn get_content_multi(
        &mut self,
        params: Vec<SubscriberGetContentParam>,
    ) -> Result<Vec<Vec<SubscriberContent>>, u32> {
        let board = &self.state.subscriber;
        Ok(params.iter().map(|param| board.find(param)).collect())
    }

    fn delete_content(&mut self, topics: Vec<String>, content_id: u64) -> Result<(), u32> {
        let contents = &mut self.state.subscriber.contents;
        let Some(content) = contents.get_mut(&content_id) else {
            return Ok(());
        };
        if content.pid != self.me {
            return Err(result::ACCESS_DENIED);
        }
        content.topics.retain(|topic| !topics.contains(topic));
        if content.topics.is_empty() {
            contents.remove(&content_id);
        }
        Ok(())
    }

    fn follow(&mut self) -> Result<(), u32> {
        Ok(())
    }

    fn unfollow_all_and_follow(&mut self) -> Result<(), u32> {
        Ok(())
    }

    fn unfollow(&mut self) -> Result<(), u32> {
        Ok(())
    }

    fn update_user_status(
        &mut self,
        params: Vec<SubscriberUserStatusParam>,
        keys: Vec<u8>,
    ) -> Result<(), u32> {
        let held = self.state.subscriber.statuses.entry(self.me).or_default();
        for (param, key) in params.into_iter().zip(keys) {
            *held.get_mut(key as usize).ok_or(result::INVALID_ARGUMENT)? = param.value;
        }
        Ok(())
    }

    fn get_friend_user_statuses(
        &mut self,
        keys: Vec<u8>,
    ) -> Result<Vec<SubscriberUserStatusInfo>, u32> {
        let mut friends = self.state.players();
        friends.retain(|pid| *pid != self.me);
        Ok(self.state.subscriber.statuses(&friends, &keys))
    }

    fn get_user_statuses(
        &mut self,
        pids: Vec<u64>,
        keys: Vec<u8>,
    ) -> Result<Vec<SubscriberUserStatusInfo>, u32> {
        Ok(self.state.subscriber.statuses(&pids, &keys))
    }
}
