use super::stream::{DecodeError, Decoded};

pub const SYN: u8 = 0;
pub const CONNECT: u8 = 1;
pub const DATA: u8 = 2;
pub const DISCONNECT: u8 = 3;
pub const PING: u8 = 4;

pub const FLAG_ACK: u16 = 0x001;
pub const FLAG_RELIABLE: u16 = 0x002;
pub const FLAG_NEED_ACK: u16 = 0x004;
pub const FLAG_HAS_SIZE: u16 = 0x008;
pub const FLAG_MULTI_ACK: u16 = 0x200;

pub const OPTION_SUPPORT: u8 = 0;
pub const OPTION_SIGNATURE: u8 = 1;
pub const OPTION_LITE_SIGNATURE: u8 = 0x80;

pub const FRAGMENT_SIZE: usize = 1300;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Packet {
    pub source_type: u8,
    pub dest_type: u8,
    pub source_port: u8,
    pub dest_port: u8,
    pub fragment: u8,
    pub kind: u8,
    pub flags: u16,
    pub sequence: u16,
    pub options: Vec<(u8, Vec<u8>)>,
    pub payload: Vec<u8>,
}

impl Packet {
    pub fn has(&self, flag: u16) -> bool {
        self.flags & flag != 0
    }

    pub fn option(&self, id: u8) -> Option<&[u8]> {
        self.options
            .iter()
            .find(|(k, _)| *k == id)
            .map(|(_, v)| v.as_slice())
    }

    pub fn encode(&self) -> Vec<u8> {
        let options: Vec<u8> = self
            .options
            .iter()
            .flat_map(|(id, value)| {
                [*id, value.len() as u8]
                    .into_iter()
                    .chain(value.iter().copied())
            })
            .collect();
        let mut out = Vec::with_capacity(12 + options.len() + self.payload.len());
        out.push(0x80);
        out.push(options.len() as u8);
        out.extend_from_slice(&(self.payload.len() as u16).to_le_bytes());
        out.push(self.source_type << 4 | self.dest_type);
        out.push(self.source_port);
        out.push(self.dest_port);
        out.push(self.fragment);
        out.extend_from_slice(&(self.kind as u16 | self.flags << 4).to_le_bytes());
        out.extend_from_slice(&self.sequence.to_le_bytes());
        out.extend_from_slice(&options);
        out.extend_from_slice(&self.payload);
        out
    }

    pub fn decode_all(buffer: &mut Vec<u8>) -> Decoded<Vec<Packet>> {
        let mut packets = Vec::new();
        loop {
            if buffer.len() < 12 {
                return Ok(packets);
            }
            if buffer[0] != 0x80 {
                return Err(DecodeError("not a PRUDP Lite packet"));
            }
            let option_size = buffer[1] as usize;
            let payload_size = u16::from_le_bytes([buffer[2], buffer[3]]) as usize;
            let total = 12 + option_size + payload_size;
            if buffer.len() < total {
                return Ok(packets);
            }
            let type_flags = u16::from_le_bytes([buffer[8], buffer[9]]);
            let mut options = Vec::new();
            let mut raw = &buffer[12..12 + option_size];
            while raw.len() >= 2 {
                let (id, size) = (raw[0], raw[1] as usize);
                let value = raw
                    .get(2..2 + size)
                    .ok_or(DecodeError("bad PRUDP option"))?;
                options.push((id, value.to_vec()));
                raw = &raw[2 + size..];
            }
            packets.push(Packet {
                source_type: buffer[4] >> 4,
                dest_type: buffer[4] & 0xF,
                source_port: buffer[5],
                dest_port: buffer[6],
                fragment: buffer[7],
                kind: (type_flags & 0xF) as u8,
                flags: type_flags >> 4,
                sequence: u16::from_le_bytes([buffer[10], buffer[11]]),
                options,
                payload: buffer[12 + option_size..total].to_vec(),
            });
            buffer.drain(..total);
        }
    }
}

#[derive(Default)]
pub struct Inbound {
    next: u16,
    waiting: std::collections::BTreeMap<u16, Packet>,
    fragments: Vec<u8>,
}

impl Inbound {
    pub fn new() -> Self {
        Self {
            next: 1,
            ..Self::default()
        }
    }

    pub fn accept(&mut self, packet: Packet) -> Vec<Vec<u8>> {
        if packet.sequence.wrapping_sub(self.next) >= 0x8000 {
            return Vec::new();
        }
        self.waiting.insert(packet.sequence, packet);
        let mut messages = Vec::new();
        while let Some(p) = self.waiting.remove(&self.next) {
            self.next = self.next.wrapping_add(1);
            if p.kind != DATA {
                continue;
            }
            self.fragments.extend_from_slice(&p.payload);
            if p.fragment == 0 {
                messages.push(std::mem::take(&mut self.fragments));
            }
        }
        messages
    }
}

pub struct Outbound {
    next: u16,
}

impl Default for Outbound {
    fn default() -> Self {
        Self { next: 1 }
    }
}

impl Outbound {
    pub fn fragments(&mut self, template: &Packet, message: &[u8]) -> Vec<Packet> {
        let chunks: Vec<&[u8]> = if message.is_empty() {
            vec![&[][..]]
        } else {
            message.chunks(FRAGMENT_SIZE).collect()
        };
        let last = chunks.len() - 1;
        chunks
            .into_iter()
            .enumerate()
            .map(|(i, chunk)| {
                let sequence = self.next;
                self.next = self.next.wrapping_add(1);
                Packet {
                    kind: DATA,
                    flags: FLAG_RELIABLE | FLAG_NEED_ACK | FLAG_HAS_SIZE,
                    sequence,
                    fragment: if i == last { 0 } else { (i + 1) as u8 },
                    payload: chunk.to_vec(),
                    ..template.clone()
                }
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encode_decode() {
        let p = Packet {
            source_type: 10,
            dest_type: 10,
            source_port: 0x1f,
            dest_port: 1,
            kind: SYN,
            flags: FLAG_NEED_ACK,
            options: vec![(OPTION_SUPPORT, vec![5, 0, 0, 0])],
            payload: vec![1, 2, 3],
            ..Packet::default()
        };
        let mut buf = p.encode();
        buf.extend(p.encode());
        buf.push(0x80);
        let got = Packet::decode_all(&mut buf).unwrap();
        assert_eq!(got, vec![p.clone(), p]);
        assert_eq!(buf, vec![0x80]);
    }

    #[test]
    fn reorders_and_joins_fragments() {
        let mut out = Outbound::default();
        let message: Vec<u8> = (0..3000u32).map(|i| i as u8).collect();
        let mut frags = out.fragments(&Packet::default(), &message);
        assert_eq!(
            frags.iter().map(|f| f.fragment).collect::<Vec<_>>(),
            vec![1, 2, 0]
        );
        frags.swap(0, 2);
        let mut inbound = Inbound::new();
        let mut got = Vec::new();
        for f in frags {
            got.extend(inbound.accept(f));
        }
        assert_eq!(got, vec![message]);
    }
}
