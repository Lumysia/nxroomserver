use hmac::{Hmac, KeyInit, Mac};
use md5::{Digest, Md5};

use super::stream::{DecodeError, Decoded, Reader, Writer};

pub const SESSION_KEY_SIZE: usize = 32;

pub fn rc4(key: &[u8], data: &mut [u8]) {
    let mut state: [u8; 256] = std::array::from_fn(|i| i as u8);
    let mut j = 0u8;
    for i in 0..256 {
        j = j.wrapping_add(state[i]).wrapping_add(key[i % key.len()]);
        state.swap(i, j as usize);
    }
    let (mut i, mut j) = (0u8, 0u8);
    for byte in data {
        i = i.wrapping_add(1);
        j = j.wrapping_add(state[i as usize]);
        state.swap(i as usize, j as usize);
        *byte ^= state[state[i as usize].wrapping_add(state[j as usize]) as usize];
    }
}

pub fn hmac_md5(key: &[u8], data: &[u8]) -> [u8; 16] {
    let mut mac = <Hmac<Md5> as KeyInit>::new_from_slice(key).expect("hmac key");
    mac.update(data);
    mac.finalize().into_bytes().into()
}

pub fn md5(parts: &[&[u8]]) -> [u8; 16] {
    let mut h = Md5::new();
    for p in parts {
        h.update(p);
    }
    h.finalize().into()
}

pub fn encrypt(key: &[u8], plain: &[u8]) -> Vec<u8> {
    let mut data = plain.to_vec();
    rc4(key, &mut data);
    let mac = hmac_md5(key, &data);
    data.extend_from_slice(&mac);
    data
}

pub fn decrypt(key: &[u8], sealed: &[u8]) -> Decoded<Vec<u8>> {
    if sealed.len() < 16 {
        return Err(DecodeError("kerberos data too short"));
    }
    let (body, mac) = sealed.split_at(sealed.len() - 16);
    if hmac_md5(key, body) != mac {
        return Err(DecodeError("kerberos checksum"));
    }
    let mut data = body.to_vec();
    rc4(key, &mut data);
    Ok(data)
}

pub struct ServerTicket {
    pub issued: u64,
    pub source: u64,
    pub session_key: [u8; SESSION_KEY_SIZE],
}

impl ServerTicket {
    pub fn seal(&self, server_key: &[u8], ticket_key: [u8; 16]) -> Vec<u8> {
        let mut w = Writer::new();
        w.u64(self.issued).pid(self.source).raw(&self.session_key);
        let key = md5(&[server_key, &ticket_key]);
        let mut out = Writer::new();
        out.buffer(&ticket_key).buffer(&encrypt(&key, &w.bytes));
        out.into_bytes()
    }

    pub fn open(server_key: &[u8], sealed: &[u8]) -> Decoded<Self> {
        let mut r = Reader::new(sealed);
        let ticket_key = r.buffer()?;
        let key = md5(&[server_key, ticket_key]);
        let plain = decrypt(&key, r.buffer()?)?;
        let mut r = Reader::new(&plain);
        let issued = r.u64()?;
        let source = r.pid()?;
        let session_key = r.take(SESSION_KEY_SIZE)?.try_into().unwrap();
        Ok(Self {
            issued,
            source,
            session_key,
        })
    }
}

pub fn client_ticket(
    source_key: &[u8],
    session_key: &[u8],
    target: u64,
    internal: &[u8],
) -> Vec<u8> {
    let mut w = Writer::new();
    w.raw(session_key).pid(target).buffer(internal);
    encrypt(source_key, &w.bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seal_and_open() {
        let ticket = ServerTicket {
            issued: 5,
            source: 77,
            session_key: [3; 32],
        };
        let sealed = ticket.seal(b"server key 16 by", [9; 16]);
        let opened = ServerTicket::open(b"server key 16 by", &sealed).unwrap();
        assert_eq!(
            (opened.issued, opened.source, opened.session_key),
            (5, 77, [3; 32])
        );
        assert!(ServerTicket::open(b"other key 16 byt", &sealed).is_err());
    }
}
