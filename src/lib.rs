pub mod ffi;
pub mod natcheck;
pub mod nex;
pub mod server;
pub mod services;
pub mod titles;
pub mod tls;
mod websocket;

use std::net::SocketAddr;

pub async fn start(
    listen: SocketAddr,
    title: &'static titles::Title,
) -> std::io::Result<SocketAddr> {
    let listener = tokio::net::TcpListener::bind(listen).await?;
    let local = listener.local_addr()?;
    let acceptor = tls::acceptor().map_err(std::io::Error::other)?;
    let hub = server::Hub::new(title);
    tokio::spawn(server::serve(listener, hub, acceptor));
    log::info!("serving {} on {local}", title.name);
    Ok(local)
}
