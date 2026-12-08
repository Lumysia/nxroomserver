use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use log::info;
use serde_json::json;
use tonic::{Request, Status};

use super::super::call::{Caller, last, new_id, page, user_id_of};
use super::super::proto::nn::npln::common::MapValue;
use super::super::proto::nn::npln::matchmaking::v1::{
    self as pb, GameSession, GameSessionCreationTicket, GameSessionShortAlias, MatchedUserSession,
    MatchmakingTicket, UserDefinition, UserSession, game_session,
    game_session_creation_ticket as creation, matchmaking_ticket as ticket, user_session,
};
use super::super::{Event, Npln, duration, now, timestamp, unix, values};
use super::auth::TOKEN_LIFE;
use super::{Reply, Stream, next_event, ok, stream};

pub const DEFAULT_CAPACITY: i32 = 4;
const ALIAS_LIFE: Duration = Duration::from_secs(60 * 60);
const CODE_LETTERS: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXY";

pub struct Room {
    pub session: GameSession,
    pub members: Vec<UserSession>,
    pub config: String,
    pub matched: bool,
}

impl Room {
    pub fn view(&self) -> GameSession {
        let mut session = self.session.clone();
        session.user_sessions = self.members.clone();
        session.current_participant_count = self.members.len() as i32;
        session
    }

    pub fn vacancy(&self) -> i32 {
        self.session.max_participant_count - self.members.len() as i32
    }

    pub fn host(&self) -> Option<&str> {
        self.members.first().map(|m| user_id_of(&m.user))
    }

    pub fn has(&self, user: &str) -> bool {
        self.members.iter().any(|m| user_id_of(&m.user) == user)
    }
}

pub struct Ticket {
    pub ticket: MatchmakingTicket,
    pub owner: String,
    pub created: SystemTime,
}

#[derive(Default)]
pub struct Sessions {
    pub rooms: BTreeMap<String, Room>,
    pub creations: HashMap<String, GameSessionCreationTicket>,
    pub tickets: BTreeMap<String, Ticket>,
    pub aliases: HashMap<String, (String, SystemTime)>,
}

impl Sessions {
    pub fn room_of_user_session(&self, name: &str) -> Option<(&String, &Room)> {
        self.rooms
            .iter()
            .find(|(_, r)| r.members.iter().any(|m| m.name == name))
    }

    pub fn leave(&mut self, gsid: &str, user: &str) -> bool {
        let Some(room) = self.rooms.get_mut(gsid) else {
            return false;
        };
        let was_host = room.host() == Some(user);
        room.members.retain(|m| user_id_of(&m.user) != user);
        if room.members.is_empty() || (was_host && !room.matched) {
            self.rooms.remove(gsid);
            self.aliases.retain(|_, (gs, _)| last(gs) != gsid);
        }
        true
    }
}

pub fn capacity_of(config: &str) -> Option<i32> {
    let name = last(config);
    let digits: String = name
        .chars()
        .rev()
        .take_while(char::is_ascii_digit)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    if let Ok(n) = digits.parse::<i32>()
        && (2..=32).contains(&n)
    {
        return Some(n);
    }
    let lower = name.to_ascii_lowercase();
    let before = &lower[..lower.find("player")?];
    let digits = &before[before.trim_end_matches(|c: char| c.is_ascii_digit()).len()..];
    digits.parse::<i32>().ok().filter(|n| (2..=32).contains(n))
}

impl Npln {
    fn session_token(
        &self,
        caller: &Caller,
        user: &UserDefinition,
        gs_name: &str,
        user_session: &str,
    ) -> String {
        let now = unix(now());
        let lat: serde_json::Map<String, serde_json::Value> = user
            .latency_data
            .iter()
            .flat_map(|l| l.latencies.iter())
            .map(|(k, d)| {
                (
                    k.clone(),
                    json!({"nanos": d.seconds * 1_000_000_000 + d.nanos as i64}),
                )
            })
            .collect();
        let uid = user_id_of(&user.user).to_string();
        self.signer.sign(
            None,
            &json!({
                "iss": "gss", "sub": uid, "iat": now, "exp": now + TOKEN_LIFE.as_secs() as i64,
                "gamesync": {
                    "attr": values::typed_json(user.attributes.as_ref()), "gsid": last(gs_name),
                    "ltcy": json!({"latencies": lat}).to_string(), "team": user.team,
                    "tid": caller.tenant_id(), "typ": 1, "uid": uid, "usid": last(user_session),
                },
            }),
        )
    }

