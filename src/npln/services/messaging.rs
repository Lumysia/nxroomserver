use std::collections::HashMap;
use std::sync::Arc;

use tonic::Request;

use super::super::call::{Caller, user_id_of};
use super::super::proto::nn::npln::messaging::v1::{
    self as pb, RecvAck, RecvMessage, recv_message_response as reply,
};
use super::super::{Event, Npln, duration, now, timestamp};
use super::{KEEP_ALIVE, Reply, Stream, next_event, ok, stream};

#[derive(Default)]
pub struct Mailbox {
    pub messages: Vec<RecvMessage>,
    pub acks: Vec<RecvAck>,
}

#[derive(Default)]
pub struct Mailboxes {
    pub by_user: HashMap<String, Mailbox>,
    pub next: u64,
}

const KEPT: usize = 256;

fn after<T: Clone>(items: &[T], resume: &str, token: impl Fn(&T) -> &str) -> Vec<T> {
    let from: u64 = resume.parse().unwrap_or(0);
    items
        .iter()
        .filter(|i| token(i).parse::<u64>().unwrap_or(0) > from)
        .cloned()
        .collect()
}

pub struct MessagingService(pub Arc<Npln>);

#[tonic::async_trait]
impl pb::messaging_server::Messaging for MessagingService {
    type RecvMessageStream = Stream<pb::RecvMessageResponse>;

    async fn recv_message(
        &self,
        request: Request<pb::RecvMessageRequest>,
    ) -> Reply<Self::RecvMessageStream> {
        let caller = Caller::of(&self.0, &request)?;
        let me = caller.user_id()?.to_string();
        let r = request.into_inner();
        let npln = self.0.clone();
        let mut events = npln.subscribe();
        ok(stream(move |tx| async move {
            let (mut message_mark, mut ack_mark) = (r.message_resume_token, r.ack_resume_token);
            loop {
                let (messages, acks) = {
                    let state = npln.state();
                    let mailbox = state.messages.by_user.get(&me);
                    (
                        mailbox
                            .map(|m| after(&m.messages, &message_mark, |x| &x.message_resume_token))
                            .unwrap_or_default(),
                        mailbox
                            .map(|m| after(&m.acks, &ack_mark, |x| &x.ack_resume_token))
                            .unwrap_or_default(),
                    )
                };
                for m in messages {
                    message_mark = m.message_resume_token.clone();
                    if tx
                        .send(Ok(pb::RecvMessageResponse {
                            reply: Some(reply::Reply::Message(m)),
                        }))
                        .await
                        .is_err()
                    {
                        return;
                    }
                }
                for a in acks {
                    ack_mark = a.ack_resume_token.clone();
                    if tx
                        .send(Ok(pb::RecvMessageResponse {
                            reply: Some(reply::Reply::Ack(a)),
                        }))
                        .await
                        .is_err()
                    {
                        return;
                    }
                }
                loop {
                    match next_event(&mut events, KEEP_ALIVE).await {
                        Some(Event::Message(user)) if user == me => break,
                        Some(_) => continue,
                        None => {
                            let beat = pb::KeepAlive {
                                idle_timeout: Some(duration(KEEP_ALIVE * 2)),
                            };
                            if tx
                                .send(Ok(pb::RecvMessageResponse {
                                    reply: Some(reply::Reply::KeepAlive(beat)),
                                }))
                                .await
                                .is_err()
                            {
                                return;
                            }
                        }
                    }
                }
            }
        }))
    }

    async fn send_message(
        &self,
        request: Request<pb::SendMessageRequest>,
    ) -> Reply<pb::SendMessageResponse> {
        let caller = Caller::of(&self.0, &request)?;
        let me = caller.user_id()?.to_string();
        let r = request.into_inner();
        let receivers: Vec<String> = r
            .receiver_users
            .iter()
            .map(|u| user_id_of(&caller.resolve(u)).to_string())
            .collect();
        {
            let mut state = self.0.state();
            let boxes = &mut state.messages;
            for receiver in &receivers {
                boxes.next += 1;
                let message = RecvMessage {
                    message_body: r.message_body.clone(),
                    sender_user: caller.user_name(&me),
                    message_resume_token: boxes.next.to_string(),
                    send_time: Some(timestamp(now())),
                };
                let mailbox = boxes.by_user.entry(receiver.clone()).or_default();
                mailbox.messages.push(message);
                if mailbox.messages.len() > KEPT {
                    mailbox.messages.remove(0);
                }
            }
        }
        for receiver in receivers {
            self.0.emit(Event::Message(receiver));
        }
        ok(pb::SendMessageResponse {})
    }

    async fn send_ack(&self, request: Request<pb::SendAckRequest>) -> Reply<pb::SendAckResponse> {
        let caller = Caller::of(&self.0, &request)?;
        let me = caller.user_id()?.to_string();
        let r = request.into_inner();
        let mut told = Vec::new();
        {
            let mut state = self.0.state();
            let boxes = &mut state.messages;
            for ack in r.acks {
                let sender = user_id_of(&caller.resolve(&ack.sender_user)).to_string();
                boxes.next += 1;
                let entry = RecvAck {
                    ack: Some(ack),
                    receiver_user: caller.user_name(&me),
                    ack_resume_token: boxes.next.to_string(),
                    ack_send_time: Some(timestamp(now())),
                };
                let mailbox = boxes.by_user.entry(sender.clone()).or_default();
                mailbox.acks.push(entry);
                if mailbox.acks.len() > KEPT {
                    mailbox.acks.remove(0);
                }
                told.push(sender);
            }
        }
        for sender in told {
            self.0.emit(Event::Message(sender));
        }
        ok(pb::SendAckResponse {})
    }
}
