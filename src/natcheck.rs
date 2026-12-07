use std::net::{Ipv4Addr, SocketAddrV4};

pub const PRIMARY_PORT: u16 = 10025;
pub const SECONDARY_PORT: u16 = 10125;

pub struct Servers {
    pub primary: Ipv4Addr,
    pub secondary: Ipv4Addr,
}

impl Servers {
    pub fn answers(&self, to: SocketAddrV4) -> bool {
        (*to.ip() == self.primary || *to.ip() == self.secondary)
            && (to.port() == PRIMARY_PORT || to.port() == SECONDARY_PORT)
    }

    pub fn reply(
        &self,
        request: &[u8],
        from: SocketAddrV4,
        to: SocketAddrV4,
    ) -> Option<(Vec<u8>, SocketAddrV4)> {
        if request.len() < 16 || !self.answers(to) {
            return None;
        }
        let kind = u32::from_be_bytes(request[0..4].try_into().unwrap());
        let other_ip = if *to.ip() == self.primary {
            self.secondary
        } else {
            self.primary
        };
        let other_port = if to.port() == PRIMARY_PORT {
            SECONDARY_PORT
        } else {
            PRIMARY_PORT
        };
        let source = match kind {
            1 | 4 | 5 | 101 | 103 => to,
            2 => SocketAddrV4::new(other_ip, other_port),
            3 | 102 => SocketAddrV4::new(*to.ip(), other_port),
            _ => return None,
        };
        let mut reply = Vec::with_capacity(16);
        reply.extend_from_slice(&kind.to_be_bytes());
        reply.extend_from_slice(&(from.port() as u32).to_be_bytes());
        reply.extend_from_slice(&from.ip().octets());
        reply.extend_from_slice(&source.ip().octets());
        Some((reply, source))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replies() {
        let servers = Servers {
            primary: Ipv4Addr::new(10, 13, 0, 1),
            secondary: Ipv4Addr::new(10, 13, 255, 254),
        };
        let from = SocketAddrV4::new(Ipv4Addr::new(10, 13, 0, 2), 4000);
        let to = SocketAddrV4::new(servers.primary, PRIMARY_PORT);
        let mut request = [0u8; 16];
        request[3] = 2;
        let (reply, source) = servers.reply(&request, from, to).unwrap();
        assert_eq!(source, SocketAddrV4::new(servers.secondary, SECONDARY_PORT));
        assert_eq!(&reply[4..12], &[0, 0, 0x0f, 0xa0, 10, 13, 0, 2]);
        request[3] = 9;
        assert!(servers.reply(&request, from, to).is_none());
    }
}