    fn matched(
        &self,
        caller: &Caller,
        user: UserDefinition,
        gs_name: &str,
        user_session: &str,
    ) -> MatchedUserSession {
        MatchedUserSession {
            matchmaking_id_token: self.session_token(caller, &user, gs_name, user_session),
            user_session: user_session.to_string(),
            user_definition: Some(user),
        }
    }

    fn definition(caller: &Caller, me: &str, given: Option<&UserDefinition>) -> UserDefinition {
        let mut user = given.cloned().unwrap_or_default();
        user.user = if user.user.is_empty() {
            caller.user_name(me)
        } else {
            caller.resolve(&user.user)
        };
        user
    }

    fn new_room(
        &self,
        caller: &Caller,
        config: &str,
        requested: Option<&GameSession>,
        matched: bool,
    ) -> Room {
        let gsid = new_id();
        let name = caller.named("gameSessions", &gsid);
        let mut session = requested.cloned().unwrap_or_default();
        session.user_sessions.clear();
        session.name = name;
        if session.max_participant_count <= 0 {
            session.max_participant_count = capacity_of(config).unwrap_or(DEFAULT_CAPACITY);
        }
        session.can_participate = true;
        session.state = game_session::State::Active as i32;
        session.host = self.host.clone();
        session.port = self.port as i32;
        session.create_time = Some(timestamp(now()));
        if requested.is_none() {
            session.is_public = true;
        }
        Room {
            session,
            members: Vec::new(),
            config: config.to_string(),
            matched,
        }
    }

    fn admit(room: &mut Room, user: &UserDefinition) -> String {
        if let Some(existing) = room.members.iter_mut().find(|m| m.user == user.user) {
            existing.attributes = user.attributes.clone();
            return existing.name.clone();
        }
        let name = format!("{}/userSessions/{}", room.session.name, new_id());
        room.members.push(UserSession {
            name: name.clone(),
            user: user.user.clone(),
            latency_data: user.latency_data.clone(),
            create_time: Some(timestamp(now())),
            state: user_session::State::Active as i32,
            team: user.team.clone(),
            attributes: user.attributes.clone(),
        });
        name
    }

    fn config_name(caller: &Caller, config: &str) -> String {
        if config.is_empty() {
            String::new()
        } else {
            caller.named("matchmakingConfigs", last(config))
        }
    }

