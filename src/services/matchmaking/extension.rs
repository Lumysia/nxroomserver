use super::search::{find_or_create, matches, summary};
use super::{Held, Kind, check_passwords, host_urls, join};
use crate::nex::proto::matchmaking::{
    AutoMatchmakeParam, CreateMatchmakeSessionParam, FindMatchmakeSessionByParticipantParam,
    FindMatchmakeSessionByParticipantResult, GatheringURLs, JoinMatchmakeSessionParam,
    MatchmakeSession, MatchmakeSessionSearchCriteria, PersistentGathering, PlayingSession,
    SimpleCommunity, SimplePlayingSession, UpdateMatchmakeSessionParam, matchmake_extension,
};
use crate::nex::proto::notification::NotificationEvent;
use crate::nex::result;
use crate::nex::wire::{AnyData, ResultRange};
use crate::services::Call;
use crate::services::notify::{self, event};

mod change {
    pub const ATTRIBUTES: u32 = 0x1;
    pub const OPEN_PARTICIPATION: u32 = 0x2;
    pub const APPLICATION_BUFFER: u32 = 0x4;
    pub const PROGRESS_SCORE: u32 = 0x8;
    pub const PARAM: u32 = 0x20;
    pub const PARAM_OVERRIDE: u32 = 0x40;
    pub const STARTED_TIME: u32 = 0x80;
    pub const USER_PASSWORD: u32 = 0x100;
    pub const GAME_MODE: u32 = 0x200;
    pub const DESCRIPTION: u32 = 0x400;
    pub const MIN_PARTICIPANTS: u32 = 0x800;
    pub const MAX_PARTICIPANTS: u32 = 0x1000;
    pub const MATCHMAKE_SYSTEM: u32 = 0x2000;
    pub const CODEWORD: u32 = 0x4000;
}

const COMMUNITY_PASSWORD_LOCKED: u32 = 1;
const COMMUNITY_OFFICIAL: u32 = 2;

impl Call<'_> {
    fn browse(&self, criteria: &MatchmakeSessionSearchCriteria, range: &ResultRange) -> Vec<&Held> {
        let found: Vec<&Held> = self
            .state
            .gatherings
            .store
            .values()
            .filter(|g| matches(criteria, false, g))
            .collect();
        log::info!("browse finds {}: {}", found.len(), summary(criteria));
        range.apply(found)
    }

    fn sessions(&self, found: &[&Held]) -> Vec<MatchmakeSession> {
        found.iter().filter_map(|g| g.to_session()).collect()
    }

    fn holders(&self, found: &[&Held]) -> Vec<AnyData> {
        found.iter().map(|g| self.state.gatherings.any(g)).collect()
    }

    fn urls(&self, found: &[&Held]) -> Vec<GatheringURLs> {
        found
            .iter()
            .map(|g| GatheringURLs {
                revision: 0,
                gid: g.base.id,
                urls: host_urls(self.state, g.base.id).unwrap_or_default(),
            })
            .collect()
    }

    fn any(&self, gid: u32) -> Result<AnyData, u32> {
        Ok(self.state.gatherings.any(self.state.gatherings.get(gid)?))
    }

    fn communities(&self, found: Vec<&Held>) -> Vec<PersistentGathering> {
        let gatherings = &self.state.gatherings;
        found
            .into_iter()
            .filter_map(|g| g.to_community(gatherings.sessions_in(g.base.id)))
            .collect()
    }

    fn playing(&self, pid: u64) -> impl Iterator<Item = &Held> {
        self.state
            .gatherings
            .store
            .values()
            .filter(move |g| g.as_session().is_some() && g.participants.contains(&pid))
    }

    fn others_in(&self, gid: u32) -> Vec<u64> {
        self.state
            .gatherings
            .store
            .get(&gid)
            .map(|g| {
                g.participants
                    .iter()
                    .copied()
                    .filter(|p| *p != self.me)
                    .collect()
            })
            .unwrap_or_default()
    }

    fn friend_notifications(&self, kinds: &[u32]) -> Vec<NotificationEvent> {
        self.state
            .gatherings
            .notification_data
            .iter()
            .filter(|((pid, kind), _)| *pid != self.me && kinds.contains(kind))
            .map(|(_, e)| e.clone())
            .collect()
    }
}

