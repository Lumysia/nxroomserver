use super::*;
use crate::nex::proto::matchmaking_eagle as eagle;
use crate::nex::proto::matchmaking_mhxx::{self as mhxx, matchmake_extension_mhxx};
use crate::nex::proto::matchmaking_mk8d::SimpleSearchCondition;
use crate::nex::proto::ranking_mk8d::{self as cup, ranking_mk8d};
use crate::nex::proto::ranking2_eagle::{Ranking2EstimateMyScoreRankInput, ranking2 as estimate};
use matchmake_extension_mk8d::{method as mk, request as mkq, response as mkr};

const HUNTER: u64 = 0x0100_7700_08DD_8000;
const SPORTS: u64 = 0x0100_D2F0_0D5C_0000;
const KART: u16 = matchmake_extension::ID;
const BOARD: u16 = ranking::ID;

fn two(title: u64) -> (Arc<Hub>, [mpsc::UnboundedReceiver<Push>; 2]) {
    let hub = hub_for(title);
    let players = [player(&hub, 11), player(&hub, 12)];
    (hub, players)
}

fn made(hub: &Arc<Hub>, pid: u64, attributes: &[u32]) -> SimpleSearchObject {
    let object = SimpleSearchObject {
        id: 900,
        owner: 77,
        attributes: attributes.to_vec(),
        ..Default::default()
    };
    let body = mkq::create_competition(&object);
    mkr::create_competition(&ask(hub, pid, KART, mk::CREATE_COMPETITION, body).unwrap()).unwrap()
}

fn searched(hub: &Arc<Hub>, param: &SimpleSearchParam) -> Vec<u32> {
    let body = mkq::search_simple_search_object(param);
    let found = ask(hub, 12, KART, mk::SEARCH_SIMPLE_SEARCH_OBJECT, body).unwrap();
    let found = mkr::search_simple_search_object(&found).unwrap();
    found.iter().map(|o| o.id).collect()
}

#[test]
fn a_tournament_is_changed_by_its_maker_only_and_keeps_its_code() {
    let (hub, _players) = two(MK8D);
    let cup = made(&hub, 11, &[1]);
    let id = cup.id;
    assert_eq!((id != 0 && id != 900, cup.owner), (true, 11));
    let next = SimpleSearchObject {
        attributes: vec![8],
        community_code: "1".into(),
        ..Default::default()
    };
    let update = |pid, id| {
        let body = mkq::update_simple_search_object(&id, &next);
        ask(&hub, pid, KART, mk::UPDATE_SIMPLE_SEARCH_OBJECT, body)
    };
    assert_eq!(update(12, id), Err(result::ACCESS_DENIED));
    assert_eq!(update(11, id + 1), Err(result::INVALID_ARGUMENT));
    assert_eq!(update(11, id), Ok(Vec::new()));
    let body = mkq::search_simple_search_object_by_object_ids(&vec![id + 1, id]);
    let method = mk::SEARCH_SIMPLE_SEARCH_OBJECT_BY_OBJECT_IDS;
    let held = ask(&hub, 12, KART, method, body).unwrap();
    let held = mkr::search_simple_search_object_by_object_ids(&held).unwrap();
    let changed = SimpleSearchObject {
        attributes: vec![8],
        ..cup
    };
    assert_eq!(held, vec![changed]);
    let delete = |pid| {
        ask(
            &hub,
            pid,
            KART,
            mk::DELETE_COMPETITION,
            mkq::delete_competition(&id),
        )
    };
    assert_eq!(delete(12), Err(result::ACCESS_DENIED));
    assert_eq!(delete(11), Ok(Vec::new()));
    assert_eq!(delete(11), Err(result::INVALID_ARGUMENT));
}

