use std::time::{Duration, Instant};

use log::info;

use super::{Caller, Npln, game_session, page, pb, user_id_of, values};

impl Npln {
    pub(super) fn query_sessions(
        &self,
        caller: &Caller,
        query: pb::QueryGameSessionsRequest,
    ) -> pb::QueryGameSessionsResponse {
        let users: Vec<_> = query
            .users
            .iter()
            .map(|u| user_id_of(&caller.resolve(u)).to_owned())
            .collect();
        let prefix = caller.named("gameSessions", "");
        let mut state = self.state();
        let signed_in = caller
            .user_id()
            .is_ok_and(|id| state.users.get(id).is_some());
        let last = &mut state.sessions.last_query_log;
        let log = last.is_none_or(|t| t.elapsed() >= Duration::from_secs(2));
        if log {
            *last = Some(Instant::now());
        }
        let mut found = Vec::new();
        let mut joinable = 0;
        let mut user_matches = 0;
        let mut private = 0;
        let mut rejected = None;
        for room in state.sessions.rooms.values() {
            let session = &room.session;
            if !session.name.starts_with(&prefix)
                || session.state != game_session::State::Active as i32
                || !session.can_participate
                || room.vacancy() < query.min_vacancy_count.max(0)
            {
                continue;
            }
            joinable += 1;
            if !session.is_public && !signed_in {
                continue;
            }
            if !users.is_empty()
                && !room.members.iter().any(|member| {
                    let id = user_id_of(&member.user);
                    users.iter().any(|u| state.users.same_player(u, id))
                })
            {
                continue;
            }
            user_matches += 1;
            if !values::wanted(session.properties.as_ref(), query.properties.as_ref()) {
                if log && rejected.is_none() {
                    rejected = Some(session.properties.clone());
                }
                continue;
            }
            private += usize::from(!session.is_public);
            found.push(room.view());
        }
        drop(state);
        let (game_sessions, next_page_token) = page(&found, query.page_size, &query.page_token);
        if log {
            let candidate = rejected
                .as_ref()
                .or_else(|| found.first().map(|s| &s.properties))
                .and_then(Option::as_ref);
            info!(
                "NPLN QueryGameSessions users={} min_vacancy={} joinable={joinable} user_matches={user_matches} property_matches={} private={private} returned={} config={:?} query={:?} candidate={candidate:?}",
                users.len(),
                query.min_vacancy_count,
                found.len(),
                game_sessions.len(),
                query.game_session_search_config,
                query.properties
            );
        }
        pb::QueryGameSessionsResponse {
            game_sessions,
            next_page_token,
        }
    }
}