    fn try_match(&self, caller: &Caller) {
        let mut changed = Vec::new();
        {
            let mut state = self.state();
            let sessions = &mut state.sessions;
            let searching: Vec<String> = sessions
                .tickets
                .iter()
                .filter(|(_, t)| t.ticket.state == ticket::State::Searching as i32)
                .map(|(k, _)| k.clone())
                .collect();
            for id in searching {
                let Some(t) = sessions.tickets.get(&id) else {
                    continue;
                };
                if t.ticket.state != ticket::State::Searching as i32 {
                    continue;
                }
                let config = t.ticket.matchmaking_config.clone();
                let attrs = t
                    .ticket
                    .user_definitions
                    .first()
                    .and_then(|u| u.attributes.clone());
                let users = t.ticket.user_definitions.clone();
                let backfill = t
                    .ticket
                    .backfill
                    .as_ref()
                    .map(|b| last(&b.game_session).to_string())
                    .filter(|b| !b.is_empty());
                let open = backfill
                    .filter(|gs| sessions.rooms.contains_key(gs))
                    .or_else(|| {
                        sessions
                            .rooms
                            .iter()
                            .find(|(_, r)| {
                                r.matched
                                    && r.config == config
                                    && r.session.can_participate
                                    && r.vacancy() >= users.len() as i32
                                    && values::agree(
                                        attrs.as_ref(),
                                        r.members.first().and_then(|m| m.attributes.as_ref()),
                                    )
                            })
                            .map(|(k, _)| k.clone())
                    });
                let partners: Vec<String> = if open.is_some() {
                    Vec::new()
                } else {
                    sessions
                        .tickets
                        .iter()
                        .filter(|(k, o)| {
                            **k != id
                                && o.ticket.state == ticket::State::Searching as i32
                                && o.ticket.matchmaking_config == config
                                && o.ticket.backfill.is_none()
                                && values::agree(
                                    attrs.as_ref(),
                                    o.ticket
                                        .user_definitions
                                        .first()
                                        .and_then(|u| u.attributes.as_ref()),
                                )
                        })
                        .map(|(k, _)| k.clone())
                        .collect()
                };
                let gsid = match open {
                    Some(gsid) => gsid,
                    None if !partners.is_empty() => {
                        let room = self.new_room(caller, &config, None, true);
                        let gsid = last(&room.session.name).to_string();
                        sessions.rooms.insert(gsid.clone(), room);
                        gsid
                    }
                    None => continue,
                };
                let mut group = vec![id.clone()];
                group.extend(partners);
                group.sort_by_key(|k| sessions.tickets.get(k).map(|t| t.created));
                for key in group {
                    let Some(room) = sessions.rooms.get_mut(&gsid) else {
                        break;
                    };
                    let Some(t) = sessions.tickets.get_mut(&key) else {
                        continue;
                    };
                    if room.vacancy() < t.ticket.user_definitions.len().max(1) as i32 {
                        continue;
                    }
                    let mut matched = Vec::new();
                    for user in t.ticket.user_definitions.clone() {
                        let us = Self::admit(room, &user);
                        matched.push(self.matched(caller, user, &room.session.name, &us));
                    }
                    t.ticket.matched_user_sessions = matched;
                    t.ticket.state = ticket::State::Succeeded as i32;
                    changed.push(t.ticket.name.clone());
                }
                if let Some(room) = sessions.rooms.get(&gsid) {
                    let view = room.view();
                    for name in &changed {
                        if let Some(t) = sessions.tickets.get_mut(last(name)) {
                            t.ticket.game_session = Some(view.clone());
                        }
                    }
                    changed.push(room.session.name.clone());
                }
            }
        }
        for name in changed {
            if name.contains("/gameSessions/") {
                self.emit(Event::Session(last(&name).to_string()));
            } else {
                self.emit(Event::Ticket(last(&name).to_string()));
            }
        }
    }
}

pub struct GameSessionService(pub Arc<Npln>);

#[tonic::async_trait]
impl pb::game_session_service_server::GameSessionService for GameSessionService {
    async fn create_game_session_creation_ticket(
        &self,
        request: Request<pb::CreateGameSessionCreationTicketRequest>,
    ) -> Reply<GameSessionCreationTicket> {
        let caller = Caller::of(&self.0, &request)?;
        let me = caller.user_id()?.to_string();
        let input = request
            .into_inner()
            .game_session_creation_ticket
            .unwrap_or_default();
        let config = Npln::config_name(&caller, &input.matchmaking_config);
        let host = Npln::definition(&caller, &me, input.user_definitions.first());
        let mut room = self
            .0
            .new_room(&caller, &config, input.game_session.as_ref(), false);
        let mut users = vec![host];
        users.extend(
            input
                .user_definitions
                .iter()
                .skip(1)
                .map(|u| Npln::definition(&caller, &me, Some(u))),
        );
        let matched: Vec<MatchedUserSession> = users
            .into_iter()
            .map(|u| {
                let us = Npln::admit(&mut room, &u);
                self.0.matched(&caller, u, &room.session.name, &us)
            })
            .collect();
        let gsid = last(&room.session.name).to_string();
        let ticket_name = caller.named("gameSessionCreationTickets", &new_id());
        let done = GameSessionCreationTicket {
            name: ticket_name.clone(),
            matchmaking_config: config.clone(),
            user_definitions: matched
                .iter()
                .filter_map(|m| m.user_definition.clone())
                .collect(),
            state: creation::State::Succeeded as i32,
            matched_user_sessions: matched,
            game_session: Some(room.view()),
        };
        info!(
            "NPLN {me} hosts game session {gsid} ({config}, {} places)",
            room.session.max_participant_count
        );
        let pending = GameSessionCreationTicket {
            state: creation::State::Pending as i32,
            matched_user_sessions: Vec::new(),
            game_session: input.game_session.map(|g| GameSession {
                properties: g.properties,
                ..GameSession::default()
            }),
            ..done.clone()
        };
        {
            let mut state = self.0.state();
            let stale: Vec<String> = state
                .sessions
                .rooms
                .iter()
                .filter(|(_, r)| !r.matched && r.host() == Some(me.as_str()))
                .map(|(k, _)| k.clone())
                .collect();
            for old in stale {
                state.sessions.rooms.remove(&old);
            }
            state.sessions.rooms.insert(gsid.clone(), room);
            state
                .sessions
                .creations
                .insert(last(&ticket_name).to_string(), done);
        }
        self.0.emit(Event::Session(gsid));
        ok(pending)
    }

