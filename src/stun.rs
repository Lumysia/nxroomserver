use std::collections::HashMap;
use std::net::{Ipv4Addr, SocketAddrV4};

use aws_lc_rs::hmac;
use base64::Engine;
use md5::{Digest, Md5};

pub const PORT: u16 = 3478;
pub const SECRET: &[u8] = b"room";
pub const REALM: &str = "room";
const MAGIC: u32 = 0x2112_A442;
const LIFETIME: u32 = 600;
const FIRST_RELAY_PORT: u16 = 61_000;

const BINDING: u16 = 0x001;
const ALLOCATE: u16 = 0x003;
const REFRESH: u16 = 0x004;
const SEND: u16 = 0x006;
const DATA: u16 = 0x007;
const CREATE_PERMISSION: u16 = 0x008;
const CHANNEL_BIND: u16 = 0x009;

const REQUEST: u16 = 0x0000;
const INDICATION: u16 = 0x0010;
const SUCCESS: u16 = 0x0100;

const A_USERNAME: u16 = 0x0006;
const A_INTEGRITY: u16 = 0x0008;
const A_CHANNEL: u16 = 0x000C;
const A_LIFETIME: u16 = 0x000D;
const A_PEER: u16 = 0x0012;
const A_DATA: u16 = 0x0013;
const A_REALM: u16 = 0x0014;
const A_RELAYED: u16 = 0x0016;
const A_MAPPED: u16 = 0x0020;
const A_FINGERPRINT: u16 = 0x8028;

pub fn credential(secret: &[u8], username: &str) -> String {
    let key = hmac::Key::new(hmac::HMAC_SHA1_FOR_LEGACY_USE_ONLY, secret);
    base64::engine::general_purpose::STANDARD.encode(hmac::sign(&key, username.as_bytes()).as_ref())
}

#[derive(Debug, PartialEq, Eq)]
pub enum Output {
    Engine {
        from: SocketAddrV4,
        to_port: u16,
        bytes: Vec<u8>,
    },
    Room {
        from_port: u16,
        to: SocketAddrV4,
        bytes: Vec<u8>,
    },
}

struct Allocation {
    relay_port: u16,
    channels: HashMap<u16, SocketAddrV4>,
}

pub struct Relay {
    server: SocketAddrV4,
    own: Ipv4Addr,
    by_client: HashMap<u16, Allocation>,
    next_port: u16,
}

struct Message<'a> {
    method: u16,
    class: u16,
    transaction: &'a [u8],
    attributes: Vec<(u16, &'a [u8])>,
}

fn parse(bytes: &[u8]) -> Option<Message<'_>> {
    if bytes.len() < 20
        || bytes[0] & 0xC0 != 0
        || u32::from_be_bytes(bytes[4..8].try_into().ok()?) != MAGIC
    {
        return None;
    }
    let kind = u16::from_be_bytes([bytes[0], bytes[1]]);
    let length = u16::from_be_bytes([bytes[2], bytes[3]]) as usize;
    let body = bytes.get(20..20 + length)?;
    let mut attributes = Vec::new();
    let mut at = 0;
    while at + 4 <= body.len() {
        let kind = u16::from_be_bytes([body[at], body[at + 1]]);
        let size = u16::from_be_bytes([body[at + 2], body[at + 3]]) as usize;
        let value = body.get(at + 4..at + 4 + size)?;
        attributes.push((kind, value));
        at += 4 + size.div_ceil(4) * 4;
    }
    Some(Message {
        method: (kind & 0x000F) | (kind & 0x00E0) >> 1 | (kind & 0x3E00) >> 2,
        class: kind & 0x0110,
        transaction: &bytes[8..20],
        attributes,
    })
}

impl Message<'_> {
    fn get(&self, kind: u16) -> Option<&[u8]> {
        self.attributes
            .iter()
            .find(|(k, _)| *k == kind)
            .map(|(_, v)| *v)
    }
}

fn xor_address(value: &[u8]) -> Option<SocketAddrV4> {
    if value.len() < 8 || value[1] != 1 {
        return None;
    }
    let port = u16::from_be_bytes([value[2], value[3]]) ^ (MAGIC >> 16) as u16;
    let ip = u32::from_be_bytes(value[4..8].try_into().ok()?) ^ MAGIC;
    Some(SocketAddrV4::new(Ipv4Addr::from(ip), port))
}

