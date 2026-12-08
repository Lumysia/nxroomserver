use base64::Engine;
use sha1_smol::Sha1;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::protocol::Role;

const GUID: &str = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11";

pub async fn accept<S: AsyncRead + AsyncWrite + Unpin>(
    mut stream: S,
    npln: &crate::npln::Npln,
) -> std::io::Result<Option<WebSocketStream<S>>> {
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
        let mut parts = line.split(' ');
        let (method, path) = (parts.next().unwrap_or(""), parts.next().unwrap_or(""));
        if let Some(token) = path.strip_prefix(crate::npln::services::ugcstore::ATTACHMENT_PATH) {
            let length = header("Content-Length")
                .and_then(|l| l.parse::<usize>().ok())
                .unwrap_or(0);
            let reply = match (method, token.strip_prefix("upload/")) {
                ("PUT" | "POST", Some(upload)) if length <= 64 << 20 => {
                    let mut body = vec![0; length];
                    stream.read_exact(&mut body).await?;
                    let mime = header("Content-Type").unwrap_or_default();
                    if npln.upload(upload, &mime, body) {
                        (200, String::new(), Vec::new())
                    } else {
                        (404, String::new(), Vec::new())
                    }
                }
                ("GET", None) => match npln.attachment(token) {
                    Some((mime, body)) => (200, mime, body),
                    None => (404, String::new(), Vec::new()),
                },
                _ => (405, String::new(), Vec::new()),
            };
            let (code, mime, body) = reply;
            let mime = if mime.is_empty() {
                "application/octet-stream".to_string()
            } else {
                mime
            };
            let head = format!(
                "HTTP/1.1 {code} {}\r\nContent-Type: {mime}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                if code == 200 { "OK" } else { "Error" },
                body.len()
            );
            stream.write_all(head.as_bytes()).await?;
            stream.write_all(&body).await?;
            stream.shutdown().await.ok();
            log::info!("NPLN attachment {method} {path} -> {code}");
            return Ok(None);
        }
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
    Ok(Some(
        WebSocketStream::from_raw_socket(stream, Role::Server, None).await,
    ))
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
        let npln = crate::npln::Npln::new(0, ("127.0.0.1", 443), ("127.0.0.1", 3478), b"k");
        let err = accept(server, &npln).await.err().unwrap().to_string();
        assert!(
            err.contains("POST /v1/Game/Foo") && err.contains("api-lp1.znc"),
            "{err}"
        );
        let mut reply = String::new();
        client.read_to_string(&mut reply).await.unwrap();
        assert!(reply.starts_with("HTTP/1.1 503"), "{reply}");
    }
}