    type TrackGameSessionCreationTicketStream = Stream<GameSessionCreationTicket>;

    async fn track_game_session_creation_ticket(
        &self,
        request: Request<pb::TrackGameSessionCreationTicketRequest>,
    ) -> Reply<Self::TrackGameSessionCreationTicketStream> {
        Caller::of(&self.0, &request)?.user_id()?;
        let id = last(&request.get_ref().name).to_string();
        let found = self.0.state().sessions.creations.get(&id).cloned();
        let name = request.get_ref().name.clone();
        ok(stream(move |tx| async move {
            let Some(done) = found else {
                let _ = tx
                    .send(Ok(GameSessionCreationTicket {
                        name,
                        state: creation::State::Failed as i32,
                        ..Default::default()
                    }))
                    .await;
                return;
            };
            let pending = GameSessionCreationTicket {
                state: creation::State::Pending as i32,
                matched_user_sessions: Vec::new(),
                game_session: None,
                ..done.clone()
            };
            if tx.send(Ok(pending)).await.is_ok() {
                tokio::time::sleep(Duration::from_millis(200)).await;
                let _ = tx.send(Ok(done)).await;
            }
        }))
    }

    async fn cancel_game_session_creation_ticket(
        &self,
        request: Request<pb::CancelGameSessionCreationTicketRequest>,
    ) -> Reply<()> {
        Caller::of(&self.0, &request)?.user_id()?;
        let id = last(&request.get_ref().name).to_string();
        let gsid = {
            let mut state = self.0.state();
            let gsid = state
                .sessions
                .creations
                .remove(&id)
                .and_then(|t| t.game_session)
                .map(|g| last(&g.name).to_string());
            if let Some(gsid) = &gsid {
                state.sessions.rooms.remove(gsid);
            }
            gsid
        };
        if let Some(gsid) = gsid {
            self.0.emit(Event::Session(gsid));
        }
        ok(())
    }

    async fn get_game_session(
        &self,
        request: Request<pb::GetGameSessionRequest>,
    ) -> Reply<GameSession> {
        let caller = Caller::of(&self.0, &request)?;
        let gsid = last(&caller.resolve(&request.get_ref().name)).to_string();
        let state = self.0.state();
        let room = state
            .sessions
            .rooms
            .get(&gsid)
            .ok_or_else(|| Status::not_found("game session not found"))?;
        ok(room.view())
    }

    async fn batch_get_game_sessions(
        &self,
        request: Request<pb::BatchGetGameSessionsRequest>,
    ) -> Reply<pb::BatchGetGameSessionsResponse> {
        Caller::of(&self.0, &request)?;
        let state = self.0.state();
        let game_sessions = request
            .get_ref()
            .names
            .iter()
            .filter_map(|n| state.sessions.rooms.get(last(n)))
            .map(Room::view)
            .collect();
        ok(pb::BatchGetGameSessionsResponse { game_sessions })
    }

