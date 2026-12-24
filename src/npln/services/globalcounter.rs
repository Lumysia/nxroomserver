use std::collections::BTreeMap;
use std::sync::Arc;

use tonic::{Request, Status};

use super::super::call::{Caller, last, new_id, page, user_id_of};
use super::super::proto::nn::npln::globalcounter::v1::{
    self as pb, Count, Counter, Holder, Season,
};
use super::super::{Npln, now, timestamp, unix};
use super::{Reply, ok};

#[derive(Default)]
pub struct Counters {
    pub holders: BTreeMap<String, Holder>,
    pub counts: BTreeMap<String, Count>,
}

const DAY: i64 = 86400;

fn season_of(count: &str) -> &str {
    count
        .find("/counts/")
        .map(|at| &count[..at])
        .unwrap_or(count)
}

fn counter_of(season: &str) -> &str {
    season
        .find("/seasons/")
        .map(|at| &season[..at])
        .unwrap_or(season)
}

impl Counters {
    fn season(&self, name: &str) -> Season {
        let counts: Vec<&Count> = self
            .counts
            .values()
            .filter(|c| season_of(&c.name) == name)
            .collect();
        let users: std::collections::BTreeSet<&str> =
            counts.iter().map(|c| c.holder.as_str()).collect();
        let today = unix(now()) / DAY * DAY;
        let day = |days: i64| prost_types::Timestamp {
            seconds: today + days * DAY,
            nanos: 0,
        };
        Season {
            name: name.to_string(),
            count: counts.iter().map(|c| c.count).sum(),
            uniq_user: users.len() as i64,
            season_start_time: Some(day(-30)),
            season_end_time: Some(day(30)),
            read_final_permission: true,
            write_final_permission: true,
            read_setting_permission: Some(true),
            write_setting_permission: Some(false),
        }
    }

    fn counter(&self, name: &str) -> Counter {
        let current = self
            .counts
            .keys()
            .filter(|k| counter_of(season_of(k)) == name)
            .filter_map(|k| last(season_of(k)).parse::<i32>().ok())
            .max()
            .unwrap_or(1);
        Counter {
            name: name.to_string(),
            current_season_id: current,
            min_season_id: 1,
            resource_link: String::new(),
        }
    }
}

pub struct CounterService(pub Arc<Npln>);

#[tonic::async_trait]
impl pb::global_counter_service_server::GlobalCounterService for CounterService {
    async fn get_counter(&self, request: Request<pb::NameRequest>) -> Reply<Counter> {
        let caller = Caller::of(&self.0, &request)?;
        ok(self
            .0
            .state()
            .counters
            .counter(&caller.resolve(&request.get_ref().name)))
    }

