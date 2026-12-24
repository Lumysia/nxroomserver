use std::sync::OnceLock;

use aws_lc_rs::encoding::{AsDer, PublicKeyX509Der};
use aws_lc_rs::rand::SystemRandom;
use aws_lc_rs::signature::{KeyPair, RSA_PKCS1_SHA256, RsaKeyPair};
use base64::Engine;
use base64::engine::general_purpose::STANDARD;

use crate::plain::{Reply, Request};

pub const HOST: &str = ".vp.n.srv.nintendo.net";

const KEY_PEM: &str = include_str!("../ca/validation-key.pem");
const KEY_VERSION: u16 = 0xE5A1;

const ACCEPTED: u8 = 0;
const FETCH_KEY: u8 = 2;

struct Key {
    pair: RsaKeyPair,
    public: String,
}

fn key() -> Option<&'static Key> {
    static KEY: OnceLock<Option<Key>> = OnceLock::new();
    KEY.get_or_init(|| {
        let body: String = KEY_PEM
            .lines()
            .filter(|line| !line.starts_with('-'))
            .collect();
        let pair = RsaKeyPair::from_pkcs8(&STANDARD.decode(body).ok()?).ok()?;
        let der: PublicKeyX509Der = pair.public_key().as_der().ok()?;
        let public = STANDARD.encode(der.as_ref());
        Some(Key { pair, public })
    })
    .as_ref()
}

struct Question<'a> {
    key_version: u16,
    game_version: [u8; 2],
    mode: [u8; 2],
    count: u16,
    records: &'a [u8],
}

fn read(body: &[u8]) -> Option<Question<'_>> {
    let token_end = body.iter().position(|b| *b == 0)?;
    let (head, records) = body[token_end + 1..].split_first_chunk::<8>()?;
    let [k0, k1, g0, g1, m0, m1, c0, c1] = *head;
    let count = u16::from_be_bytes([c0, c1]);
    let whole = count > 0 && !records.is_empty() && records.len() % usize::from(count) == 0;
    whole.then_some(Question {
        key_version: u16::from_be_bytes([k0, k1]),
        game_version: [g0, g1],
        mode: [m0, m1],
        count,
        records,
    })
}

fn verdict(key: &Key, asked: &Question) -> Option<Vec<u8>> {
    let mut reply = vec![ACCEPTED];
    reply.extend(asked.game_version);
    reply.extend(asked.mode);
    if asked.key_version != KEY_VERSION {
        reply[0] = FETCH_KEY;
        reply.extend([0, 0]);
        return Some(reply);
    }
    reply.extend(asked.count.to_be_bytes());
    reply.resize(reply.len() + 4 * usize::from(asked.count), 0);
    let signed = [asked.records, &asked.game_version, &asked.mode].concat();
    let mut signature = vec![0; key.pair.public_modulus_len()];
    key.pair
        .sign(
            &RSA_PKCS1_SHA256,
            &SystemRandom::new(),
            &signed,
            &mut signature,
        )
        .ok()?;
    reply.extend(signature);
    Some(reply)
}

fn public_key(key: &Key) -> Vec<u8> {
    let mut reply = KEY_VERSION.to_be_bytes().to_vec();
    reply.extend(key.public.as_bytes());
    reply.push(0);
    reply
}

pub fn answer(request: &Request) -> Reply {
    let Some(key) = key() else {
        return Reply::empty(500);
    };
    let body = match (request.method.as_str(), request.path.as_str()) {
        ("POST", "/v1/public_key") => public_key(key),
        ("POST", "/v1/validate") => match read(&request.body) {
            Some(asked) => match verdict(key, &asked) {
                Some(reply) => reply,
                None => return Reply::empty(500),
            },
            None => return Reply::empty(400),
        },
        _ => return Reply::empty(404),
    };
    Reply {
        code: 200,
        mime: String::new(),
        body,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use aws_lc_rs::signature::{RSA_PKCS1_2048_8192_SHA256, RsaPublicKeyComponents};

    fn ask(path: &str, body: Vec<u8>) -> Reply {
        answer(&Request {
            host: format!("v3-lp1{HOST}"),
            method: "POST".into(),
            path: path.into(),
            headers: Vec::new(),
            content_type: String::new(),
            body,
        })
    }

    fn question(key_version: u16, count: u16, records: &[u8]) -> Vec<u8> {
        let mut body = b"token\0".to_vec();
        body.extend(key_version.to_be_bytes());
        body.extend([0, 7, 0, 1]);
        body.extend(count.to_be_bytes());
        body.extend(records);
        body
    }

    fn fetched() -> (u16, Vec<u8>) {
        let reply = ask("/v1/public_key", b"token\0".to_vec());
        assert_eq!((reply.code, reply.body.len()), (200, 2 + 392 + 1));
        let text = reply.body[2..].split(|b| *b == 0).next().unwrap();
        let version = u16::from_be_bytes([reply.body[0], reply.body[1]]);
        (version, STANDARD.decode(text).unwrap())
    }

    fn signs(der: &[u8], message: &[u8], signature: &[u8]) -> bool {
        let third_zero = der
            .iter()
            .enumerate()
            .filter(|(_, b)| **b == 0)
            .nth(2)
            .unwrap()
            .0;
        RsaPublicKeyComponents {
            n: &der[third_zero + 1..][..256],
            e: &der[der.len() - 3..],
        }
        .verify(&RSA_PKCS1_2048_8192_SHA256, message, signature)
        .is_ok()
    }

    #[test]
    fn a_game_with_another_key_is_told_to_fetch_this_one_and_then_gets_a_signature() {
        let record = [9u8; 40];
        let stale = ask("/v1/validate", question(0, 1, &record));
        assert_eq!((stale.code, stale.body[0]), (200, 2));

        let (version, der) = fetched();
        assert_ne!(version, 0);
        let reply = ask("/v1/validate", question(version, 1, &record)).body;
        assert_eq!(reply[..11], [0, 0, 7, 0, 1, 0, 1, 0, 0, 0, 0]);
        assert_eq!(reply.len(), 11 + 256);
        let message = [&record[..], &[0, 7, 0, 1]].concat();
        assert!(signs(&der, &message, &reply[11..]));
        assert!(!signs(&der, &record, &reply[11..]));
    }

    #[test]
    fn a_team_of_any_record_size_gets_one_result_each_before_the_signature() {
        let (version, der) = fetched();
        for size in [0x104, 0x148, 0x158] {
            let records = vec![3; 6 * size];
            let reply = ask("/v1/validate", question(version, 6, &records)).body;
            assert_eq!(reply[5..7], [0, 6]);
            assert_eq!(reply[7..31], [0; 24]);
            assert!(signs(
                &der,
                &[&records[..], &[0, 7, 0, 1]].concat(),
                &reply[31..]
            ));
        }
    }

    #[test]
    fn a_question_that_does_not_add_up_is_refused() {
        for body in [
            Vec::new(),
            b"token".to_vec(),
            b"token\0\0\0".to_vec(),
            question(KEY_VERSION, 0, &[]),
            question(KEY_VERSION, 0, &[1; 8]),
            question(KEY_VERSION, 3, &[1; 8]),
        ] {
            assert_eq!(ask("/v1/validate", body).code, 400);
        }
        assert_eq!(ask("/v1/other", Vec::new()).code, 404);
    }
}
