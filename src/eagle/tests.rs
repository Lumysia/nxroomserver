use futures_util::{SinkExt, StreamExt};
use tokio::io::DuplexStream;
use tokio::sync::mpsc;
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::protocol::Role;

use super::packet::op;
use super::*;
use crate::nex::proto::matchmaking::MatchmakeSession;
use crate::nex::proto::notification::notification;
use crate::nex::wire::Variant;
use crate::server::Push;
use crate::services::matchmaking::{Held, join, leave};

const PLUMBER: u64 = 0x0100_2770_11F1_A000;
const BLOCKS: u64 = 0x0100_4060_0C5C_E000;

struct Game {
    ws: WebSocketStream<DuplexStream>,
    node: u16,
}

fn opened(title: u64, players: &[u64]) -> (Arc<Hub>, u32, Vec<String>) {
    let npln = crate::npln::Npln::new(title, ("server.example", 443), ("10.0.0.1", 3478), b"k");
    let hub = Hub::new(npln);
    let mut session = MatchmakeSession::default();
    session.base.max_participants = 35;
    let gid = lock(&hub.state)
        .gatherings
        .register(Held::session(session), players[0]);
    let mut tokens = Vec::new();
    for pid in players {
        let (push, mut pushed) = mpsc::unbounded_channel();
        crate::services::connected(&hub, *pid as u32, *pid, push);
        join(&mut lock(&hub.state), gid, *pid, &[], "").unwrap();
        tokens.extend(std::iter::from_fn(|| pushed.try_recv().ok()).find_map(token));
    }
    (hub, gid, tokens)
}