impl matchmake_extension::Handler for Call<'_> {
    fn close_participation(&mut self, gid: u32) -> Result<(), u32> {
        self.state
            .gatherings
            .member_mut(gid, self.me)?
            .set_participation(false);
        Ok(())
    }

    fn open_participation(&mut self, gid: u32) -> Result<(), u32> {
        self.state
            .gatherings
            .member_mut(gid, self.me)?
            .set_participation(true);
        Ok(())
    }

    fn auto_matchmake_postpone(
        &mut self,
        gathering: AnyData,
        message: String,
    ) -> Result<AnyData, u32> {
        let wanted = Held::of(&gathering)?;
        let gid = find_or_create(self.state, self.me, wanted, &[], &message, &[])?;
        self.any(gid)
    }

    fn browse_matchmake_session(
        &mut self,
        search_criteria: MatchmakeSessionSearchCriteria,
        range: ResultRange,
    ) -> Result<Vec<AnyData>, u32> {
        Ok(self.holders(&self.browse(&search_criteria, &range)))
    }

    fn browse_matchmake_session_with_host_urls(
        &mut self,
        search_criteria: MatchmakeSessionSearchCriteria,
        range: ResultRange,
    ) -> Result<(Vec<AnyData>, Vec<GatheringURLs>), u32> {
        let found = self.browse(&search_criteria, &range);
        Ok((self.holders(&found), self.urls(&found)))
    }

    fn create_matchmake_session(
        &mut self,
        gathering: AnyData,
        description: String,
        _num_participants: u16,
    ) -> Result<(u32, Vec<u8>), u32> {
        let gid = self
            .state
            .gatherings
            .register(Held::of(&gathering)?, self.me);
        join(self.state, gid, self.me, &[], &description)?;
        Ok((gid, self.state.gatherings.session_key(gid)))
    }

    fn join_matchmake_session(&mut self, gid: u32, message: String) -> Result<Vec<u8>, u32> {
        check_passwords(self.state.gatherings.get(gid)?, "", "")?;
        join(self.state, gid, self.me, &[], &message)?;
        Ok(self.state.gatherings.session_key(gid))
    }

    fn modify_current_game_attribute(
        &mut self,
        gid: u32,
        attrib: u32,
        value: u32,
    ) -> Result<(), u32> {
        let g = self.state.gatherings.member_mut(gid, self.me)?;
        if let Some(slot) = g
            .as_session_mut()
            .and_then(|s| s.attribs.get_mut(attrib as usize))
        {
            *slot = value;
        }
        Ok(())
    }

    fn update_notification_data(
        &mut self,
        kind: u32,
        param1: u64,
        param2: u64,
        param3: String,
    ) -> Result<(), u32> {
        if !event::GAME_SPECIFIC.contains(&kind) {
            return Ok(());
        }
        let told = notify::event(self.me, kind * 1000, param1, param2, &param3);
        let friends: Vec<u64> = self
            .state
            .players()
            .into_iter()
            .filter(|p| *p != self.me)
            .collect();
        notify::send(self.state, &friends, &told);
        self.state
            .gatherings
            .notification_data
            .insert((self.me, kind), told);
        Ok(())
    }

    fn get_friend_notification_data(&mut self, kind: i32) -> Result<Vec<NotificationEvent>, u32> {
        Ok(self.friend_notifications(&[kind as u32]))
    }

    fn update_application_buffer(&mut self, gid: u32, buffer: Vec<u8>) -> Result<(), u32> {
        match &mut self.state.gatherings.member_mut(gid, self.me)?.kind {
            Kind::Session(s) => s.application_data = buffer,
            Kind::Community(c) => c.application_buffer = buffer,
            Kind::Plain => {}
        }
        Ok(())
    }

    fn update_matchmake_session_attribute(
        &mut self,
        gid: u32,
        attribs: Vec<u32>,
    ) -> Result<(), u32> {
        let g = self.state.gatherings.member_mut(gid, self.me)?;
        if let Some(s) = g.as_session_mut() {
            s.attribs = attribs;
        }
        Ok(())
    }

    fn get_friend_notification_data_list(
        &mut self,
        types: Vec<u32>,
    ) -> Result<Vec<NotificationEvent>, u32> {
        Ok(self.friend_notifications(&types))
    }

    fn update_matchmake_session(&mut self, gathering: AnyData) -> Result<(), u32> {
        let updated = Held::of(&gathering)?;
        let g = self.state.gatherings.member_mut(updated.base.id, self.me)?;
        if let (Some(s), Some(new)) = (g.as_session_mut(), updated.as_session()) {
            let key = std::mem::take(&mut s.session_key);
            *s = MatchmakeSession {
                session_key: key,
                ..new.clone()
            };
        }
        Ok(())
    }

    fn auto_matchmake_with_search_criteria_postpone(
        &mut self,
        search_criteria: Vec<MatchmakeSessionSearchCriteria>,
        gathering: AnyData,
        message: String,
    ) -> Result<AnyData, u32> {
        let wanted = Held::of(&gathering)?;
        let gid = find_or_create(self.state, self.me, wanted, &search_criteria, &message, &[])?;
        self.any(gid)
    }

    fn get_playing_session(&mut self, pids: Vec<u64>) -> Result<Vec<PlayingSession>, u32> {
        Ok(pids
            .iter()
            .filter_map(|pid| {
                self.playing(*pid).next().map(|g| PlayingSession {
                    revision: 0,
                    pid: *pid,
                    gathering: self.state.gatherings.any(g),
                })
            })
            .collect())
    }

    fn create_community(
        &mut self,
        community: PersistentGathering,
        message: String,
    ) -> Result<u32, u32> {
        let gid = self
            .state
            .gatherings
            .register(Held::community(community), self.me);
        join(self.state, gid, self.me, &[], &message)?;
        Ok(gid)
    }

    fn update_community(&mut self, community: PersistentGathering) -> Result<(), u32> {
        let updated = Held::community(community);
        let g = self.state.gatherings.member_mut(updated.base.id, self.me)?;
        if g.is_community() {
            g.kind = updated.kind;
        }
        Ok(())
    }

    fn join_community(&mut self, gid: u32, message: String, password: String) -> Result<(), u32> {
        if let Kind::Community(c) = &self.state.gatherings.get(gid)?.kind
            && (c.r#type == COMMUNITY_PASSWORD_LOCKED || !c.password.is_empty())
            && c.password != password
        {
            return Err(result::INVALID_PASSWORD);
        }
        join(self.state, gid, self.me, &[], &message)
    }

    fn find_community_by_gathering_id(
        &mut self,
        gids: Vec<u32>,
    ) -> Result<Vec<PersistentGathering>, u32> {
        let store = &self.state.gatherings.store;
        Ok(self.communities(gids.iter().filter_map(|g| store.get(g)).collect()))
    }

    fn find_official_community(
        &mut self,
        _available_only: bool,
        range: ResultRange,
    ) -> Result<Vec<PersistentGathering>, u32> {
        let official = self
            .state
            .gatherings
            .store
            .values()
            .filter(|g| matches!(&g.kind, Kind::Community(c) if c.r#type == COMMUNITY_OFFICIAL))
            .collect();
        Ok(self.communities(range.apply(official)))
    }

    fn find_community_by_participant(
        &mut self,
        pid: u64,
        range: ResultRange,
    ) -> Result<Vec<PersistentGathering>, u32> {
        let joined = self
            .state
            .gatherings
            .store
            .values()
            .filter(|g| g.is_community() && g.participants.contains(&pid))
            .collect();
        Ok(self.communities(range.apply(joined)))
    }

    fn update_privacy_setting(
        &mut self,
        _online_status: bool,
        _community_participation: bool,
    ) -> Result<(), u32> {
        Ok(())
    }

    fn get_my_block_list(&mut self) -> Result<Vec<u64>, u32> {
        Ok(self
            .state
            .gatherings
            .block_lists
            .get(&self.me)
            .cloned()
            .unwrap_or_default())
    }

    fn add_to_block_list(&mut self, pids: Vec<u64>) -> Result<(), u32> {
        let list = self
            .state
            .gatherings
            .block_lists
            .entry(self.me)
            .or_default();
        for pid in pids {
            if !list.contains(&pid) {
                list.push(pid);
            }
        }
        Ok(())
    }

    fn remove_from_block_list(&mut self, pids: Vec<u64>) -> Result<(), u32> {
        if let Some(list) = self.state.gatherings.block_lists.get_mut(&self.me) {
            list.retain(|p| !pids.contains(p));
        }
        Ok(())
    }

    fn clear_my_block_list(&mut self) -> Result<(), u32> {
        self.state.gatherings.block_lists.remove(&self.me);
        Ok(())
    }

    fn report_violation(
        &mut self,
        pid: u64,
        _username: String,
        violation_code: u32,
    ) -> Result<(), u32> {
        log::info!("{:#x} reported {pid:#x} for {violation_code}", self.me);
        Ok(())
    }

    fn is_violation_user(&mut self) -> Result<(bool, u32), u32> {
        Ok((false, 0))
    }

    fn join_matchmake_session_ex(
        &mut self,
        gid: u32,
        gmessage: String,
        _ignore_block_list: bool,
        _num_participants: u16,
    ) -> Result<Vec<u8>, u32> {
        self.join_matchmake_session(gid, gmessage)
    }

    fn get_simple_playing_session(
        &mut self,
        pids: Vec<u64>,
        include_login_user: bool,
    ) -> Result<Vec<SimplePlayingSession>, u32> {
        Ok(pids
            .iter()
            .copied()
            .chain(include_login_user.then_some(self.me))
            .filter_map(|pid| {
                let g = self.playing(pid).next()?;
                let s = g.as_session()?;
                Some(SimplePlayingSession {
                    revision: 0,
                    pid,
                    gid: g.base.id,
                    game_mode: s.game_mode,
                    attribute: s.attribs.first().copied().unwrap_or(0),
                })
            })
            .collect())
    }

    fn get_simple_community(&mut self, gids: Vec<u32>) -> Result<Vec<SimpleCommunity>, u32> {
        let gatherings = &self.state.gatherings;
        Ok(gids
            .iter()
            .filter_map(|g| gatherings.store.get(g))
            .filter(|g| g.is_community())
            .map(|g| SimpleCommunity {
                revision: 0,
                gid: g.base.id,
                matchmake_session_count: gatherings.sessions_in(g.base.id),
            })
            .collect())
    }

    fn auto_matchmake_with_gathering_id_postpone(
        &mut self,
        gids: Vec<u32>,
        gathering: AnyData,
        message: String,
    ) -> Result<AnyData, u32> {
        let store = &self.state.gatherings.store;
        let open = gids
            .iter()
            .copied()
            .find(|g| store.get(g).is_some_and(|g| g.has_room_for(1)));
        let gid = match open {
            Some(gid) => {
                join(self.state, gid, self.me, &[], &message)?;
                gid
            }
            None => find_or_create(
                self.state,
                self.me,
                Held::of(&gathering)?,
                &[],
                &message,
                &[],
            )?,
        };
        self.any(gid)
    }

    fn update_progress_score(&mut self, gid: u32, score: u8) -> Result<(), u32> {
        let g = self.state.gatherings.member_mut(gid, self.me)?;
        if let Some(s) = g.as_session_mut() {
            s.progress_score = score;
        }
        Ok(())
    }

    fn debug_notify_event(
        &mut self,
        pid: u64,
        main_type: u32,
        sub_type: u32,
        param1: u64,
        param2: u64,
        param3: String,
    ) -> Result<(), u32> {
        let told = notify::event(
            self.me,
            main_type * 1000 + sub_type,
            param1,
            param2,
            &param3,
        );
        notify::send(self.state, &[pid], &told);
        Ok(())
    }

    fn generate_matchmake_session_system_password(&mut self, gid: u32) -> Result<String, u32> {
        let password = format!("{:016x}", rand::random::<u64>());
        self.state
            .gatherings
            .member_mut(gid, self.me)?
            .system_password = password.clone();
        let set = notify::event(
            self.me,
            event::SYSTEM_PASSWORD_SET,
            gid as u64,
            0,
            &password,
        );
        notify::send(self.state, &self.others_in(gid), &set);
        Ok(password)
    }

    fn clear_matchmake_session_system_password(&mut self, gid: u32) -> Result<(), u32> {
        self.state
            .gatherings
            .member_mut(gid, self.me)?
            .system_password
            .clear();
        let cleared = notify::event(self.me, event::SYSTEM_PASSWORD_CLEARED, gid as u64, 0, "");
        notify::send(self.state, &self.others_in(gid), &cleared);
        Ok(())
    }

    fn create_matchmake_session_with_param(
        &mut self,
        param: CreateMatchmakeSessionParam,
    ) -> Result<MatchmakeSession, u32> {
        let gid = self
            .state
            .gatherings
            .register(Held::session(param.session), self.me);
        join(
            self.state,
            gid,
            self.me,
            &param.additional_participants,
            &param.join_message,
        )?;
        self.state.gatherings.session(gid)
    }

    fn join_matchmake_session_with_param(
        &mut self,
        param: JoinMatchmakeSessionParam,
    ) -> Result<MatchmakeSession, u32> {
        check_passwords(
            self.state.gatherings.get(param.gid)?,
            &param.user_password,
            &param.system_password,
        )?;
        join(
            self.state,
            param.gid,
            self.me,
            &param.participants,
            &param.join_message,
        )?;
        self.state.gatherings.session(param.gid)
    }

    fn auto_matchmake_with_param_postpone(
        &mut self,
        param: AutoMatchmakeParam,
    ) -> Result<MatchmakeSession, u32> {
        let store = &self.state.gatherings.store;
        let joining = 1 + param.participants.len();
        let target = param
            .target_gids
            .iter()
            .copied()
            .find(|g| store.get(g).is_some_and(|g| g.has_room_for(joining)));
        let gid = match target {
            Some(gid) => {
                join(
                    self.state,
                    gid,
                    self.me,
                    &param.participants,
                    &param.join_message,
                )?;
                gid
            }
            None => find_or_create(
                self.state,
                self.me,
                Held::session(param.session),
                &param.search_criteria,
                &param.join_message,
                &param.participants,
            )?,
        };
        self.state.gatherings.session(gid)
    }

    fn find_matchmake_session_by_gathering_id_detail(
        &mut self,
        gid: u32,
    ) -> Result<MatchmakeSession, u32> {
        self.state.gatherings.session(gid)
    }

    fn browse_matchmake_session_no_holder(
        &mut self,
        search_criteria: MatchmakeSessionSearchCriteria,
        range: ResultRange,
    ) -> Result<Vec<MatchmakeSession>, u32> {
        Ok(self.sessions(&self.browse(&search_criteria, &range)))
    }

    fn browse_matchmake_session_with_host_urls_no_holder(
        &mut self,
        search_criteria: MatchmakeSessionSearchCriteria,
        range: ResultRange,
    ) -> Result<(Vec<MatchmakeSession>, Vec<GatheringURLs>), u32> {
        let found = self.browse(&search_criteria, &range);
        Ok((self.sessions(&found), self.urls(&found)))
    }

    fn update_matchmake_session_part(
        &mut self,
        param: UpdateMatchmakeSessionParam,
    ) -> Result<(), u32> {
        let g = self.state.gatherings.member_mut(param.gid, self.me)?;
        let has = |flag: u32| param.modification_flags & flag != 0;
        if has(change::OPEN_PARTICIPATION) {
            g.set_participation(param.open_participation);
        }
        if has(change::DESCRIPTION) {
            g.base.description = param.description;
        }
        if has(change::MIN_PARTICIPANTS) {
            g.base.min_participants = param.min_participants;
        }
        if has(change::MAX_PARTICIPANTS) {
            g.base.max_participants = param.max_participants;
        }
        let Some(s) = g.as_session_mut() else {
            return Ok(());
        };
        if has(change::ATTRIBUTES) {
            s.attribs = param.attributes;
        }
        if has(change::APPLICATION_BUFFER) {
            s.application_data = param.application_buffer;
        }
        if has(change::PROGRESS_SCORE) {
            s.progress_score = param.progress_score;
        }
        if has(change::PARAM_OVERRIDE) {
            s.param = param.param;
        } else if has(change::PARAM) {
            for (key, value) in param.param.param {
                match s.param.param.iter_mut().find(|(k, _)| *k == key) {
                    Some(slot) => slot.1 = value,
                    None => s.param.param.push((key, value)),
                }
            }
        }
        if has(change::STARTED_TIME) {
            s.started_time = param.started_time;
        }
        if has(change::USER_PASSWORD) {
            s.user_password_enabled = !param.user_password.is_empty();
            s.user_password = param.user_password;
        }
        if has(change::GAME_MODE) {
            s.game_mode = param.game_mode;
        }
        if has(change::MATCHMAKE_SYSTEM) {
            s.matchmake_system = param.matchmake_system;
        }
        if has(change::CODEWORD) {
            s.codeword = param.codeword;
        }
        Ok(())
    }

    fn request_matchmaking(&mut self, param: AutoMatchmakeParam) -> Result<u64, u32> {
        let session = self.auto_matchmake_with_param_postpone(param)?;
        Ok(session.base.id as u64)
    }

    fn withdraw_matchmaking(&mut self, request_id: u64) -> Result<(), u32> {
        super::leave(
            self.state,
            request_id as u32,
            self.me,
            event::END_PARTICIPATION,
            "",
        );
        Ok(())
    }

    fn withdraw_matchmaking_all(&mut self) -> Result<(), u32> {
        let joined: Vec<u32> = self.playing(self.me).map(|g| g.base.id).collect();
        for gid in joined {
            super::leave(self.state, gid, self.me, event::END_PARTICIPATION, "");
        }
        Ok(())
    }

    fn find_matchmake_session_by_gathering_id(
        &mut self,
        gids: Vec<u32>,
    ) -> Result<Vec<MatchmakeSession>, u32> {
        let store = &self.state.gatherings.store;
        Ok(gids
            .iter()
            .filter_map(|g| store.get(g)?.to_session())
            .collect())
    }

    fn find_matchmake_session_by_single_gathering_id(
        &mut self,
        gid: u32,
    ) -> Result<MatchmakeSession, u32> {
        self.state.gatherings.session(gid)
    }

    fn find_matchmake_session_by_owner(
        &mut self,
        pid: u64,
        range: ResultRange,
    ) -> Result<Vec<MatchmakeSession>, u32> {
        let owned: Vec<&Held> = self
            .state
            .gatherings
            .store
            .values()
            .filter(|g| g.as_session().is_some() && g.base.owner == pid)
            .collect();
        Ok(self.sessions(&range.apply(owned)))
    }

    fn find_matchmake_session_by_participant(
        &mut self,
        param: FindMatchmakeSessionByParticipantParam,
    ) -> Result<Vec<FindMatchmakeSessionByParticipantResult>, u32> {
        Ok(param
            .pids
            .iter()
            .flat_map(|pid| {
                self.playing(*pid).filter_map(|g| {
                    Some(FindMatchmakeSessionByParticipantResult {
                        revision: 0,
                        pid: *pid,
                        session: g.to_session()?,
                    })
                })
            })
            .collect())
    }

    fn browse_matchmake_session_no_holder_no_result_range(
        &mut self,
        search_criteria: MatchmakeSessionSearchCriteria,
    ) -> Result<Vec<MatchmakeSession>, u32> {
        Ok(self.sessions(&self.browse(&search_criteria, &search_criteria.range)))
    }

    fn browse_matchmake_session_with_host_urls_no_holder_no_result_range(
        &mut self,
        search_criteria: MatchmakeSessionSearchCriteria,
    ) -> Result<(Vec<MatchmakeSession>, Vec<GatheringURLs>), u32> {
        let found = self.browse(&search_criteria, &search_criteria.range);
        Ok((self.sessions(&found), self.urls(&found)))
    }
}
