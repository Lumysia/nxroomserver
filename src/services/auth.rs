use base64::Engine;
use log::info;

use crate::nex::proto::authentication::{
    AuthenticationInfo, RVConnectionData, ValidateAndRequestTicketParam,
    ValidateAndRequestTicketResult, authentication_nx,
};
use crate::nex::result;
use crate::nex::types::datetime_now;
use crate::nex::wire::AnyData;
use crate::server::{Hub, SECURE_PID};

const SECURE_URL: &str = "prudps:/address=0.0.0.1;port=1;CID=1;PID=2;sid=2;stream=10;type=2";
const SERVER_NAME: &str = "branch:roomserver build:1";

pub struct Login<'a> {
    pub hub: &'a Hub,
}

struct Ticket {
    pid: u64,
    ticket: Vec<u8>,
    key: String,
}

impl Login<'_> {
    fn sign_in(&self, username: &str, data: Option<&AnyData>) -> Result<Ticket, u32> {
        let token = data
            .and_then(AnyData::get::<AuthenticationInfo>)
            .map(|info| info.token);
        let pid = player_id(username, token.as_deref()).ok_or(result::INVALID_ARGUMENT)?;
        let account = username
            .parse::<u64>()
            .ok()
            .or_else(|| token.as_deref().and_then(token_account));
        if let Some(account) = account {
            crate::sync::lock(&self.hub.state)
                .accounts
                .insert(pid, account);
        }
        let key = hex(&rand::random::<[u8; 16]>());
        info!("player {pid:#x} signed in");
        Ok(Ticket {
            pid,
            ticket: self.hub.issue_ticket(pid, &unhex(&key), SECURE_PID),
            key,
        })
    }
}

fn connection_data() -> RVConnectionData {
    RVConnectionData {
        revision: 1,
        main_station: SECURE_URL.into(),
        special_protocols: Vec::new(),
        special_station: String::new(),
        server_time: datetime_now(),
    }
}

impl authentication_nx::Handler for Login<'_> {
    fn validate_and_request_ticket(
        &mut self,
        username: String,
    ) -> Result<(u32, u64, Vec<u8>, RVConnectionData, String), u32> {
        let t = self.sign_in(&username, None)?;
        Ok((
            result::SUCCESS,
            t.pid,
            t.ticket,
            connection_data(),
            SERVER_NAME.into(),
        ))
    }

    fn validate_and_request_ticket_with_custom_data(
        &mut self,
        username: String,
        extra_data: AnyData,
    ) -> Result<(u32, u64, Vec<u8>, RVConnectionData, String, String), u32> {
        let t = self.sign_in(&username, Some(&extra_data))?;
        Ok((
            result::SUCCESS,
            t.pid,
            t.ticket,
            connection_data(),
            SERVER_NAME.into(),
            t.key,
        ))
    }

    fn request_ticket(&mut self, source: u64, target: u64) -> Result<(u32, Vec<u8>, String), u32> {
        let key = hex(&rand::random::<[u8; 16]>());
        let ticket = self.hub.issue_ticket(source, &unhex(&key), target);
        Ok((result::SUCCESS, ticket, key))
    }

    fn get_pid(&mut self, username: String) -> Result<u64, u32> {
        let state = crate::sync::lock(&self.hub.state);
        let account = username.parse::<u64>().ok();
        Ok(account
            .and_then(|a| state.names(0).get(&a).copied())
            .unwrap_or(0))
    }

    fn get_name(&mut self, pid: u64) -> Result<String, u32> {
        let state = crate::sync::lock(&self.hub.state);
        Ok(state.account_of(pid).unwrap_or(pid).to_string())
    }

    fn validate_and_request_ticket_with_param(
        &mut self,
        param: ValidateAndRequestTicketParam,
    ) -> Result<ValidateAndRequestTicketResult, u32> {
        let t = self.sign_in(&param.username, Some(&param.data))?;
        Ok(ValidateAndRequestTicketResult {
            revision: 0,
            pid: t.pid,
            ticket: t.ticket,
            server_url: SECURE_URL.into(),
            server_time: datetime_now(),
            server_name: SERVER_NAME.into(),
            source_key: t.key,
        })
    }
}

fn token_account(token: &str) -> Option<u64> {
    u64::from_str_radix(claims(token)?.get("sub")?.as_str()?, 16).ok()
}

fn claims(token: &str) -> Option<serde_json::Value> {
    let encoded = token.split('.').nth(1)?;
    let json = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(encoded.trim_end_matches('='))
        .ok()?;
    serde_json::from_slice(&json).ok()
}

pub fn player_id(username: &str, token: Option<&str>) -> Option<u64> {
    token
        .and_then(token_player)
        .or_else(|| username.parse::<u64>().ok())
}

fn token_player(token: &str) -> Option<u64> {
    let value = claims(token)?;
    let person = value.get("sub")?.as_str()?;
    let device = value
        .get("di")
        .and_then(|d| d.as_str())
        .filter(|d| !d.is_empty() && *d != person);
    match device {
        Some(device) => Some(fnv1a(&[person.as_bytes(), b":", device.as_bytes()]) >> 1 | 1),
        None => u64::from_str_radix(person, 16).ok(),
    }
}

fn fnv1a(parts: &[&[u8]]) -> u64 {
    parts
        .iter()
        .flat_map(|p| p.iter())
        .fold(0xcbf2_9ce4_8422_2325, |hash, byte| {
            (hash ^ *byte as u64).wrapping_mul(0x0000_0100_0000_01b3)
        })
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn unhex(text: &str) -> Vec<u8> {
    (0..text.len())
        .step_by(2)
        .filter_map(|i| u8::from_str_radix(&text[i..i + 2], 16).ok())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn player_id_from_token() {
        let token = |claims: &str| {
            format!(
                "h.{}.s",
                base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(claims)
            )
        };
        assert_eq!(
            player_id("", Some(&token(r#"{"sub":"4e58000000000007"}"#))),
            Some(0x4e58000000000007)
        );
        let one = player_id("", Some(&token(r#"{"sub":"4e58000000000007","di":"aa"}"#))).unwrap();
        let two = player_id("", Some(&token(r#"{"sub":"4e58000000000007","di":"bb"}"#))).unwrap();
        assert_ne!(one, two);
        assert_eq!(
            Some(one),
            player_id("", Some(&token(r#"{"sub":"4e58000000000007","di":"aa"}"#)))
        );
        assert_eq!(player_id("1234", None), Some(1234));
        assert_eq!(
            player_id(
                "18286386066390473907",
                Some(&token(r#"{"sub":"4e58000000000007","di":"aa"}"#))
            ),
            Some(one)
        );
        assert_eq!(player_id("x", None), None);
    }
}
