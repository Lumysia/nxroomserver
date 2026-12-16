use std::collections::BTreeMap;

use super::Call;
use super::notify::{self, event};
use super::records::{Listing, hex_u32, hex_u64};
use crate::nex::proto::matchmaking::{
    MatchmakeRefereeEndRoundParam, MatchmakeRefereePersonalRoundResult, MatchmakeRefereeRound,
    MatchmakeRefereeStartRoundParam, MatchmakeRefereeStats, MatchmakeRefereeStatsInitParam,
    MatchmakeRefereeStatsTarget, matchmake_referee,
};
use crate::nex::result;
use crate::nex::wire::Structure;

pub mod error {
    pub const ALREADY_EXISTS: u32 = 0x806F_0003;
    pub const NOT_PARTICIPATED_ROUND: u32 = 0x806F_0005;
    pub const STATS_NOT_FOUND: u32 = 0x806F_0006;
    pub const ROUND_NOT_FOUND: u32 = 0x806F_0007;
}

pub mod outcome {
    pub const WIN: u32 = 1;
    pub const LOSS: u32 = 2;
    pub const DRAW: u32 = 3;
}

const STARTED: u32 = 0;
const SUMMARIZED: u32 = 2;

pub struct Round {
    pub category: u32,
    pub gid: u32,
    pub pids: Vec<u64>,
    pub state: u32,
    pub results: Vec<MatchmakeRefereePersonalRoundResult>,
}

#[derive(Default)]
pub struct Rounds {
    pub rounds: BTreeMap<u64, Round>,
    next_id: u64,
    pub stats: BTreeMap<(u64, u32), MatchmakeRefereeStats>,
}

impl Rounds {
    pub fn list(&self, listing: &mut Listing) {
        for ((pid, category), stats) in &self.stats {
            listing.add(
                format!("stats/{pid:016x}/{category:08x}"),
                *pid,
                stats.bytes(),
            );
        }
    }

    pub fn take(&mut self, key: &str, value: Option<&[u8]>) -> Option<()> {
        let (pid, category) = key.strip_prefix("stats/")?.split_once('/')?;
        let at = (hex_u64(pid)?, hex_u32(category)?);
        match value {
            Some(bytes) => {
                self.stats
                    .insert(at, MatchmakeRefereeStats::parse(bytes).ok()?);
            }
            None => {
                self.stats.remove(&at);
            }
        }
        Some(())
    }

    pub fn start(&mut self, category: u32, gid: u32, pids: Vec<u64>) -> u64 {
        self.next_id += 1;
        self.rounds.insert(
            self.next_id,
            Round {
                category,
                gid,
                pids,
                state: STARTED,
                results: Vec::new(),
            },
        );
        self.next_id
    }

    pub fn round(&self, id: u64) -> Result<&Round, u32> {
        self.rounds.get(&id).ok_or(error::ROUND_NOT_FOUND)
    }

    pub fn view(&self, id: u64) -> Result<MatchmakeRefereeRound, u32> {
        let round = self.round(id)?;
        Ok(MatchmakeRefereeRound {
            revision: 0,
            id,
            gid: round.gid,
            state: round.state,
            personal_data_category: round.category,
            results: round.results.clone(),
        })
    }

    pub fn end(
        &mut self,
        id: u64,
        by: u64,
        results: Vec<MatchmakeRefereePersonalRoundResult>,
    ) -> Result<Vec<u64>, u32> {
        let round = self.rounds.get_mut(&id).ok_or(error::ROUND_NOT_FOUND)?;
        if !round.pids.contains(&by) {
            return Err(error::NOT_PARTICIPATED_ROUND);
        }
        if round.state == SUMMARIZED {
            return Ok(Vec::new());
        }
        round.state = SUMMARIZED;
        round.results = results;
        let category = round.category;
        for r in &round.results {
            let Some(stats) = self.stats.get_mut(&(r.pid, category)) else {
                continue;
            };
            match r.round_win_loss {
                outcome::WIN => {
                    stats.recent_win += 1;
                    stats.total_win += 1;
                }
                outcome::LOSS => {
                    stats.recent_loss += 1;
                    stats.total_loss += 1;
                }
                outcome::DRAW => {
                    stats.recent_draw += 1;
                    stats.total_draw += 1;
                }
                _ => {}
            }
            stats.rating_value = stats.rating_value.saturating_add_signed(r.rating_change);
        }
        Ok(round.pids.clone())
    }

    pub fn stats_of(
        &self,
        target: &MatchmakeRefereeStatsTarget,
        me: u64,
    ) -> Result<MatchmakeRefereeStats, u32> {
        let pid = if target.pid == 0 { me } else { target.pid };
        self.stats
            .get(&(pid, target.category))
            .cloned()
            .ok_or(error::STATS_NOT_FOUND)
    }

    pub fn create(
        &mut self,
        pid: u64,
        param: &MatchmakeRefereeStatsInitParam,
    ) -> MatchmakeRefereeStats {
        let stats = MatchmakeRefereeStats {
            unique_id: 0,
            category: param.category,
            pid,
            rating_value: param.initial_rating,
            ..Default::default()
        };
        self.stats.insert((pid, param.category), stats.clone());
        stats
    }
}

