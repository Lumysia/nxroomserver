use std::collections::BTreeMap;

use crate::nex::proto::matchmaking::{SimplePlayingSession, matchmake_extension};
use crate::nex::proto::matchmaking_mk8d::{
    SimpleSearchObject, SimpleSearchParam, matchmake_extension_mk8d,
    simple_search_condition_operator as operator,
};
use crate::nex::proto::ranking::RankingScoreData;
use crate::nex::proto::ranking_mk8d::{
    CommonDataList, CompetitionRankingGetScoreParam, CompetitionRankingInfo,
    CompetitionRankingInfoGetParam, CompetitionRankingScoreData, CompetitionRankingScoreInfo,
    CompetitionRankingUploadScoreParam, ScorePack, ranking_mk8d,
};
use crate::nex::result;
use crate::nex::types::datetime_now;
use crate::services::Call;
use crate::services::matchmaking::{check_passwords, join};

const NO_TEAM: u8 = 255;

#[derive(Default)]
struct Entry {
    score: u32,
    team: u8,
    updated: u64,
    metadata: Vec<u8>,
}

#[derive(Default)]
struct Season {
    entries: BTreeMap<u64, Entry>,
    team_scores: BTreeMap<u8, u32>,
}

#[derive(Default)]
pub struct Tournaments {
    objects: BTreeMap<u32, SimpleSearchObject>,
    next_id: u32,
    favorites: BTreeMap<u64, Vec<u32>>,
    seasons: BTreeMap<(u32, u32), Season>,
    packs: BTreeMap<(u64, u32), Vec<u8>>,
}

impl Tournaments {
    fn add(&mut self, mut object: SimpleSearchObject, owner: u64) -> SimpleSearchObject {
        self.next_id += 1;
        object.id = self.next_id;
        object.owner = owner;
        if object.community_code.is_empty() {
            let code = rand::random::<u64>() % 1_000_000_000_000;
            object.community_code = format!("{code:012}");
        }
        self.objects.insert(object.id, object.clone());
        object
    }

    fn owned(&mut self, id: u32, owner: u64) -> Result<&mut SimpleSearchObject, u32> {
        let object = self.objects.get_mut(&id).ok_or(result::INVALID_ARGUMENT)?;
        if object.owner != owner {
            return Err(result::ACCESS_DENIED);
        }
        Ok(object)
    }

    fn team_scores(season: &Season) -> Vec<u32> {
        let teams = season.team_scores.keys().max().map(|t| *t as usize + 1);
        (0..teams.unwrap_or(0))
            .map(|team| season.team_scores.get(&(team as u8)).copied().unwrap_or(0))
            .collect()
    }
}

fn holds(have: u32, operator: u32, want: u32) -> bool {
    match operator {
        operator::EQUAL => have == want,
        operator::GREATER_THAN => have > want,
        operator::LESS_THAN => have < want,
        operator::GREATER_THAN_OR_EQUAL => have >= want,
        operator::LESS_THAN_OR_EQUAL => have <= want,
        _ => true,
    }
}

fn found(object: &SimpleSearchObject, param: &SimpleSearchParam) -> bool {
    (param.id == 0 || param.id == object.id)
        && (param.owner == 0 || param.owner == object.owner)
        && (param.community_code.is_empty() || param.community_code == object.community_code)
        && param
            .conditions
            .iter()
            .zip(&object.attributes)
            .all(|(condition, have)| holds(*have, condition.operator, condition.value))
}

impl matchmake_extension_mk8d::Handler for Call<'_> {
    fn create_simple_search_object(&mut self, object: SimpleSearchObject) -> Result<u32, u32> {
        Ok(self.state.tournaments.add(object, self.me).id)
    }

    fn update_simple_search_object(
        &mut self,
        id: u32,
        object: SimpleSearchObject,
    ) -> Result<(), u32> {
        let held = self.state.tournaments.owned(id, self.me)?;
        let kept = (held.owner, held.community_code.clone());
        *held = SimpleSearchObject {
            id,
            owner: kept.0,
            community_code: kept.1,
            ..object
        };
        Ok(())
    }

    fn delete_simple_search_object(&mut self, id: u32) -> Result<(), u32> {
        self.state.tournaments.owned(id, self.me)?;
        self.state.tournaments.objects.remove(&id);
        Ok(())
    }

    fn search_simple_search_object(
        &mut self,
        param: SimpleSearchParam,
    ) -> Result<Vec<SimpleSearchObject>, u32> {
        let all = self.state.tournaments.objects.values();
        Ok(param
            .range
            .apply(all.filter(|o| found(o, &param)).cloned().collect()))
    }

    fn search_simple_search_object_by_object_ids(
        &mut self,
        ids: Vec<u32>,
    ) -> Result<Vec<SimpleSearchObject>, u32> {
        let objects = &self.state.tournaments.objects;
        Ok(ids
            .iter()
            .filter_map(|id| objects.get(id).cloned())
            .collect())
    }

    fn join_matchmake_session_with_extra_participants(
        &mut self,
        gid: u32,
        join_message: String,
        _ignore_blacklist: bool,
        _participation_count: u16,
        _extra_participants: u32,
    ) -> Result<Vec<u8>, u32> {
        check_passwords(self.state.gatherings.get(gid)?, "", "")?;
        join(self.state, gid, self.me, &[], &join_message)?;
        Ok(self.state.gatherings.session_key(gid))
    }

    fn custom_get_simple_playing_session(
        &mut self,
        pids: Vec<u64>,
        include_login_user: bool,
    ) -> Result<Vec<SimplePlayingSession>, u32> {
        matchmake_extension::Handler::get_simple_playing_session(self, pids, include_login_user)
    }

    fn create_competition(
        &mut self,
        competition: SimpleSearchObject,
    ) -> Result<SimpleSearchObject, u32> {
        Ok(self.state.tournaments.add(competition, self.me))
    }

    fn delete_competition(&mut self, id: u32) -> Result<(), u32> {
        self.delete_simple_search_object(id)
    }

    fn register_favorite_competition(&mut self, id: u32) -> Result<(), u32> {
        let list = self.state.tournaments.favorites.entry(self.me).or_default();
        if !list.contains(&id) {
            list.push(id);
        }
        Ok(())
    }

    fn unregister_favorite_competition(&mut self, id: u32) -> Result<(), u32> {
        if let Some(list) = self.state.tournaments.favorites.get_mut(&self.me) {
            list.retain(|held| *held != id);
        }
        Ok(())
    }

    fn get_favorite_competition(&mut self) -> Result<Vec<SimpleSearchObject>, u32> {
        let tournaments = &self.state.tournaments;
        Ok(tournaments
            .favorites
            .get(&self.me)
            .into_iter()
            .flatten()
            .filter_map(|id| tournaments.objects.get(id).cloned())
            .collect())
    }
}

