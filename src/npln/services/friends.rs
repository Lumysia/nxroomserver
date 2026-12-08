use std::sync::Arc;

use tonic::Request;

use super::super::Npln;
use super::super::call::{Caller, page};
use super::super::proto::nn::npln::friends::v1::{
    self as pb, FriendUser, friend_user::Relationship, subscribe_friend_users_response as sub,
};
use super::{KEEP_ALIVE, Reply, Stream, next_event, ok, stream};

impl Npln {
    pub fn friend_users(&self, caller: &Caller, me: &str) -> Vec<FriendUser> {
        let state = self.state();
        state
            .users
            .others(me)
            .map(|p| FriendUser {
                name: format!("{}/friendUsers/{}", caller.user_name(me), p.id),
                friend_user: caller.user_name(&p.id),
                nsa_id: p.nsa.clone(),
                relationship: Some(Relationship {
                    favorite: false,
                    presence_deliverable: true,
                    presence_receivable: true,
                }),
            })
            .collect()
    }

    pub fn are_friends(&self, a: &str, b: &str) -> bool {
        a == b || {
            let state = self.state();
            state.users.get(a).is_some() && state.users.get(b).is_some()
        }
    }
}

pub struct FriendsService(pub Arc<Npln>);

#[tonic::async_trait]
impl pb::friends_server::Friends for FriendsService {
    async fn activate_user(
        &self,
        request: Request<pb::ActivateUserRequest>,
    ) -> Reply<pb::ActivateUserResponse> {
        Caller::of(&self.0, &request)?.user_id()?;
        ok(pb::ActivateUserResponse {})
    }

    async fn list_friend_users(
        &self,
        request: Request<pb::ListFriendUsersRequest>,
    ) -> Reply<pb::ListFriendUsersResponse> {
        let caller = Caller::of(&self.0, &request)?;
        let me = caller.user_id()?.to_string();
        let all = self.0.friend_users(&caller, &me);
        let r = request.get_ref();
        let (friend_users, next_page_token) = page(&all, r.page_size, &r.page_token);
        ok(pb::ListFriendUsersResponse {
            friend_users,
            next_page_token,
        })
    }

    async fn list_blocking_users(
        &self,
        request: Request<pb::ListBlockingUsersRequest>,
    ) -> Reply<pb::ListBlockingUsersResponse> {
        Caller::of(&self.0, &request)?.user_id()?;
        ok(pb::ListBlockingUsersResponse::default())
    }

    type SubscribeFriendUsersStream = Stream<pb::SubscribeFriendUsersResponse>;

    async fn subscribe_friend_users(
        &self,
        request: Request<pb::SubscribeFriendUsersRequest>,
    ) -> Reply<Self::SubscribeFriendUsersStream> {
        let caller = Caller::of(&self.0, &request)?;
        let me = caller.user_id()?.to_string();
        let npln = self.0.clone();
        let mut events = npln.subscribe();
        ok(stream(move |tx| async move {
            let mut last = None;
            loop {
                let friends = npln.friend_users(&caller, &me);
                let mut accounts: Vec<sub::FriendAccount> = Vec::new();
                for friend in friends {
                    match accounts.iter_mut().find(|a| a.nsa_id == friend.nsa_id) {
                        Some(account) => account.users.push(friend),
                        None => accounts.push(sub::FriendAccount {
                            nsa_id: friend.nsa_id.clone(),
                            users: vec![friend],
                        }),
                    }
                }
                let reply = pb::SubscribeFriendUsersResponse {
                    friend_accounts: accounts,
                    blocking_accounts: Vec::new(),
                    keep_alive_interval: Some(super::super::duration(KEEP_ALIVE)),
                };
                if last.as_ref() != Some(&reply) || last.is_none() {
                    if tx.send(Ok(reply.clone())).await.is_err() {
                        return;
                    }
                    last = Some(reply);
                }
                loop {
                    match next_event(&mut events, KEEP_ALIVE).await {
                        Some(super::super::Event::Friends) => break,
                        Some(_) => continue,
                        None if tx.is_closed() => return,
                        None => {
                            if let Some(reply) = &last
                                && tx.send(Ok(reply.clone())).await.is_err()
                            {
                                return;
                            }
                        }
                    }
                }
            }
        }))
    }
}