impl Call<'_> {
    pub fn start_round(&mut self, category: u32, gid: u32, pids: Vec<u64>) -> Result<u64, u32> {
        let g = self.state.gatherings.get(gid)?;
        if !g.participants.contains(&self.me) {
            return Err(result::NOT_PARTICIPATED);
        }
        let id = self.state.referee.start(category, gid, pids.clone());
        let started = notify::event(self.me, event::ROUND_STARTED, id, gid as u64, "");
        notify::send(self.state, &pids, &started);
        Ok(id)
    }

    pub fn end_round(
        &mut self,
        id: u64,
        results: Vec<MatchmakeRefereePersonalRoundResult>,
    ) -> Result<(), u32> {
        let players = self.state.referee.end(id, self.me, results)?;
        let summarized = notify::event(self.me, event::ROUND_SUMMARIZED, id, 0, "");
        notify::send(self.state, &players, &summarized);
        Ok(())
    }
}

impl matchmake_referee::Handler for Call<'_> {
    fn start_round(&mut self, param: MatchmakeRefereeStartRoundParam) -> Result<u64, u32> {
        self.start_round(param.personal_data_category, param.gid, param.pids)
    }

    fn get_start_round_param(
        &mut self,
        round_id: u64,
    ) -> Result<MatchmakeRefereeStartRoundParam, u32> {
        let round = self.state.referee.round(round_id)?;
        Ok(MatchmakeRefereeStartRoundParam {
            revision: 0,
            personal_data_category: round.category,
            gid: round.gid,
            pids: round.pids.clone(),
        })
    }

    fn end_round(&mut self, param: MatchmakeRefereeEndRoundParam) -> Result<(), u32> {
        self.end_round(param.round_id, param.results)
    }

    fn end_round_without_report(&mut self, round_id: u64) -> Result<(), u32> {
        self.end_round(round_id, Vec::new())
    }

    fn get_round_participants(&mut self, round_id: u64) -> Result<Vec<u64>, u32> {
        Ok(self.state.referee.round(round_id)?.pids.clone())
    }

    fn get_not_summarized_round(&mut self) -> Result<Vec<MatchmakeRefereeRound>, u32> {
        let rounds = &self.state.referee;
        Ok(rounds
            .rounds
            .iter()
            .filter(|(_, r)| r.state != SUMMARIZED && r.pids.contains(&self.me))
            .filter_map(|(id, _)| rounds.view(*id).ok())
            .collect())
    }

    fn get_round(&mut self, round: u64) -> Result<MatchmakeRefereeRound, u32> {
        self.state.referee.view(round)
    }

    fn get_stats_primary(
        &mut self,
        target: MatchmakeRefereeStatsTarget,
    ) -> Result<MatchmakeRefereeStats, u32> {
        self.state.referee.stats_of(&target, self.me)
    }

    fn get_stats_primaries(
        &mut self,
        targets: Vec<MatchmakeRefereeStatsTarget>,
    ) -> Result<(Vec<MatchmakeRefereeStats>, Vec<u32>), u32> {
        let mut stats = Vec::new();
        let mut codes = Vec::new();
        for target in &targets {
            match self.state.referee.stats_of(target, self.me) {
                Ok(found) => {
                    stats.push(found);
                    codes.push(result::SUCCESS);
                }
                Err(code) => {
                    stats.push(MatchmakeRefereeStats::default());
                    codes.push(code);
                }
            }
        }
        Ok((stats, codes))
    }

    fn get_stats_all(
        &mut self,
        target: MatchmakeRefereeStatsTarget,
    ) -> Result<Vec<MatchmakeRefereeStats>, u32> {
        let pid = if target.pid == 0 { self.me } else { target.pid };
        Ok(self
            .state
            .referee
            .stats
            .iter()
            .filter(|((owner, _), _)| *owner == pid)
            .map(|(_, stats)| stats.clone())
            .collect())
    }

    fn create_stats(
        &mut self,
        param: MatchmakeRefereeStatsInitParam,
    ) -> Result<MatchmakeRefereeStats, u32> {
        if self
            .state
            .referee
            .stats
            .contains_key(&(self.me, param.category))
        {
            return Err(error::ALREADY_EXISTS);
        }
        Ok(self.state.referee.create(self.me, &param))
    }

    fn get_or_create_stats(
        &mut self,
        param: MatchmakeRefereeStatsInitParam,
    ) -> Result<MatchmakeRefereeStats, u32> {
        let found = self
            .state
            .referee
            .stats
            .get(&(self.me, param.category))
            .cloned();
        Ok(found.unwrap_or_else(|| self.state.referee.create(self.me, &param)))
    }

    fn reset_stats(&mut self) -> Result<(), u32> {
        let me = self.me;
        self.state.referee.stats.retain(|(pid, _), _| *pid != me);
        Ok(())
    }
}