fn xor_value(address: SocketAddrV4) -> Vec<u8> {
    let mut v = vec![0, 1];
    v.extend_from_slice(&(address.port() ^ (MAGIC >> 16) as u16).to_be_bytes());
    v.extend_from_slice(&(u32::from(*address.ip()) ^ MAGIC).to_be_bytes());
    v
}

fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = !0u32;
    for byte in bytes {
        crc ^= *byte as u32;
        for _ in 0..8 {
            crc = if crc & 1 != 0 {
                crc >> 1 ^ 0xEDB8_8320
            } else {
                crc >> 1
            };
        }
    }
    !crc
}

struct Builder {
    bytes: Vec<u8>,
}

impl Builder {
    fn new(method: u16, class: u16, transaction: &[u8]) -> Self {
        let kind = (method & 0x000F) | (method & 0x0070) << 1 | (method & 0x0F80) << 2 | class;
        let mut bytes = Vec::with_capacity(64);
        bytes.extend_from_slice(&kind.to_be_bytes());
        bytes.extend_from_slice(&[0, 0]);
        bytes.extend_from_slice(&MAGIC.to_be_bytes());
        bytes.extend_from_slice(transaction);
        Self { bytes }
    }

    fn attribute(mut self, kind: u16, value: &[u8]) -> Self {
        self.bytes.extend_from_slice(&kind.to_be_bytes());
        self.bytes
            .extend_from_slice(&(value.len() as u16).to_be_bytes());
        self.bytes.extend_from_slice(value);
        self.bytes.resize(self.bytes.len().div_ceil(4) * 4, 0);
        self.set_length(self.bytes.len());
        self
    }

    fn set_length(&mut self, total: usize) {
        let length = (total - 20) as u16;
        self.bytes[2..4].copy_from_slice(&length.to_be_bytes());
    }

    fn finish(mut self, key: Option<&[u8]>) -> Vec<u8> {
        if let Some(key) = key {
            let end = self.bytes.len();
            self.set_length(end + 24);
            let mac = hmac::sign(
                &hmac::Key::new(hmac::HMAC_SHA1_FOR_LEGACY_USE_ONLY, key),
                &self.bytes,
            );
            self = self.attribute(A_INTEGRITY, mac.as_ref());
        }
        let end = self.bytes.len();
        self.set_length(end + 8);
        let check = crc32(&self.bytes) ^ 0x5354_554E;
        self.attribute(A_FINGERPRINT, &check.to_be_bytes()).bytes
    }
}

fn integrity_key(request: &Message) -> Option<Vec<u8>> {
    request.get(A_INTEGRITY)?;
    let user = std::str::from_utf8(request.get(A_USERNAME)?).ok()?;
    let realm = request
        .get(A_REALM)
        .and_then(|r| std::str::from_utf8(r).ok());
    let password = credential(SECRET, user);
    Some(match realm {
        Some(realm) => Md5::digest(format!("{user}:{realm}:{password}").as_bytes()).to_vec(),
        None => password.into_bytes(),
    })
}

impl Relay {
    pub fn new(server: SocketAddrV4, own: Ipv4Addr) -> Self {
        Self {
            server,
            own,
            by_client: HashMap::new(),
            next_port: FIRST_RELAY_PORT,
        }
    }

    pub fn relays(&self, port: u16) -> bool {
        self.by_client.values().any(|a| a.relay_port == port)
    }

    fn reply(&self, client_port: u16, bytes: Vec<u8>) -> Option<Output> {
        Some(Output::Engine {
            from: self.server,
            to_port: client_port,
            bytes,
        })
    }