    async fn query_game_sessions(
        &self,
        request: Request<pb::QueryGameSessionsRequest>,
    ) -> Reply<pb::QueryGameSessionsResponse> {
        let caller = Caller::of(&self.0, &request)?;
        let me = caller.user_id().unwrap_or_default().to_string();
        let r = request.into_inner();
        let users: Vec<String> = r
            .users
            .iter()
            .map(|u| user_id_of(&caller.resolve(u)).to_string())
            .collect();
        let state = self.0.state();
        let found: Vec<GameSession> = state
            .sessions
            .rooms
            .values()
            .filter(|room| {
                room.session.state == game_session::State::Active as i32
                    && room.session.can_participate
            })
            .filter(|room| room.vacancy() >= r.min_vacancy_count.max(0))
            .filter(|room| values::wanted(room.session.properties.as_ref(), r.properties.as_ref()))
            .filter(|room| users.is_empty() || users.iter().any(|u| room.has(u)))
            .filter(|room| room.session.is_public || !users.is_empty() || room.has(&me))
            .map(Room::view)
            .collect();
        drop(state);
        let (game_sessions, next_page_token) = page(&found, r.page_size, &r.page_token);
        ok(pb::QueryGameSessionsResponse {
            game_sessions,
            next_page_token,
        })
    }

    async fn join_game_session(
        &self,
        request: Request<pb::JoinGameSessionRequest>,
    ) -> Reply<pb::JoinGameSessionResponse> {
        let caller = Caller::of(&self.0, &request)?;
        let me = caller.user_id()?.to_string();
        let r = request.into_inner();
        let gsid = last(&caller.resolve(&r.name)).to_string();
        let users: Vec<UserDefinition> = if r.user_definitions.is_empty() {
            vec![Npln::definition(&caller, &me, None)]
        } else {
            r.user_definitions
                .iter()
                .map(|u| Npln::definition(&caller, &me, Some(u)))
                .collect()
        };
        let reply = {
            let mut state = self.0.state();
            let room = state
                .sessions
                .rooms
                .get_mut(&gsid)
                .ok_or_else(|| Status::not_found("game session not found"))?;
            let rejoin = users.iter().all(|u| room.has(user_id_of(&u.user)));
            if !rejoin {
                if !room.session.password.is_empty() && room.session.password != r.password {
                    return Err(Status::permission_denied("wrong password"));
                }
                if !room.session.can_participate {
                    return Err(Status::failed_precondition("game session is closed"));
                }
                if room.vacancy() < users.len() as i32 {
                    return Err(Status::failed_precondition("game session is full"));
                }
            }
            let matched = users
                .into_iter()
                .map(|u| {
                    let us = Npln::admit(room, &u);
                    self.0.matched(&caller, u, &room.session.name, &us)
                })
                .collect();
            pb::JoinGameSessionResponse {
                matched_user_sessions: matched,
                game_session: Some(room.view()),
            }
        };
        info!("NPLN {me} joins game session {gsid}");
        self.0.emit(Event::Session(gsid));
        ok(reply)
    }

    async fn sync_game_session(
        &self,
        request: Request<pb::SyncGameSessionRequest>,
    ) -> Reply<pb::SyncGameSessionResponse> {
        let caller = Caller::of(&self.0, &request)?;
        let me = caller.user_id()?.to_string();
        let r = request.into_inner();
        let input = r.game_session.unwrap_or_default();
        let gsid = last(&caller.resolve(&input.name)).to_string();
        let members = {
            let mut state = self.0.state();
            let room = state
                .sessions
                .rooms
                .get_mut(&gsid)
                .ok_or_else(|| Status::not_found("game session not found"))?;
            if !r.keep_alive_only {
                if !room.has(&me) {
                    return Err(Status::permission_denied("not in this game session"));
                }
                if input.properties.is_some() {
                    room.session.properties = input.properties;
                }
                if input.max_participant_count > 0 {
                    room.session.max_participant_count = input.max_participant_count;
                }
                room.session.is_public = input.is_public;
                room.session.password = input.password;
                room.session.can_participate = input.can_participate;
                if input.state != game_session::State::Unspecified as i32 {
                    room.session.state = input.state;
                }
            }
            room.members.clone()
        };
        if !r.keep_alive_only {
            self.0.emit(Event::Session(gsid));
        }
        ok(pb::SyncGameSessionResponse {
            user_sessions: members,
        })
    }

