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
        let mut found = Vec::new();
        let mut joinable = 0;
        let mut user_matches = 0;
        let mut alternate = 0;
        let mut private = 0;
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
            if !users.is_empty() && !users.iter().any(|u| room.has(u)) {
                let matches_player = room.members.iter().any(|member| {
                    let id = user_id_of(&member.user);
                    users.iter().any(|u| state.users.same_player(u, id))
                });
                if !matches_player {
                    continue;
                }
                alternate += 1;
            }
            user_matches += 1;
            if !values::wanted(session.properties.as_ref(), query.properties.as_ref()) {
                continue;
            }
            private += usize::from(!session.is_public);
            found.push(room.view());
        }
        let last = &mut state.sessions.last_query_log;
        let log = last.is_none_or(|t| t.elapsed() >= Duration::from_secs(2));
        if log {
            *last = Some(Instant::now());
        }
        drop(state);
        let (game_sessions, next_page_token) = page(&found, query.page_size, &query.page_token);
        if log {
            info!(
                "NPLN QueryGameSessions users={} min_vacancy={} joinable={joinable} user_matches={user_matches} alternate={alternate} property_matches={} private={private} returned={}",
                users.len(),
                query.min_vacancy_count,
                found.len(),
                game_sessions.len()
            );
        }
        pb::QueryGameSessionsResponse {
            game_sessions,
            next_page_token,
        }
    }
}