fn token(push: Push) -> Option<String> {
    let Push::Call { protocol, body, .. } = push else {
        return None;
    };
    assert_eq!(protocol, notification::ID);
    let mut reader = crate::nex::stream::Reader::new(&body);
    let event: crate::nex::wire::NotificationEvent =
        crate::nex::wire::Structure::read(&mut reader).unwrap();
    let value = |name: &str| {
        let found = event.map.iter().find(|(key, _)| key == name)?;
        match &found.1 {
            Variant::Text(text) => Some(text.clone()),
            _ => None,
        }
    };
    let (_, path) = value("url")?
        .split_once(":443")
        .map(|(a, b)| (a.len(), b.to_string()))?;
    assert_eq!(room_of(&path), Some(event.param1 as u32));
    assert_eq!(event.r#type, 200000);
    value("token")
}

fn sent(op: u8, to: Option<u16>, payload: &[u8]) -> Message {
    let head = match to {
        None => ((op as u32) << 14).to_be_bytes()[1..].to_vec(),
        Some(node) => (1 << 30 | (op as u32) << 22 | node as u32)
            .to_be_bytes()
            .to_vec(),
    };
    Message::Binary([&head[..], payload].concat().into())
}

impl Game {
    async fn connected(hub: &Arc<Hub>, gid: u32) -> Self {
        let (near, far) = tokio::io::duplex(1 << 16);
        let far = WebSocketStream::from_raw_socket(far, Role::Server, None).await;
        tokio::spawn(serve(far, hub.clone(), gid));
        let ws = WebSocketStream::from_raw_socket(near, Role::Client, None).await;
        let mut game = Self { ws, node: 0 };
        let (op, _, accepted) = game.next().await.unwrap();
        assert_eq!((op, accepted.len()), (op::ACCEPTED, 10));
        game.node = u16::from_be_bytes([accepted[0], accepted[1]]);
        game
    }

    async fn next(&mut self) -> Option<(u8, u16, Vec<u8>)> {
        let Some(Ok(Message::Binary(data))) = self.ws.next().await else {
            return None;
        };
        let head = u32::from_be_bytes([0, data[0], data[1], data[2]]);
        Some((
            (head >> 14) as u8,
            (head >> 3 & 0x7FF) as u16,
            data[3..].to_vec(),
        ))
    }

    async fn send(&mut self, op: u8, to: Option<u16>, payload: &[u8]) {
        self.ws.send(sent(op, to, payload)).await.unwrap();
    }

    async fn login(&mut self, token: &str) -> Option<Vec<u8>> {
        let version = b"2.0.4";
        let mut first = vec![0; 19];
        first[18] = version.len() as u8;
        first.extend(version);
        self.send(op::LOGIN, None, &[&[0][..], &first[1..]].concat())
            .await;
        let token = [token.as_bytes(), b"\0"].concat();
        let parts: Vec<&[u8]> = token.chunks(100).collect();
        for (at, part) in parts.iter().enumerate() {
            let head = 2 | (at + 1 == parts.len()) as u8;
            let part = [&[head, part.len() as u8][..], part].concat();
            self.send(op::LOGIN, None, &part).await;
        }
        let (op, _, answer) = self.next().await?;
        assert_eq!((op, &answer[..4]), (op::LOGIN_RESULT, &[0, 0, 0, 1][..]));
        self.send(op::READY, None, &[]).await;
        let (op, _, nodes) = self.next().await?;
        assert_eq!((op, nodes[0]), (op::NODE_NOTICE, 4));
        Some(nodes[1..129].to_vec())
    }
}

fn call(body: &[u8]) -> Vec<u8> {
    [&[0; 8][..], body].concat()
}

#[tokio::test]
async fn players_of_a_session_meet_on_the_relay_and_pass_calls() {
    let (hub, gid, tokens) = opened(PLUMBER, &[11, 12]);
    let mut one = Game::connected(&hub, gid).await;
    let mut two = Game::connected(&hub, gid).await;
    assert_eq!((one.node, two.node), (1, 2));
    assert_eq!(one.login(&tokens[0]).await.unwrap()[0], 0b0100_0000);
    assert_eq!(two.login(&tokens[1]).await.unwrap()[0], 0b0110_0000);
    let (op, _, joined) = one.next().await.unwrap();
    assert_eq!((op, &joined[..3]), (op::NODE_NOTICE, &[0, 0, 2][..]));

    one.send(33, Some(2), &call(&[7, 8])).await;
    let (op, from, body) = two.next().await.unwrap();
    assert_eq!((op, from, &body[8..]), (33, 1, &[7, 8][..]));
    two.send(38, Some(1025), &call(&[9])).await;
    for game in [&mut one, &mut two] {
        let (op, from, body) = game.next().await.unwrap();
        assert_eq!((op, from, &body[8..]), (38, 2, &[9][..]));
    }
    let add = [&[3][..], &5u64.to_be_bytes(), &[0]].concat();
    for total in [5, 10] {
        one.send(op::ADD_TO_COUNTER, Some(0), &call(&add)).await;
        let (op, from, body) = one.next().await.unwrap();
        assert_eq!((op, from, body[8], body[16]), (op::COUNTER_IS, 0, 3, total));
    }
    one.send(op::PING, None, &[1; 8]).await;
    let (op, _, pong) = one.next().await.unwrap();
    assert_eq!((op, &pong[8..]), (op::PONG, &[1; 8][..]));

    two.send(op::DISCONNECTED, None, &[]).await;
    assert_eq!(two.next().await.unwrap().0, op::DISCONNECTED);
    assert!(two.next().await.is_none());
    let (op, _, gone) = one.next().await.unwrap();
    assert_eq!((op, &gone[..3]), (op::NODE_NOTICE, &[3, 0, 2][..]));
}

#[tokio::test]
async fn only_a_ticket_of_the_session_opens_the_relay() {
    let (hub, gid, tokens) = opened(PLUMBER, &[11, 12]);
    let mut stranger = Game::connected(&hub, gid).await;
    assert!(stranger.login("bm90IGEgdGlja2V0").await.is_none());
    leave(&mut lock(&hub.state), gid, 12, 3008, "");
    let mut late = Game::connected(&hub, gid).await;
    assert!(late.login(&tokens[1]).await.is_none());
    let mut early = Game::connected(&hub, gid).await;
    early.send(33, Some(1), &call(&[1])).await;
    assert!(early.next().await.is_none());
}

#[tokio::test]
async fn a_player_who_leaves_the_session_is_dropped_unless_the_game_stays_on() {
    for (title, stays, first) in [(PLUMBER, false, 0b0100_0000), (BLOCKS, true, 0b1100_0000)] {
        let (hub, gid, tokens) = opened(title, &[11, 12]);
        let mut game = Game::connected(&hub, gid).await;
        assert_eq!(game.login(&tokens[0]).await.unwrap()[0], first);
        leave(&mut lock(&hub.state), gid, 11, 3008, "");
        if stays {
            game.send(op::PING, None, &[1; 8]).await;
        }
        assert_eq!(game.next().await.is_some(), stays);
    }
}

#[test]
fn a_game_without_the_relay_gets_no_ticket() {
    let (_, _, tokens) = opened(1, &[11, 12]);
    assert!(tokens.is_empty());
}
