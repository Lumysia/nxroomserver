pub mod blocks;
mod calls;
pub mod eagle;
mod ffi;
pub mod kept;
pub mod natcheck;
pub mod nex;
pub mod npln;
mod placeholder;
mod plain;
mod replay;
pub mod scores;
pub mod server;
pub mod services;
pub mod stun;
mod sync;
pub mod titles;
pub mod tls;
mod validation;
mod websocket;

use std::collections::BTreeSet;
use std::net::SocketAddr;
use std::sync::Arc;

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

pub struct Server {
    pub address: SocketAddr,
    hub: Arc<server::Hub>,
}

impl Server {
    /// The accounts (the id token's `sub`) of players who share a NEX session or an NPLN game
    /// session with another player.
    pub fn matched(&self) -> BTreeSet<u64> {
        self.hub.matched()
    }

    /// The records of players that outlive the room, each change once from the start on, under
    /// the account (the id token's `sub`) that owns it. The first call gets them, later ones none.
    pub fn kept(&self) -> Option<tokio::sync::mpsc::UnboundedReceiver<kept::Record>> {
        self.hub.npln.keeper.changes()
    }

    /// Gives the server a record kept from an earlier room; false for a key or value it can't
    /// read. A record given here is not told back through `kept`.
    pub fn keep(&self, record: &kept::Record) -> bool {
        self.hub.keep(record)
    }

    /// Whether the game of `account` (the id token's `sub`) is shown only its own scores on
    /// every board; the others in the room still see all of them.
    pub fn show_own_scores_only(&self, account: u64, own_only: bool) {
        self.hub.npln.own_only.set(account, own_only);
    }

    /// Who the friends of `account` are, by their accounts (the id token's `sub`). A NEX DataStore
    /// search for friends' objects then finds only theirs; until it is told, it finds everyone's.
    pub fn set_friends(&self, account: u64, friends: impl IntoIterator<Item = u64>) {
        let friends = friends.into_iter().collect();
        let mut state = sync::lock(&self.hub.state);
        state.friends.insert(account, friends);
    }
}

pub async fn start(listen: SocketAddr, title_id: u64) -> std::io::Result<Server> {
    start_with(listen, title_id, Endpoints::default()).await
}

pub async fn start_with(
    listen: SocketAddr,
    title_id: u64,
    endpoints: Endpoints,
) -> std::io::Result<Server> {
    let listener = tokio::net::TcpListener::bind(listen).await?;
    let local = listener.local_addr()?;
    let acceptor = tls::acceptor().map_err(std::io::Error::other)?;
    let npln = npln::Npln::new(
        title_id,
        (&endpoints.server.0, endpoints.server.1),
        (&endpoints.ice.0, endpoints.ice.1),
        stun::SECRET,
    );
    let npln_title = npln.title_for("").name.clone();
    let hub = server::Hub::new(npln);
    tokio::spawn(server::serve(listener, hub.clone(), acceptor));
    log::info!("serving {title_id:016x} (NEX) and {npln_title} (NPLN) on {local}");
    Ok(Server {
        address: local,
        hub,
    })
}