#[test]
fn tournaments_are_searched_by_what_is_asked() {
    let (hub, _players) = two(MK8D);
    let ids = [&[3, 150][..], &[3, 50], &[4, 150], &[3]].map(|a| made(&hub, 11, a).id);
    let searched = |hub: &Arc<Hub>, param: &SimpleSearchParam| -> Vec<usize> {
        let found = searched(hub, param).into_iter();
        let place = |id| ids.iter().position(|known| *known == id);
        found.filter_map(place).map(|at| at + 1).collect()
    };
    let all = SimpleSearchParam::default();
    assert_eq!(searched(&hub, &all), [1, 2, 3, 4]);
    let condition = |value, operator| SimpleSearchCondition {
        value,
        operator,
        ..Default::default()
    };
    let with = |conditions: &[SimpleSearchCondition]| SimpleSearchParam {
        conditions: conditions.to_vec(),
        ..Default::default()
    };
    let cases: [(&[SimpleSearchCondition], &[usize]); 7] = [
        (&[condition(3, 1)], &[1, 2, 4]),
        (&[condition(3, 1), condition(100, 2)], &[1, 4]),
        (&[condition(0, 0), condition(100, 3)], &[2, 4]),
        (&[condition(4, 4)], &[3]),
        (&[condition(3, 5)], &[1, 2, 4]),
        (&[condition(9, 9)], &[1, 2, 3, 4]),
        (&[condition(5, 1)], &[]),
    ];
    for (conditions, wanted) in cases {
        assert_eq!(searched(&hub, &with(conditions)), wanted);
    }
    let paged = SimpleSearchParam {
        range: ResultRange {
            offset: 1,
            size: 2,
            ..Default::default()
        },
        owner: 11,
        ..Default::default()
    };
    assert_eq!(searched(&hub, &paged), [2, 3]);
}

#[test]
fn favorite_tournaments_come_in_the_order_they_were_picked() {
    let (hub, _players) = two(MK8D);
    let (first, second) = (made(&hub, 11, &[]).id, made(&hub, 11, &[]).id);
    for id in [second, first, second] {
        let body = mkq::register_favorite_competition(&id);
        ask(&hub, 12, KART, mk::REGISTER_FAVORITE_COMPETITION, body).unwrap();
    }
    let list = |pid| {
        let body = mkq::get_favorite_competition();
        let list = ask(&hub, pid, KART, mk::GET_FAVORITE_COMPETITION, body).unwrap();
        let list = mkr::get_favorite_competition(&list).unwrap();
        list.iter().map(|o| o.id).collect::<Vec<u32>>()
    };
    assert_eq!((list(12), list(11)), (vec![second, first], vec![]));
    let body = mkq::unregister_favorite_competition(&second);
    ask(&hub, 12, KART, mk::UNREGISTER_FAVORITE_COMPETITION, body).unwrap();
    assert_eq!(list(12), [first]);
}

fn upload(hub: &Arc<Hub>, pid: u64, (id, season): (u32, u32), score: u32, team: (u8, u32)) {
    let param = cup::CompetitionRankingUploadScoreParam {
        id,
        season_id: season,
        score,
        team_id: team.0,
        team_score: team.1,
        metadata: vec![pid as u8],
        ..Default::default()
    };
    let body = ranking_mk8d::request::upload_competition_ranking_score(&param);
    let method = ranking_mk8d::method::UPLOAD_COMPETITION_RANKING_SCORE;
    assert_eq!(ask(hub, pid, BOARD, method, body), Ok(vec![1]));
}