    async fn query_counters(
        &self,
        request: Request<pb::QueryCountersRequest>,
    ) -> Reply<pb::QueryCountersResponse> {
        let caller = Caller::of(&self.0, &request)?;
        let r = request.into_inner();
        let parent = caller.resolve(&r.parent);
        let state = self.0.state();
        let names: std::collections::BTreeSet<String> = state
            .counters
            .counts
            .keys()
            .map(|k| counter_of(season_of(k)).to_string())
            .filter(|c| c.starts_with(&parent))
            .collect();
        let all: Vec<Counter> = names.iter().map(|n| state.counters.counter(n)).collect();
        let (counters, next_page_token) = page(&all, r.page_size, &r.page_token);
        ok(pb::QueryCountersResponse {
            counters,
            next_page_token,
        })
    }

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
            .counters
            .holders
            .insert(holder.name.clone(), holder.clone());
        ok(holder)
    }

    async fn update_holder(&self, request: Request<pb::UpdateHolderRequest>) -> Reply<Holder> {
        let caller = Caller::of(&self.0, &request)?;
        let r = request.into_inner();
        let input = r.holder.unwrap_or_default();
        let name = caller.resolve(&input.name);
        let mut state = self.0.state();
        let holder = state
            .counters
            .holders
            .get_mut(&name)
            .ok_or_else(|| Status::not_found("holder not found"))?;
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
        holder.update_time = Some(timestamp(now()));
        ok(holder.clone())
    }

    async fn get_holder(&self, request: Request<pb::NameRequest>) -> Reply<Holder> {
        let caller = Caller::of(&self.0, &request)?;
        let name = caller.resolve(&request.get_ref().name);
        self.0
            .state()
            .counters
            .holders
            .get(&name)
            .cloned()
            .map(tonic::Response::new)
            .ok_or_else(|| Status::not_found("holder not found"))
    }

    async fn delete_holder(&self, request: Request<pb::DeleteHolderRequest>) -> Reply<()> {
        let caller = Caller::of(&self.0, &request)?;
        let name = caller.resolve(&request.get_ref().name);
        let mut state = self.0.state();
        state.counters.holders.remove(&name);
        state.counters.counts.retain(|_, c| c.holder != name);
        ok(())
    }

    async fn list_holders(
        &self,
        request: Request<pb::ListRequest>,
    ) -> Reply<pb::ListHoldersResponse> {
        let caller = Caller::of(&self.0, &request)?;
        let r = request.into_inner();
        let parent = caller.resolve(&r.parent);
        let all: Vec<Holder> = self
            .0
            .state()
            .counters
            .holders
            .values()
            .filter(|h| h.name.starts_with(&parent))
            .cloned()
            .collect();
        let (holders, next_page_token) = page(&all, r.page_size, &r.page_token);
        ok(pb::ListHoldersResponse {
            holders,
            next_page_token,
        })
    }

    async fn get_season(&self, request: Request<pb::NameRequest>) -> Reply<Season> {
        let caller = Caller::of(&self.0, &request)?;
        ok(self
            .0
            .state()
            .counters
            .season(&caller.resolve(&request.get_ref().name)))
    }

    async fn batch_get_seasons(
        &self,
        request: Request<pb::BatchGetSeasonsRequest>,
    ) -> Reply<pb::BatchGetSeasonsResponse> {
        let caller = Caller::of(&self.0, &request)?;
        let state = self.0.state();
        let seasons = request
            .get_ref()
            .names
            .iter()
            .map(|n| state.counters.season(&caller.resolve(n)))
            .collect();
        ok(pb::BatchGetSeasonsResponse { seasons })
    }

    async fn list_seasons(
        &self,
        request: Request<pb::ListRequest>,
    ) -> Reply<pb::ListSeasonsResponse> {
        let caller = Caller::of(&self.0, &request)?;
        let r = request.into_inner();
        let parent = caller.resolve(&r.parent);
        let state = self.0.state();
        let mut names: std::collections::BTreeSet<String> = state
            .counters
            .counts
            .keys()
            .map(|k| season_of(k).to_string())
            .filter(|s| counter_of(s) == parent)
            .collect();
        names.insert(format!("{parent}/seasons/1"));
        let all: Vec<Season> = names.iter().map(|n| state.counters.season(n)).collect();
        let (seasons, next_page_token) = page(&all, r.page_size, &r.page_token);
        ok(pb::ListSeasonsResponse {
            seasons,
            next_page_token,
        })
    }

    async fn get_count(&self, request: Request<pb::NameRequest>) -> Reply<Count> {
        let caller = Caller::of(&self.0, &request)?;
        let name = caller.resolve(&request.get_ref().name);
        self.0
            .state()
            .counters
            .counts
            .get(&name)
            .cloned()
            .map(tonic::Response::new)
            .ok_or_else(|| Status::not_found("count not found"))
    }

    async fn delete_count(&self, request: Request<pb::NameRequest>) -> Reply<()> {
        let caller = Caller::of(&self.0, &request)?;
        self.0
            .state()
            .counters
            .counts
            .remove(&caller.resolve(&request.get_ref().name));
        ok(())
    }

    async fn list_counts(
        &self,
        request: Request<pb::ListCountsRequest>,
    ) -> Reply<pb::ListCountsResponse> {
        let caller = Caller::of(&self.0, &request)?;
        let r = request.into_inner();
        let parent = caller.resolve(&r.parent);
        let all: Vec<Count> = self
            .0
            .state()
            .counters
            .counts
            .values()
            .filter(|c| season_of(&c.name) == parent)
            .cloned()
            .collect();
        let (counts, next_page_token) = page(&all, r.page_size, &r.page_token);
        ok(pb::ListCountsResponse {
            counts,
            next_page_token,
        })
    }

    async fn update_count(&self, request: Request<pb::UpdateCountRequest>) -> Reply<Count> {
        let caller = Caller::of(&self.0, &request)?;
        let r = request.into_inner();
        let mut input = r.count.unwrap_or_default();
        input.name = caller.resolve(&input.name);
        let mut state = self.0.state();
        let exists = state.counters.counts.contains_key(&input.name);
        if !exists && !r.allow_missing {
            return Err(Status::not_found("count not found"));
        }
        input.update_time = Some(timestamp(now()));
        state
            .counters
            .counts
            .insert(input.name.clone(), input.clone());
        ok(input)
    }

    async fn add_count(&self, request: Request<pb::AddCountRequest>) -> Reply<Count> {
        let caller = Caller::of(&self.0, &request)?;
        let me = caller.user_id()?.to_string();
        let r = request.into_inner();
        let season = caller.resolve(&r.season);
        let mut state = self.0.state();
        let holder = state
            .counters
            .holders
            .values()
            .find(|h| user_id_of(&h.owner) == me && season.starts_with(counter_of(&h.name)))
            .map(|h| h.name.clone())
            .unwrap_or_else(|| caller.user_name(&me));
        let name = format!("{season}/counts/{}", last(&holder));
        let count = state
            .counters
            .counts
            .entry(name.clone())
            .or_insert_with(|| Count {
                name,
                holder,
                ..Count::default()
            });
        count.count = count.count.saturating_add(r.count);
        count.update_time = Some(timestamp(now()));
        ok(count.clone())
    }

    async fn move_count(&self, request: Request<pb::MoveCountRequest>) -> Reply<Count> {
        let caller = Caller::of(&self.0, &request)?;
        let r = request.into_inner();
        let from = caller.resolve(&r.count.unwrap_or_default().name);
        let mut state = self.0.state();
        let mut count = state
            .counters
            .counts
            .remove(&from)
            .ok_or_else(|| Status::not_found("count not found"))?;
        count.name = format!(
            "{}/counts/{}",
            caller.resolve(&r.destination_season),
            last(&from)
        );
        count.update_time = Some(timestamp(now()));
        state
            .counters
            .counts
            .insert(count.name.clone(), count.clone());
        ok(count)
    }

    async fn purge_count_holders(
        &self,
        request: Request<pb::PurgeCountHoldersRequest>,
    ) -> Reply<pb::PurgeCountHoldersResponse> {
        let caller = Caller::of(&self.0, &request)?;
        let r = request.into_inner();
        let parent = caller.resolve(&r.parent);
        let holder = caller.resolve(&r.holder);
        let mut state = self.0.state();
        let gone: Vec<String> = state
            .counters
            .counts
            .values()
            .filter(|c| c.name.starts_with(&parent) && (r.holder.is_empty() || c.holder == holder))
            .map(|c| c.name.clone())
            .collect();
        for name in &gone {
            state.counters.counts.remove(name);
        }
        ok(pb::PurgeCountHoldersResponse {
            purge_count: gone.len() as i32,
            purge_sample: gone.into_iter().take(10).collect(),
        })
    }
}