    async fn list_user_sessions(
        &self,
        request: Request<pb::ListUserSessionsRequest>,
    ) -> Reply<pb::ListUserSessionsResponse> {
        let caller = Caller::of(&self.0, &request)?;
        let r = request.get_ref();
        let parent = caller.resolve(&r.parent);
        let state = self.0.state();
        let all: Vec<UserSession> = if parent.contains("/gameSessions/") {
            state
                .sessions
                .rooms
                .get(last(&parent))
                .map(|room| room.members.clone())
                .unwrap_or_default()
        } else {
            let user = user_id_of(&parent).to_string();
            state
                .sessions
                .rooms
                .values()
                .flat_map(|room| room.members.iter())
                .filter(|m| user_id_of(&m.user) == user)
                .cloned()
                .collect()
        };
        let (user_sessions, next_page_token) = page(&all, r.page_size, &r.page_token);
        ok(pb::ListUserSessionsResponse {
            user_sessions,
            next_page_token,
        })
    }

    async fn get_user_session(
        &self,
        request: Request<pb::GetUserSessionRequest>,
    ) -> Reply<UserSession> {
        let caller = Caller::of(&self.0, &request)?;
        let name = caller.resolve(&request.get_ref().name);
        let state = self.0.state();
        state
            .sessions
            .rooms
            .values()
            .flat_map(|room| room.members.iter())
            .find(|m| m.name == name || last(&m.name) == last(&name))
            .cloned()
            .map(tonic::Response::new)
            .ok_or_else(|| Status::not_found("user session not found"))
    }

    async fn issue_matchmaking_id_token(
        &self,
        request: Request<pb::IssueMatchmakingIdTokenRequest>,
    ) -> Reply<pb::IssueMatchmakingIdTokenResponse> {
        let caller = Caller::of(&self.0, &request)?;
        let me = caller.user_id()?.to_string();
        let r = request.into_inner();
        let gsid = last(&caller.resolve(&r.game_session)).to_string();
        let mut wanted: Vec<String> = r
            .users
            .iter()
            .map(|u| user_id_of(&caller.resolve(u)).to_string())
            .collect();
        if wanted.is_empty() {
            wanted.push(me);
        }
        let state = self.0.state();
        let room = state
            .sessions
            .rooms
            .get(&gsid)
            .ok_or_else(|| Status::not_found("game session not found"))?;
        let matched_user_sessions = room
            .members
            .iter()
            .filter(|m| wanted.iter().any(|u| u == user_id_of(&m.user)))
            .map(|m| {
                let user = UserDefinition {
                    user: m.user.clone(),
                    attributes: m.attributes.clone(),
                    latency_data: m.latency_data.clone(),
                    team: m.team.clone(),
                };
                self.0.matched(&caller, user, &room.session.name, &m.name)
            })
            .collect();
        ok(pb::IssueMatchmakingIdTokenResponse {
            matched_user_sessions,
            game_session: Some(room.view()),
        })
    }

    async fn issue_user_delegation_token(
        &self,
        request: Request<pb::IssueUserDelegationTokenRequest>,
    ) -> Reply<pb::IssueUserDelegationTokenResponse> {
        let caller = Caller::of(&self.0, &request)?;
        let me = caller.user_id()?.to_string();
        let r = request.into_inner();
        let delegator = if r.delegator_user.is_empty() {
            caller.user_name(&me)
        } else {
            caller.resolve(&r.delegator_user)
        };
        let mandatary = caller.resolve(&r.mandatary_user);
        let now = unix(now());
        let token = self.0.signer.sign(
            None,
            &json!({"iss": "npln", "sub": user_id_of(&delegator), "iat": now, "exp": now + TOKEN_LIFE.as_secs() as i64,
                    "delegation": {"mandatary": user_id_of(&mandatary), "actions": r.delegation_actions}}),
        );
        ok(pb::IssueUserDelegationTokenResponse {
            user_delegation_detail: Some(pb::UserDelegationDetail {
                delegator_user: delegator,
                mandatary_user: mandatary,
                attributes: r.attributes,
                delegation_actions: r.delegation_actions,
                user_delegation_token: token,
                ttl: Some(duration(TOKEN_LIFE)),
            }),
        })
    }

    async fn issue_public_key(
        &self,
        request: Request<pb::IssuePublicKeyRequest>,
    ) -> Reply<pb::IssuePublicKeyResponse> {
        Caller::of(&self.0, &request)?;
        ok(pb::IssuePublicKeyResponse {
            key: self.0.signer.public_key(),
        })
    }

