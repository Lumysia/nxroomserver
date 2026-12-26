use super::{Caller, Npln, game_session, last, page, pb, user_id_of, values};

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
        let search = self.search(caller, &query.game_session_search_config);
        let prefix = caller.named("gameSessions", "");
        let mut state = self.state();
        let signed_in = caller
            .user_id()
            .is_ok_and(|id| state.users.get(id).is_some());
        let mut found = Vec::new();
        let mut joinable = 0;
        let mut user_matches = 0;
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
            if !users.is_empty()
                && !room.members.iter().any(|member| {
                    let id = user_id_of(&member.user);
                    users.iter().any(|u| state.users.same_player(u, id))
                })
            {
                continue;
            }
            user_matches += 1;
            let properties = room.properties();
            let asked = query.properties.as_ref();
            let fits = match search {
                Some(s) => {
                    last(&room.config) == s.of
                        && room.joinable()
                        && s.asks.met(asked, properties.as_ref())
                }
                None => values::wanted(properties.as_ref(), asked),
            };
            if !fits {
                continue;
            }
            private += usize::from(!session.is_public);
            found.push(room.view());
        }
        if let Ok(me) = caller.user_id() {
            state.sessions.journal.listed(me, found.len());
        }
        drop(state);
        let (game_sessions, next_page_token) = page(&found, query.page_size, &query.page_token);
        crate::npln::rpc::detail(|| {
            format!(
                "joinable={joinable} user_matches={user_matches} property_matches={} private={private}",
                found.len()
            )
        });
        pb::QueryGameSessionsResponse {
            game_sessions,
            next_page_token,
        }
    }
}
