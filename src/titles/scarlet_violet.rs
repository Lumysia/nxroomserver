use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use log::info;
use tonic::{Request, Status};

use crate::npln::call::{Caller, last, new_id, page, user_id_of};
use crate::npln::proto::nn::npln::timber::v1::{
    self as pb, Competition, CompetitionAlias, CompetitionInvitation, CompetitionNotification,
    CompetitionParticipant, CompetitionUser, CompetitionUserBattleRecord, TradeBox,
    competition_notification::Notification, competition_participant::State as Participation,
    trade_box::State as Trade,
};
use crate::npln::services::{KEEP_ALIVE, Reply, Stream, next_event, ok, stream};
use crate::npln::{Event, Npln, now, timestamp};

pub const SERVICE: &str = "timber";
const COMPETITION: &str = "competition";
const TRADE: &str = "tradebox";

#[derive(Default)]
pub struct Timber {
    pub competitions: BTreeMap<String, Competition>,
    pub aliases: BTreeMap<String, String>,
    pub invitations: BTreeMap<String, CompetitionInvitation>,
    pub participants: BTreeMap<String, CompetitionParticipant>,
    pub notifications: BTreeMap<String, CompetitionNotification>,
    pub users: BTreeMap<String, CompetitionUser>,
    pub records: BTreeMap<String, CompetitionUserBattleRecord>,
    pub boxes: BTreeMap<String, (TradeBox, String)>,
    pub version: u64,
}

fn enabled(npln: &Npln, caller: &Caller) -> Result<(), Status> {
    if npln.title_for(&caller.tenant).has(SERVICE) {
        Ok(())
    } else {
        Err(Status::unimplemented("this title has no timber services"))
    }
}

fn competition_of(name: &str) -> &str {
    name.find("/participants/")
        .or_else(|| name.find("/invitations/"))
        .map(|at| &name[..at])
        .unwrap_or(name)
}

