pub mod call;
pub mod described;
pub mod kept;
pub mod meeting;
pub mod proto;
mod replies;
mod rpc;
pub mod services;
pub mod titles;
pub mod token;
pub mod values;

use std::net::SocketAddr;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use hyper_util::rt::{TokioExecutor, TokioIo, TokioTimer};
use hyper_util::service::TowerToHyperService;
use log::{debug, info};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::sync::broadcast;

pub use call::Caller;
pub use services::State;
pub use titles::{Title, Titles};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    Session(String),
    Ticket(String),
    Presence(String),
    Friends,
    Message(String),
    Document(String),
    Store(&'static str),
    Records,
}

pub struct Npln {
    pub signer: token::Signer,
    pub titles: Titles,
    pub described: Vec<crate::blocks::Described>,
    pub room_title: u64,
    pub host: String,
    pub port: u16,
    pub ice: (String, u16),
    pub ice_secret: Vec<u8>,
    pub keeper: Arc<crate::kept::Keeper>,
    pub own_only: crate::scores::OwnOnly,
    pub files: Arc<crate::plain::Files>,
    pub http: crate::blocks::http::Services,
    pub(crate) rpc_log: rpc::Log,
    state: Mutex<State>,
    events: broadcast::Sender<Event>,
}

impl Npln {
    pub fn new(
        room_title: u64,
        server: (&str, u16),
        ice: (&str, u16),
        ice_secret: &[u8],
    ) -> Arc<Self> {
        Arc::new(Self {
            signer: token::Signer::new(),
            titles: Titles::bundled(),
            described: described::bundled(),
            room_title,
            host: server.0.to_string(),
            port: server.1,
            ice: (ice.0.to_string(), ice.1),
            ice_secret: ice_secret.to_vec(),
            keeper: Arc::default(),
            own_only: Default::default(),
            files: Arc::default(),
            http: crate::blocks::http::Services::bundled(),
            rpc_log: rpc::Log::default(),
            state: Mutex::new(State::default()),
            events: broadcast::channel(4096).0,
        })
    }

    pub fn state(&self) -> MutexGuard<'_, State> {
        crate::sync::lock(&self.state)
    }

    pub fn emit(&self, event: Event) {
        let _ = self.events.send(event);
    }

    pub fn subscribe(&self) -> broadcast::Receiver<Event> {
        self.events.subscribe()
    }

    pub fn title_for(&self, tenant: &str) -> &Title {
        self.titles.for_tenant(tenant, self.room_title)
    }
}

pub fn now() -> SystemTime {
    SystemTime::now()
}

pub fn unix(time: SystemTime) -> i64 {
    time.duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

pub fn timestamp(time: SystemTime) -> prost_types::Timestamp {
    let since = time.duration_since(UNIX_EPOCH).unwrap_or_default();
    prost_types::Timestamp {
        seconds: since.as_secs() as i64,
        nanos: since.subsec_nanos() as i32,
    }
}

pub fn duration(d: Duration) -> prost_types::Duration {
    prost_types::Duration {
        seconds: d.as_secs() as i64,
        nanos: d.subsec_nanos() as i32,
    }
}

pub async fn serve<S>(stream: S, peer: SocketAddr, npln: Arc<Npln>)
where
    S: AsyncRead + AsyncWrite + Send + Unpin + 'static,
{
    info!("NPLN client connected from {peer}");
    let service = call::Logged::new(
        described::Router::new(services::routes(&npln), npln.clone()),
        npln.clone(),
    );
    let result = hyper::server::conn::http2::Builder::new(TokioExecutor::new())
        .timer(TokioTimer::new())
        .keep_alive_interval(Some(Duration::from_secs(30)))
        .serve_connection(TokioIo::new(stream), TowerToHyperService::new(service))
        .await;
    match result {
        Ok(()) => info!("NPLN client from {peer} left"),
        Err(e) => debug!("NPLN connection from {peer} ended: {e}"),
    }
}