    pub fn from_engine(&mut self, client_port: u16, bytes: &[u8]) -> Option<Output> {
        if bytes.len() >= 4 && (0x40..0x80).contains(&bytes[0]) {
            let channel = u16::from_be_bytes([bytes[0], bytes[1]]);
            let length = u16::from_be_bytes([bytes[2], bytes[3]]) as usize;
            let allocation = self.by_client.get(&client_port)?;
            let peer = *allocation.channels.get(&channel)?;
            let payload = bytes.get(4..4 + length)?.to_vec();
            return Some(Output::Room {
                from_port: allocation.relay_port,
                to: peer,
                bytes: payload,
            });
        }
        let message = parse(bytes)?;
        let client = SocketAddrV4::new(self.own, client_port);
        let key = integrity_key(&message);
        let key = key.as_deref();
        let ok = |m: &Message| Builder::new(m.method, SUCCESS, m.transaction);
        match (message.method, message.class) {
            (BINDING, REQUEST) => self.reply(
                client_port,
                ok(&message)
                    .attribute(A_MAPPED, &xor_value(client))
                    .finish(key),
            ),
            (ALLOCATE, REQUEST) => {
                let relay_port = match self.by_client.get(&client_port) {
                    Some(a) => a.relay_port,
                    None => {
                        let port = self.next_port;
                        self.next_port = self.next_port.checked_add(1).unwrap_or(FIRST_RELAY_PORT);
                        self.by_client.insert(
                            client_port,
                            Allocation {
                                relay_port: port,
                                channels: HashMap::new(),
                            },
                        );
                        port
                    }
                };
                let relayed = SocketAddrV4::new(self.own, relay_port);
                let reply = ok(&message)
                    .attribute(A_RELAYED, &xor_value(relayed))
                    .attribute(A_LIFETIME, &LIFETIME.to_be_bytes())
                    .attribute(A_MAPPED, &xor_value(client))
                    .finish(key);
                self.reply(client_port, reply)
            }
            (REFRESH, REQUEST) => {
                let lifetime = message
                    .get(A_LIFETIME)
                    .and_then(|l| l.try_into().ok())
                    .map(u32::from_be_bytes)
                    .unwrap_or(LIFETIME);
                if lifetime == 0 {
                    self.by_client.remove(&client_port);
                }
                self.reply(
                    client_port,
                    ok(&message)
                        .attribute(A_LIFETIME, &lifetime.min(LIFETIME).to_be_bytes())
                        .finish(key),
                )
            }
            (CREATE_PERMISSION, REQUEST) => self.reply(client_port, ok(&message).finish(key)),
            (CHANNEL_BIND, REQUEST) => {
                let channel = message
                    .get(A_CHANNEL)
                    .filter(|c| c.len() >= 2)
                    .map(|c| u16::from_be_bytes([c[0], c[1]]))?;
                let peer = message.get(A_PEER).and_then(xor_address)?;
                self.by_client
                    .get_mut(&client_port)?
                    .channels
                    .insert(channel, peer);
                self.reply(client_port, ok(&message).finish(key))
            }
            (SEND, INDICATION) => {
                let allocation = self.by_client.get(&client_port)?;
                let peer = message.get(A_PEER).and_then(xor_address)?;
                let data = message.get(A_DATA)?.to_vec();
                Some(Output::Room {
                    from_port: allocation.relay_port,
                    to: peer,
                    bytes: data,
                })
            }
            _ => None,
        }
    }