#[test]
fn a_tournament_ranks_its_players_in_every_season() {
    let (hub, _players) = two(MK8D);
    upload(&hub, 11, (5, 2), 40, (2, 7));
    upload(&hub, 12, (5, 2), 90, (2, 3));
    upload(&hub, 11, (5, 1), 10, (255, 9));
    upload(&hub, 11, (6, 1), 10, (0, 1));
    upload(&hub, 11, (5, 2), 50, (0, 1));
    let param = cup::CompetitionRankingGetScoreParam {
        id: 5,
        ..Default::default()
    };
    let body = ranking_mk8d::request::get_competition_ranking_score(&param);
    let method = ranking_mk8d::method::GET_COMPETITION_RANKING_SCORE;
    let info = ask(&hub, 12, BOARD, method, body).unwrap();
    let info = ranking_mk8d::response::get_competition_ranking_score(&info).unwrap();
    let seasons: Vec<_> = info
        .iter()
        .map(|s| (s.season_id, s.num_participants, s.team_scores.clone()))
        .collect();
    assert_eq!(seasons, [(1, 1, vec![]), (2, 2, vec![1, 0, 10])]);
    let rows: Vec<_> = info[1]
        .scores
        .iter()
        .map(|s| (s.rank, s.pid, s.score, s.team_id, s.metadata.clone()))
        .collect();
    assert_eq!(rows, [(1, 12, 90, 2, vec![12]), (2, 11, 50, 0, vec![11])]);
    assert!(info[1].scores.iter().all(|s| s.last_update > 0));
    let infos = |rank_order| {
        let param = cup::CompetitionRankingInfoGetParam {
            rank_order,
            ..Default::default()
        };
        let body = ranking_mk8d::request::get_competition_info(&param);
        let method = ranking_mk8d::method::GET_COMPETITION_INFO;
        let info = ask(&hub, 12, BOARD, method, body).unwrap();
        let info = ranking_mk8d::response::get_competition_info(&info).unwrap();
        info.into_iter()
            .map(|i| (i.id, i.num_participants, i.team_scores))
            .collect::<Vec<_>>()
    };
    let (five, six) = ((5, 2, vec![1, 0, 10]), (6, 1, vec![1]));
    assert_eq!(infos(0), [five.clone(), six.clone()]);
    assert_eq!(infos(1), [six, five]);
}

#[test]
fn a_score_pack_goes_to_the_ranking_and_comes_back() {
    let (hub, _players) = two(MK8D);
    let score = rk::RankingScoreData {
        category: 3,
        score: 70,
        ..Default::default()
    };
    let body = ranking_mk8d::request::upload_score_pack(&score, &vec![4, 2]);
    let method = ranking_mk8d::method::UPLOAD_SCORE_PACK;
    ask(&hub, 11, BOARD, method, body).unwrap();
    let body = ranking_mk8d::request::get_score_pack(&vec![12, 11], &3);
    let pack = ask(&hub, 12, BOARD, ranking_mk8d::method::GET_SCORE_PACK, body).unwrap();
    let pack = ranking_mk8d::response::get_score_pack(&pack).unwrap();
    assert_eq!(pack.data, [vec![], vec![4, 2]]);
    let order = rk::RankingOrderParam::default();
    let body = ranking::request::get_ranking(&2, &3, &order, &0, &0);
    let rows = ask(&hub, 12, BOARD, ranking::method::GET_RANKING, body).unwrap();
    let rows = ranking::response::get_ranking(&rows).unwrap();
    assert_eq!((rows.data[0].pid, rows.data[0].score), (11, 70));
    let body = ranking::request::upload_common_data(&vec![9], &0);
    ask(&hub, 12, BOARD, ranking::method::UPLOAD_COMMON_DATA, body).unwrap();
    let body = ranking_mk8d::request::get_commmon_data_by_pid_list(&vec![11, 12]);
    let method = ranking_mk8d::method::GET_COMMMON_DATA_BY_PID_LIST;
    let list = ask(&hub, 11, BOARD, method, body).unwrap();
    let list = ranking_mk8d::response::get_commmon_data_by_pid_list(&list).unwrap();
    assert_eq!(list.data, [vec![], vec![9]]);
}

