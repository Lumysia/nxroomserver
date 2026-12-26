use std::collections::BTreeMap;

use super::Call;
use super::records::{Listing, hex_u32, hex_u64};
use crate::nex::proto::ranking::{
    RankingCachedResult, RankingChangeAttributesParam, RankingOrderParam, RankingRankData,
    RankingResult, RankingScoreData, RankingStats, ranking, ranking_stat_flags,
};
use crate::nex::stream::{Reader, Writer};
use crate::nex::types::{datetime_from_unix, datetime_now, now_unix};

pub const NOT_FOUND: u32 = 0x8067_0005;

const ORDER_DESCENDING: u8 = 1;
const UPDATE_ALWAYS: u8 = 1;
const ORDINAL: u8 = 1;
const NO_GROUP: u8 = 255;
const MODE_NEAR: u8 = 1;
const MODE_FRIEND_NEAR: u8 = 3;
const MODE_USER: u8 = 4;
const CHANGE_GROUPS: u8 = 0x1;
const CHANGE_PARAM: u8 = 0x2;
const CACHE_SECONDS: u64 = 300;

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Score {
    pub score: u32,
    pub descending: bool,
    pub groups: Vec<u8>,
    pub param: u64,
    pub time: u64,
}

impl Score {
    pub fn bytes(&self) -> Vec<u8> {
        let mut w = Writer::new();
        w.u32(self.score)
            .bool(self.descending)
            .qbuffer(&self.groups)
            .u64(self.param)
            .u64(self.time);
        w.into_bytes()
    }

    pub fn parse(bytes: &[u8]) -> Option<Self> {
        let mut r = Reader::new(bytes);
        Some(Self {
            score: r.u32().ok()?,
            descending: r.bool().ok()?,
            groups: r.qbuffer().ok()?.to_vec(),
            param: r.u64().ok()?,
            time: r.u64().ok()?,
        })
    }
}

pub type Holder = (u64, u64);

#[derive(Default)]
pub struct Boards {
    pub scores: BTreeMap<u32, BTreeMap<Holder, Score>>,
    pub common_data: BTreeMap<Holder, Vec<u8>>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    pub pid: u64,
    pub unique_id: u64,
    pub rank: u32,
    pub score: Score,
}

impl Boards {
    pub fn list(&self, listing: &mut Listing) {
        for (category, scores) in &self.scores {
            for ((pid, id), score) in scores {
                listing.add(
                    format!("scores/{category:08x}/{pid:016x}/{id:016x}"),
                    *pid,
                    score.bytes(),
                );
            }
        }
        for ((pid, id), data) in &self.common_data {
            listing.add(format!("common/{pid:016x}/{id:016x}"), *pid, data.clone());
        }
    }

    pub fn take(&mut self, key: &str, value: Option<&[u8]>) -> Option<()> {
        let mut parts = key.split('/');
        match parts.next()? {
            "scores" => {
                let category = hex_u32(parts.next()?)?;
                let holder = (hex_u64(parts.next()?)?, hex_u64(parts.next()?)?);
                match value {
                    Some(bytes) => {
                        let score = Score::parse(bytes)?;
                        self.scores
                            .entry(category)
                            .or_default()
                            .insert(holder, score);
                    }
                    None => {
                        self.scores.get_mut(&category).map(|s| s.remove(&holder));
                    }
                }
            }
            "common" => {
                let holder = (hex_u64(parts.next()?)?, hex_u64(parts.next()?)?);
                match value {
                    Some(bytes) => {
                        self.common_data.insert(holder, bytes.to_vec());
                    }
                    None => {
                        self.common_data.remove(&holder);
                    }
                }
            }
            _ => return None,
        }
        Some(())
    }

