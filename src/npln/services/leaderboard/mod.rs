mod boards;

use std::cmp::Ordering;
use std::sync::Arc;

use tonic::{Request, Status};

use super::super::call::{Caller, last, new_id, page, user_id_of};
use super::super::proto::nn::npln::leaderboard::v1::{
    self as pb, Holder, Score, browse_leaderboard_request::Filter,
};
use super::super::{Npln, now, timestamp};
use super::{Reply, State, ok};
pub use boards::{Boards, Order, SCORE_HOLDERS, season_of};
use boards::{board, chart, window};

fn resolve(caller: &Caller, name: &str) -> String {
    let name = caller.resolve(name);
    let own = |collection: &str| {
        let parent = name.strip_suffix("/default")?;
        (last(parent) == collection).then(|| parent.to_string())
    };
    let own = ["holders", "scoreHolders", "scores"]
        .into_iter()
        .find_map(own);
    match (own, caller.user_id()) {
        (Some(parent), Ok(me)) => format!("{parent}/{me}"),
        _ => name,
    }
}

pub struct LeaderboardService(pub Arc<Npln>);

impl LeaderboardService {
    fn ranked(&self, state: &State, caller: &Caller, season: &str) -> Vec<Score> {
        let me = caller.user_id().ok();
        let own_only = self.0.own_only.contains(state.account_of(me));
        state
            .leaderboards
            .ranked(season, self.order(caller), me.filter(|_| own_only))
    }

    fn order(&self, caller: &Caller) -> Order {
        self.0.title_for(&caller.tenant).score_order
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
            resolve(&caller, &r.parent).trim_end_matches('/')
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
        let name = resolve(&caller, &input.name);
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
        let name = resolve(&caller, &request.get_ref().name);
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
        let parent = resolve(&caller, &r.parent);
        let owners: Vec<String> = r
            .owners
            .iter()
            .map(|o| user_id_of(&resolve(&caller, o)).to_string())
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
        let name = resolve(&caller, &request.get_ref().name);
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
        score.name = resolve(&caller, &score.name);
        score.holder = resolve(&caller, &score.holder);
        if season_of(&score.name) == score.name {
            score.name = format!("{}{SCORE_HOLDERS}{}", score.name, last(&score.holder));
        }
        score.update_time = Some(timestamp(now()));
        score.rank = None;
        let order = self.order(&caller);
        let mut state = self.0.state();
        let boards = &mut state.leaderboards;
        let keep_old = !r.force
            && boards
                .scores
                .get(&score.name)
                .is_some_and(|old| order.better(old.score, score.score) != Ordering::Greater);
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
        let name = resolve(&caller, &request.get_ref().name);
        let state = self.0.state();
        self.ranked(&state, &caller, season_of(&name))
            .into_iter()
            .find(|s| s.name == name)
            .map(tonic::Response::new)
            .ok_or_else(|| Status::not_found("score not found"))
    }

    async fn delete_score(&self, request: Request<pb::NameRequest>) -> Reply<()> {
        let caller = Caller::of(&self.0, &request)?;
        let name = resolve(&caller, &request.get_ref().name);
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
        let season = resolve(&caller, &r.season);
        let state = self.0.state();
        let ranked = self.ranked(&state, &caller, &season);
        let order = self.order(&caller);
        let board = match r.filter {
            Some(Filter::Holders(f)) => {
                let holders: Vec<String> = f.holders.iter().map(|h| resolve(&caller, h)).collect();
                let total = ranked.len();
                let scores = ranked
                    .into_iter()
                    .filter(|s| holders.contains(&s.holder))
                    .collect();
                board(&season, order, total, scores)
            }
            Some(Filter::Near(f)) => {
                let target = resolve(&caller, &f.target_holder);
                let start = f.page_token.parse().unwrap_or_else(|_| {
                    let at = ranked.iter().position(|s| s.holder == target);
                    at.unwrap_or(0)
                        .saturating_sub(f.page_size.max(0) as usize / 2)
                });
                window(&season, order, &ranked, start, f.page_size)
            }
            Some(Filter::Range(f)) => {
                let start = f.page_token.parse().unwrap_or(f.offset.max(0) as usize);
                window(&season, order, &ranked, start, f.page_size)
            }
            None => board(&season, order, ranked.len(), ranked),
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
        let season = resolve(&caller, &r.season);
        let state = self.0.state();
        let ranked = self.ranked(&state, &caller, &season);
        let scores = r
            .indexes
            .iter()
            .filter_map(|i| ranked.get(*i as usize).cloned())
            .collect();
        ok(pb::LeaderboardResponse {
            leaderboard: Some(board(&season, self.order(&caller), ranked.len(), scores)),
        })
    }

    async fn purge_score_holders(
        &self,
        request: Request<pb::PurgeScoreHoldersRequest>,
    ) -> Reply<pb::PurgeResponse> {
        let caller = Caller::of(&self.0, &request)?;
        let r = request.into_inner();
        let season = resolve(&caller, &r.season);
        let holder = resolve(&caller, &r.holder);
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
        let user = user_id_of(&resolve(&caller, &request.get_ref().user)).to_string();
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
            name: resolve(&caller, &request.get_ref().name),
            current_season: 1,
            min_season: 1,
        })
    }

    async fn get_chart(&self, request: Request<pb::NameRequest>) -> Reply<pb::Chart> {
        let caller = Caller::of(&self.0, &request)?;
        let name = resolve(&caller, &request.get_ref().name);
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
                chart(&resolve(&caller, n), |season| {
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
        let name = resolve(&caller, &request.get_ref().score);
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
        let ranked = self.ranked(&state, &caller, &resolve(&caller, &r.season));
        let find_rank_scores = r
            .names
            .iter()
            .map(|n| {
                let name = resolve(&caller, n);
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
        let ranked = self.ranked(&state, &caller, &resolve(&caller, &r.season));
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
                    resolve(&caller, &r.season)
                } else {
                    resolve(&caller, &q.season)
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
        let name = resolve(&caller, &request.get_ref().name);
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
        let order = self.order(&caller);
        let better = self
            .ranked(&state, &caller, &resolve(&caller, &r.season))
            .iter()
            .filter(|s| order.better(s.score, r.score) == Ordering::Less)
            .count();
        ok(pb::EstimateScoreRankResponse {
            estimated_score_rank: Some(pb::estimate_score_rank_response::Estimate {
                score: r.score,
                estimated_rank: better as i64 + 1,
            }),
        })
    }
}
