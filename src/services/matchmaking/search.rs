use log::info;

use super::{Held, join};
use crate::nex::proto::matchmaking::MatchmakeSessionSearchCriteria;
use crate::services::State;

const NEAREST_NEIGHBOR: u32 = 1;
const BROADEN_RANGE: u32 = 2;
const BROADEN_RANGE_WITH_PROGRESS_SCORE: u32 = 4;
const DISTANCE_ATTRIBUTE: usize = 1;

fn ranks_by_distance(selection_method: u32) -> bool {
    matches!(
        selection_method,
        NEAREST_NEIGHBOR | BROADEN_RANGE | BROADEN_RANGE_WITH_PROGRESS_SCORE
    )
}

fn accepts(want: &str, have: u32) -> bool {
    want.is_empty() || want.split('|').any(|choice| in_range(choice, have))
}

fn in_range(want: &str, have: u32) -> bool {
    let (lo, hi) = want.split_once(',').unwrap_or((want, want));
    match (lo.trim().parse::<u32>(), hi.trim().parse::<u32>()) {
        (Ok(lo), Ok(hi)) => (lo..=hi).contains(&have),
        _ => false,
    }
}

fn accepts_attributes(c: &MatchmakeSessionSearchCriteria, have: &[u32]) -> bool {
    let ranked = ranks_by_distance(c.selection_method).then_some(DISTANCE_ATTRIBUTE);
    c.attribs.len() == have.len()
        && c.attribs
            .iter()
            .zip(have)
            .enumerate()
            .all(|(slot, (want, have))| ranked == Some(slot) || accepts(want, *have))
}

pub fn summary(c: &MatchmakeSessionSearchCriteria) -> String {
    format!(
        "mode {} attributes [{}] method {}",
        c.game_mode,
        c.attribs.join(" ; "),
        c.selection_method
    )
}

pub fn matches(c: &MatchmakeSessionSearchCriteria, automatch: bool, g: &Held) -> bool {
    let Some(s) = g.as_session() else {
        return false;
    };
    let auto = automatch;
    s.refer_gid == c.refer_gid
        && s.codeword == c.codeword
        && accepts_attributes(c, &s.attribs)
        && accepts(&c.game_mode, s.game_mode)
        && accepts(&c.matchmake_system, s.matchmake_system)
        && accepts(&c.min_participants, g.base.min_participants as u32)
        && accepts(&c.max_participants, g.base.max_participants as u32)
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
    let (outcome, gid) = match found {
        Some(g) => ("joins", g.base.id),
        None => {
            let mut wanted = wanted;
            wanted.awaiting_open = wanted.as_session().is_some_and(|s| !s.open_participation);
            ("creates", state.gatherings.register(wanted, caller))
        }
    };
    let criteria: Vec<String> = criteria.iter().map(summary).collect();
    info!(
        "search {outcome} gathering {gid}: mode {} attributes {:?}, {} criteria: {}",
        template.game_mode,
        template.attribs,
        criteria.len(),
        criteria.join(", ")
    );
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
        assert!(matches(&c(&["4|5", "", "0,1|7"]), true, &g));
        assert!(!matches(&c(&["4|6", "", ""]), true, &g));
        assert!(!matches(&c(&["4|", "", ""]), true, &g));
    }

    #[test]
    fn only_the_methods_that_rank_by_distance_leave_the_second_attribute_uncompared() {
        let mut s = MatchmakeSession {
            attribs: vec![5, 9],
            ..Default::default()
        };
        s.base.max_participants = 4;
        s.base.host = 1;
        let g = Held::session(s);
        let accepting: Vec<u32> = (0..=5)
            .filter(|method| {
                let c = MatchmakeSessionSearchCriteria {
                    attribs: vec![String::new(), "7".into()],
                    selection_method: *method,
                    ..Default::default()
                };
                matches(&c, true, &g)
            })
            .collect();
        assert_eq!(accepting, [1, 2, 4]);
    }
}