    pub fn from_room(&self, from: SocketAddrV4, to_port: u16, bytes: &[u8]) -> Option<Output> {
        let (client_port, allocation) = self
            .by_client
            .iter()
            .find(|(_, a)| a.relay_port == to_port)?;
        let wrapped = match allocation.channels.iter().find(|(_, peer)| **peer == from) {
            Some((channel, _)) => {
                let mut out = Vec::with_capacity(4 + bytes.len().div_ceil(4) * 4);
                out.extend_from_slice(&channel.to_be_bytes());
                out.extend_from_slice(&(bytes.len() as u16).to_be_bytes());
                out.extend_from_slice(bytes);
                out.resize(out.len().div_ceil(4) * 4, 0);
                out
            }
            None => {
                let transaction: [u8; 12] = rand::random();
                Builder::new(DATA, INDICATION, &transaction)
                    .attribute(A_PEER, &xor_value(from))
                    .attribute(A_DATA, bytes)
                    .finish(None)
            }
        };
        Some(Output::Engine {
            from: self.server,
            to_port: *client_port,
            bytes: wrapped,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(method: u16, attributes: &[(u16, Vec<u8>)]) -> Vec<u8> {
        let mut b = Builder::new(method, REQUEST, &[7; 12]);
        for (k, v) in attributes {
            b = b.attribute(*k, v);
        }
        b.finish(None)
    }

    fn server() -> SocketAddrV4 {
        "10.13.255.253:3478".parse().unwrap()
    }

    #[test]
    fn binding_answers_the_clients_own_address() {
        let mut relay = Relay::new(server(), Ipv4Addr::new(10, 13, 0, 2));
        let Some(Output::Engine {
            from,
            to_port,
            bytes,
        }) = relay.from_engine(5000, &request(BINDING, &[]))
        else {
            panic!()
        };
        assert_eq!((from, to_port), (server(), 5000));
        let reply = parse(&bytes).unwrap();
        assert_eq!((reply.method, reply.class), (BINDING, SUCCESS));
        assert_eq!(
            xor_address(reply.get(A_MAPPED).unwrap()),
            Some("10.13.0.2:5000".parse().unwrap())
        );
        let fingerprint = reply.get(A_FINGERPRINT).unwrap();
        assert_eq!(
            u32::from_be_bytes(fingerprint.try_into().unwrap()),
            crc32(&bytes[..bytes.len() - 8]) ^ 0x5354_554E
        );
    }

    #[test]
    fn two_relays_carry_data_both_ways() {
        let mut a = Relay::new(server(), Ipv4Addr::new(10, 13, 0, 1));
        let mut b = Relay::new(server(), Ipv4Addr::new(10, 13, 0, 2));
        let relayed = |r: &mut Relay| {
            let Some(Output::Engine { bytes, .. }) = r.from_engine(6000, &request(ALLOCATE, &[]))
            else {
                panic!()
            };
            xor_address(parse(&bytes).unwrap().get(A_RELAYED).unwrap()).unwrap()
        };
        let (ra, rb) = (relayed(&mut a), relayed(&mut b));
        let send = Builder::new(SEND, INDICATION, &[1; 12])
            .attribute(A_PEER, &xor_value(rb))
            .attribute(A_DATA, b"pia")
            .finish(None);
        let Some(Output::Room {
            from_port,
            to,
            bytes,
        }) = a.from_engine(6000, &send)
        else {
            panic!()
        };
        assert_eq!(
            (from_port, to, bytes.as_slice()),
            (ra.port(), rb, &b"pia"[..])
        );
        let Some(Output::Engine { to_port, bytes, .. }) = b.from_room(ra, rb.port(), b"pia") else {
            panic!()
        };
        let data = parse(&bytes).unwrap();
        assert_eq!(
            (to_port, data.method, data.get(A_DATA)),
            (6000, DATA, Some(&b"pia"[..]))
        );
        assert_eq!(xor_address(data.get(A_PEER).unwrap()), Some(ra));

        let bind = request(
            CHANNEL_BIND,
            &[(A_CHANNEL, vec![0x40, 0x01, 0, 0]), (A_PEER, xor_value(ra))],
        );
        assert!(matches!(
            b.from_engine(6000, &bind),
            Some(Output::Engine { .. })
        ));
        let Some(Output::Engine { bytes, .. }) = b.from_room(ra, rb.port(), b"hi") else {
            panic!()
        };
        assert_eq!(&bytes[..6], &[0x40, 0x01, 0, 2, b'h', b'i']);
        let Some(Output::Room { to, bytes, .. }) =
            b.from_engine(6000, &[0x40, 0x01, 0, 3, b'y', b'o', b'u', 0])
        else {
            panic!()
        };
        assert_eq!((to, bytes.as_slice()), (ra, &b"you"[..]));
    }

    #[test]
    fn signed_requests_get_signed_answers() {
        let user = "1900000000:u-a";
        let mut b = Builder::new(ALLOCATE, REQUEST, &[3; 12])
            .attribute(A_USERNAME, user.as_bytes())
            .attribute(A_REALM, REALM.as_bytes());
        let key =
            Md5::digest(format!("{user}:{REALM}:{}", credential(SECRET, user)).as_bytes()).to_vec();
        b = Builder {
            bytes: b.finish(Some(&key)),
        };
        let mut relay = Relay::new(server(), Ipv4Addr::new(10, 13, 0, 3));
        let Some(Output::Engine { bytes, .. }) = relay.from_engine(7000, &b.bytes) else {
            panic!()
        };
        let reply = parse(&bytes).unwrap();
        let at = bytes.len() - 8 - 24;
        let mut signed = bytes[..at].to_vec();
        signed[2..4].copy_from_slice(&((at + 24 - 20) as u16).to_be_bytes());
        let mac = hmac::sign(
            &hmac::Key::new(hmac::HMAC_SHA1_FOR_LEGACY_USE_ONLY, &key),
            &signed,
        );
        assert_eq!(reply.get(A_INTEGRITY), Some(mac.as_ref()));
    }
}
