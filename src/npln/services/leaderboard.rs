use std::collections::BTreeMap;
use std::sync::Arc;

use tonic::{Request, Status};

use super::super::call::{Caller, last, new_id, page, user_id_of};
use super::super::kept::named_user;
use super::super::proto::nn::npln::leaderboard::v1::{
    self as pb, Holder, Leaderboard, Rank, Score, browse_leaderboard_request::Filter,
};
use super::super::{Npln, now, timestamp};
use super::{Reply, State, ok};

#[derive(Default)]
pub struct Boards {
    pub holders: BTreeMap<String, Holder>,
    pub scores: BTreeMap<String, Score>,
}

pub fn season_of(score_name: &str) -> &str {
    score_name
        .find("/scores/")
        .map(|at| &score_name[..at])
        .unwrap_or(score_name)
}

impl Boards {
    pub fn owner<'a>(&'a self, score: &'a Score) -> &'a str {
        self.holders
            .get(&score.holder)
            .map_or(&score.holder, |h| &h.owner)
    }

    pub fn ranked(&self, season: &str, only: Option<&str>) -> Vec<Score> {
        let mut list: Vec<Score> = self
            .scores
            .values()
            .filter(|s| season_of(&s.name) == season)
            .filter(|s| only.is_none() || named_user(self.owner(s)) == only)
            .cloned()
            .collect();
        list.sort_by(|a, b| {
            b.score.cmp(&a.score).then_with(|| {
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

fn board(
    season: &str,
    total: usize,
    scores: Vec<Score>,
    prev: String,
    next: String,
) -> Leaderboard {
    Leaderboard {
        season: season.to_string(),
        total_count: total as i32,
        scores,
        prev_page_token: prev,
        next_page_token: next,
        rank_update_time: Some(timestamp(now())),
        ..Leaderboard::default()
    }
}

pub struct LeaderboardService(pub Arc<Npln>);

impl LeaderboardService {
    fn ranked(&self, state: &State, caller: &Caller, season: &str) -> Vec<Score> {
        let me = caller.user_id().ok();
        let own_only = self.0.own_only.contains(state.account_of(me));
        state.leaderboards.ranked(season, me.filter(|_| own_only))
    }
}

#[tonic::async_trait]
impl pb::leaderboard_service_server::LeaderboardService for LeaderboardService {
    async fn create_holder(&self, request: Request<pb::CreateHolderRequest>) -> Reply<Holder> {
        let caller = Caller::of(&self.0, &request)?;
        let me = caller.user_id()?.to_string();
        let r = request.into_inner();
        let mut holder = r.holder.unwrap_or_default();
        let id = if holder.name.is_empty() {
            new_id()
        } else {
            last(&holder.name).to_string()
        };
        holder.name = format!(
            "{}/holders/{id}",
            caller.resolve(&r.parent).trim_end_matches('/')
        );
        if holder.owner.is_empty() {
            holder.owner = caller.user_name(&me);
        }
        holder.create_time = Some(timestamp(now()));
        holder.update_time = holder.create_time;
        self.0
            .state()
            .leaderboards
            .holders
            .insert(holder.name.clone(), holder.clone());
        self.0.keep_leaderboards(&caller);
        ok(holder)
    }

    async fn update_holder(&self, request: Request<pb::UpdateHolderRequest>) -> Reply<Holder> {
        let caller = Caller::of(&self.0, &request)?;
        let r = request.into_inner();
        let input = r.holder.unwrap_or_default();
        let name = caller.resolve(&input.name);
        if name.is_empty() {
            return Err(Status::invalid_argument("a holder needs a name"));
        }
        let owner = caller
            .user_id()
            .map(|me| caller.user_name(me))
            .unwrap_or_default();
        let mut state = self.0.state();
        let holder = state
            .leaderboards
            .holders
            .entry(name.clone())
            .or_insert_with(|| {
                let created = Some(timestamp(now()));
                Holder {
                    name,
                    owner,
                    create_time: created,
                    update_time: created,
                    ..Holder::default()
                }
            });
        let paths = r.update_mask.map(|m| m.paths).unwrap_or_default();
        let wants = |f: &str| paths.is_empty() || paths.iter().any(|p| p == f);
        if wants("display_name") {
            holder.display_name = input.display_name;
        }
        if wants("fields") {
            holder.fields = input.fields;
        }
        if wants("type") {
            holder.r#type = input.r#type;
        }
        if wants("resource_link") {
            holder.resource_link = input.resource_link;
        }
        holder.update_time = Some(timestamp(now()));
        let holder = holder.clone();
        drop(state);
        self.0.keep_leaderboards(&caller);
        ok(holder)
    }

    async fn get_holder(&self, request: Request<pb::NameRequest>) -> Reply<Holder> {
        let caller = Caller::of(&self.0, &request)?;
        let name = caller.resolve(&request.get_ref().name);
        self.0
            .state()
            .leaderboards
            .holders
            .get(&name)
            .cloned()
            .map(tonic::Response::new)
            .ok_or_else(|| Status::not_found("holder not found"))
    }

    async fn search_holders(
        &self,
        request: Request<pb::SearchHoldersRequest>,
    ) -> Reply<pb::SearchHoldersResponse> {
        let caller = Caller::of(&self.0, &request)?;
        let r = request.into_inner();
        let parent = caller.resolve(&r.parent);
        let owners: Vec<String> = r
            .owners
            .iter()
            .map(|o| user_id_of(&caller.resolve(o)).to_string())
            .collect();
        let found: Vec<Holder> = self
            .0
            .state()
            .leaderboards
            .holders
            .values()
            .filter(|h| h.name.starts_with(&parent))
            .filter(|h| owners.is_empty() || owners.iter().any(|o| o == user_id_of(&h.owner)))
            .cloned()
            .collect();
        let (holders, next_page_token) = page(&found, r.page_size, &r.page_token);
        ok(pb::SearchHoldersResponse {
            holders,
            next_page_token,
        })
    }

    async fn delete_holder(&self, request: Request<pb::NameRequest>) -> Reply<()> {
        let caller = Caller::of(&self.0, &request)?;
        let name = caller.resolve(&request.get_ref().name);
        let mut state = self.0.state();
        state.leaderboards.holders.remove(&name);
        state.leaderboards.scores.retain(|_, s| s.holder != name);
        drop(state);
        self.0.keep_leaderboards(&caller);
        ok(())
    }

    async fn register_score(&self, request: Request<pb::RegisterScoreRequest>) -> Reply<Score> {
        let caller = Caller::of(&self.0, &request)?;
        caller.user_id()?;
        let r = request.into_inner();
        let mut score = r.score.unwrap_or_default();
        score.name = caller.resolve(&score.name);
        score.holder = caller.resolve(&score.holder);
        if !score.name.contains("/scores/") {
            score.name = format!(
                "{}/scores/{}",
                score.name.trim_end_matches('/'),
                last(&score.holder)
            );
        }
        score.update_time = Some(timestamp(now()));
        score.rank = None;
        let mut state = self.0.state();
        let boards = &mut state.leaderboards;
        let keep_old = !r.force
            && boards
                .scores
                .get(&score.name)
                .is_some_and(|old| old.score >= score.score);
        if !keep_old {
            boards.scores.insert(score.name.clone(), score.clone());
        }
        let ranked = self.ranked(&state, &caller, season_of(&score.name));
        drop(state);
        self.0.keep_leaderboards(&caller);
        ok(ranked
            .into_iter()
            .find(|s| s.name == score.name)
            .unwrap_or(score))
    }

    async fn get_score(&self, request: Request<pb::NameRequest>) -> Reply<Score> {
        let caller = Caller::of(&self.0, &request)?;
        let name = caller.resolve(&request.get_ref().name);
        let state = self.0.state();
        self.ranked(&state, &caller, season_of(&name))
            .into_iter()
            .find(|s| s.name == name)
            .map(tonic::Response::new)
            .ok_or_else(|| Status::not_found("score not found"))
    }

    async fn delete_score(&self, request: Request<pb::NameRequest>) -> Reply<()> {
        let caller = Caller::of(&self.0, &request)?;
        let name = caller.resolve(&request.get_ref().name);
        self.0.state().leaderboards.scores.remove(&name);
        self.0.keep_leaderboards(&caller);
        ok(())
    }

    async fn browse_leaderboard(
        &self,
        request: Request<pb::BrowseLeaderboardRequest>,
    ) -> Reply<pb::LeaderboardResponse> {
        let caller = Caller::of(&self.0, &request)?;
        let r = request.into_inner();
        let season = caller.resolve(&r.season);
        let state = self.0.state();
        let ranked = self.ranked(&state, &caller, &season);
        let total = ranked.len();
        let board = match r.filter {
            Some(Filter::Holders(f)) => {
                let holders: Vec<String> = f.holders.iter().map(|h| caller.resolve(h)).collect();
                board(
                    &season,
                    total,
                    ranked
                        .into_iter()
                        .filter(|s| holders.contains(&s.holder))
                        .collect(),
                    String::new(),
                    String::new(),
                )
            }
            Some(Filter::Near(f)) => {
                let target = caller.resolve(&f.target_holder);
                let size = if f.page_size > 0 {
                    f.page_size as usize
                } else {
                    10
                };
                let at = ranked.iter().position(|s| s.holder == target).unwrap_or(0);
                let start = f
                    .page_token
                    .parse()
                    .unwrap_or_else(|_| at.saturating_sub(size / 2));
                let end = (start + size).min(ranked.len());
                let next = if end < ranked.len() {
                    end.to_string()
                } else {
                    String::new()
                };
                let prev = if start > 0 {
                    start.saturating_sub(size).to_string()
                } else {
                    String::new()
                };
                board(
                    &season,
                    total,
                    ranked[start.min(end)..end].to_vec(),
                    prev,
                    next,
                )
            }
            Some(Filter::Range(f)) => {
                let size = if f.page_size > 0 {
                    f.page_size as usize
                } else {
                    10
                };
                let start = f
                    .page_token
                    .parse()
                    .unwrap_or(f.offset.max(0) as usize)
                    .min(ranked.len());
                let end = (start + size).min(ranked.len());
                let next = if end < ranked.len() {
                    end.to_string()
                } else {
                    String::new()
                };
                let prev = if start > 0 {
                    start.saturating_sub(size).to_string()
                } else {
                    String::new()
                };
                board(&season, total, ranked[start..end].to_vec(), prev, next)
            }
            None => board(&season, total, ranked, String::new(), String::new()),
        };
        ok(pb::LeaderboardResponse {
            leaderboard: Some(board),
        })
    }

    async fn browse_indexes_leaderboard(
        &self,
        request: Request<pb::BrowseIndexesLeaderboardRequest>,
    ) -> Reply<pb::LeaderboardResponse> {
        let caller = Caller::of(&self.0, &request)?;
        let r = request.into_inner();
        let season = caller.resolve(&r.season);
        let state = self.0.state();
        let ranked = self.ranked(&state, &caller, &season);
        let scores = r
            .indexes
            .iter()
            .filter_map(|i| ranked.get(*i as usize).cloned())
            .collect();
        ok(pb::LeaderboardResponse {
            leaderboard: Some(board(
                &season,
                ranked.len(),
                scores,
                String::new(),
                String::new(),
            )),
        })
    }

    async fn purge_score_holders(
        &self,
        request: Request<pb::PurgeScoreHoldersRequest>,
    ) -> Reply<pb::PurgeResponse> {
        let caller = Caller::of(&self.0, &request)?;
        let r = request.into_inner();
        let season = caller.resolve(&r.season);
        let holder = caller.resolve(&r.holder);
        let mut state = self.0.state();
        let gone: Vec<String> = state
            .leaderboards
            .scores
            .values()
            .filter(|s| season_of(&s.name) == season && (r.holder.is_empty() || s.holder == holder))
            .map(|s| s.name.clone())
            .collect();
        for name in &gone {
            state.leaderboards.scores.remove(name);
        }
        drop(state);
        self.0.keep_leaderboards(&caller);
        ok(pb::PurgeResponse {
            purge_count: gone.len() as i32,
            purge_sample: gone.into_iter().take(10).collect(),
        })
    }

    async fn purge_user_scores(
        &self,
        request: Request<pb::PurgeUserScoresRequest>,
    ) -> Reply<pb::PurgeResponse> {
        let caller = Caller::of(&self.0, &request)?;
        let user = user_id_of(&caller.resolve(&request.get_ref().user)).to_string();
        let mut state = self.0.state();
        let boards = &mut state.leaderboards;
        let owned: Vec<String> = boards
            .holders
            .values()
            .filter(|h| user_id_of(&h.owner) == user)
            .map(|h| h.name.clone())
            .collect();
        let gone: Vec<String> = boards
            .scores
            .values()
            .filter(|s| owned.contains(&s.holder))
            .map(|s| s.name.clone())
            .collect();
        for name in &gone {
            boards.scores.remove(name);
        }
        drop(state);
        self.0.keep_leaderboards(&caller);
        ok(pb::PurgeResponse {
            purge_count: gone.len() as i32,
            purge_sample: gone.into_iter().take(10).collect(),
        })
    }

    async fn get_category(&self, request: Request<pb::NameRequest>) -> Reply<pb::Category> {
        let caller = Caller::of(&self.0, &request)?;
        ok(pb::Category {
            name: caller.resolve(&request.get_ref().name),
            current_season: 1,
            min_season: 1,
        })
    }

    async fn get_chart(&self, request: Request<pb::NameRequest>) -> Reply<pb::Chart> {
        let caller = Caller::of(&self.0, &request)?;
        let name = caller.resolve(&request.get_ref().name);
        let state = self.0.state();
        ok(chart(&name, |season| self.ranked(&state, &caller, season)))
    }

    async fn batch_get_charts(
        &self,
        request: Request<pb::BatchGetChartsRequest>,
    ) -> Reply<pb::BatchGetChartsResponse> {
        let caller = Caller::of(&self.0, &request)?;
        let state = self.0.state();
        let charts = request
            .get_ref()
            .names
            .iter()
            .map(|n| {
                chart(&caller.resolve(n), |season| {
                    self.ranked(&state, &caller, season)
                })
            })
            .collect();
        ok(pb::BatchGetChartsResponse { charts })
    }

    async fn fetch_rank_score(
        &self,
        request: Request<pb::FetchRankScoreRequest>,
    ) -> Reply<pb::FetchRankScoreResponse> {
        let caller = Caller::of(&self.0, &request)?;
        let name = caller.resolve(&request.get_ref().score);
        let state = self.0.state();
        let rank_score = self
            .ranked(&state, &caller, season_of(&name))
            .into_iter()
            .find(|s| s.name == name);
        ok(pb::FetchRankScoreResponse { rank_score })
    }

    async fn find_rank_scores(
        &self,
        request: Request<pb::FindRankScoresRequest>,
    ) -> Reply<pb::FindRankScoresResponse> {
        let caller = Caller::of(&self.0, &request)?;
        let r = request.into_inner();
        let state = self.0.state();
        let ranked = self.ranked(&state, &caller, &caller.resolve(&r.season));
        let find_rank_scores = r
            .names
            .iter()
            .map(|n| {
                let name = caller.resolve(n);
                let found = ranked
                    .iter()
                    .find(|s| s.name == name || s.holder == name)
                    .cloned();
                pb::find_rank_scores_response::Found {
                    request_score: n.clone(),
                    found: found.is_some(),
                    rank_score: found,
                }
            })
            .collect();
        ok(pb::FindRankScoresResponse { find_rank_scores })
    }

    async fn retrieve_scores_by_percentiles(
        &self,
        request: Request<pb::RetrieveScoresByPercentilesRequest>,
    ) -> Reply<pb::RetrieveScoresByPercentilesResponse> {
        let caller = Caller::of(&self.0, &request)?;
        let r = request.into_inner();
        let state = self.0.state();
        let ranked = self.ranked(&state, &caller, &caller.resolve(&r.season));
        let index = ((r.percentile / 100.0) * ranked.len() as f64).floor() as usize;
        let score = ranked
            .get(index.min(ranked.len().saturating_sub(1)))
            .cloned();
        ok(pb::RetrieveScoresByPercentilesResponse {
            percentile_score: vec![pb::retrieve_scores_by_percentiles_response::Percentile {
                request_percentile: r.percentile,
                score,
            }],
            rank_update_time: Some(timestamp(now())),
        })
    }

    async fn retrieve_quantile_scores(
        &self,
        request: Request<pb::RetrieveQuantileScoresRequest>,
    ) -> Reply<pb::RetrieveQuantileScoresResponse> {
        let caller = Caller::of(&self.0, &request)?;
        let r = request.into_inner();
        let state = self.0.state();
        let quantile_scores = r
            .quantile_scores
            .into_iter()
            .map(|mut q| {
                let season = if q.season.is_empty() {
                    caller.resolve(&r.season)
                } else {
                    caller.resolve(&q.season)
                };
                let ranked = self.ranked(&state, &caller, &season);
                let index = (q.quantile.clamp(0.0, 1.0) * ranked.len().saturating_sub(1) as f64)
                    .round() as usize;
                q.score = ranked.get(index).map(|s| s.score).unwrap_or_default();
                q.season = season;
                q.rank_update_time = Some(timestamp(now()));
                q
            })
            .collect();
        ok(pb::RetrieveQuantileScoresResponse { quantile_scores })
    }

    async fn get_season(&self, request: Request<pb::NameRequest>) -> Reply<pb::Season> {
        let caller = Caller::of(&self.0, &request)?;
        let name = caller.resolve(&request.get_ref().name);
        let count = self.ranked(&self.0.state(), &caller, &name).len() as i32;
        ok(pb::Season {
            name,
            read_final_permission: true,
            write_final_permission: true,
            rank_update_time: Some(timestamp(now())),
            count,
            ..pb::Season::default()
        })
    }

    async fn estimate_score_rank(
        &self,
        request: Request<pb::EstimateScoreRankRequest>,
    ) -> Reply<pb::EstimateScoreRankResponse> {
        let caller = Caller::of(&self.0, &request)?;
        let r = request.into_inner();
        let state = self.0.state();
        let better = self
            .ranked(&state, &caller, &caller.resolve(&r.season))
            .iter()
            .filter(|s| s.score > r.score)
            .count();
        ok(pb::EstimateScoreRankResponse {
            estimated_score_rank: Some(pb::estimate_score_rank_response::Estimate {
                score: r.score,
                estimated_rank: better as i64 + 1,
            }),
        })
    }
}

fn chart(name: &str, ranked: impl Fn(&str) -> Vec<Score>) -> pb::Chart {
    let season = name.find("/charts/").map(|at| &name[..at]).unwrap_or(name);
    let ranked = ranked(season);
    let highest = ranked.first().map(|s| s.score).unwrap_or(0);
    let lowest = ranked.last().map(|s| s.score).unwrap_or(0);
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
