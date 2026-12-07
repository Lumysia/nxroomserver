use super::stream::{DecodeError, Decoded, Reader, Writer};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Message {
    Request {
        protocol: u16,
        call_id: u32,
        method: u32,
        body: Vec<u8>,
    },
    Response {
        protocol: u16,
        call_id: u32,
        method: u32,
        outcome: Result<Vec<u8>, u32>,
    },
}

fn protocol_header(w: &mut Writer, protocol: u16, request: bool) {
    let flag = if request { 0x80 } else { 0 };
    if protocol < 0x7F {
        w.u8(protocol as u8 | flag);
    } else {
        w.u8(0x7F | flag).u16(protocol);
    }
}

impl Message {
    pub fn encode(&self) -> Vec<u8> {
        let mut w = Writer::new();
        match self {
            Message::Request {
                protocol,
                call_id,
                method,
                body,
            } => {
                protocol_header(&mut w, *protocol, true);
                w.u32(*call_id).u32(*method).raw(body);
            }
            Message::Response {
                protocol,
                call_id,
                method,
                outcome,
            } => {
                protocol_header(&mut w, *protocol, false);
                match outcome {
                    Ok(body) => {
                        w.bool(true).u32(*call_id).u32(method | 0x8000).raw(body);
                    }
                    Err(code) => {
                        w.bool(false).u32(*code).u32(*call_id);
                    }
                }
            }
        }
        let mut out = (w.bytes.len() as u32).to_le_bytes().to_vec();
        out.extend(w.bytes);
        out
    }

    pub fn decode(bytes: &[u8]) -> Decoded<Self> {
        let mut r = Reader::new(bytes);
        if r.u32()? as usize != bytes.len() - 4 {
            return Err(DecodeError("RMC size"));
        }
        let first = r.u8()?;
        let protocol = match first & 0x7F {
            0x7F => r.u16()?,
            p => p as u16,
        };
        if first & 0x80 != 0 {
            let call_id = r.u32()?;
            let method = r.u32()?;
            return Ok(Message::Request {
                protocol,
                call_id,
                method,
                body: r.rest().to_vec(),
            });
        }
        if r.bool()? {
            let call_id = r.u32()?;
            let method = r.u32()? & !0x8000;
            Ok(Message::Response {
                protocol,
                call_id,
                method,
                outcome: Ok(r.rest().to_vec()),
            })
        } else {
            let code = r.u32()?;
            let call_id = r.u32()?;
            Ok(Message::Response {
                protocol,
                call_id,
                method: 0,
                outcome: Err(code),
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip() {
        for m in [
            Message::Request {
                protocol: 109,
                call_id: 3,
                method: 40,
                body: vec![1, 2],
            },
            Message::Request {
                protocol: 0x200,
                call_id: 3,
                method: 1,
                body: vec![],
            },
            Message::Response {
                protocol: 10,
                call_id: 3,
                method: 6,
                outcome: Ok(vec![9]),
            },
        ] {
            assert_eq!(Message::decode(&m.encode()).unwrap(), m);
        }
        let err = Message::Response {
            protocol: 10,
            call_id: 3,
            method: 0,
            outcome: Err(0x80010001),
        };
        assert_eq!(Message::decode(&err.encode()).unwrap(), err);
    }
}