    async fn create_game_session_short_alias(
        &self,
        request: Request<pb::CreateGameSessionShortAliasRequest>,
    ) -> Reply<GameSessionShortAlias> {
        let caller = Caller::of(&self.0, &request)?;
        caller.user_id()?;
        let input = request
            .into_inner()
            .game_session_short_alias
            .unwrap_or_default();
        let gs = caller.named("gameSessions", last(&caller.resolve(&input.game_session)));
        let wanted = last(&input.name).to_ascii_uppercase();
        let mut state = self.0.state();
        let aliases = &mut state.sessions.aliases;
        let code = if !wanted.is_empty() && !aliases.contains_key(&wanted) {
            wanted
        } else {
            loop {
                let code: String = (0..6)
                    .map(|_| {
                        CODE_LETTERS[rand::random::<u32>() as usize % CODE_LETTERS.len()] as char
                    })
                    .collect();
                if !aliases.contains_key(&code) {
                    break code;
                }
            }
        };
        let expiry = now() + ALIAS_LIFE;
        aliases.insert(code.clone(), (gs.clone(), expiry));
        ok(GameSessionShortAlias {
            name: format!("{}/GameSessionShortAliases/{code}", caller.tenant),
            game_session: gs,
            expire_time: Some(timestamp(expiry)),
        })
    }

    async fn get_game_session_short_alias(
        &self,
        request: Request<pb::GetGameSessionShortAliasRequest>,
    ) -> Reply<GameSessionShortAlias> {
        let caller = Caller::of(&self.0, &request)?;
        let name = request.into_inner().name;
        let code = last(&name).to_ascii_uppercase();
        let state = self.0.state();
        match state.sessions.aliases.get(&code) {
            Some((gs, expiry)) if *expiry > now() => ok(GameSessionShortAlias {
                name: format!("{}/GameSessionShortAliases/{code}", caller.tenant),
                game_session: gs.clone(),
                expire_time: Some(timestamp(*expiry)),
            }),
            _ => Err(Status::not_found("no game session has this code")),
        }
    }

    async fn allocate_ice_server_set(
        &self,
        request: Request<pb::AllocateIceServerSetRequest>,
    ) -> Reply<pb::IceServerSet> {
        let caller = Caller::of(&self.0, &request)?;
        let me = caller.user_id()?.to_string();
        let (host, port) = self.0.ice.clone();
        let expires = unix(now()) + 3600;
        let username = format!("{expires}:{me}");
        let password = crate::stun::credential(&self.0.ice_secret, &username);
        ok(pb::IceServerSet {
            name: caller.named("iceServerSets", "room"),
            stun_server: Some(pb::StunServer {
                host: host.clone(),
                port: port as i32,
                protocol: pb::stun_server::Protocol::Udp as i32,
            }),
            turn_servers: vec![pb::TurnServer {
                host,
                port: port as i32,
                protocol: pb::turn_server::Protocol::Udp as i32,
                username,
                password,
            }],
            ttl: Some(prost_types::Duration::default()),
            update_time: Some(timestamp(now())),
            client_cache_duration: Some(duration(Duration::from_secs(90))),
        })
    }

    async fn list_latency_measurement_servers(
        &self,
        request: Request<pb::ListLatencyMeasurementServersRequest>,
    ) -> Reply<pb::ListLatencyMeasurementServersResponse> {
        let caller = Caller::of(&self.0, &request)?;
        let (host, port) = self.0.ice.clone();
        ok(pb::ListLatencyMeasurementServersResponse {
            latency_measurement_servers: vec![pb::LatencyMeasurementServer {
                name: caller.named("latencyMeasurementServers", "room-udp"),
                region: "room".into(),
                host,
                port: port as i32,
                protocol: pb::latency_measurement_server::Protocol::Udp as i32,
            }],
            next_page_token: String::new(),
        })
    }
}

pub struct MatchmakerService(pub Arc<Npln>);

