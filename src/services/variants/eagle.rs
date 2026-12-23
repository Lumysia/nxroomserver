use crate::nex::proto::matchmaking::{
    MatchmakeRefereeEndRoundParam, MatchmakeRefereeRound, MatchmakeRefereeStats,
    MatchmakeRefereeStatsInitParam, MatchmakeRefereeStatsTarget, matchmake_referee as common,
};
use crate::nex::proto::matchmaking_eagle::{MatchmakeRefereeStartRoundParam, matchmake_referee};
use crate::nex::proto::ranking2::Ranking2EstimateScoreRankOutput;
use crate::nex::proto::ranking2_eagle::{Ranking2EstimateMyScoreRankInput, ranking2};
use crate::services::Call;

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
            personal_data_category: round.category,
            gid: round.gid,
            pids: round.pids.clone(),
            ..Default::default()
        })
    }

    fn end_round(&mut self, param: MatchmakeRefereeEndRoundParam) -> Result<(), u32> {
        common::Handler::end_round(self, param)
    }

    fn end_round_with_partial_report(
        &mut self,
        param: MatchmakeRefereeEndRoundParam,
    ) -> Result<(), u32> {
        common::Handler::end_round(self, param)
    }

    fn end_round_without_report(&mut self, round_id: u64) -> Result<(), u32> {
        common::Handler::end_round_without_report(self, round_id)
    }

    fn get_round_participants(&mut self, round_id: u64) -> Result<Vec<u64>, u32> {
        common::Handler::get_round_participants(self, round_id)
    }

    fn get_not_summarized_round(&mut self) -> Result<Vec<MatchmakeRefereeRound>, u32> {
        common::Handler::get_not_summarized_round(self)
    }

    fn get_round(&mut self, round: u64) -> Result<MatchmakeRefereeRound, u32> {
        common::Handler::get_round(self, round)
    }

    fn get_stats_primary(
        &mut self,
        target: MatchmakeRefereeStatsTarget,
    ) -> Result<MatchmakeRefereeStats, u32> {
        common::Handler::get_stats_primary(self, target)
    }

    fn get_stats_primaries(
        &mut self,
        targets: Vec<MatchmakeRefereeStatsTarget>,
    ) -> Result<(Vec<MatchmakeRefereeStats>, Vec<u32>), u32> {
        common::Handler::get_stats_primaries(self, targets)
    }

    fn get_stats_all(
        &mut self,
        target: MatchmakeRefereeStatsTarget,
    ) -> Result<Vec<MatchmakeRefereeStats>, u32> {
        common::Handler::get_stats_all(self, target)
    }

    fn create_stats(
        &mut self,
        param: MatchmakeRefereeStatsInitParam,
    ) -> Result<MatchmakeRefereeStats, u32> {
        common::Handler::create_stats(self, param)
    }

    fn get_or_create_stats(
        &mut self,
        param: MatchmakeRefereeStatsInitParam,
    ) -> Result<MatchmakeRefereeStats, u32> {
        common::Handler::get_or_create_stats(self, param)
    }

    fn reset_stats(&mut self) -> Result<(), u32> {
        common::Handler::reset_stats(self)
    }
}

impl ranking2::Handler for Call<'_> {
    fn get_estimate_my_score_rank(
        &mut self,
        input: Ranking2EstimateMyScoreRankInput,
    ) -> Result<Ranking2EstimateScoreRankOutput, u32> {
        let ranked = self.state.ranking2.ranked(input.category, self.only());
        let mine = ranked.iter().position(|(pid, _)| *pid == self.me);
        Ok(Ranking2EstimateScoreRankOutput {
            revision: 0,
            rank: mine.map(|i| i as u32 + 1).unwrap_or(0),
            length: ranked.len() as u32,
            score: mine.map(|i| ranked[i].1).unwrap_or(0),
            category: input.category,
            season: 0,
            sampling_rate: 0,
        })
    }
}