type Copier<T> = (&'static str, fn(&mut T, &T));

fn masked<T: Clone>(target: &mut T, input: T, paths: &[String], fields: &[Copier<T>]) {
    for (name, copy) in fields {
        if paths.is_empty() || paths.iter().any(|p| p == name) {
            copy(target, &input);
        }
    }
}

impl Timber {
    fn tick(&mut self) -> String {
        self.version += 1;
        self.version.to_string()
    }

    fn notification(&mut self, participant: &str) -> &mut CompetitionNotification {
        let name = format!("{participant}/notification");
        let etag = self.tick();
        self.notifications
            .entry(name.clone())
            .or_insert(CompetitionNotification {
                name,
                etag,
                update_time: Some(timestamp(now())),
                notification: None,
            })
    }

    fn pair(&mut self, competition: &str) -> Vec<String> {
        let waiting: Vec<String> = self
            .participants
            .values()
            .filter(|p| {
                competition_of(&p.name) == competition && p.state == Participation::Active as i32
            })
            .filter(|p| {
                !self
                    .notifications
                    .get(&format!("{}/notification", p.name))
                    .is_some_and(|n| matches!(n.notification, Some(Notification::MatchingKey(_))))
            })
            .map(|p| p.name.clone())
            .collect();
        let mut told = Vec::new();
        for pair in waiting.chunks(2).filter(|c| c.len() == 2) {
            let key = new_id();
            for participant in pair {
                let etag = self.tick();
                let n = self.notification(participant);
                n.notification = Some(Notification::MatchingKey(key.clone()));
                n.etag = etag;
                n.update_time = Some(timestamp(now()));
                told.push(participant.clone());
            }
        }
        told
    }
}

impl Npln {
    fn standing_competition(&self, caller: &Caller, kind: i32) -> Competition {
        let mut state = self.state();
        let timber = &mut state.timber;
        if let Some(c) = timber
            .competitions
            .values()
            .find(|c| c.competition_type == kind && c.searchable && c.owner_participant.is_empty())
        {
            return c.clone();
        }
        let start = now();
        let competition = Competition {
            name: caller.named("competitions", &new_id()),
            competition_type: kind,
            season: 1,
            read_permission: pb::competition::Permission::Anybody as i32,
            write_permission: pb::competition::Permission::Anybody as i32,
            searchable: true,
            max_participant_count: 100_000,
            min_participant_count: 2,
            matching_key_creator: pb::competition::MatchingKeyCreator::Server as i32,
            create_time: Some(timestamp(start)),
            update_time: Some(timestamp(start)),
            start_participate_time: Some(timestamp(start)),
            end_participate_time: Some(timestamp(start + Duration::from_secs(30 * 24 * 3600))),
            start_battle_time: Some(timestamp(start)),
            end_battle_time: Some(timestamp(start + Duration::from_secs(30 * 24 * 3600))),
            ..Competition::default()
        };
        timber
            .competitions
            .insert(competition.name.clone(), competition.clone());
        competition
    }

    fn add_participant(
        &self,
        caller: &Caller,
        competition: &str,
        mut participant: CompetitionParticipant,
    ) -> Result<CompetitionParticipant, Status> {
        let me = caller.user_id()?.to_string();
        let mut state = self.state();
        let timber = &mut state.timber;
        participant.name = format!("{competition}/participants/{me}");
        let fresh = !timber.participants.contains_key(&participant.name);
        let c = timber
            .competitions
            .get_mut(competition)
            .ok_or_else(|| Status::not_found("competition not found"))?;
        if participant.state == 0 {
            participant.state = Participation::Accepted as i32;
        }
        participant.create_time = Some(timestamp(now()));
        if fresh {
            c.participant_count += 1;
        }
        timber
            .participants
            .insert(participant.name.clone(), participant.clone());
        timber.notification(&participant.name);
        Ok(participant)
    }

    fn set_participation(
        &self,
        caller: &Caller,
        name: &str,
        to: Participation,
        binary: Option<Vec<u8>>,
    ) -> Result<CompetitionParticipant, Status> {
        let name = caller.resolve(name);
        let (participant, told) = {
            let mut state = self.state();
            let timber = &mut state.timber;
            let p = timber
                .participants
                .get_mut(&name)
                .ok_or_else(|| Status::not_found("participant not found"))?;
            p.state = to as i32;
            if let Some(b) = binary {
                p.participant_binary = b;
            }
            let t = Some(timestamp(now()));
            match to {
                Participation::Active => p.activate_time = t,
                Participation::Inactive => p.deactivate_time = t,
                Participation::Cancelled => p.cancel_time = t,
                _ => {}
            }
            let participant = p.clone();
            if to != Participation::Active {
                timber.notification(&name).notification = None;
            }
            let told = timber.pair(competition_of(&name));
            (participant, told)
        };
        if !told.is_empty() {
            info!(
                "NPLN competition {} paired {} players",
                last(competition_of(&name)),
                told.len()
            );
        }
        self.emit(Event::Store(COMPETITION));
        Ok(participant)
    }
}

pub struct CompetitionService(pub Arc<Npln>);

#[tonic::async_trait]
impl pb::competition_service_server::CompetitionService for CompetitionService {
    async fn get_competition(
        &self,
        request: Request<pb::GetCompetitionRequest>,
    ) -> Reply<Competition> {
        let caller = Caller::of(&self.0, &request)?;
        enabled(&self.0, &caller)?;
        let name = caller.resolve(&request.get_ref().name);
        self.0
            .state()
            .timber
            .competitions
            .get(&name)
            .cloned()
            .map(tonic::Response::new)
            .ok_or_else(|| Status::not_found("competition not found"))
    }

    async fn create_competition(
        &self,
        request: Request<pb::CreateCompetitionRequest>,
    ) -> Reply<Competition> {
        let caller = Caller::of(&self.0, &request)?;
        enabled(&self.0, &caller)?;
        let r = request.into_inner();
        let mut c = r.competition.unwrap_or_default();
        let id = if r.competition_id.is_empty() {
            new_id()
        } else {
            r.competition_id
        };
        c.name = format!(
            "{}/competitions/{id}",
            if r.parent.is_empty() {
                caller.tenant.clone()
            } else {
                caller.resolve(&r.parent)
            }
        );
        c.create_time = Some(timestamp(now()));
        c.update_time = c.create_time;
        let mut state = self.0.state();
        if c.competition_alias.is_empty() {
            c.competition_alias = (0..8)
                .map(|_| char::from(b'0' + rand::random::<u8>() % 10))
                .collect();
        }
        state
            .timber
            .aliases
            .insert(c.competition_alias.clone(), c.name.clone());
        state.timber.competitions.insert(c.name.clone(), c.clone());
        ok(c)
    }

    async fn update_competition(
        &self,
        request: Request<pb::UpdateCompetitionRequest>,
    ) -> Reply<Competition> {
        let caller = Caller::of(&self.0, &request)?;
        enabled(&self.0, &caller)?;
        let r = request.into_inner();
        let input = r.competition.unwrap_or_default();
        let name = caller.resolve(&input.name);
        let paths = r.update_mask.map(|m| m.paths).unwrap_or_default();
        let mut state = self.0.state();
        let c = state
            .timber
            .competitions
            .get_mut(&name)
            .ok_or_else(|| Status::not_found("competition not found"))?;
        let keep = (c.name.clone(), c.create_time, c.competition_alias.clone());
        if paths.is_empty() {
            *c = input;
        } else {
            masked(
                c,
                input,
                &paths,
                &[
                    ("main_titles", |t, i| t.main_titles = i.main_titles.clone()),
                    ("sub_titles", |t, i| t.sub_titles = i.sub_titles.clone()),
                    ("searchable", |t, i| t.searchable = i.searchable),
                    ("application_data", |t, i| {
                        t.application_data = i.application_data.clone()
                    }),
                    ("max_participant_count", |t, i| {
                        t.max_participant_count = i.max_participant_count
                    }),
                    ("start_battle_time", |t, i| {
                        t.start_battle_time = i.start_battle_time
                    }),
                    ("end_battle_time", |t, i| {
                        t.end_battle_time = i.end_battle_time
                    }),
                ],
            );
        }
        (c.name, c.create_time, c.competition_alias) = keep;
        c.update_time = Some(timestamp(now()));
        ok(c.clone())
    }

    async fn delete_competition(
        &self,
        request: Request<pb::DeleteCompetitionRequest>,
    ) -> Reply<()> {
        let caller = Caller::of(&self.0, &request)?;
        enabled(&self.0, &caller)?;
        let name = caller.resolve(&request.get_ref().name);
        let mut state = self.0.state();
        state.timber.competitions.remove(&name);
        state.timber.aliases.retain(|_, c| *c != name);
        state
            .timber
            .participants
            .retain(|p, _| competition_of(p) != name);
        ok(())
    }

    async fn search_competitions(
        &self,
        request: Request<pb::SearchCompetitionsRequest>,
    ) -> Reply<pb::SearchCompetitionsResponse> {
        let caller = Caller::of(&self.0, &request)?;
        enabled(&self.0, &caller)?;
        let r = request.into_inner();
        for kind in &r.competition_types {
            let ranked = [
                pb::CompetitionType::RankedSingles as i32,
                pb::CompetitionType::RankedDoubles as i32,
            ];
            if ranked.contains(kind) {
                self.0.standing_competition(&caller, *kind);
            }
        }
        let found: Vec<Competition> = self
            .0
            .state()
            .timber
            .competitions
            .values()
            .filter(|c| {
                c.searchable
                    && (r.competition_types.is_empty()
                        || r.competition_types.contains(&c.competition_type))
            })
            .cloned()
            .collect();
        let (competitions, next_page_token) = page(&found, r.page_size, &r.page_token);
        ok(pb::SearchCompetitionsResponse {
            competitions,
            next_page_token,
        })
    }

    async fn host_competition(
        &self,
        request: Request<pb::HostCompetitionRequest>,
    ) -> Reply<pb::HostCompetitionResponse> {
        let caller = Caller::of(&self.0, &request)?;
        enabled(&self.0, &caller)?;
        let r = request.into_inner();
        let mut c = r.competition.unwrap_or_default();
        c.name = caller.named("competitions", &new_id());
        c.create_time = Some(timestamp(now()));
        c.update_time = c.create_time;
        c.matching_key_creator = pb::competition::MatchingKeyCreator::Server as i32;
        {
            let mut state = self.0.state();
            if c.competition_alias.is_empty() {
                c.competition_alias = loop {
                    let code: String = (0..8)
                        .map(|_| char::from(b'0' + rand::random::<u8>() % 10))
                        .collect();
                    if !state.timber.aliases.contains_key(&code) {
                        break code;
                    }
                };
            }
            state
                .timber
                .aliases
                .insert(c.competition_alias.clone(), c.name.clone());
            state.timber.competitions.insert(c.name.clone(), c.clone());
        }
        let participant = self.0.add_participant(
            &caller,
            &c.name,
            r.competition_participant.unwrap_or_default(),
        )?;
        let mut state = self.0.state();
        if let Some(stored) = state.timber.competitions.get_mut(&c.name) {
            stored.owner_participant = participant.name.clone();
            c = stored.clone();
        }
        info!(
            "NPLN {} hosts competition {} ({})",
            caller.user_id()?,
            last(&c.name),
            c.competition_alias
        );
        ok(pb::HostCompetitionResponse {
            competition: Some(c),
            participant: Some(participant),
        })
    }

    async fn finalize_competition(
        &self,
        request: Request<pb::FinalizeCompetitionRequest>,
    ) -> Reply<Competition> {
        let caller = Caller::of(&self.0, &request)?;
        enabled(&self.0, &caller)?;
        let name = caller.resolve(&request.get_ref().name);
        let mut state = self.0.state();
        let c = state
            .timber
            .competitions
            .get_mut(&name)
            .ok_or_else(|| Status::not_found("competition not found"))?;
        c.finalize_time = Some(timestamp(now()));
        let c = c.clone();
        for p in state
            .timber
            .participants
            .values_mut()
            .filter(|p| competition_of(&p.name) == name)
        {
            p.finalized = true;
        }
        ok(c)
    }

    async fn get_competition_alias(
        &self,
        request: Request<pb::GetCompetitionAliasRequest>,
    ) -> Reply<CompetitionAlias> {
        let caller = Caller::of(&self.0, &request)?;
        enabled(&self.0, &caller)?;
        let name = request.into_inner().name;
        let code = last(&name).to_string();
        let competition = self
            .0
            .state()
            .timber
            .aliases
            .get(&code)
            .cloned()
            .ok_or_else(|| Status::not_found("no competition has this code"))?;
        ok(CompetitionAlias {
            name: caller.resolve(&name),
            competition,
        })
    }

    async fn get_competition_invitation(
        &self,
        request: Request<pb::GetCompetitionInvitationRequest>,
    ) -> Reply<CompetitionInvitation> {
        let caller = Caller::of(&self.0, &request)?;
        enabled(&self.0, &caller)?;
        let name = caller.resolve(&request.get_ref().name);
        self.0
            .state()
            .timber
            .invitations
            .get(&name)
            .cloned()
            .map(tonic::Response::new)
            .ok_or_else(|| Status::not_found("invitation not found"))
    }

    async fn create_competition_invitation(
        &self,
        request: Request<pb::CreateCompetitionInvitationRequest>,
    ) -> Reply<CompetitionInvitation> {
        let caller = Caller::of(&self.0, &request)?;
        enabled(&self.0, &caller)?;
        let r = request.into_inner();
        ok(invite(
            &self.0,
            &caller,
            &r.parent,
            r.competition_invitation.unwrap_or_default(),
            &r.competition_invitation_id,
        ))
    }

    async fn list_competition_invitations(
        &self,
        request: Request<pb::ListCompetitionInvitationsRequest>,
    ) -> Reply<pb::ListCompetitionInvitationsResponse> {
        let caller = Caller::of(&self.0, &request)?;
        enabled(&self.0, &caller)?;
        let r = request.into_inner();
        let parent = caller.resolve(&r.parent);
        let all: Vec<CompetitionInvitation> = self
            .0
            .state()
            .timber
            .invitations
            .values()
            .filter(|i| competition_of(&i.name) == parent)
            .cloned()
            .collect();
        let (competition_invitations, next_page_token) = page(&all, r.page_size, &r.page_token);
        ok(pb::ListCompetitionInvitationsResponse {
            competition_invitations,
            next_page_token,
        })
    }

    async fn delete_competition_invitation(
        &self,
        request: Request<pb::DeleteCompetitionInvitationRequest>,
    ) -> Reply<()> {
        let caller = Caller::of(&self.0, &request)?;
        enabled(&self.0, &caller)?;
        self.0
            .state()
            .timber
            .invitations
            .remove(&caller.resolve(&request.get_ref().name));
        ok(())
    }

    async fn batch_create_competition_invitations(
        &self,
        request: Request<pb::BatchCreateCompetitionInvitationsRequest>,
    ) -> Reply<pb::BatchCreateCompetitionInvitationsResponse> {
        let caller = Caller::of(&self.0, &request)?;
        enabled(&self.0, &caller)?;
        let r = request.into_inner();
        let competition_invitations = r
            .requests
            .into_iter()
            .map(|i| {
                let parent = if i.parent.is_empty() {
                    r.parent.clone()
                } else {
                    i.parent
                };
                invite(
                    &self.0,
                    &caller,
                    &parent,
                    i.competition_invitation.unwrap_or_default(),
                    &i.competition_invitation_id,
                )
            })
            .collect();
        ok(pb::BatchCreateCompetitionInvitationsResponse {
            competition_invitations,
        })
    }

    async fn get_competition_participant(
        &self,
        request: Request<pb::GetCompetitionParticipantRequest>,
    ) -> Reply<CompetitionParticipant> {
        let caller = Caller::of(&self.0, &request)?;
        enabled(&self.0, &caller)?;
        let name = caller.resolve(&request.get_ref().name);
        self.0
            .state()
            .timber
            .participants
            .get(&name)
            .cloned()
            .map(tonic::Response::new)
            .ok_or_else(|| Status::not_found("participant not found"))
    }

    async fn create_competition_participant(
        &self,
        request: Request<pb::CreateCompetitionParticipantRequest>,
    ) -> Reply<CompetitionParticipant> {
        let caller = Caller::of(&self.0, &request)?;
        enabled(&self.0, &caller)?;
        let r = request.into_inner();
        let participant = self.0.add_participant(
            &caller,
            &caller.resolve(&r.parent),
            r.competition_participant.unwrap_or_default(),
        )?;
        self.0.emit(Event::Store(COMPETITION));
        ok(participant)
    }

    async fn activate_competition_participant(
        &self,
        request: Request<pb::ParticipantChange>,
    ) -> Reply<CompetitionParticipant> {
        let caller = Caller::of(&self.0, &request)?;
        enabled(&self.0, &caller)?;
        let r = request.into_inner();
        ok(self.0.set_participation(
            &caller,
            &r.name,
            Participation::Active,
            r.participant_binary,
        )?)
    }

    async fn deactivate_competition_participant(
        &self,
        request: Request<pb::ParticipantChange>,
    ) -> Reply<CompetitionParticipant> {
        let caller = Caller::of(&self.0, &request)?;
        enabled(&self.0, &caller)?;
        let r = request.into_inner();
        ok(self.0.set_participation(
            &caller,
            &r.name,
            Participation::Inactive,
            r.participant_binary,
        )?)
    }

    async fn cancel_competition_participant(
        &self,
        request: Request<pb::ParticipantChange>,
    ) -> Reply<CompetitionParticipant> {
        let caller = Caller::of(&self.0, &request)?;
        enabled(&self.0, &caller)?;
        let r = request.into_inner();
        ok(self.0.set_participation(
            &caller,
            &r.name,
            Participation::Cancelled,
            r.participant_binary,
        )?)
    }

    async fn get_competition_notification(
        &self,
        request: Request<pb::GetCompetitionNotificationRequest>,
    ) -> Reply<CompetitionNotification> {
        let caller = Caller::of(&self.0, &request)?;
        enabled(&self.0, &caller)?;
        let name = caller.resolve(&request.get_ref().name);
        let participant = name.trim_end_matches("/notification").to_string();
        ok(self.0.state().timber.notification(&participant).clone())
    }

    async fn update_competition_notification(
        &self,
        request: Request<pb::UpdateCompetitionNotificationRequest>,
    ) -> Reply<CompetitionNotification> {
        let caller = Caller::of(&self.0, &request)?;
        enabled(&self.0, &caller)?;
        let input = request
            .into_inner()
            .competition_notification
            .unwrap_or_default();
        let participant = caller
            .resolve(&input.name)
            .trim_end_matches("/notification")
            .to_string();
        let reply = {
            let mut state = self.0.state();
            let etag = state.timber.tick();
            let n = state.timber.notification(&participant);
            n.notification = input.notification;
            n.etag = etag;
            n.update_time = Some(timestamp(now()));
            n.clone()
        };
        self.0.emit(Event::Store(COMPETITION));
        ok(reply)
    }

    type ReceiveCompetitionNotificationStream = Stream<pb::ReceiveCompetitionNotificationResponse>;

    async fn receive_competition_notification(
        &self,
        request: Request<pb::ReceiveCompetitionNotificationRequest>,
    ) -> Reply<Self::ReceiveCompetitionNotificationStream> {
        let caller = Caller::of(&self.0, &request)?;
        enabled(&self.0, &caller)?;
        let participant = caller
            .resolve(&request.get_ref().name)
            .trim_end_matches("/notification")
            .to_string();
        let npln = self.0.clone();
        let mut events = npln.subscribe();
        ok(stream(move |tx| async move {
            let etag = |npln: &Npln| npln.state().timber.notification(&participant).etag.clone();
            let mut seen = etag(&npln);
            if tx
                .send(Ok(pb::ReceiveCompetitionNotificationResponse {}))
                .await
                .is_err()
            {
                return;
            }
            loop {
                match next_event(&mut events, KEEP_ALIVE).await {
                    Some(Event::Store(COMPETITION)) => {
                        let now = etag(&npln);
                        if now != seen {
                            seen = now;
                            if tx
                                .send(Ok(pb::ReceiveCompetitionNotificationResponse {}))
                                .await
                                .is_err()
                            {
                                return;
                            }
                        }
                    }
                    Some(_) => {}
                    None if tx.is_closed() => return,
                    None => {}
                }
            }
        }))
    }

    async fn invalidate_competition_notification(
        &self,
        request: Request<pb::InvalidateCompetitionNotificationRequest>,
    ) -> Reply<CompetitionNotification> {
        let caller = Caller::of(&self.0, &request)?;
        enabled(&self.0, &caller)?;
        let r = request.into_inner();
        let participant = caller
            .resolve(&r.name)
            .trim_end_matches("/notification")
            .to_string();
        let mut state = self.0.state();
        let etag = state.timber.tick();
        let n = state.timber.notification(&participant);
        if !r.e_tag.is_empty() && r.e_tag != n.etag {
            return Err(Status::aborted("notification changed"));
        }
        n.notification = Some(Notification::Invalid(
            pb::competition_notification::CompetitionInvalidNotification {},
        ));
        n.etag = etag;
        ok(n.clone())
    }

    async fn get_competition_user(
        &self,
        request: Request<pb::GetCompetitionUserRequest>,
    ) -> Reply<CompetitionUser> {
        let caller = Caller::of(&self.0, &request)?;
        enabled(&self.0, &caller)?;
        let name = caller.resolve(&request.get_ref().name);
        self.0
            .state()
            .timber
            .users
            .get(&name)
            .cloned()
            .map(tonic::Response::new)
            .ok_or_else(|| Status::not_found("competition user not found"))
    }

    async fn create_competition_user(
        &self,
        request: Request<pb::CreateCompetitionUserRequest>,
    ) -> Reply<CompetitionUser> {
        let caller = Caller::of(&self.0, &request)?;
        enabled(&self.0, &caller)?;
        let me = caller.user_id()?.to_string();
        let r = request.into_inner();
        let mut user = r.competition_user.unwrap_or_default();
        user.name = if user.name.is_empty() {
            format!("{}/competitionUser", caller.user_name(&me))
        } else {
            caller.resolve(&user.name)
        };
        let _ = r.parent;
        self.0
            .state()
            .timber
            .users
            .insert(user.name.clone(), user.clone());
        ok(user)
    }

    async fn update_competition_user(
        &self,
        request: Request<pb::UpdateCompetitionUserRequest>,
    ) -> Reply<CompetitionUser> {
        let caller = Caller::of(&self.0, &request)?;
        enabled(&self.0, &caller)?;
        let r = request.into_inner();
        let input = r.competition_user.unwrap_or_default();
        let name = caller.resolve(&input.name);
        let paths = r.update_mask.map(|m| m.paths).unwrap_or_default();
        let mut state = self.0.state();
        let user = state
            .timber
            .users
            .entry(name.clone())
            .or_insert_with(|| CompetitionUser {
                name: name.clone(),
                ..CompetitionUser::default()
            });
        if paths.is_empty() {
            *user = CompetitionUser { name, ..input };
        } else {
            masked(
                user,
                input,
                &paths,
                &[
                    ("category", |t, i| t.category = i.category),
                    ("birthmonth", |t, i| t.birthmonth = i.birthmonth.clone()),
                    ("area", |t, i| t.area = i.area),
                    ("language_code", |t, i| {
                        t.language_code = i.language_code.clone()
                    }),
                    ("current_official_competition", |t, i| {
                        t.current_official_competition = i.current_official_competition.clone()
                    }),
                    ("current_friendly_competition", |t, i| {
                        t.current_friendly_competition = i.current_friendly_competition.clone()
                    }),
                    ("current_ranked_singles_competition", |t, i| {
                        t.current_ranked_singles_competition =
                            i.current_ranked_singles_competition.clone()
                    }),
                    ("current_ranked_doubles_competition", |t, i| {
                        t.current_ranked_doubles_competition =
                            i.current_ranked_doubles_competition.clone()
                    }),
                    ("battle_stats", |t, i| t.battle_stats = i.battle_stats),
                ],
            );
        }
        ok(user.clone())
    }

    async fn get_competition_user_battle_record(
        &self,
        request: Request<pb::GetCompetitionUserBattleRecordRequest>,
    ) -> Reply<CompetitionUserBattleRecord> {
        let caller = Caller::of(&self.0, &request)?;
        enabled(&self.0, &caller)?;
        let name = caller.resolve(&request.get_ref().name);
        self.0
            .state()
            .timber
            .records
            .get(&name)
            .cloned()
            .map(tonic::Response::new)
            .ok_or_else(|| Status::not_found("battle record not found"))
    }

    async fn create_competition_user_battle_record(
        &self,
        request: Request<pb::CreateCompetitionUserBattleRecordRequest>,
    ) -> Reply<CompetitionUserBattleRecord> {
        let caller = Caller::of(&self.0, &request)?;
        enabled(&self.0, &caller)?;
        let r = request.into_inner();
        let mut record = r.competition_user_battle_record.unwrap_or_default();
        record.name = format!(
            "{}/battleRecords/{}",
            caller.resolve(&r.parent).trim_end_matches('/'),
            new_id()
        );
        self.0
            .state()
            .timber
            .records
            .insert(record.name.clone(), record.clone());
        ok(record)
    }

    async fn update_competition_user_battle_record(
        &self,
        request: Request<pb::UpdateCompetitionUserBattleRecordRequest>,
    ) -> Reply<CompetitionUserBattleRecord> {
        let caller = Caller::of(&self.0, &request)?;
        enabled(&self.0, &caller)?;
        let input = request
            .into_inner()
            .competition_user_battle_record
            .unwrap_or_default();
        let name = caller.resolve(&input.name);
        let record = CompetitionUserBattleRecord {
            name: name.clone(),
            ..input
        };
        self.0.state().timber.records.insert(name, record.clone());
        ok(record)
    }

    async fn finish_competition_user_battle_record(
        &self,
        request: Request<pb::FinishCompetitionUserBattleRecordRequest>,
    ) -> Reply<CompetitionUserBattleRecord> {
        let caller = Caller::of(&self.0, &request)?;
        enabled(&self.0, &caller)?;
        let name = caller.resolve(&request.get_ref().name);
        let record = self
            .0
            .state()
            .timber
            .records
            .remove(&name)
            .ok_or_else(|| Status::not_found("battle record not found"))?;
        let participant = user_id_of(&name).to_string();
        let mut state = self.0.state();
        if let Some(user) = state
            .timber
            .users
            .values_mut()
            .find(|u| user_id_of(&u.name) == participant)
        {
            let stats = user.battle_stats.get_or_insert_default();
            stats.battle_count += 1;
            if record.disconnect {
                stats.disconnect_count += 1;
            }
        }
        ok(record)
    }
}

fn invite(
    npln: &Npln,
    caller: &Caller,
    parent: &str,
    mut invitation: CompetitionInvitation,
    id: &str,
) -> CompetitionInvitation {
    let id = if id.is_empty() {
        new_id()
    } else {
        id.to_string()
    };
    invitation.name = format!(
        "{}/invitations/{id}",
        caller.resolve(parent).trim_end_matches('/')
    );
    invitation.create_time = Some(timestamp(now()));
    npln.state()
        .timber
        .invitations
        .insert(invitation.name.clone(), invitation.clone());
    invitation
}

pub struct TradeBoxService(pub Arc<Npln>);

impl Npln {
    fn trade(&self) -> Vec<String> {
        let mut state = self.state();
        let open: Vec<String> = state
            .timber
            .boxes
            .iter()
            .filter(|(_, (b, _))| b.state == Trade::Trading as i32)
            .map(|(k, _)| k.clone())
            .collect();
        let mut traded = Vec::new();
        let mut used = Vec::new();
        for a in &open {
            if used.contains(a) {
                continue;
            }
            let owner_a = state.timber.boxes[a].1.clone();
            let Some(b) = open
                .iter()
                .find(|b| !used.contains(*b) && *b != a && state.timber.boxes[*b].1 != owner_a)
                .cloned()
            else {
                continue;
            };
            used.push(a.clone());
            used.push(b.clone());
            let (pa, sa) = (
                state.timber.boxes[a].0.payload.clone(),
                state.timber.boxes[a].0.signature.clone(),
            );
            let (pb_, sb) = (
                state.timber.boxes[&b].0.payload.clone(),
                state.timber.boxes[&b].0.signature.clone(),
            );
            let t = Some(timestamp(now()));
            if let Some((x, _)) = state.timber.boxes.get_mut(a) {
                (x.payload, x.signature, x.state, x.timestamp) = (pb_, sb, Trade::Traded as i32, t);
            }
            if let Some((x, _)) = state.timber.boxes.get_mut(&b) {
                (x.payload, x.signature, x.state, x.timestamp) = (pa, sa, Trade::Traded as i32, t);
            }
            traded.push(a.clone());
            traded.push(b);
        }
        traded
    }
}

#[tonic::async_trait]
impl pb::trade_box_service_server::TradeBoxService for TradeBoxService {
    async fn create_trade_box(
        &self,
        request: Request<pb::CreateTradeBoxRequest>,
    ) -> Reply<TradeBox> {
        let caller = Caller::of(&self.0, &request)?;
        enabled(&self.0, &caller)?;
        let me = caller.user_id()?.to_string();
        let r = request.into_inner();
        let mut b = r.trade_box.unwrap_or_default();
        let id = if r.trade_box_id.is_empty() {
            new_id()
        } else {
            r.trade_box_id
        };
        let parent = if r.parent.is_empty() {
            caller.user_name(&me)
        } else {
            caller.resolve(&r.parent)
        };
        b.name = format!("{}/tradeBoxes/{id}", parent.trim_end_matches('/'));
        b.state = Trade::Trading as i32;
        b.timestamp = Some(timestamp(now()));
        self.0
            .state()
            .timber
            .boxes
            .insert(b.name.clone(), (b.clone(), me.clone()));
        info!("NPLN {me} offers a surprise trade");
        if !self.0.trade().is_empty() {
            self.0.emit(Event::Store(TRADE));
        }
        let current = self
            .0
            .state()
            .timber
            .boxes
            .get(&b.name)
            .map(|(b, _)| b.clone())
            .unwrap_or(b);
        ok(current)
    }

    async fn delete_trade_box(&self, request: Request<pb::DeleteTradeBoxRequest>) -> Reply<()> {
        let caller = Caller::of(&self.0, &request)?;
        enabled(&self.0, &caller)?;
        self.0
            .state()
            .timber
            .boxes
            .remove(&caller.resolve(&request.get_ref().name));
        ok(())
    }

    async fn cancel_trade_box(
        &self,
        request: Request<pb::CancelTradeBoxRequest>,
    ) -> Reply<pb::CancelTradeBoxResponse> {
        let caller = Caller::of(&self.0, &request)?;
        enabled(&self.0, &caller)?;
        let name = caller.resolve(&request.get_ref().name);
        let mut state = self.0.state();
        match state.timber.boxes.get(&name) {
            Some((b, _)) if b.state == Trade::Traded as i32 => {
                Err(Status::failed_precondition("already traded"))
            }
            Some(_) => {
                state.timber.boxes.remove(&name);
                ok(pb::CancelTradeBoxResponse {})
            }
            None => Err(Status::not_found("trade box not found")),
        }
    }

    type TrackTradeBoxStream = Stream<pb::TrackTradeBoxResponse>;

    async fn track_trade_box(
        &self,
        request: Request<pb::TrackTradeBoxRequest>,
    ) -> Reply<Self::TrackTradeBoxStream> {
        let caller = Caller::of(&self.0, &request)?;
        enabled(&self.0, &caller)?;
        let name = caller.resolve(&request.get_ref().name);
        let npln = self.0.clone();
        let mut events = npln.subscribe();
        ok(stream(move |tx| async move {
            loop {
                let current = npln.state().timber.boxes.get(&name).map(|(b, _)| b.clone());
                let Some(current) = current else {
                    let _ = tx.send(Err(Status::not_found("trade box not found"))).await;
                    return;
                };
                if current.state == Trade::Traded as i32 {
                    let _ = tx
                        .send(Ok(pb::TrackTradeBoxResponse {
                            trade_box: Some(current),
                            traded: true,
                            keep_alive: None,
                        }))
                        .await;
                    return;
                }
                match next_event(&mut events, KEEP_ALIVE).await {
                    Some(Event::Store(TRADE)) => {}
                    Some(_) => {}
                    None => {
                        if tx
                            .send(Ok(pb::TrackTradeBoxResponse {
                                trade_box: None,
                                traded: false,
                                keep_alive: Some(pb::KeepAlive::default()),
                            }))
                            .await
                            .is_err()
                        {
                            return;
                        }
                    }
                }
            }
        }))
    }
}
