use std::collections::BTreeMap;
use std::sync::LazyLock;
use std::time::Instant;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use log::{debug, info};
use serde::Deserialize;
use tokio::sync::mpsc::Sender;

use super::packet::{NODES, Packet, To, encode, op};
use crate::nex::types::now_unix;

const HOST: &str = "eagle.lp1.s.n.srv.nintendo.net";
const PATH: &str = "/eagle/";
const TICKET_SECONDS: u64 = 3 * 3600;
const TOKEN_LIMIT: usize = 8192;
const COUNTERS: usize = 32;
const LOGGED_IN: u32 = 1;

mod notice {
    pub const ADDED: u8 = 0;
    pub const REMOVED: u8 = 3;
    pub const ALL: u8 = 4;
}

static STARTED: LazyLock<Instant> = LazyLock::new(Instant::now);

fn clock() -> [u8; 8] {
    (STARTED.elapsed().as_millis() as u64).to_be_bytes()
}

#[derive(Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Relay {
    outlives_session: bool,
    lists_itself: bool,
}

#[derive(Default)]
pub struct Rooms {
    pub relay: Option<Relay>,
    rooms: BTreeMap<u32, Room>,
}

#[derive(Default)]
struct Room {
    tickets: BTreeMap<u64, [u8; 32]>,
    peers: BTreeMap<u16, Peer>,
    last: u16,
    counters: [u64; COUNTERS],
}

#[derive(PartialEq)]
enum Phase {
    New,
    Named,
    LoggedIn,
    Ready,
}

struct Peer {
    out: Sender<Vec<u8>>,
    phase: Phase,
    token: Vec<u8>,
    pid: u64,
}

pub fn room_of(path: &str) -> Option<u32> {
    path.strip_prefix(PATH)?.parse().ok()
}

impl Rooms {
    pub fn ticket(&mut self, gid: u32, pid: u64) -> Option<(String, String)> {
        self.relay.as_ref()?;
        let signature: [u8; 32] = rand::random();
        let room = self.rooms.entry(gid).or_default();
        room.tickets.insert(pid, signature);
        let token = serde_json::json!({
            "payload": {
                "expires_at": (now_unix() + TICKET_SECONDS).to_string(),
                "server_env": "lp1",
                "server_id": gid.to_string(),
                "user_id": format!("{pid:016x}"),
            },
            "signature": STANDARD.encode(signature),
            "version": 1,
        });
        let url = format!("wss://{HOST}:443{PATH}{gid}");
        Some((url, STANDARD.encode(token.to_string())))
    }

    pub fn left(&mut self, gid: u32, pid: u64) {
        let stays = self.relay.as_ref().is_some_and(|r| r.outlives_session);
        if let Some(room) = self.rooms.get_mut(&gid) {
            room.tickets.remove(&pid);
            if !stays {
                room.drop_player(pid);
            }
        }
        self.tidy(gid);
    }

    pub fn closed(&mut self, gid: u32) {
        let room = self.rooms.get(&gid).into_iter();
        let pids: Vec<u64> = room.flat_map(|r| r.tickets.keys().copied()).collect();
        for pid in pids {
            self.left(gid, pid);
        }
    }

    fn tidy(&mut self, gid: u32) {
        let empty = |room: &Room| room.tickets.is_empty() && room.peers.is_empty();
        if self.rooms.get(&gid).is_some_and(empty) {
            self.rooms.remove(&gid);
        }
    }

    pub fn enter(&mut self, gid: u32, out: Sender<Vec<u8>>) -> Option<u16> {
        self.rooms.get_mut(&gid)?.enter(out)
    }

    pub fn exit(&mut self, gid: u32, node: u16) {
        if let Some(room) = self.rooms.get_mut(&gid) {
            room.remove(node);
        }
        self.tidy(gid);
    }

    pub fn is_ready(&self, gid: u32, node: u16) -> bool {
        let peer = self.rooms.get(&gid).and_then(|r| r.peers.get(&node));
        peer.is_some_and(|p| p.phase == Phase::Ready)
    }

    pub fn receive(&mut self, gid: u32, node: u16, data: &[u8]) -> Option<()> {
        let lists_itself = self.relay.as_ref().is_some_and(|r| r.lists_itself);
        let room = self.rooms.get_mut(&gid)?;
        let packet = Packet::read(data)?;
        let peer = room.peers.get(&node)?;
        match packet.op {
            op::LOGIN => room.login(node, packet.payload)?,
            op::READY if peer.phase == Phase::LoggedIn => room.ready(node, lists_itself),
            op::PING => {
                let pong = [&clock()[..], packet.payload.get(..8)?].concat();
                room.send(&[node], op::PONG, 0, &pong);
            }
            op::DISCONNECTED => {
                room.send(&[node], op::DISCONNECTED, 0, &[]);
                return None;
            }
            op::FIRST_CALL.. if peer.phase == Phase::Ready => room.relay(node, &packet)?,
            _ => return None,
        }
        Some(())
    }
}

impl Room {
    fn enter(&mut self, out: Sender<Vec<u8>>) -> Option<u16> {
        let after = self.last % (NODES - 1) + 1;
        let mut free = (after..NODES).chain(1..after);
        let node = free.find(|node| !self.peers.contains_key(node))?;
        self.last = node;
        let peer = Peer {
            out,
            phase: Phase::New,
            token: Vec::new(),
            pid: 0,
        };
        self.peers.insert(node, peer);
        let accepted = [&node.to_be_bytes()[..], &clock()].concat();
        self.send(&[node], op::ACCEPTED, 0, &accepted);
        Some(node)
    }

