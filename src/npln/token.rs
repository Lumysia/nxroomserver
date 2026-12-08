use aws_lc_rs::rand::SystemRandom;
use aws_lc_rs::signature::{
    ECDSA_P256_SHA256_FIXED, ECDSA_P256_SHA256_FIXED_SIGNING, EcdsaKeyPair, KeyPair,
    UnparsedPublicKey,
};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde_json::{Value, json};

pub struct Signer {
    key: EcdsaKeyPair,
    kid: String,
    random: SystemRandom,
}

impl Signer {
    pub fn new() -> Self {
        let random = SystemRandom::new();
        let pkcs8 = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &random)
            .expect("P-256 key generation");
        let key = EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, pkcs8.as_ref())
            .expect("P-256 key from its own PKCS#8");
        let kid = hex(&rand::random::<[u8; 8]>());
        Self { key, kid, random }
    }

    pub fn sign(&self, jku: Option<&str>, claims: &Value) -> String {
        let mut header = json!({"alg": "ES256", "kid": self.kid, "typ": "JWT"});
        if let Some(jku) = jku {
            header["jku"] = json!(jku);
        }
        let signing = format!(
            "{}.{}",
            URL_SAFE_NO_PAD.encode(header.to_string()),
            URL_SAFE_NO_PAD.encode(claims.to_string())
        );
        let signature = self
            .key
            .sign(&self.random, signing.as_bytes())
            .expect("ES256 signature");
        format!("{signing}.{}", URL_SAFE_NO_PAD.encode(signature.as_ref()))
    }

    pub fn public_key(&self) -> String {
        URL_SAFE_NO_PAD.encode(self.key.public_key().as_ref())
    }

    pub fn verify(&self, token: &str, now: i64) -> Option<Value> {
        let (signing, signature) = token.rsplit_once('.')?;
        let signature = URL_SAFE_NO_PAD.decode(signature).ok()?;
        UnparsedPublicKey::new(&ECDSA_P256_SHA256_FIXED, self.key.public_key().as_ref())
            .verify(signing.as_bytes(), &signature)
            .ok()?;
        let claims = claims(token)?;
        (claims.get("exp")?.as_i64()? > now).then_some(claims)
    }
}

impl Default for Signer {
    fn default() -> Self {
        Self::new()
    }
}

pub fn claims(token: &str) -> Option<Value> {
    let payload = token.split('.').nth(1)?;
    let bytes = URL_SAFE_NO_PAD.decode(payload.trim_end_matches('=')).ok()?;
    serde_json::from_slice(&bytes).ok()
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signs_and_verifies_until_expiry() {
        let signer = Signer::new();
        let token = signer.sign(
            Some("jwkSets/nplnAccessToken"),
            &json!({"sub": "u-a", "exp": 100}),
        );
        assert_eq!(signer.verify(&token, 99).unwrap()["sub"], "u-a");
        assert!(signer.verify(&token, 100).is_none());
        let other = Signer::new();
        assert!(other.verify(&token, 0).is_none());
        let mut forged = token.clone();
        forged.replace_range(forged.len() - 4.., "AAAA");
        assert!(signer.verify(&forged, 0).is_none());
    }
}
