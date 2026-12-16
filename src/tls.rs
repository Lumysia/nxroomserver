use std::collections::HashMap;
use std::fmt;
use std::sync::{Arc, Mutex};

use ::aws_lc_rs::digest::{SHA256, digest};
use ::aws_lc_rs::signature::{ECDSA_P256_SHA256_ASN1_SIGNING, EcdsaKeyPair};
use rcgen::{
    BasicConstraints, CertificateParams, DistinguishedName, DnType, ExtendedKeyUsagePurpose, IsCa,
    Issuer, KeyPair, KeyUsagePurpose, PKCS_ECDSA_P256_SHA256, date_time_ymd,
};
use tokio_rustls::TlsAcceptor;
use tokio_rustls::rustls::ServerConfig;
use tokio_rustls::rustls::crypto::aws_lc_rs;
use tokio_rustls::rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use tokio_rustls::rustls::server::{ClientHello, ResolvesServerCert};
use tokio_rustls::rustls::sign::{CertifiedKey, SigningKey};

type Error = Box<dyn std::error::Error + Send + Sync>;

pub const ROOM_CA_PEM: &str = include_str!("../ca/room-ca.pem");

const ROOM_CA_SEED: &[u8] = b"nxroomserver room CA v1: this key is public on purpose";

const DEFAULT_NAMES: &[&str] = &["*.nintendo.net", "*.nintendo.com", "localhost"];

const CACHED_NAMES: usize = 256;

fn room_ca_key() -> Result<KeyPair, Error> {
    let scalar = digest(&SHA256, ROOM_CA_SEED);
    let mut sec1 = vec![0x30, 0x31, 0x02, 0x01, 0x01, 0x04, 0x20];
    sec1.extend_from_slice(scalar.as_ref());
    sec1.extend_from_slice(&[
        0xa0, 0x0a, 0x06, 0x08, 0x2a, 0x86, 0x48, 0xce, 0x3d, 0x03, 0x01, 0x07,
    ]);
    let key = EcdsaKeyPair::from_private_key_der(&ECDSA_P256_SHA256_ASN1_SIGNING, &sec1)
        .map_err(|_| "the room CA key does not parse")?;
    let pkcs8 = key
        .to_pkcs8v1()
        .map_err(|_| "the room CA key does not serialize")?;
    Ok(KeyPair::try_from(pkcs8.as_ref())?)
}

fn room_ca_params() -> Result<CertificateParams, Error> {
    let mut params = CertificateParams::new(Vec::<String>::new())?;
    let mut name = DistinguishedName::new();
    name.push(DnType::OrganizationName, "nxroomserver");
    name.push(DnType::CommonName, "nxroomserver room CA");
    params.distinguished_name = name;
    params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    params.key_usages = vec![
        KeyUsagePurpose::KeyCertSign,
        KeyUsagePurpose::CrlSign,
        KeyUsagePurpose::DigitalSignature,
    ];
    params.not_before = date_time_ymd(2020, 1, 1);
    params.not_after = date_time_ymd(2099, 12, 31);
    Ok(params)
}

pub fn room_ca_der() -> Option<Vec<u8>> {
    use base64::Engine;
    let encoded: String = ROOM_CA_PEM
        .lines()
        .filter(|line| !line.starts_with("-----"))
        .collect();
    base64::engine::general_purpose::STANDARD
        .decode(encoded)
        .ok()
}

pub fn room_ca_pem() -> Result<String, Error> {
    Ok(room_ca_params()?.self_signed(&room_ca_key()?)?.pem())
}

struct RoomCertificates {
    issuer: Issuer<'static, KeyPair>,
    key: KeyPair,
    signing_key: Arc<dyn SigningKey>,
    default: Arc<CertifiedKey>,
    by_name: Mutex<HashMap<String, Arc<CertifiedKey>>>,
}

impl fmt::Debug for RoomCertificates {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RoomCertificates").finish_non_exhaustive()
    }
}

impl RoomCertificates {
    fn new() -> Result<Self, Error> {
        let issuer = Issuer::new(room_ca_params()?, room_ca_key()?);
        let key = KeyPair::generate_for(&PKCS_ECDSA_P256_SHA256)?;
        let signing_key = aws_lc_rs::default_provider()
            .key_provider
            .load_private_key(PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(
                key.serialize_der(),
            )))?;
        let default = certified(&issuer, &key, &signing_key, DEFAULT_NAMES)?;
        Ok(Self {
            issuer,
            key,
            signing_key,
            default,
            by_name: Mutex::new(HashMap::new()),
        })
    }

    fn for_name(&self, name: &str) -> Option<Arc<CertifiedKey>> {
        let name = name.to_ascii_lowercase();
        let mut cache = crate::sync::lock(&self.by_name);
        if let Some(found) = cache.get(&name) {
            return Some(found.clone());
        }
        let made = certified(&self.issuer, &self.key, &self.signing_key, &[name.as_str()]).ok()?;
        if cache.len() < CACHED_NAMES {
            cache.insert(name, made.clone());
        }
        Some(made)
    }
}

impl ResolvesServerCert for RoomCertificates {
    fn resolve(&self, hello: ClientHello<'_>) -> Option<Arc<CertifiedKey>> {
        match hello.server_name() {
            Some(name) => self.for_name(name).or_else(|| Some(self.default.clone())),
            None => Some(self.default.clone()),
        }
    }
}

fn certified(
    issuer: &Issuer<'static, KeyPair>,
    key: &KeyPair,
    signing_key: &Arc<dyn SigningKey>,
    names: &[&str],
) -> Result<Arc<CertifiedKey>, Error> {
    let mut params =
        CertificateParams::new(names.iter().map(|n| n.to_string()).collect::<Vec<_>>())?;
    params
        .distinguished_name
        .push(DnType::CommonName, "nxroomserver");
    params.extended_key_usages = vec![ExtendedKeyUsagePurpose::ServerAuth];
    params.key_usages = vec![KeyUsagePurpose::DigitalSignature];
    params.not_before = date_time_ymd(2020, 1, 1);
    params.not_after = date_time_ymd(2099, 12, 31);
    let cert = params.signed_by(key, issuer)?;
    Ok(Arc::new(CertifiedKey::new(
        vec![CertificateDer::from(cert.der().to_vec())],
        signing_key.clone(),
    )))
}

pub fn acceptor() -> Result<TlsAcceptor, Error> {
    let mut config = ServerConfig::builder_with_provider(Arc::new(aws_lc_rs::default_provider()))
        .with_safe_default_protocol_versions()?
        .with_no_client_auth()
        .with_cert_resolver(Arc::new(RoomCertificates::new()?));
    config.alpn_protocols = vec![b"h2".to_vec(), b"http/1.1".to_vec()];
    Ok(TlsAcceptor::from(Arc::new(config)))
}
