use super::{Held, join};
use crate::nex::proto::matchmaking::MatchmakeSessionSearchCriteria;
use crate::services::State;

fn in_range(want: &str, have: u32) -> bool {
    if want.is_empty() {
        return true;
    }
    match want.split_once(',') {
        Some((lo, hi)) => match (lo.trim().parse::<u32>(), hi.trim().parse::<u32>()) {
            (Ok(lo), Ok(hi)) => (lo..=hi).contains(&have),
            _ => false,
        },
        None => want.trim().parse::<u32>().is_ok_and(|v| v == have),
    }
}

pub fn matches(c: &MatchmakeSessionSearchCriteria, automatch: bool, g: &Held) -> bool {
    let Some(s) = g.as_session() else {
        return false;
    };
    let auto = automatch;
    s.refer_gid == c.refer_gid
        && s.codeword == c.codeword
        && s.attribs.len() == c.attribs.len()
        && c.attribs
            .iter()
            .zip(&s.attribs)
            .enumerate()
            .all(|(i, (want, have))| i == 1 && c.selection_method != 0 || in_range(want, *have))
        && in_range(&c.game_mode, s.game_mode)
        && in_range(&c.matchmake_system, s.matchmake_system)
        && in_range(&c.min_participants, g.base.min_participants as u32)
        && in_range(&c.max_participants, g.base.max_participants as u32)
        && (!(auto || c.vacant_only) || g.has_room_for(c.vacant_participants.max(1) as usize))
        && (auto || !c.exclude_locked || s.open_participation)
        && (!auto || g.open_to_automatch())
        && (!(auto || c.exclude_non_host_pid) || g.base.host != 0)
        && (!(auto || c.exclude_user_password) || !s.user_password_enabled)
        && (!(auto || c.exclude_system_password) || g.system_password.is_empty())
}

pub fn find_or_create(
    state: &mut State,
    caller: u64,
    wanted: Held,
    criteria: &[MatchmakeSessionSearchCriteria],
    message: &str,
    extra: &[u64],
) -> Result<u32, u32> {
    let template = wanted.as_session().cloned().unwrap_or_default();
    let found = state.gatherings.store.values().find(|g| {
        g.has_room_for(1 + extra.len())
            && if criteria.is_empty() {
                g.as_session().is_some_and(|s| {
                    s.game_mode == template.game_mode
                        && s.matchmake_system == template.matchmake_system
                        && g.open_to_automatch()
                        && g.system_password.is_empty()
                        && !s.user_password_enabled
                })
            } else {
                criteria.iter().any(|c| matches(c, true, g))
            }
    });
    let gid = match found {
        Some(g) => g.base.id,
        None => {
            let mut wanted = wanted;
            wanted.awaiting_open = wanted.as_session().is_some_and(|s| !s.open_participation);
            state.gatherings.register(wanted, caller)
        }
    };
    join(state, gid, caller, extra, message)?;
    Ok(gid)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::nex::proto::matchmaking::MatchmakeSession;

    #[test]
    fn criteria() {
        let mut s = MatchmakeSession {
            game_mode: 2,
            attribs: vec![5, 9, 1],
            ..Default::default()
        };
        s.base.max_participants = 4;
        s.base.host = 1;
        let g = Held::session(s);
        let c = |attribs: &[&str]| MatchmakeSessionSearchCriteria {
            attribs: attribs.iter().map(|s| s.to_string()).collect(),
            game_mode: "2".into(),
            ..Default::default()
        };
        assert!(matches(&c(&["5", "", ""]), true, &g));
        assert!(matches(&c(&["1,6", "9", "1"]), true, &g));
        assert!(!matches(&c(&["6", "", ""]), true, &g));
        assert!(!matches(&c(&["5", ""]), true, &g));
    }
}
