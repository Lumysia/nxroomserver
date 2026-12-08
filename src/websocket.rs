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
    let Some(key) = header("Sec-WebSocket-Key") else {
        let line = text.lines().next().unwrap_or("").to_string();
        let host = header("Host").unwrap_or_default();
        stream
            .write_all(b"HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
            .await?;
        stream.shutdown().await.ok();
        return Err(std::io::Error::other(format!(
            "plain HTTP \"{line}\" for {host}, answered 503"
        )));
    };
    let accept = base64::engine::general_purpose::STANDARD
        .encode(Sha1::from(format!("{key}{GUID}")).digest().bytes());
    let protocol = header("Sec-WebSocket-Protocol")
        .filter(|p| p.split(',').any(|p| p.trim() == "NEX"))
        .map(|_| "Sec-WebSocket-Protocol: NEX\r\n")
        .unwrap_or("");
    let response = format!(
        "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-Websocket-Accept: {accept}\r\n{protocol}\r\n"
    );
    stream.write_all(response.as_bytes()).await?;
    Ok(WebSocketStream::from_raw_socket(stream, Role::Server, None).await)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn plain_http_gets_503() {
        let (mut client, server) = tokio::io::duplex(4096);
        client
            .write_all(b"POST /v1/Game/Foo HTTP/1.1\r\nHost: api-lp1.znc.srv.nintendo.net\r\n\r\n")
            .await
            .unwrap();
        let err = accept(server).await.err().unwrap().to_string();
        assert!(
            err.contains("POST /v1/Game/Foo") && err.contains("api-lp1.znc"),
            "{err}"
        );
        let mut reply = String::new();
        client.read_to_string(&mut reply).await.unwrap();
        assert!(reply.starts_with("HTTP/1.1 503"), "{reply}");
    }
}
