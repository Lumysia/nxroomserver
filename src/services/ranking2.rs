use std::collections::BTreeMap;

use super::Call;
use super::records::{Listing, hex_u32, hex_u64};
use crate::nex::proto::ranking2::{
    Ranking2CategorySetting, Ranking2ChartInfo, Ranking2ChartInfoInput, Ranking2CommonData,
    Ranking2EstimateScoreRankInput, Ranking2EstimateScoreRankOutput, Ranking2GetByListParam,
    Ranking2GetParam, Ranking2Info, Ranking2RankData, Ranking2ScoreData, ranking2,
};
use crate::nex::types::datetime_now;
use crate::nex::wire::Structure;

const MODE_AROUND_SELF: u8 = 1;
const LOWEST_RANK: u32 = 1000;

#[derive(Default)]
pub struct Boards {
    scores: BTreeMap<u32, BTreeMap<u64, u32>>,
    common_data: BTreeMap<u64, Ranking2CommonData>,
}

impl Boards {
    pub fn list(&self, listing: &mut Listing) {
        for (category, scores) in &self.scores {
            for (pid, score) in scores {
                listing.add(
                    format!("scores/{category:08x}/{pid:016x}"),
                    *pid,
                    score.to_le_bytes().to_vec(),
                );
            }
        }
        for (pid, data) in &self.common_data {
            listing.add(format!("common/{pid:016x}"), *pid, data.bytes());
        }
    }

    pub fn take(&mut self, key: &str, value: Option<&[u8]>) -> Option<()> {
        if let Some(rest) = key.strip_prefix("scores/") {
            let (category, pid) = rest.split_once('/')?;
            let (category, pid) = (hex_u32(category)?, hex_u64(pid)?);
            match value {
                Some(bytes) => {
                    let score = u32::from_le_bytes(bytes.try_into().ok()?);
                    self.scores.entry(category).or_default().insert(pid, score);
                }
                None => {
                    self.scores.get_mut(&category).map(|s| s.remove(&pid));
                }
            }
        } else {
            let pid = hex_u64(key.strip_prefix("common/")?)?;
            match value {
                Some(bytes) => {
                    self.common_data
                        .insert(pid, Ranking2CommonData::parse(bytes).ok()?);
                }
                None => {
                    self.common_data.remove(&pid);
                }
            }
        }
        Some(())
    }

    pub fn ranked(&self, category: u32, only: Option<u64>) -> Vec<(u64, u32)> {
        let mut rows: Vec<(u64, u32)> = self
            .scores
            .get(&category)
            .map(|s| {
                s.iter()
                    .filter(|(p, _)| only.is_none_or(|me| me == **p))
                    .map(|(p, s)| (*p, *s))
                    .collect()
            })
            .unwrap_or_default();
        rows.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
        rows
    }

    fn info(&self, rows: impl Iterator<Item = (usize, (u64, u32))>, total: usize) -> Ranking2Info {
        Ranking2Info {
            revision: 0,
            data: rows
                .map(|(i, (pid, score))| Ranking2RankData {
                    revision: 0,
                    misc: 0,
                    unique_id: 0,
                    pid,
                    rank: i as u32 + 1,
                    score,
                    common_data: self.common_data.get(&pid).cloned().unwrap_or_default(),
                })
                .collect(),
            lowest_rank: total as u32,
            num_entries: total as u32,
            season: 0,
        }
    }

    fn chart(&self, input: &Ranking2ChartInfoInput, only: Option<u64>) -> Ranking2ChartInfo {
        let category = input.chart_index;
        let scores: Vec<u32> = self
            .ranked(category, only)
            .into_iter()
            .map(|(_, s)| s)
            .collect();
        let (highest, lowest) = (
            scores.first().copied().unwrap_or(0),
            scores.last().copied().unwrap_or(0),
        );
        let sum: f64 = scores.iter().map(|s| *s as f64).sum();
        Ranking2ChartInfo {
            revision: 0,
            create_time: datetime_now(),
            index: input.chart_index,
            category,
            season: 0,
            bins_size: 1,
            sampling_rate: 1,
            score_order: true,
            estimate_length: scores.len() as u32,
            estimate_highest_score: highest,
            estimate_lowest_score: lowest,
            estimate_median_score: scores.get(scores.len() / 2).copied().unwrap_or(0),
            estimate_average_score: if scores.is_empty() {
                0.0
            } else {
                sum / scores.len() as f64
            },
            highest_bins_score: highest,
            lowest_bins_score: lowest,
            bins_width: highest - lowest + 1,
            attribute1: 0,
            attribute2: 0,
            quantities: vec![scores.len() as u32],
        }
    }
}

