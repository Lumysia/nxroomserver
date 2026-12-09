pub mod ffi;
pub mod natcheck;
pub mod nex;
pub mod npln;
pub mod server;
pub mod services;
pub mod stun;
mod sync;
pub mod titles;
pub mod tls;
mod websocket;

use std::net::SocketAddr;

pub struct Endpoints {
    pub server: (String, u16),
    pub ice: (String, u16),
}

impl Default for Endpoints {
    fn default() -> Self {
        Self {
            server: ("gamesync.lp1.npln.srv.nintendo.net".into(), 443),
            ice: ("10.13.255.253".into(), stun::PORT),
        }
    }
}

pub async fn start(
    listen: SocketAddr,
    title: &'static titles::Title,
) -> std::io::Result<SocketAddr> {
    start_with(listen, title, Endpoints::default()).await
}

pub async fn start_with(
    listen: SocketAddr,
    title: &'static titles::Title,
    endpoints: Endpoints,
) -> std::io::Result<SocketAddr> {
    let listener = tokio::net::TcpListener::bind(listen).await?;
    let local = listener.local_addr()?;
    let acceptor = tls::acceptor().map_err(std::io::Error::other)?;
    let npln = npln::Npln::new(
        title.title_id,
        (&endpoints.server.0, endpoints.server.1),
        (&endpoints.ice.0, endpoints.ice.1),
        stun::SECRET,
    );
    let npln_title = npln.title_for("").name.clone();
    let hub = server::Hub::new(title, npln);
    tokio::spawn(server::serve(listener, hub, acceptor));
    log::info!(
        "serving {} (NEX) and {npln_title} (NPLN) on {local}",
        title.name
    );
    Ok(local)
}
