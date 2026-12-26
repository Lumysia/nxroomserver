use std::cmp::Ordering;
use std::collections::BTreeMap;

use super::super::super::kept::named_user;
use super::super::super::proto::nn::npln::leaderboard::v1::{
    self as pb, Holder, Leaderboard, Rank, Score, leaderboard::UpdateType,
};
use super::super::super::{now, timestamp};

const PAGE: usize = 10;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Order {
    #[default]
    HighestFirst,
    LowestFirst,
}

impl Order {
    pub fn better(self, a: i64, b: i64) -> Ordering {
        match self {
            Self::HighestFirst => b.cmp(&a),
            Self::LowestFirst => a.cmp(&b),
        }
    }
}

#[derive(Default)]
pub struct Boards {
    pub holders: BTreeMap<String, Holder>,
    pub scores: BTreeMap<String, Score>,
}

const SEASONS: &str = "/seasons/";
pub const SCORE_HOLDERS: &str = "/scoreHolders/";

pub fn season_of(name: &str) -> &str {
    let Some(at) = name.find(SEASONS) else {
        return name;
    };
    let id = at + SEASONS.len();
    name[id..].find('/').map_or(name, |end| &name[..id + end])
}

impl Boards {
    pub fn owner<'a>(&'a self, score: &'a Score) -> &'a str {
        self.holders
            .get(&score.holder)
            .map_or(&score.holder, |h| &h.owner)
    }

    pub fn ranked(&self, season: &str, order: Order, only: Option<&str>) -> Vec<Score> {
        let mut list: Vec<Score> = self
            .scores
            .values()
            .filter(|s| season_of(&s.name) == season)
            .filter(|s| only.is_none() || named_user(self.owner(s)) == only)
            .cloned()
            .collect();
        list.sort_by(|a, b| {
            order.better(a.score, b.score).then_with(|| {
                let at = |s: &Score| {
                    s.update_time
                        .map(|t| (t.seconds, t.nanos))
                        .unwrap_or_default()
                };
                at(a).cmp(&at(b))
            })
        });
        let mut rank = 0;
        let mut previous = None;
        for (index, score) in list.iter_mut().enumerate() {
            if previous != Some(score.score) {
                rank = index as i32 + 1;
                previous = Some(score.score);
            }
            score.rank = Some(Rank {
                rank,
                index: index as i32,
            });
            score.holder_detail = self.holders.get(&score.holder).cloned();
        }
        list
    }
}

pub fn board(season: &str, order: Order, total: usize, scores: Vec<Score>) -> Leaderboard {
    Leaderboard {
        season: season.to_string(),
        total_count: total as i32,
        scores,
        score_order_asc: order == Order::LowestFirst,
        update_type: UpdateType::Exceed as i32,
        rank_update_time: Some(timestamp(now())),
        ..Leaderboard::default()
    }
}

pub fn window(
    season: &str,
    order: Order,
    ranked: &[Score],
    start: usize,
    page_size: i32,
) -> Leaderboard {
    let size = usize::try_from(page_size)
        .ok()
        .filter(|s| *s > 0)
        .unwrap_or(PAGE);
    let start = start.min(ranked.len());
    let end = start.saturating_add(size).min(ranked.len());
    let mut board = board(season, order, ranked.len(), ranked[start..end].to_vec());
    if start > 0 {
        board.prev_page_token = start.saturating_sub(size).to_string();
    }
    if end < ranked.len() {
        board.next_page_token = end.to_string();
    }
    board
}

pub fn chart(name: &str, ranked: impl Fn(&str) -> Vec<Score>) -> pb::Chart {
    let season = name.find("/charts/").map(|at| &name[..at]).unwrap_or(name);
    let ranked = ranked(season);
    let highest = ranked.iter().map(|s| s.score).max().unwrap_or(0);
    let lowest = ranked.iter().map(|s| s.score).min().unwrap_or(0);
    let bins = 10i64;
    let width = ((highest - lowest) / bins).max(1);
    let mut quantities = vec![0i64; bins as usize];
    for s in &ranked {
        let bin = (((s.score - lowest) / width).min(bins - 1)) as usize;
        quantities[bin] += 1;
    }
    let median = ranked.get(ranked.len() / 2).map(|s| s.score).unwrap_or(0);
    pb::Chart {
        name: name.to_string(),
        bins_size: bins as i32,
        highest_bin_score: highest,
        lowest_bin_score: lowest,
        bins_width: width,
        quantities,
        chart_update_time: Some(timestamp(now())),
        rank_update_time: Some(timestamp(now())),
        total_count: ranked.len() as i32,
        highest_score: highest,
        lowest_score: lowest,
        median_score: median,
        ..pb::Chart::default()
    }
}