    pub fn put(&mut self, category: u32, holder: Holder, data: &RankingScoreData) {
        let descending = data.order == ORDER_DESCENDING;
        let board = self.scores.entry(category).or_default();
        let better = |old: &Score| {
            if descending {
                data.score > old.score
            } else {
                data.score < old.score
            }
        };
        let keep =
            data.update_mode != UPDATE_ALWAYS && board.get(&holder).is_some_and(|old| !better(old));
        if !keep {
            board.insert(
                holder,
                Score {
                    score: data.score,
                    descending,
                    groups: data.groups.clone(),
                    param: data.param,
                    time: now_unix(),
                },
            );
        }
    }

    pub fn ranked(&self, category: u32, order: &RankingOrderParam, only: Option<u64>) -> Vec<Row> {
        let Some(board) = self.scores.get(&category) else {
            return Vec::new();
        };
        let mut rows: Vec<(&Holder, &Score)> = board
            .iter()
            .filter(|((pid, _), _)| only.is_none_or(|me| me == *pid))
            .filter(|(_, s)| {
                order.group_index == NO_GROUP
                    || s.groups.get(order.group_index as usize) == Some(&order.group_num)
            })
            .collect();
        let descending = rows.first().is_some_and(|(_, s)| s.descending);
        rows.sort_by(|a, b| {
            let by_score = if descending {
                b.1.score.cmp(&a.1.score)
            } else {
                a.1.score.cmp(&b.1.score)
            };
            by_score.then(a.1.time.cmp(&b.1.time)).then(a.0.cmp(b.0))
        });
        let mut out: Vec<Row> = Vec::with_capacity(rows.len());
        for (i, (holder, score)) in rows.into_iter().enumerate() {
            let tied = out
                .last()
                .filter(|prev| order.order_calc != ORDINAL && prev.score.score == score.score);
            out.push(Row {
                pid: holder.0,
                unique_id: holder.1,
                rank: tied.map(|prev| prev.rank).unwrap_or(i as u32 + 1),
                score: score.clone(),
            });
        }
        out
    }

    pub fn data(&self, category: u32, row: &Row) -> RankingRankData {
        RankingRankData {
            revision: 0,
            pid: row.pid,
            unique_id: row.unique_id,
            rank: row.rank,
            category,
            score: row.score.score,
            groups: row.score.groups.clone(),
            param: row.score.param,
            common_data: self
                .common_data
                .get(&(row.pid, row.unique_id))
                .or_else(|| self.common_data.get(&(row.pid, 0)))
                .cloned()
                .unwrap_or_default(),
            update_time: datetime_from_unix(row.score.time),
        }
    }

    fn result(&self, category: u32, rows: &[Row], total: usize) -> RankingResult {
        RankingResult {
            revision: 0,
            data: rows.iter().map(|row| self.data(category, row)).collect(),
            total: total as u32,
            since_time: datetime_from_unix(0),
        }
    }

    fn window(
        &self,
        mode: u8,
        order: &RankingOrderParam,
        rows: Vec<Row>,
        selected: &[Holder],
    ) -> Vec<Row> {
        let count = (order.count as usize).max(1);
        let is_selected = |row: &Row| {
            selected
                .iter()
                .any(|(pid, id)| row.pid == *pid && (*id == 0 || row.unique_id == *id))
        };
        match mode {
            MODE_NEAR | MODE_FRIEND_NEAR => {
                let start = rows
                    .iter()
                    .position(is_selected)
                    .map(|i| i.saturating_sub(count / 2))
                    .unwrap_or(0);
                rows.into_iter().skip(start).take(count).collect()
            }
            MODE_USER => rows.into_iter().filter(is_selected).collect(),
            _ => rows
                .into_iter()
                .skip(order.offset as usize)
                .take(count)
                .collect(),
        }
    }

    fn cached(
        &self,
        category: u32,
        order: &RankingOrderParam,
        only: Option<u64>,
    ) -> RankingCachedResult {
        let rows = self.ranked(category, order, only);
        let total = rows.len();
        let top: Vec<Row> = rows
            .into_iter()
            .skip(order.offset as usize)
            .take((order.count as usize).max(1))
            .collect();
        RankingCachedResult {
            revision: 0,
            base: self.result(category, &top, total),
            created_time: datetime_now(),
            expired_time: datetime_from_unix(now_unix() + CACHE_SECONDS),
            max_length: order.count,
        }
    }
}

