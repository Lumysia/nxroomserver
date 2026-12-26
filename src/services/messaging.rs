use super::Call;
use crate::nex::proto::messaging::{
    BinaryMessage, MessageRecipient, TextMessage, UserMessage, message_delivery, messaging,
    recipient_type,
};
use crate::nex::result;
use crate::nex::types::datetime_now;
use crate::nex::wire::{AnyData, ResultRange};

#[derive(Debug, Clone)]
enum Body {
    Text(String),
    Binary(Vec<u8>),
}

#[derive(Debug, Clone)]
struct Held {
    header: UserMessage,
    body: Body,
}

impl Held {
    fn of(data: &AnyData) -> Result<Self, u32> {
        if let Some(text) = data.get::<TextMessage>() {
            Ok(Self {
                header: text.base,
                body: Body::Text(text.body),
            })
        } else if let Some(binary) = data.get::<BinaryMessage>() {
            Ok(Self {
                header: binary.base,
                body: Body::Binary(binary.body),
            })
        } else {
            Err(result::INVALID_ARGUMENT)
        }
    }

    fn any(&self) -> AnyData {
        match &self.body {
            Body::Text(body) => AnyData::of(&TextMessage {
                revision: 0,
                base: self.header.clone(),
                body: body.clone(),
            }),
            Body::Binary(body) => AnyData::of(&BinaryMessage {
                revision: 0,
                base: self.header.clone(),
                body: body.clone(),
            }),
        }
    }

    fn is_for(&self, recipient: &MessageRecipient) -> bool {
        let to = &self.header.recipient;
        to.r#type == recipient.r#type
            && if to.r#type == recipient_type::GATHERING {
                to.gid == recipient.gid
            } else {
                to.pid == recipient.pid
            }
    }
}

#[derive(Default)]
pub struct Mailboxes {
    messages: Vec<Held>,
    next_id: u32,
}

impl Call<'_> {
    fn may_read(&self, recipient: &MessageRecipient) -> Result<(), u32> {
        let allowed = if recipient.r#type == recipient_type::GATHERING {
            self.state
                .gatherings
                .get(recipient.gid)
                .is_ok_and(|g| g.participants.contains(&self.me) || g.base.owner == self.me)
        } else {
            recipient.pid == self.me
        };
        allowed.then_some(()).ok_or(result::ACCESS_DENIED)
    }

    fn mailbox(&self, recipient: &MessageRecipient) -> Result<Vec<&Held>, u32> {
        self.may_read(recipient)?;
        Ok(self
            .state
            .messaging
            .messages
            .iter()
            .filter(|m| m.is_for(recipient))
            .collect())
    }

    fn deliver(
        &mut self,
        message: &AnyData,
        targets: Option<&[u64]>,
    ) -> Result<(AnyData, Vec<u64>), u32> {
        let mut held = Held::of(message)?;
        let to = &mut held.header.recipient;
        let named = self.state.names(self.me).get(&to.pid).copied();
        to.pid = named.unwrap_or(to.pid);
        let boxes = &mut self.state.messaging;
        boxes.next_id += 1;
        held.header.id = boxes.next_id;
        held.header.sender = self.me;
        held.header.reception_time = datetime_now();
        let to = held.header.recipient.clone();
        let receivers: Vec<u64> = match targets {
            Some(targets) => targets.to_vec(),
            None if to.r#type == recipient_type::GATHERING => self
                .state
                .gatherings
                .get(to.gid)?
                .participants
                .iter()
                .copied()
                .filter(|p| *p != self.me)
                .collect(),
            None => vec![to.pid],
        };
        let modified = held.any();
        let body = message_delivery::request::deliver_message(&modified);
        for pid in &receivers {
            self.state.push(
                *pid,
                message_delivery::ID,
                message_delivery::method::DELIVER_MESSAGE,
                &body,
            );
        }
        match targets {
            Some(targets) => {
                for pid in targets {
                    let mut copy = held.clone();
                    copy.header.recipient = MessageRecipient {
                        revision: 0,
                        r#type: recipient_type::PRINCIPAL,
                        pid: *pid,
                        gid: 0,
                    };
                    self.state.messaging.messages.push(copy);
                }
            }
            None => self.state.messaging.messages.push(held),
        }
        Ok((modified, receivers))
    }
}

impl messaging::Handler for Call<'_> {
    fn deliver_message(&mut self, message: AnyData) -> Result<(AnyData, Vec<u32>, Vec<u64>), u32> {
        let (modified, receivers) = self.deliver(&message, None)?;
        Ok((modified, Vec::new(), receivers))
    }

    fn get_number_of_messages(&mut self, recipient: MessageRecipient) -> Result<u32, u32> {
        Ok(self.mailbox(&recipient)?.len() as u32)
    }

    fn get_message_headers(
        &mut self,
        recipient: MessageRecipient,
        range: ResultRange,
    ) -> Result<Vec<UserMessage>, u32> {
        let found = range.apply(self.mailbox(&recipient)?);
        Ok(found.into_iter().map(|m| m.header.clone()).collect())
    }

    fn retrieve_all_messages_within_range(
        &mut self,
        recipient: MessageRecipient,
        range: ResultRange,
    ) -> Result<Vec<AnyData>, u32> {
        let found = range.apply(self.mailbox(&recipient)?);
        Ok(found.into_iter().map(Held::any).collect())
    }

    fn retrieve_messages(
        &mut self,
        recipient: MessageRecipient,
        message_ids: Vec<u32>,
        leave_on_server: bool,
    ) -> Result<Vec<AnyData>, u32> {
        let found: Vec<AnyData> = self
            .mailbox(&recipient)?
            .into_iter()
            .filter(|m| message_ids.contains(&m.header.id))
            .map(Held::any)
            .collect();
        if !leave_on_server {
            self.delete_messages(recipient, message_ids)?;
        }
        Ok(found)
    }

    fn delete_messages(
        &mut self,
        recipient: MessageRecipient,
        message_ids: Vec<u32>,
    ) -> Result<(), u32> {
        self.may_read(&recipient)?;
        self.state
            .messaging
            .messages
            .retain(|m| !(m.is_for(&recipient) && message_ids.contains(&m.header.id)));
        Ok(())
    }

    fn delete_all_messages(&mut self, recipient: MessageRecipient) -> Result<u32, u32> {
        self.may_read(&recipient)?;
        let before = self.state.messaging.messages.len();
        self.state
            .messaging
            .messages
            .retain(|m| !m.is_for(&recipient));
        Ok((before - self.state.messaging.messages.len()) as u32)
    }
}

impl message_delivery::Handler for Call<'_> {
    fn deliver_message(&mut self, message: AnyData) -> Result<(), u32> {
        self.deliver(&message, None)?;
        Ok(())
    }
}
