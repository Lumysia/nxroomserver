mod packet;
mod rooms;
#[cfg(test)]
mod tests;

use std::sync::Arc;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use log::info;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::sync::mpsc;
use tokio::time::{Instant, sleep_until};
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::{Error, Message};

use crate::server::Hub;
use crate::sync::lock;
pub use rooms::{Relay, Rooms, room_of};

const QUEUE: usize = 1024;
const LOGIN_TIME: Duration = Duration::from_secs(10);
const SILENCE: Duration = Duration::from_secs(90);

pub async fn serve<S: AsyncRead + AsyncWrite + Unpin>(
    ws: WebSocketStream<S>,
    hub: Arc<Hub>,
    gid: u32,
) -> Result<(), Error> {
    let (out, mut queue) = mpsc::channel(QUEUE);
    let Some(node) = lock(&hub.state).eagle.enter(gid, out) else {
        info!("a game asked the relay for session {gid}, which is not open");
        return Ok(());
    };
    let (mut sink, mut source) = ws.split();
    let mut deadline = Instant::now() + LOGIN_TIME;
    let result = loop {
        tokio::select! {
            packet = queue.recv() => match packet {
                Some(packet) => {
                    if let Err(error) = sink.send(Message::Binary(packet.into())).await {
                        break Err(error);
                    }
                }
                None => break sink.close().await,
            },
            frame = source.next() => {
                let data = match frame {
                    Some(Ok(Message::Binary(data))) => data,
                    Some(Ok(Message::Close(_))) | None => break Ok(()),
                    Some(Ok(_)) => continue,
                    Some(Err(error)) => break Err(error),
                };
                let eagle = &mut lock(&hub.state).eagle;
                if eagle.receive(gid, node, &data).is_none() {
                    eagle.exit(gid, node);
                } else if eagle.is_ready(gid, node) {
                    deadline = Instant::now() + SILENCE;
                }
            }
            _ = sleep_until(deadline) => break sink.close().await,
        }
    };
    lock(&hub.state).eagle.exit(gid, node);
    info!("node {node} left the relay of session {gid}");
    result
}