impl Call<'_> {
    fn holder(&self, unique_id: u64) -> Holder {
        (self.me, unique_id)
    }
}

impl ranking::Handler for Call<'_> {
    fn upload_score(&mut self, score_data: RankingScoreData, unique_id: u64) -> Result<(), u32> {
        let holder = self.holder(unique_id);
        self.state
            .ranking
            .put(score_data.category, holder, &score_data);
        Ok(())
    }

    fn delete_score(&mut self, category: u32, unique_id: u64) -> Result<(), u32> {
        let holder = self.holder(unique_id);
        if let Some(board) = self.state.ranking.scores.get_mut(&category) {
            board.remove(&holder);
        }
        Ok(())
    }

    fn delete_all_scores(&mut self, unique_id: u64) -> Result<(), u32> {
        let holder = self.holder(unique_id);
        for board in self.state.ranking.scores.values_mut() {
            board.remove(&holder);
        }
        Ok(())
    }

    fn upload_common_data(&mut self, common_data: Vec<u8>, unique_id: u64) -> Result<(), u32> {
        let holder = self.holder(unique_id);
        self.state.ranking.common_data.insert(holder, common_data);
        Ok(())
    }

    fn delete_common_data(&mut self, unique_id: u64) -> Result<(), u32> {
        let holder = self.holder(unique_id);
        self.state.ranking.common_data.remove(&holder);
        Ok(())
    }

    fn get_common_data(&mut self, unique_id: u64) -> Result<Vec<u8>, u32> {
        let boards = &self.state.ranking;
        boards
            .common_data
            .get(&self.holder(unique_id))
            .or_else(|| {
                boards
                    .common_data
                    .iter()
                    .find(|((_, id), _)| unique_id != 0 && *id == unique_id)
                    .map(|(_, data)| data)
            })
            .cloned()
            .ok_or(NOT_FOUND)
    }

    fn change_attributes(
        &mut self,
        category: u32,
        param: RankingChangeAttributesParam,
        unique_id: u64,
    ) -> Result<(), u32> {
        let holder = self.holder(unique_id);
        let score = self
            .state
            .ranking
            .scores
            .get_mut(&category)
            .and_then(|board| board.get_mut(&holder))
            .ok_or(NOT_FOUND)?;
        if param.flags & CHANGE_GROUPS != 0 {
            score.groups = param.groups;
        }
        if param.flags & CHANGE_PARAM != 0 {
            score.param = param.param;
        }
        Ok(())
    }

    fn change_all_attributes(
        &mut self,
        param: RankingChangeAttributesParam,
        unique_id: u64,
    ) -> Result<(), u32> {
        let holder = self.holder(unique_id);
        for score in self
            .state
            .ranking
            .scores
            .values_mut()
            .filter_map(|board| board.get_mut(&holder))
        {
            if param.flags & CHANGE_GROUPS != 0 {
                score.groups = param.groups.clone();
            }
            if param.flags & CHANGE_PARAM != 0 {
                score.param = param.param;
            }
        }
        Ok(())
    }

    fn get_ranking(
        &mut self,
        mode: u8,
        category: u32,
        order: RankingOrderParam,
        unique_id: u64,
        pid: u64,
    ) -> Result<RankingResult, u32> {
        let boards = &self.state.ranking;
        let rows = boards.ranked(category, &order, self.only());
        let total = rows.len();
        let pid = self.holder_among(pid, rows.iter().map(|row| row.pid));
        let selected = [(pid, unique_id)];
        let shown = boards.window(mode, &order, rows, &selected);
        if shown.is_empty() {
            return Err(NOT_FOUND);
        }
        Ok(boards.result(category, &shown, total))
    }

    fn get_approx_order(
        &mut self,
        category: u32,
        order: RankingOrderParam,
        score: u32,
        _unique_id: u64,
        _pid: u64,
    ) -> Result<u32, u32> {
        let rows = self.state.ranking.ranked(category, &order, self.only());
        let descending = rows.first().is_some_and(|r| r.score.descending);
        let ahead = rows
            .iter()
            .filter(|r| {
                if descending {
                    r.score.score > score
                } else {
                    r.score.score < score
                }
            })
            .count();
        Ok(ahead as u32 + 1)
    }

    fn get_stats(
        &mut self,
        category: u32,
        order: RankingOrderParam,
        flags: u32,
    ) -> Result<RankingStats, u32> {
        let scores: Vec<f64> = self
            .state
            .ranking
            .ranked(category, &order, self.only())
            .iter()
            .map(|r| r.score.score as f64)
            .collect();
        let total: f64 = scores.iter().sum();
        let lowest = scores.iter().copied().fold(f64::INFINITY, f64::min);
        let highest = scores.iter().copied().fold(0.0, f64::max);
        let all = [
            (ranking_stat_flags::RANKING_COUNT, scores.len() as f64),
            (ranking_stat_flags::TOTAL_SCORE, total),
            (
                ranking_stat_flags::LOWEST_SCORE,
                if scores.is_empty() { 0.0 } else { lowest },
            ),
            (ranking_stat_flags::HIGHEST_SCORE, highest),
            (
                ranking_stat_flags::AVERAGE_SCORE,
                if scores.is_empty() {
                    0.0
                } else {
                    total / scores.len() as f64
                },
            ),
        ];
        Ok(RankingStats {
            revision: 0,
            stats: all
                .iter()
                .map(|(flag, value)| if flags & flag != 0 { *value } else { 0.0 })
                .collect(),
        })
    }

    fn get_ranking_by_pid_list(
        &mut self,
        pids: Vec<u64>,
        mode: u8,
        category: u32,
        order: RankingOrderParam,
        _unique_id: u64,
    ) -> Result<RankingResult, u32> {
        let boards = &self.state.ranking;
        let rows = boards.ranked(category, &order, self.only());
        let total = rows.len();
        let selected: Vec<Holder> = pids
            .iter()
            .map(|pid| self.holder_among(*pid, rows.iter().map(|row| row.pid)))
            .map(|pid| (pid, 0))
            .collect();
        let shown = match mode {
            MODE_NEAR | MODE_FRIEND_NEAR => boards.window(mode, &order, rows, &selected),
            _ => boards.window(MODE_USER, &order, rows, &selected),
        };
        Ok(boards.result(category, &shown, total))
    }

    fn get_ranking_by_unique_id_list(
        &mut self,
        ids: Vec<u64>,
        _mode: u8,
        category: u32,
        order: RankingOrderParam,
        _unique_id: u64,
    ) -> Result<RankingResult, u32> {
        let boards = &self.state.ranking;
        let rows = boards.ranked(category, &order, self.only());
        let total = rows.len();
        let shown: Vec<Row> = rows
            .into_iter()
            .filter(|row| ids.contains(&row.unique_id))
            .collect();
        Ok(boards.result(category, &shown, total))
    }

    fn get_cached_topx_ranking(
        &mut self,
        category: u32,
        order: RankingOrderParam,
    ) -> Result<RankingCachedResult, u32> {
        Ok(self.state.ranking.cached(category, &order, self.only()))
    }

    fn get_cached_topx_rankings(
        &mut self,
        categories: Vec<u32>,
        order: Vec<RankingOrderParam>,
    ) -> Result<Vec<RankingCachedResult>, u32> {
        let (boards, only) = (&self.state.ranking, self.only());
        Ok(categories
            .iter()
            .zip(
                order
                    .iter()
                    .chain(std::iter::repeat(&RankingOrderParam::default())),
            )
            .map(|(category, order)| boards.cached(*category, order, only))
            .collect())
    }
}
