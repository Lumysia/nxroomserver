use base64::Engine;
use log::info;

use super::Handled;
use crate::nex::result;
use crate::nex::stream::{Decoded, Reader, Writer};
use crate::nex::types::datetime_now;
use crate::server::{Hub, SECURE_PID};

const SECURE_URL: &str = "prudps:/address=0.0.0.1;port=1;CID=1;PID=2;sid=2;stream=10;type=2";
const SERVER_NAME: &str = "branch:roomserver build:1";

pub fn call(hub: &Hub, method: u32, r: &mut Reader, w: &mut Writer) -> Handled {
    match method {
        1 => {
            let username = r.string()?;
            let pid = player_id(&username, None).ok_or(result::INVALID_ARGUMENT)?;
            remember(hub, &username, None, pid);
            let (ticket, _) = ticket(hub, pid);
            w.result(result::SUCCESS).pid(pid).buffer(&ticket);
            connection_data(w);
            w.string(SERVER_NAME);
        }
        2 => {
            let username = r.string()?;
            let token = token_of(r)?;
            let pid = player_id(&username, token.as_deref()).ok_or(result::INVALID_ARGUMENT)?;
            remember(hub, &username, token.as_deref(), pid);
            let (ticket, key) = ticket(hub, pid);
            w.result(result::SUCCESS).pid(pid).buffer(&ticket);
            connection_data(w);
            w.string(SERVER_NAME).string(&key);
        }
        3 => {
            let source = r.pid()?;
            let target = r.pid()?;
            let key = hex(&rand::random::<[u8; 16]>());
            let ticket = hub.issue_ticket(source, &unhex(&key), target);
            w.result(result::SUCCESS).buffer(&ticket).string(&key);
        }
        4 => {
            let username = r.string()?;
            let account = username.parse::<u64>().ok();
            let state = crate::sync::lock(&hub.state);
            w.pid(
                account
                    .and_then(|a| state.accounts.get(&a).copied())
                    .unwrap_or(0),
            );
        }
        5 => {
            let pid = r.pid()?;
            let state = crate::sync::lock(&hub.state);
            let account = state
                .accounts
                .iter()
                .find(|(_, p)| **p == pid)
                .map(|(a, _)| *a)
                .unwrap_or(pid);
            w.string(&account.to_string());
        }
        6 => {
            let (username, token) = r.structure(|r, _| {
                r.u32()?;
                let username = r.string()?;
                let token = token_of(r)?;
                Ok((username, token))
            })?;
            let pid = player_id(&username, token.as_deref()).ok_or(result::INVALID_ARGUMENT)?;
            remember(hub, &username, token.as_deref(), pid);
            let (ticket, key) = ticket(hub, pid);
            w.structure(0, |w| {
                w.pid(pid)
                    .buffer(&ticket)
                    .string(SECURE_URL)
                    .u64(datetime_now())
                    .string(SERVER_NAME)
                    .string(&key);
            });
        }
        _ => return Err(result::NOT_IMPLEMENTED),
    }
    Ok(())
}

fn ticket(hub: &Hub, pid: u64) -> (Vec<u8>, String) {
    let key = hex(&rand::random::<[u8; 16]>());
    info!("player {pid:#x} signed in");
    (hub.issue_ticket(pid, &unhex(&key), SECURE_PID), key)
}

fn remember(hub: &Hub, username: &str, token: Option<&str>, pid: u64) {
    let account = username
        .parse::<u64>()
        .ok()
        .or_else(|| token.and_then(token_account));
    if let Some(account) = account {
        crate::sync::lock(&hub.state).accounts.insert(account, pid);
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

fn connection_data(w: &mut Writer) {
    w.structure(1, |w| {
        w.string(SECURE_URL).u32(0).string("").u64(datetime_now());
    });
}

fn token_of(r: &mut Reader) -> Decoded<Option<String>> {
    let (name, body) = r.any_data()?;
    if name != "AuthenticationInfo" {
        return Ok(None);
    }
    let mut body = Reader::new(body);
    body.structure(|_, _| Ok(()))?;
    Ok(body.structure(|r, _| r.string()).ok())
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
