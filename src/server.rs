use std::collections::{BTreeSet, HashMap};
use std::net::SocketAddr;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};

use futures_util::{SinkExt, StreamExt};
use log::{debug, info, warn};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc;
use tokio_rustls::TlsAcceptor;
use tokio_tungstenite::tungstenite::Message as WsMessage;

use crate::nex::kerberos::{self, ServerTicket};
use crate::nex::prudp::{self, Inbound, Outbound, Packet};
use crate::nex::rmc::Message;
use crate::nex::stream::{Reader, Writer};
use crate::services::{self, Caller, State};
use crate::websocket;

const HTTP2_PREFACE: &[u8] = b"PRI ";

pub const AUTH_PORT: u8 = 1;
pub const SECURE_PORT: u8 = 2;
pub const SECURE_PID: u64 = 2;

pub struct Hub {
    pub npln: Arc<crate::npln::Npln>,
    pub secure_key: [u8; 16],
    pub state: Mutex<State>,
    pub title: crate::services::Title,
    pub(crate) calls: crate::calls::Seen,
    next_cid: AtomicU32,
}

pub enum Push {
    Call {
        protocol: u16,
        method: u32,
        body: Vec<u8>,
    },
    Close,
}

impl Hub {
    pub fn new(npln: Arc<crate::npln::Npln>) -> Arc<Self> {
        let mut state = State::default();
        state.datastore.files = npln.files.clone();
        let title = crate::services::Title::of(npln.room_title);
        state.eagle.relay = title.relay.clone();
        Arc::new(Self {
            title,
            npln,
            secure_key: rand::random(),
            state: Mutex::new(state),
            calls: Default::default(),
            next_cid: AtomicU32::new(1),
        })
    }

    pub fn matched(&self) -> BTreeSet<u64> {
        let mut accounts = crate::sync::lock(&self.state).matched_accounts();
        accounts.extend(self.npln.state().matched_accounts());
        accounts
    }

    pub fn keep(&self, record: &crate::kept::Record) -> bool {
        if record.key.starts_with(crate::npln::kept::PART) {
            self.npln.take(record)
        } else if let Some(service) = self.npln.http.for_record(&record.key) {
            service.take(&self.npln.keeper, record)
        } else {
            crate::services::take(self, record)
        }
    }

    pub fn issue_ticket(&self, source: u64, source_key: &[u8], target: u64) -> Vec<u8> {
        let session_key: [u8; kerberos::SESSION_KEY_SIZE] = rand::random();
        let internal = ServerTicket {
            issued: crate::nex::types::datetime_now(),
            source,
            session_key,
        }
        .seal(&self.secure_key, rand::random());
        kerberos::client_ticket(source_key, &session_key, target, &internal)
    }

    fn open_secure(&self, payload: &[u8]) -> Option<(u64, u32, Vec<u8>)> {
        let mut r = Reader::new(payload);
        let ticket = ServerTicket::open(&self.secure_key, r.buffer().ok()?).ok()?;
        let request = kerberos::decrypt(&ticket.session_key, r.buffer().ok()?).ok()?;
        let mut r = Reader::new(&request);
        let pid = r.pid().ok()?;
        if pid != ticket.source {
            return None;
        }
        r.u32().ok()?;
        let check = r.u32().ok()?;
        let cid = self.next_cid.fetch_add(1, Ordering::Relaxed);
        let mut w = Writer::new();
        w.u32(4).u32(check.wrapping_add(1));
        Some((pid, cid, w.into_bytes()))
    }
}

pub async fn serve(listener: TcpListener, hub: Arc<Hub>, tls: TlsAcceptor) {
    loop {
        let Ok((socket, peer)) = listener.accept().await else {
            continue;
        };
        let (hub, tls) = (hub.clone(), tls.clone());
        tokio::spawn(async move {
            if let Err(e) = session(socket, peer, hub, tls).await {
                debug!("connection {peer} ended: {e}");
            }
        });
    }
}

struct Vport {
    base: Packet,
    inbound: Inbound,
    outbound: Outbound,
    secure: Option<(u64, u32)>,
    next_call: u32,
}

async fn session(
    socket: TcpStream,
    peer: SocketAddr,
    hub: Arc<Hub>,
    tls: TlsAcceptor,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    socket.set_nodelay(true)?;
    info!("connection from {peer}");
    let stream = tls
        .accept(socket)
        .await
        .inspect_err(|e| info!("TLS with {peer} failed: {e}"))?;
    let stream = crate::replay::Replay::after(stream, HTTP2_PREFACE.len()).await?;
    if stream.seen() == HTTP2_PREFACE {
        crate::npln::serve(
            crate::placeholder::Filled::new(stream),
            peer,
            hub.npln.clone(),
        )
        .await;
        return Ok(());
    }
    let (path, ws) = match websocket::accept(stream, &hub.npln)
        .await
        .inspect_err(|e| info!("WebSocket with {peer} failed: {e}"))?
    {
        Some(opened) => opened,
        None => return Ok(()),
    };
    if let Some(gid) = crate::eagle::room_of(&path) {
        return Ok(crate::eagle::serve(ws, hub, gid).await?);
    }
    info!("game connected from {peer}");
    let (mut sink, mut source) = ws.split();
    let (push_tx, mut push_rx) = mpsc::unbounded_channel::<Push>();
    let mut buffer = Vec::new();
    let mut vports: HashMap<(u8, u8), Vport> = HashMap::new();
    let mut secure_cid: Option<u32> = None;
    let result = loop {
        let mut out: Vec<Packet> = Vec::new();
        tokio::select! {
            frame = source.next() => {
                let data = match frame {
                    Some(Ok(WsMessage::Binary(data))) => data,
                    Some(Ok(WsMessage::Close(_))) | None => break Ok(()),
                    Some(Ok(_)) => continue,
                    Some(Err(e)) => break Err(e.into()),
                };
                buffer.extend_from_slice(&data);
                let packets = match Packet::decode_all(&mut buffer) {
                    Ok(p) => p,
                    Err(e) => break Err(e.into()),
                };
                for packet in packets {
                    if let Some(cid) = handle_packet(&hub, packet, &mut vports, &push_tx, &mut out) {
                        secure_cid = Some(cid);
                    }
                }
            }
            push = push_rx.recv() => {
                match push {
                    Some(Push::Call { protocol, method, body }) => {
                        if let Some(vport) = vports.values_mut().find(|v| v.secure.is_some()) {
                            let call_id = vport.next_call;
                            vport.next_call = vport.next_call.wrapping_add(1);
                            let message = Message::Request { protocol, call_id, method, body }.encode();
                            out.extend(vport.outbound.fragments(&vport.base, &message));
                        }
                    }
                    Some(Push::Close) | None => break Ok(()),
                }
            }
        }
        for packet in out {
            sink.send(WsMessage::Binary(packet.encode().into())).await?;
        }
    };
    if let Some(cid) = secure_cid {
        services::disconnected(&hub, cid);
    }
    info!("game from {peer} left");
    result
}

