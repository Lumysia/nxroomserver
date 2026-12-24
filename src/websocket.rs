use base64::Engine;
use sha1_smol::Sha1;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::protocol::Role;

const GUID: &str = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11";

pub async fn accept<S: AsyncRead + AsyncWrite + Unpin>(
    mut stream: S,
    npln: &crate::npln::Npln,
) -> std::io::Result<Option<(String, WebSocketStream<S>)>> {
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
    let line = text.lines().next().unwrap_or("").to_string();
    let mut parts = line.split(' ');
    let (method, path) = (parts.next().unwrap_or(""), parts.next().unwrap_or(""));
    let Some(key) = header("Sec-WebSocket-Key") else {
        let host = header("Host")
            .and_then(|host| host.split(':').next().map(str::to_string))
            .unwrap_or_default();
        let length = header("Content-Length")
            .and_then(|l| l.parse::<usize>().ok())
            .unwrap_or(0);
        let mut body = vec![0; length.min(crate::plain::BODY_LIMIT)];
        if length <= crate::plain::BODY_LIMIT {
            stream.read_exact(&mut body).await?;
        }
        let headers = text
            .lines()
            .skip(1)
            .filter_map(|line| line.split_once(':'))
            .map(|(name, value)| (name.trim().to_ascii_lowercase(), value.trim().to_string()))
            .collect();
        let request = crate::plain::Request {
            host: host.clone(),
            method: method.to_string(),
            path: path.to_string(),
            headers,
            content_type: header("Content-Type").unwrap_or_default(),
            body,
        };
        let reply = (length <= crate::plain::BODY_LIMIT)
            .then(|| crate::plain::answer(npln, request))
            .flatten();
        let Some(reply) = reply else {
            stream
                .write_all(b"HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                .await?;
            stream.shutdown().await.ok();
            return Err(std::io::Error::other(format!(
                "plain HTTP \"{line}\" for {host}, answered 503"
            )));
        };
        let head = format!(
            "HTTP/1.1 {} {}\r\nContent-Type: {}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            reply.code,
            if reply.code == 200 { "OK" } else { "Error" },
            reply.mime(),
            reply.body.len()
        );
        stream.write_all(head.as_bytes()).await?;
        stream.write_all(&reply.body).await?;
        stream.shutdown().await.ok();
        log::info!("plain HTTP {method} {path} -> {}", reply.code);
        return Ok(None);
    };
    let accept = base64::engine::general_purpose::STANDARD
        .encode(Sha1::from(format!("{key}{GUID}")).digest().bytes());
    let protocol = header("Sec-WebSocket-Protocol")
        .and_then(|offered| {
            let offered: Vec<&str> = offered.split(',').map(str::trim).collect();
            let wanted = offered.iter().find(|p| **p == "NEX").or(offered.first())?;
            Some(format!("Sec-WebSocket-Protocol: {wanted}\r\n"))
        })
        .unwrap_or_default();
    let response = format!(
        "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-Websocket-Accept: {accept}\r\n{protocol}\r\n"
    );
    stream.write_all(response.as_bytes()).await?;
    let ws = WebSocketStream::from_raw_socket(stream, Role::Server, None).await;
    Ok(Some((path.to_string(), ws)))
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
