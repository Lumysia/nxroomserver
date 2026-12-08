use std::collections::HashMap;
use std::sync::Arc;

use tokio_stream::StreamExt;
use tonic::{Request, Streaming};

use super::super::call::{Caller, user_id_of};
use super::super::proto::nn::npln::friends::v1::{
    self as pb, Presence, State as Online, keep_alive_request, subscribe_presences_response as sub,
};
use super::super::{Event, Npln, duration, now, timestamp};
use super::{KEEP_ALIVE, Reply, Stream, next_event, ok, stream};

#[derive(Default)]
pub struct Presences {
    pub by_user: HashMap<String, Presence>,
}

impl Npln {
    fn presence_of(&self, caller: &Caller, user: &str) -> Presence {
        let state = self.state();
        state
            .presence
            .by_user
            .get(user)
            .cloned()
            .unwrap_or_else(|| Presence {
                name: format!("{}/presence", caller.user_name(user)),
                state: Online::Offline as i32,
                ..Presence::default()
            })
    }

    fn set_presence(
        &self,
        caller: &Caller,
        user: &str,
        update: Option<Presence>,
        mask: Vec<String>,
    ) {
        {
            let mut state = self.state();
            let current = state
                .presence
                .by_user
                .entry(user.to_string())
                .or_insert_with(|| Presence {
                    name: format!("{}/presence", caller.user_name(user)),
                    ..Presence::default()
                });
            match update {
                Some(update) => {
                    let all = mask.is_empty();
                    let wants = |field: &str| {
                        all || mask
                            .iter()
                            .any(|m| m == field || m.starts_with(&format!("{field}.")))
                    };
                    if wants("state") {
                        current.state = update.state;
                    }
                    if wants("attributes") {
                        if all || mask.iter().any(|m| m == "attributes") {
                            current.attributes = update.attributes;
                        } else {
                            for m in &mask {
                                if let Some(key) = m.strip_prefix("attributes.") {
                                    match update.attributes.get(key) {
                                        Some(v) => {
                                            current.attributes.insert(key.to_string(), v.clone())
                                        }
                                        None => current.attributes.remove(key),
                                    };
                                }
                            }
                        }
                    }
                    if current.state == Online::Unspecified as i32 {
                        current.state = Online::Online as i32;
                    }
                }
                None => current.state = Online::Offline as i32,
            }
            current.last_online_time = Some(timestamp(now()));
        }
        self.emit(Event::Presence(user.to_string()));
    }
}

pub struct PresenceService(pub Arc<Npln>);

#[tonic::async_trait]
impl pb::presence_service_server::PresenceService for PresenceService {
    type KeepAliveStream = Stream<pb::KeepAliveResponse>;

    async fn keep_alive(
        &self,
        request: Request<Streaming<pb::KeepAliveRequest>>,
    ) -> Reply<Self::KeepAliveStream> {
        let caller = Caller::of(&self.0, &request)?;
        let me = caller.user_id()?.to_string();
        let mut inbound = request.into_inner();
        let npln = self.0.clone();
        let heartbeat = pb::KeepAliveResponse {
            heartbeat: Some(pb::Heartbeat {
                interval: Some(duration(KEEP_ALIVE)),
                deadline: Some(duration(KEEP_ALIVE * 3)),
            }),
        };
        ok(stream(move |tx| async move {
            if tx.send(Ok(heartbeat)).await.is_err() {
                return;
            }
            loop {
                match tokio::time::timeout(KEEP_ALIVE, inbound.next()).await {
                    Ok(Some(Ok(message))) => {
                        if let Some(keep_alive_request::Request::UpdatePresence(update)) =
                            message.request
                        {
                            let mask = update.update_mask.map(|m| m.paths).unwrap_or_default();
                            npln.set_presence(
                                &caller,
                                &me,
                                Some(update.presence.unwrap_or_default()),
                                mask,
                            );
                        }
                    }
                    Ok(_) => break,
                    Err(_) => {
                        if tx.send(Ok(heartbeat)).await.is_err() {
                            break;
                        }
                    }
                }
            }
            npln.set_presence(&caller, &me, None, Vec::new());
        }))
    }

    type SubscribePresencesStream = Stream<pb::SubscribePresencesResponse>;

    async fn subscribe_presences(
        &self,
        request: Request<pb::SubscribePresencesRequest>,
    ) -> Reply<Self::SubscribePresencesStream> {
        let caller = Caller::of(&self.0, &request)?;
        let me = caller.user_id()?.to_string();
        let r = request.into_inner();
        let npln = self.0.clone();
        let mut events = npln.subscribe();
        let mut watched: Vec<String> = r
            .presences
            .iter()
            .map(|p| user_id_of(&caller.resolve(p)).to_string())
            .collect();
        if watched.is_empty() {
            watched = npln
                .state()
                .users
                .others(&me)
                .map(|p| p.id.clone())
                .collect();
        }
        if r.max_presence_count > 0 {
            watched.truncate(r.max_presence_count as usize);
        }
        let follow_all = r.presences.is_empty();
        let message = |presences: Vec<Presence>, n: usize| pb::SubscribePresencesResponse {
            response: Some(sub::Response::Presences(sub::Presences {
                presences,
                resume_token: n.to_string(),
            })),
        };
        ok(stream(move |tx| async move {
            let mut sent = 1usize;
            let all = watched
                .iter()
                .map(|u| npln.presence_of(&caller, u))
                .collect();
            if tx.send(Ok(message(all, sent))).await.is_err() {
                return;
            }
            let done = pb::SubscribePresencesResponse {
                response: Some(sub::Response::EnumerationDone(
                    sub::PresenceEnumerationDone {},
                )),
            };
            if tx.send(Ok(done)).await.is_err() {
                return;
            }
            loop {
                match next_event(&mut events, KEEP_ALIVE).await {
                    Some(Event::Presence(user)) if watched.contains(&user) => {
                        sent += 1;
                        if tx
                            .send(Ok(message(vec![npln.presence_of(&caller, &user)], sent)))
                            .await
                            .is_err()
                        {
                            return;
                        }
                    }
                    Some(Event::Friends) if follow_all => {
                        let now: Vec<String> = npln
                            .state()
                            .users
                            .others(&me)
                            .map(|p| p.id.clone())
                            .collect();
                        let added: Vec<String> = now
                            .iter()
                            .filter(|u| !watched.contains(u))
                            .cloned()
                            .collect();
                        watched = now;
                        if !added.is_empty() {
                            sent += 1;
                            let list = added.iter().map(|u| npln.presence_of(&caller, u)).collect();
                            if tx.send(Ok(message(list, sent))).await.is_err() {
                                return;
                            }
                        }
                    }
                    Some(_) => {}
                    None => {
                        let beat = pb::SubscribePresencesResponse {
                            response: Some(sub::Response::Heartbeat(pb::Heartbeat {
                                interval: Some(duration(KEEP_ALIVE)),
                                deadline: Some(duration(KEEP_ALIVE * 3)),
                            })),
                        };
                        if tx.send(Ok(beat)).await.is_err() {
                            return;
                        }
                    }
                }
            }
        }))
    }
}
