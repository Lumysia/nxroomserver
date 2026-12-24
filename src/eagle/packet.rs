pub const NODES: u16 = 1024;
const NODE_BITS: usize = 11;

pub mod op {
    pub const ACCEPTED: u8 = 0;
    pub const LOGIN: u8 = 1;
    pub const LOGIN_RESULT: u8 = 2;
    pub const READY: u8 = 3;
    pub const PING: u8 = 4;
    pub const PONG: u8 = 5;
    pub const NODE_NOTICE: u8 = 8;
    pub const DISCONNECTED: u8 = 9;
    pub const FIRST_CALL: u8 = 16;
    pub const COUNTER_IS: u8 = 16;
    pub const SET_COUNTER: u8 = 17;
    pub const GET_COUNTER: u8 = 18;
    pub const ADD_TO_COUNTER: u8 = 19;
}

#[derive(Debug, PartialEq)]
pub enum To {
    Nodes(Vec<u16>),
    Others,
    Everyone,
}

#[derive(Debug, PartialEq)]
pub struct Packet<'a> {
    pub op: u8,
    pub to: To,
    pub payload: &'a [u8],
}

struct Bits<'a> {
    data: &'a [u8],
    at: usize,
}

impl Bits<'_> {
    fn take(&mut self, count: usize) -> Option<u16> {
        (0..count).try_fold(0, |all, _| {
            let byte = self.data.get(self.at / 8)?;
            let bit = byte >> (7 - self.at % 8) & 1;
            self.at += 1;
            Some(all << 1 | bit as u16)
        })
    }
}

impl<'a> Packet<'a> {
    pub fn read(data: &'a [u8]) -> Option<Self> {
        let mut bits = Bits { data, at: 0 };
        let relay = bits.take(2)?;
        let op = bits.take(8)? as u8;
        bits.take(NODE_BITS)?;
        let to = match relay {
            0 => To::Nodes(Vec::new()),
            1 => match bits.take(NODE_BITS)? {
                NODES => To::Others,
                node if node == NODES + 1 => To::Everyone,
                node if node < NODES => To::Nodes(vec![node]),
                _ => return None,
            },
            2 => {
                let mut nodes = Vec::new();
                for node in 0..NODES {
                    if bits.take(1)? == 1 {
                        nodes.push(node);
                    }
                }
                To::Nodes(nodes)
            }
            _ => return None,
        };
        let payload = data.get(bits.at.div_ceil(8)..)?;
        Some(Self { op, to, payload })
    }
}

pub fn encode(op: u8, source: u16, payload: &[u8]) -> Vec<u8> {
    let head = (op as u32) << 14 | (source as u32) << 3;
    [&head.to_be_bytes()[1..], payload].concat()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_packet_names_its_receivers() {
        let one = [0b0100_0101, 0b0000_0000, 0b0010_1000, 0b0000_0011, 9];
        let read = Packet::read(&one).unwrap();
        assert_eq!((read.op, read.to), (20, To::Nodes(vec![3])));
        assert_eq!(read.payload, [9]);
        let mut many = vec![0b1000_0101, 0, 0b0000_1000];
        many.resize(131, 0);
        many[2] |= 0b0000_0100;
        many[3] = 0b0001_0000;
        many.push(7);
        let read = Packet::read(&many).unwrap();
        assert_eq!(read.to, To::Nodes(vec![0, 6]));
        assert_eq!(read.payload, [7]);
        let all = [0b0100_0101, 0, 0b0000_1100, 0];
        assert_eq!(Packet::read(&all).unwrap().to, To::Others);
        assert_eq!(Packet::read(&many[..60]), None);
    }

    #[test]
    fn an_answer_has_no_receivers() {
        let bytes = encode(op::PONG, 5, &[1, 2]);
        assert_eq!(bytes, [0b0000_0001, 0b0100_0000, 0b0010_1000, 1, 2]);
        let read = Packet::read(&bytes).unwrap();
        assert_eq!((read.op, read.payload), (op::PONG, &[1, 2][..]));
    }
}