impl ranking2::Handler for Call<'_> {
    fn put_score(&mut self, socres: Vec<Ranking2ScoreData>, _unique_id: u64) -> Result<(), u32> {
        for score in socres {
            self.state
                .ranking2
                .scores
                .entry(score.category)
                .or_default()
                .insert(self.me, score.score);
        }
        Ok(())
    }

    fn get_common_data(
        &mut self,
        _option_flags: u32,
        pid: u64,
        _unique_id: u64,
    ) -> Result<Ranking2CommonData, u32> {
        let common = &self.state.ranking2.common_data;
        let pid = self.holder_among(pid, common.keys().copied());
        Ok(common.get(&pid).cloned().unwrap_or_default())
    }

    fn put_common_data(&mut self, data: Ranking2CommonData, _unique_id: u64) -> Result<(), u32> {
        self.state.ranking2.common_data.insert(self.me, data);
        Ok(())
    }

    fn delete_common_data(&mut self, _unique_id: u64) -> Result<(), u32> {
        self.state.ranking2.common_data.remove(&self.me);
        Ok(())
    }

    fn get_ranking(&mut self, param: Ranking2GetParam) -> Result<Ranking2Info, u32> {
        let boards = &self.state.ranking2;
        let ranked = boards.ranked(param.category, self.only());
        let count = param.count as usize;
        let me = self.holder_among(param.pid, ranked.iter().map(|(pid, _)| *pid));
        let start = match param.mode {
            MODE_AROUND_SELF => ranked
                .iter()
                .position(|(p, _)| *p == me)
                .map(|i| i.saturating_sub(count / 2))
                .unwrap_or(0),
            _ => param.offset as usize,
        };
        let total = ranked.len();
        let rows = ranked
            .into_iter()
            .enumerate()
            .skip(start)
            .take(count.max(1));
        Ok(boards.info(rows, total))
    }

    fn get_ranking_by_principal_id(
        &mut self,
        param: Ranking2GetByListParam,
        pids: Vec<u64>,
    ) -> Result<Ranking2Info, u32> {
        let boards = &self.state.ranking2;
        let ranked = boards.ranked(param.category, self.only());
        let total = ranked.len();
        let pids: Vec<u64> = pids
            .iter()
            .map(|pid| self.holder_among(*pid, ranked.iter().map(|(pid, _)| *pid)))
            .collect();
        let rows = ranked
            .into_iter()
            .enumerate()
            .filter(|(_, (p, _))| pids.contains(p));
        Ok(boards.info(rows, total))
    }

    fn get_category_setting(&mut self, _category: u32) -> Result<Ranking2CategorySetting, u32> {
        Ok(Ranking2CategorySetting {
            revision: 0,
            min_score: 0,
            max_score: u32::MAX,
            lowest_rank: LOWEST_RANK,
            reset_month: 0,
            reset_day: 0,
            reset_hour: 0,
            reset_mode: 0,
            max_seasons_to_go_back: 0,
            score_order: true,
        })
    }

    fn get_ranking_chart(
        &mut self,
        input: Ranking2ChartInfoInput,
    ) -> Result<Ranking2ChartInfo, u32> {
        Ok(self.state.ranking2.chart(&input, self.only()))
    }

    fn get_ranking_charts(
        &mut self,
        inputs: Vec<Ranking2ChartInfoInput>,
    ) -> Result<Vec<Ranking2ChartInfo>, u32> {
        let only = self.only();
        Ok(inputs
            .iter()
            .map(|i| self.state.ranking2.chart(i, only))
            .collect())
    }

    fn get_estimate_score_rank(
        &mut self,
        input: Ranking2EstimateScoreRankInput,
    ) -> Result<Ranking2EstimateScoreRankOutput, u32> {
        let ranked = self.state.ranking2.ranked(input.category, self.only());
        Ok(Ranking2EstimateScoreRankOutput {
            revision: 0,
            rank: ranked.iter().filter(|(_, s)| *s > input.score).count() as u32 + 1,
            length: ranked.len() as u32,
            score: input.score,
            category: input.category,
            season: 0,
            sampling_rate: 0,
        })
    }
}