#[tonic::async_trait]
impl pb::matchmaker_server::Matchmaker for MatchmakerService {
    async fn create_matchmaking_ticket(
        &self,
        request: Request<pb::CreateMatchmakingTicketRequest>,
    ) -> Reply<MatchmakingTicket> {
        let caller = Caller::of(&self.0, &request)?;
        let me = caller.user_id()?.to_string();
        let mut input = request.into_inner().matchmaking_ticket.unwrap_or_default();
        input.name = caller.named("matchmakingTickets", &new_id());
        input.matchmaking_config = Npln::config_name(&caller, &input.matchmaking_config);
        input.user_definitions = if input.user_definitions.is_empty() {
            vec![Npln::definition(&caller, &me, None)]
        } else {
            input
                .user_definitions
                .iter()
                .map(|u| Npln::definition(&caller, &me, Some(u)))
                .collect()
        };
        input.state = ticket::State::Searching as i32;
        input.matched_user_sessions.clear();
        input.game_session = None;
        let reply = input.clone();
        info!("NPLN {me} searches {}", input.matchmaking_config);
        self.0.state().sessions.tickets.insert(
            last(&input.name).to_string(),
            Ticket {
                ticket: input,
                owner: me,
                created: now(),
            },
        );
        self.0.try_match(&caller);
        ok(reply)
    }

    type TrackMatchmakingTicketStream = Stream<MatchmakingTicket>;

    async fn track_matchmaking_ticket(
        &self,
        request: Request<pb::TrackMatchmakingTicketRequest>,
    ) -> Reply<Self::TrackMatchmakingTicketStream> {
        Caller::of(&self.0, &request)?.user_id()?;
        let id = last(&request.get_ref().name).to_string();
        let npln = self.0.clone();
        let mut events = npln.subscribe();
        ok(stream(move |tx| async move {
            let mut last_sent: Option<MatchmakingTicket> = None;
            loop {
                let current = npln
                    .state()
                    .sessions
                    .tickets
                    .get(&id)
                    .map(|t| t.ticket.clone());
                let Some(current) = current else {
                    let _ = tx
                        .send(Err(Status::not_found("matchmaking ticket not found")))
                        .await;
                    return;
                };
                if last_sent.as_ref() != Some(&current) {
                    if tx.send(Ok(current.clone())).await.is_err() {
                        return;
                    }
                    let state =
                        ticket::State::try_from(current.state).unwrap_or(ticket::State::Searching);
                    if !matches!(
                        state,
                        ticket::State::Searching
                            | ticket::State::Placing
                            | ticket::State::RequiringAcceptance
                    ) {
                        return;
                    }
                    last_sent = Some(current);
                }
                if next_event(&mut events, super::KEEP_ALIVE).await.is_none() && tx.is_closed() {
                    return;
                }
            }
        }))
    }

    async fn cancel_matchmaking_ticket(
        &self,
        request: Request<pb::CancelMatchmakingTicketRequest>,
    ) -> Reply<()> {
        Caller::of(&self.0, &request)?.user_id()?;
        let id = last(&request.get_ref().name).to_string();
        if let Some(t) = self.0.state().sessions.tickets.get_mut(&id)
            && t.ticket.state == ticket::State::Searching as i32
        {
            t.ticket.state = ticket::State::Cancelled as i32;
        }
        self.0.emit(Event::Ticket(id));
        ok(())
    }

    async fn create_acceptance(
        &self,
        request: Request<pb::CreateAcceptanceRequest>,
    ) -> Reply<pb::Acceptance> {
        let caller = Caller::of(&self.0, &request)?;
        caller.user_id()?;
        let r = request.into_inner();
        let mut acceptance = r.acceptance.unwrap_or_default();
        acceptance.name = format!("{}/acceptances/{}", caller.resolve(&r.parent), new_id());
        ok(acceptance)
    }
}

pub fn properties_with(base: Option<&MapValue>, update: &MapValue) -> MapValue {
    let mut out = base.cloned().unwrap_or_default();
    values::merge(&mut out, update);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capacity_comes_from_the_config_name() {
        assert_eq!(
            capacity_of("tenants/t/matchmakingConfigs/Mmc_CoOps2"),
            Some(2)
        );
        assert_eq!(capacity_of("Farm4Player"), Some(4));
        assert_eq!(capacity_of("UnionCircle"), None);
    }
}
