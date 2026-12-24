use super::State;
use crate::nex::proto::notification::{NotificationEvent, notification};
use crate::nex::wire::Structure;

pub mod event {
    pub const PARTICIPATE: u32 = 3001;
    pub const CANCEL_PARTICIPATION: u32 = 3002;
    pub const DISCONNECT: u32 = 3007;
    pub const END_PARTICIPATION: u32 = 3008;
    pub const OWNERSHIP_CHANGED: u32 = 4000;
    pub const GATHERING_UNREGISTERED: u32 = 109000;
    pub const HOST_CHANGED: u32 = 110000;
    pub const ROUND_STARTED: u32 = 116000;
    pub const ROUND_SUMMARIZED: u32 = 118000;
    pub const SYSTEM_PASSWORD_SET: u32 = 120000;
    pub const SYSTEM_PASSWORD_CLEARED: u32 = 121000;
    pub const ADDED_TO_GATHERING: u32 = 122000;
    pub const RELAY_READY: u32 = 200000;
    pub const GAME_SPECIFIC: std::ops::RangeInclusive<u32> = 101..=108;
}

pub const RENDEZ_VOUS: u64 = 257049437023956657;

pub fn event(source: u64, kind: u32, param1: u64, param2: u64, text: &str) -> NotificationEvent {
    NotificationEvent {
        pid: source,
        r#type: kind,
        param1,
        param2,
        text: text.to_string(),
        ..NotificationEvent::default()
    }
}

pub fn send(state: &State, targets: &[u64], event: &NotificationEvent) {
    let mut body = crate::nex::stream::Writer::new();
    event.write(&mut body);
    let mut told: Vec<u64> = Vec::new();
    for pid in targets {
        if !told.contains(pid) {
            told.push(*pid);
            state.push(
                *pid,
                notification::ID,
                notification::method::PROCESS_NOTIFICATION_EVENT,
                &body.bytes,
            );
        }
    }
}