impl ranking_mk8d::Handler for Call<'_> {
    fn get_competition_ranking_score(
        &mut self,
        param: CompetitionRankingGetScoreParam,
    ) -> Result<Vec<CompetitionRankingScoreInfo>, u32> {
        let seasons = &self.state.tournaments.seasons;
        Ok(seasons
            .range((param.id, 0)..=(param.id, u32::MAX))
            .map(|((_, season_id), season)| {
                let mut rows: Vec<(&u64, &Entry)> = season.entries.iter().collect();
                rows.sort_by(|a, b| b.1.score.cmp(&a.1.score).then(a.0.cmp(b.0)));
                let scores = rows
                    .iter()
                    .enumerate()
                    .map(|(i, (pid, entry))| CompetitionRankingScoreData {
                        revision: 0,
                        rank: i as u32 + 1,
                        pid: **pid,
                        score: entry.score,
                        last_update: entry.updated,
                        team_id: entry.team,
                        metadata: entry.metadata.clone(),
                    })
                    .collect();
                CompetitionRankingScoreInfo {
                    revision: 0,
                    season_id: *season_id,
                    scores: param.range.apply(scores),
                    num_participants: season.entries.len() as u32,
                    team_scores: Tournaments::team_scores(season),
                }
            })
            .collect())
    }

    fn upload_competition_ranking_score(
        &mut self,
        param: CompetitionRankingUploadScoreParam,
    ) -> Result<bool, u32> {
        let season = self
            .state
            .tournaments
            .seasons
            .entry((param.id, param.season_id))
            .or_default();
        season.entries.insert(
            self.me,
            Entry {
                score: param.score,
                team: param.team_id,
                updated: datetime_now(),
                metadata: param.metadata,
            },
        );
        if param.team_id != NO_TEAM {
            *season.team_scores.entry(param.team_id).or_default() += param.team_score;
        }
        Ok(true)
    }

    fn get_competition_info(
        &mut self,
        param: CompetitionRankingInfoGetParam,
    ) -> Result<Vec<CompetitionRankingInfo>, u32> {
        let mut latest: BTreeMap<u32, &Season> = BTreeMap::new();
        for ((id, _), season) in &self.state.tournaments.seasons {
            latest.insert(*id, season);
        }
        let mut infos: Vec<CompetitionRankingInfo> = latest
            .into_iter()
            .map(|(id, season)| CompetitionRankingInfo {
                revision: 0,
                id,
                num_participants: season.entries.len() as u32,
                team_scores: Tournaments::team_scores(season),
            })
            .collect();
        infos.sort_by_key(|info| std::cmp::Reverse(info.num_participants));
        if param.rank_order != 0 {
            infos.reverse();
        }
        Ok(param.range.apply(infos))
    }

    fn upload_score_pack(
        &mut self,
        score_data: RankingScoreData,
        metadata: Vec<u8>,
    ) -> Result<(), u32> {
        let holder = (self.me, 0);
        self.state
            .ranking
            .put(score_data.category, holder, &score_data);
        self.state
            .tournaments
            .packs
            .insert((self.me, score_data.category), metadata);
        super::super::records::settle_part(self.hub, self.state, "nex/ranking/", self.me);
        Ok(())
    }

    fn get_score_pack(&mut self, pids: Vec<u64>, category: u32) -> Result<ScorePack, u32> {
        let packs = &self.state.tournaments.packs;
        Ok(ScorePack {
            revision: 0,
            data: pids
                .iter()
                .map(|pid| packs.get(&(*pid, category)).cloned().unwrap_or_default())
                .collect(),
        })
    }

    fn get_commmon_data_by_pid_list(&mut self, pids: Vec<u64>) -> Result<CommonDataList, u32> {
        let common = &self.state.ranking.common_data;
        Ok(CommonDataList {
            revision: 0,
            data: pids
                .iter()
                .map(|pid| common.get(&(*pid, 0)).cloned().unwrap_or_default())
                .collect(),
        })
    }
}