fn handle_packet(
    hub: &Arc<Hub>,
    packet: Packet,
    vports: &mut HashMap<(u8, u8), Vport>,
    push: &mpsc::UnboundedSender<Push>,
    out: &mut Vec<Packet>,
) -> Option<u32> {
    let key = (packet.source_port, packet.source_type);
    let local = packet.dest_port;
    let base = Packet {
        source_type: packet.dest_type,
        dest_type: packet.source_type,
        source_port: local,
        dest_port: packet.source_port,
        ..Packet::default()
    };
    let ack = |flags: u16| Packet {
        kind: packet.kind,
        flags,
        sequence: packet.sequence,
        fragment: packet.fragment,
        ..base.clone()
    };
    if packet.has(prudp::FLAG_ACK) || packet.has(prudp::FLAG_MULTI_ACK) {
        return None;
    }
    let mut new_cid = None;
    match packet.kind {
        prudp::SYN => {
            let mut reply = ack(prudp::FLAG_ACK);
            reply.options = vec![
                (
                    prudp::OPTION_SUPPORT,
                    packet
                        .option(prudp::OPTION_SUPPORT)
                        .unwrap_or(&[0; 4])
                        .to_vec(),
                ),
                (
                    prudp::OPTION_SIGNATURE,
                    kerberos::hmac_md5(&hub.secure_key, &[local, packet.source_port]).to_vec(),
                ),
            ];
            out.push(reply);
        }
        prudp::CONNECT => {
            let mut reply = ack(prudp::FLAG_ACK | prudp::FLAG_HAS_SIZE);
            reply.options = vec![(
                prudp::OPTION_SUPPORT,
                packet
                    .option(prudp::OPTION_SUPPORT)
                    .unwrap_or(&[0; 4])
                    .to_vec(),
            )];
            let mut vport = Vport {
                base: base.clone(),
                inbound: Inbound::new(),
                outbound: Outbound::default(),
                secure: None,
                next_call: 1,
            };
            vport.inbound.accept(packet.clone());
            if local == SECURE_PORT {
                let Some((pid, cid, response)) = hub.open_secure(&packet.payload) else {
                    warn!("secure connection refused: bad ticket");
                    return None;
                };
                info!("player {pid:#x} connected (connection {cid})");
                services::connected(hub, cid, pid, push.clone());
                vport.secure = Some((pid, cid));
                reply.payload = response;
                new_cid = Some(cid);
            }
            vports.insert(key, vport);
            out.push(reply);
        }
        prudp::PING => {
            if packet.has(prudp::FLAG_NEED_ACK) {
                out.push(ack(prudp::FLAG_ACK));
            }
        }
        prudp::DISCONNECT => {
            for _ in 0..3 {
                out.push(ack(prudp::FLAG_ACK));
            }
            if let Some(vport) = vports.remove(&key)
                && let Some((_, cid)) = vport.secure
            {
                services::disconnected(hub, cid);
            }
        }
        prudp::DATA => {
            if packet.has(prudp::FLAG_NEED_ACK) {
                out.push(ack(prudp::FLAG_ACK));
            }
            let vport = vports.get_mut(&key)?;
            for message in vport.inbound.accept(packet) {
                let reply = match Message::decode(&message) {
                    Ok(Message::Request {
                        protocol,
                        call_id,
                        method,
                        body,
                    }) => {
                        let caller = Caller {
                            pid: vport.secure.map(|s| s.0).unwrap_or(0),
                            cid: vport.secure.map(|s| s.1).unwrap_or(0),
                        };
                        let outcome = services::call(hub, &caller, local, protocol, method, &body);
                        Message::Response {
                            protocol,
                            call_id,
                            method,
                            outcome,
                        }
                    }
                    Ok(Message::Response {
                        protocol,
                        method,
                        outcome,
                        ..
                    }) => {
                        if let Err(code) = outcome {
                            debug!("game answered {protocol}.{method} with {code:#x}");
                        }
                        continue;
                    }
                    Err(e) => {
                        warn!("bad RMC message: {e}");
                        continue;
                    }
                };
                out.extend(vport.outbound.fragments(&base, &reply.encode()));
            }
        }
        _ => {}
    }
    new_cid
}
