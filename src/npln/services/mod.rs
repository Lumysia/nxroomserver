pub mod auth;
pub mod friends;
pub mod gamesync;
pub mod globalcounter;
pub mod hydro;
pub mod leaderboard;
pub mod maintenance;
pub mod matchmaking;
pub mod messaging;
pub mod presence;
pub mod ugcstore;

use std::collections::BTreeSet;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use tokio::sync::{broadcast, mpsc};
use tokio_stream::wrappers::ReceiverStream;
use tonic::Status;
use tonic::service::Routes;

use super::proto::nn::npln;
use super::{Event, Npln};

pub type Stream<T> = Pin<Box<dyn tokio_stream::Stream<Item = Result<T, Status>> + Send>>;
pub type Reply<T> = Result<tonic::Response<T>, Status>;

pub const KEEP_ALIVE: Duration = Duration::from_secs(30);

#[derive(Default)]
pub struct State {
    pub users: auth::Users,
    pub presence: presence::Presences,
    pub sessions: matchmaking::Sessions,
    pub gamesync: gamesync::Store,
    pub messages: messaging::Mailboxes,
    pub hydro: hydro::Contents,
    pub ugc: ugcstore::Store,
    pub leaderboards: leaderboard::Boards,
    pub counters: globalcounter::Counters,
    pub timber: crate::titles::scarlet_violet::Timber,
}

impl State {
    pub fn matched_accounts(&self) -> BTreeSet<u64> {
        self.sessions
            .rooms
            .values()
            .map(|room| {
                room.members
                    .iter()
                    .filter_map(|m| self.users.get(super::call::user_id_of(&m.user)))
                    .collect::<Vec<_>>()
            })
            .filter(|players| players.iter().map(|p| p.pid).collect::<BTreeSet<_>>().len() > 1)
            .flatten()
            .filter_map(|p| u64::from_str_radix(&p.nsa, 16).ok())
            .collect()
    }
}

pub fn stream<T, F, Fut>(produce: F) -> Stream<T>
where
    T: Send + 'static,
    F: FnOnce(mpsc::Sender<Result<T, Status>>) -> Fut,
    Fut: Future<Output = ()> + Send + 'static,
{
    let (tx, rx) = mpsc::channel(64);
    tokio::spawn(produce(tx));
    Box::pin(ReceiverStream::new(rx))
}

pub async fn next_event(events: &mut broadcast::Receiver<Event>, wait: Duration) -> Option<Event> {
    match tokio::time::timeout(wait, events.recv()).await {
        Ok(Ok(event)) => Some(event),
        Ok(Err(broadcast::error::RecvError::Lagged(_))) => Some(Event::Friends),
        Ok(Err(broadcast::error::RecvError::Closed)) | Err(_) => None,
    }
}

pub fn ok<T: super::rpc::Summary>(value: T) -> Reply<T> {
    super::rpc::response(&value);
    Ok(tonic::Response::new(value))
}

pub fn routes(npln: &Arc<Npln>) -> Routes {
    let mut routes = Routes::builder();
    routes
        .add_service(npln::auth::v1::auth_server::AuthServer::new(auth::AuthService(npln.clone())))
        .add_service(npln::auth::v1::user_service_server::UserServiceServer::new(auth::UserService(npln.clone())))
        .add_service(npln::friends::v1::friends_server::FriendsServer::new(friends::FriendsService(npln.clone())))
        .add_service(npln::friends::v1::presence_service_server::PresenceServiceServer::new(presence::PresenceService(npln.clone())))
        .add_service(npln::gamesync::v1::gamesync_server::GamesyncServer::new(gamesync::GamesyncService(npln.clone())))
        .add_service(npln::globalcounter::v1::global_counter_service_server::GlobalCounterServiceServer::new(globalcounter::CounterService(npln.clone())))
        .add_service(npln::hydro::v1::datastore_server::DatastoreServer::new(hydro::DatastoreService(npln.clone())))
        .add_service(npln::leaderboard::v1::leaderboard_service_server::LeaderboardServiceServer::new(leaderboard::LeaderboardService(npln.clone())))
        .add_service(npln::maintenance::v1::maintenance_schedule_service_server::MaintenanceScheduleServiceServer::new(maintenance::MaintenanceService))
        .add_service(npln::matchmaking::v1::game_session_service_server::GameSessionServiceServer::new(matchmaking::GameSessionService(npln.clone())))
        .add_service(npln::matchmaking::v1::matchmaker_server::MatchmakerServer::new(matchmaking::MatchmakerService(npln.clone())))
        .add_service(npln::messaging::v1::messaging_server::MessagingServer::new(messaging::MessagingService(npln.clone())))
        .add_service(npln::ugcstore::v1::ugcstore_server::UgcstoreServer::new(ugcstore::UgcstoreService(npln.clone())))
        .add_service(npln::ugcstore::v1::screening_server::ScreeningServer::new(ugcstore::ScreeningService(npln.clone())))
        .add_service(npln::timber::v1::competition_service_server::CompetitionServiceServer::new(crate::titles::scarlet_violet::CompetitionService(npln.clone())))
        .add_service(npln::timber::v1::trade_box_service_server::TradeBoxServiceServer::new(crate::titles::scarlet_violet::TradeBoxService(npln.clone())));
    routes.routes()
}