#[test]
fn hunters_see_the_others_in_the_room_by_name() {
    let (hub, _players) = two(HUNTER);
    let name = mhxx::FriendUserParam {
        name: "Ann".into(),
        ..Default::default()
    };
    let body = matchmake_extension_mhxx::request::update_friend_user_profile(&name);
    let method = matchmake_extension_mhxx::method::UPDATE_FRIEND_USER_PROFILE;
    ask(&hub, 11, KART, method, body).unwrap();
    let friends = |pid| {
        let method = matchmake_extension_mhxx::method::GET_FRIENDS;
        let infos = ask(&hub, pid, KART, method, Vec::new()).unwrap();
        matchmake_extension_mhxx::response::get_friends(&infos).unwrap()
    };
    let seen = |infos: Vec<mhxx::FriendUserInfo>| {
        let seen = infos.into_iter().map(|i| (i.pid, i.name, i.presence));
        seen.collect::<Vec<_>>()
    };
    assert_eq!(seen(friends(12)), [(11, "Ann".into(), 1)]);
    assert_eq!(seen(friends(11)), [(12, String::new(), 1)]);
    let body = matchmake_extension_mhxx::request::get_friend_user_profiles(&vec![40, 11]);
    let method = matchmake_extension_mhxx::method::GET_FRIEND_USER_PROFILES;
    let infos = ask(&hub, 12, KART, method, body).unwrap();
    let infos = matchmake_extension_mhxx::response::get_friend_user_profiles(&infos).unwrap();
    assert_eq!(seen(infos), [(40, String::new(), 0), (11, "Ann".into(), 1)]);
}

#[test]
fn a_round_of_sports_is_kept_by_the_referee() {
    let (hub, _players) = two(SPORTS);
    let gid = hosted(&hub, 11);
    let start = eagle::MatchmakeRefereeStartRoundParam {
        personal_data_category: 6,
        gid,
        pids: vec![11, 12],
        event_id: 5,
        ..Default::default()
    };
    use eagle::matchmake_referee as referee;
    let body = referee::request::start_round(&start);
    let round = ask(&hub, 11, referee::ID, referee::method::START_ROUND, body).unwrap();
    let round = referee::response::start_round(&round).unwrap();
    let body = referee::request::get_start_round_param(&round);
    let method = referee::method::GET_START_ROUND_PARAM;
    let held = ask(&hub, 12, referee::ID, method, body).unwrap();
    let held = referee::response::get_start_round_param(&held).unwrap();
    assert_eq!((held.gid, held.personal_data_category), (gid, 6));
    assert_eq!((held.event_id, held.pids), (5, vec![11, 12]));
    let report = eagle::MatchmakeRefereeEndRoundParam {
        round_id: round,
        ..Default::default()
    };
    let body = referee::request::end_round_with_partial_report(&report);
    let method = referee::method::END_ROUND_WITH_PARTIAL_REPORT;
    assert_eq!(ask(&hub, 11, referee::ID, method, body), Ok(Vec::new()));
    let body = referee::request::get_round_participants(&round);
    let method = referee::method::GET_ROUND_PARTICIPANTS;
    let pids = ask(&hub, 11, referee::ID, method, body).unwrap();
    assert_eq!(
        referee::response::get_round_participants(&pids),
        Ok(vec![11, 12])
    );
}

#[test]
fn a_battle_puts_the_players_own_coins_on_the_board_of_its_event() {
    use eagle::matchmake_referee as referee;
    let (hub, _players) = two(0x0100_2770_11F1_A000);
    let gid = hosted(&hub, 11);
    for coins in [[40, 90], [25, 95]] {
        let start = eagle::MatchmakeRefereeStartRoundParam {
            gid,
            pids: vec![11, 12],
            event_id: 100,
            ..Default::default()
        };
        let round_id = on!(&hub, 11, referee, START_ROUND, start_round(start)).unwrap();
        let results = [11, 12].into_iter().zip(coins);
        let results = results.map(
            |(pid, event_id)| eagle::MatchmakeRefereePersonalRoundResult {
                pid,
                event_id,
                ..Default::default()
            },
        );
        let report = eagle::MatchmakeRefereeEndRoundParam {
            round_id,
            results: results.collect(),
            ..Default::default()
        };
        for pid in [12, 11] {
            on!(&hub, pid, referee, END_ROUND, end_round(report)).unwrap();
        }
    }
    let param = Ranking2GetParam {
        category: 100,
        count: 10,
        ..Default::default()
    };
    let board = on!(&hub, 11, ranking2, GET_RANKING, get_ranking(param)).unwrap();
    let scores = board.data.iter().map(|d| (d.pid, d.score));
    assert_eq!(scores.collect::<Vec<_>>(), [(12, 95), (11, 40)]);
}

