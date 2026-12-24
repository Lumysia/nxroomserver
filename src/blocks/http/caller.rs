use aws_lc_rs::digest::{SHA256, digest};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde_json::json;

use crate::npln::token::{self, Signer};
use crate::plain::Request;

pub struct Caller {
    pub account: u64,
    device: String,
    player: u64,
}

impl Caller {
    pub fn of(request: &Request) -> Option<Self> {
        let bearer = request
            .headers
            .iter()
            .find(|(name, _)| name == "authorization")?
            .1
            .strip_prefix("Bearer ")?;
        let claims = token::claims(bearer)?;
        Some(Self {
            account: u64::from_str_radix(claims["sub"].as_str()?, 16).ok()?,
            device: claims["di"].as_str().unwrap_or_default().to_string(),
            player: crate::services::player_id("", Some(bearer))?,
        })
    }

    pub fn token(&self, signer: &Signer, expires: i64, most_bytes: usize) -> Option<String> {
        let claims = json!({
            "sub": format!("{:016x}", self.account),
            "di": self.device,
            "exp": expires,
        });
        let unsigned = || {
            let header = json!({"alg": "none"}).to_string();
            let [header, claims] = [header, claims.to_string()].map(|p| URL_SAFE_NO_PAD.encode(p));
            format!("{header}.{claims}.")
        };
        [signer.sign(None, &claims), unsigned()]
            .into_iter()
            .find(|token| token.len() <= most_bytes)
    }

    fn digest(&self, seed: &str, kind: &str) -> [u8; 32] {
        let text = format!("{seed}-{kind}:{:016x}", self.player);
        let digest = digest(&SHA256, text.as_bytes());
        digest.as_ref().try_into().expect("SHA-256 is 32 bytes")
    }

    pub fn id(&self, seed: &str, kind: &str) -> u64 {
        let first = self.digest(seed, kind)[..8].try_into();
        u64::from_be_bytes(first.expect("8 of 32 bytes")) >> 1 | 1
    }

    pub fn password(&self, seed: &str, kind: &str) -> String {
        token::hex(&self.digest(seed, &format!("{kind}-password"))[..20])
    }
}