    fn ready_nodes(&self) -> Vec<u16> {
        let ready = self.peers.iter().filter(|(_, p)| p.phase == Phase::Ready);
        ready.map(|(node, _)| *node).collect()
    }

    fn send(&mut self, to: &[u16], op: u8, source: u16, payload: &[u8]) {
        let bytes = encode(op, source, payload);
        let mut stuck = Vec::new();
        for node in to {
            if let Some(peer) = self.peers.get(node)
                && peer.out.try_send(bytes.clone()).is_err()
            {
                stuck.push(*node);
            }
        }
        for node in stuck {
            self.remove(node);
        }
    }

    fn notify(&mut self, kind: u8, node: u16) {
        let others: Vec<u16> = self
            .ready_nodes()
            .into_iter()
            .filter(|n| *n != node)
            .collect();
        let notice = [&[kind][..], &node.to_be_bytes(), &clock()].concat();
        self.send(&others, op::NODE_NOTICE, 0, &notice);
    }

    fn remove(&mut self, node: u16) {
        let gone = self.peers.remove(&node);
        if gone.is_some_and(|peer| peer.phase == Phase::Ready) {
            self.notify(notice::REMOVED, node);
        }
    }

    fn drop_player(&mut self, pid: u64) {
        let held = self.peers.iter().filter(|(_, p)| p.pid == pid);
        let nodes: Vec<u16> = held.map(|(node, _)| *node).collect();
        for node in nodes {
            self.remove(node);
        }
    }

    fn login(&mut self, node: u16, data: &[u8]) -> Option<()> {
        let peer = self.peers.get_mut(&node)?;
        let (head, rest) = data.split_first()?;
        let (phase, last) = (head >> 1, head & 1 == 1);
        match (phase, &peer.phase) {
            (0, Phase::New) => {
                let version = String::from_utf8_lossy(rest.get(18..)?);
                info!("node {node} speaks Eagle {version}");
                peer.phase = Phase::Named;
                return Some(());
            }
            (1, Phase::Named) => {}
            _ => return None,
        }
        let (size, part) = rest.split_first()?;
        peer.token.extend(part.get(..*size as usize)?);
        if peer.token.len() > TOKEN_LIMIT {
            return None;
        }
        if !last {
            return Some(());
        }
        let token = std::mem::take(&mut peer.token);
        let Some(pid) = self.admitted(&token) else {
            info!("node {node} came without a valid ticket");
            return None;
        };
        self.drop_player(pid);
        let peer = self.peers.get_mut(&node)?;
        (peer.pid, peer.phase) = (pid, Phase::LoggedIn);
        let user = format!("{pid:016x}\0");
        let mut answer = LOGGED_IN.to_be_bytes().to_vec();
        answer.push(0);
        answer.extend((user.len() as u16).to_be_bytes());
        answer.extend(user.as_bytes());
        self.send(&[node], op::LOGIN_RESULT, 0, &answer);
        Some(())
    }

    fn admitted(&self, token: &[u8]) -> Option<u64> {
        let token = token.strip_suffix(b"\0").unwrap_or(token);
        let token = STANDARD.decode(token).ok()?;
        let token: serde_json::Value = serde_json::from_slice(&token).ok()?;
        let payload = &token["payload"];
        let expires: u64 = payload["expires_at"].as_str()?.parse().ok()?;
        let pid = u64::from_str_radix(payload["user_id"].as_str()?, 16).ok()?;
        let signature = STANDARD.decode(token["signature"].as_str()?).ok()?;
        let given = self.tickets.get(&pid)?;
        (signature == given && expires > now_unix()).then_some(pid)
    }

    fn ready(&mut self, node: u16, lists_itself: bool) {
        if let Some(peer) = self.peers.get_mut(&node) {
            peer.phase = Phase::Ready;
            info!("player {:#x} is node {node} of the relay", peer.pid);
        }
        let mut there = vec![0u8; NODES as usize / 8];
        let server = lists_itself.then_some(0);
        for node in self.ready_nodes().into_iter().chain(server) {
            there[node as usize / 8] |= 0x80 >> (node % 8);
        }
        let notice = [&[notice::ALL][..], &there, &clock()].concat();
        self.send(&[node], op::NODE_NOTICE, 0, &notice);
        self.notify(notice::ADDED, node);
    }

    fn relay(&mut self, from: u16, packet: &Packet) -> Option<()> {
        let body = packet.payload.get(8..)?;
        let mut to = match &packet.to {
            To::Nodes(nodes) => nodes.clone(),
            To::Others | To::Everyone => self.ready_nodes(),
        };
        if packet.to == To::Others {
            to.retain(|node| *node != from);
        }
        if to.contains(&0) {
            self.count(from, packet.op, body)?;
        }
        let ready = self.ready_nodes();
        to.retain(|node| ready.contains(node));
        self.send(&to, packet.op, from, &[&clock()[..], body].concat());
        Some(())
    }

    fn count(&mut self, from: u16, op: u8, body: &[u8]) -> Option<()> {
        if ![op::SET_COUNTER, op::GET_COUNTER, op::ADD_TO_COUNTER].contains(&op) {
            debug!("node {from} asked the relay itself for {op}, which it does not know");
            return Some(());
        }
        let index = *body.first()?;
        let counter = self.counters.get_mut(index as usize)?;
        let given = || Some(u64::from_be_bytes(body.get(1..9)?.try_into().ok()?));
        match op {
            op::SET_COUNTER => *counter = given()?,
            op::ADD_TO_COUNTER => *counter = counter.wrapping_add(given()?),
            _ => {}
        }
        let value = counter.to_be_bytes();
        let answer = [&clock()[..], &[index], &value, &[0, 0]].concat();
        self.send(&[from], op::COUNTER_IS, 0, &answer);
        Some(())
    }
}