fn hosted(hub: &Arc<Hub>, pid: u64) -> u32 {
    let session = AnyData::of(&session(""));
    let body = matchmake_extension::request::create_matchmake_session(&session, &"".into(), &1);
    let method = matchmake_extension::method::CREATE_MATCHMAKE_SESSION;
    let made = ask(hub, pid, KART, method, body).unwrap();
    let made = matchmake_extension::response::create_matchmake_session(&made).unwrap();
    made.0
}

#[test]
fn a_player_asks_for_an_own_estimated_rank() {
    let (hub, _players) = two(SPORTS);
    for (pid, score) in [(11, 40), (12, 90)] {
        let scores = vec![Ranking2ScoreData {
            category: 2,
            score,
            ..Default::default()
        }];
        let body = ranking2::request::put_score(&scores, &0);
        ask(&hub, pid, ranking2::ID, ranking2::method::PUT_SCORE, body).unwrap();
    }
    let rank = |category| {
        let input = Ranking2EstimateMyScoreRankInput {
            category,
            ..Default::default()
        };
        let body = estimate::request::get_estimate_my_score_rank(&input);
        let method = estimate::method::GET_ESTIMATE_MY_SCORE_RANK;
        let output = ask(&hub, 11, estimate::ID, method, body).unwrap();
        let output = estimate::response::get_estimate_my_score_rank(&output).unwrap();
        (output.rank, output.length, output.score, output.category)
    };
    assert_eq!(rank(2), (2, 2, 40, 2));
    assert_eq!(rank(3), (0, 0, 0, 3));
}

#[test]
fn nobody_reaches_what_only_descriptions_may_ask() {
    let (hub, _players) = two(MK8D);
    let answer = ask(&hub, 11, u16::MAX, 2, vec![0; 8]);
    assert_eq!(answer, Err(result::NOT_IMPLEMENTED));
}

#[test]
fn a_tournament_is_there_in_the_next_room() {
    let (hub, _players) = two(MK8D);
    let mut changes = hub.npln.keeper.changes().unwrap();
    let cup = made(&hub, 11, &[3]);
    let gone = made(&hub, 11, &[4]);
    upload(&hub, 12, (cup.id, 1), 90, (1, 3));
    let body = mkq::delete_competition(&gone.id);
    ask(&hub, 11, KART, mk::DELETE_COMPETITION, body).unwrap();
    let (next, _others) = two(MK8D);
    let mut kept = 0;
    while let Ok(record) = changes.try_recv() {
        assert!(super::super::take(&next, &record), "{}", record.key);
        kept += 1;
    }
    assert_eq!(kept, 6);
    assert_eq!(searched(&next, &SimpleSearchParam::default()), [cup.id]);
    let param = cup::CompetitionRankingInfoGetParam::default();
    let body = ranking_mk8d::request::get_competition_info(&param);
    let method = ranking_mk8d::method::GET_COMPETITION_INFO;
    let info = ask(&next, 11, BOARD, method, body).unwrap();
    let info = ranking_mk8d::response::get_competition_info(&info).unwrap();
    assert_eq!((info[0].id, info[0].num_participants), (cup.id, 1));
    assert_eq!(info[0].team_scores, [0, 3]);
}
