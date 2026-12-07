use base64::Engine;
use sha1_smol::Sha1;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::protocol::Role;

const GUID: &str = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11";

pub async fn accept<S: AsyncRead + AsyncWrite + Unpin>(
    mut stream: S,
) -> std::io::Result<WebSocketStream<S>> {
    let mut request = Vec::new();
    let mut byte = [0u8; 1];
    while !request.ends_with(b"\r\n\r\n") {
        if request.len() > 8192 || stream.read(&mut byte).await? == 0 {
            return Err(std::io::Error::other("bad WebSocket request"));
        }
        request.push(byte[0]);
    }
    let text = String::from_utf8_lossy(&request);
    let header = |name: &str| {
        text.lines().find_map(|line| {
            let (k, v) = line.split_once(':')?;
            k.trim()
                .eq_ignore_ascii_case(name)
                .then(|| v.trim().to_string())
        })
    };
    let key =
        header("Sec-WebSocket-Key").ok_or_else(|| std::io::Error::other("no WebSocket key"))?;
    let accept = base64::engine::general_purpose::STANDARD
        .encode(Sha1::from(format!("{key}{GUID}")).digest().bytes());
    let protocol = header("Sec-WebSocket-Protocol")
        .filter(|p| p.split(',').any(|p| p.trim() == "NEX"))
        .map(|_| "Sec-WebSocket-Protocol: NEX\r\n")
        .unwrap_or("");
    let response = format!(
        "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {accept}\r\n{protocol}\r\n"
    );
    stream.write_all(response.as_bytes()).await?;
    Ok(WebSocketStream::from_raw_socket(stream, Role::Server, None).await)
}
