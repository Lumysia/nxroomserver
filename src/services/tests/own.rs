use super::*;
use crate::nex::proto::datastore_smo::{self as smo, data_store_smo as odyssey};
use crate::nex::proto::datastore_splatoon2::{self as coconut, data_store_splatoon2 as posts};
use crate::nex::proto::datastore_ssbu::{self as share, data_store_ssbu as shares};
use crate::nex::proto::matchmaking_ssbu::{ArenaCode, matchmake_extension_ssbu as arena};
use crate::nex::proto::ranking_splatoon2::{self as league, ranking_splatoon2 as board};
use crate::nex::proto::utility_splatoon2::utility_splatoon2 as tags;
use crate::nex::proto::utility_strikers::utility_strikers as strikers;
use crate::nex::wire::Variant;

const ODYSSEY: u64 = 0x0100_0000_0001_0000;
const INK: u64 = 0x0100_3BC0_000A_0000;
const SMASH: u64 = 0x0100_6A80_0016_E000;
const STRIKERS: u64 = 0x0100_1940_1051_C000;
const KINGDOM: u16 = 7;

fn three(title: u64) -> (Arc<Hub>, [mpsc::UnboundedReceiver<Push>; 3]) {
    let hub = hub_for(title);
    let players = [11, 12, 13].map(|pid| player(&hub, pid));
    (hub, players)
}

fn uploaded(hub: &Arc<Hub>, pid: u64, param: &ds::DataStorePreparePostParam) -> u64 {
    let info = on!(
        hub,
        pid,
        data_store,
        PREPARE_POST_OBJECT,
        prepare_post_object(param)
    )
    .unwrap();
    send(hub, &info.url, vec![9; 40]);
    info.data_id
}

fn posted(hub: &Arc<Hub>, pid: u64, slot: u16) -> u64 {
    let data_id = uploaded(hub, pid, &post_param("balloon", slot));
    let done = ds::DataStoreCompletePostParam {
        data_id,
        success: true,
        ..Default::default()
    };
    on!(
        hub,
        pid,
        data_store,
        COMPLETE_POST_OBJECT,
        complete_post_object(done)
    )
    .unwrap();
    data_id
}

#[test]
fn a_balloon_is_found_by_others_and_its_queues_come_back_to_its_owner() {
    let (hub, _players) = three(ODYSSEY);
    let balloon = posted(&hub, 11, 65535);
    let achievement = posted(&hub, 11, 1);
    let search = smo::DataStoreSearchBalloonParam {
        data_type: KINGDOM,
        result_set_count: 2,
        ..Default::default()
    };
    let sets = |pid| on!(&hub, pid, odyssey, SEARCH_BALLOON, search_balloon(search)).unwrap();
    let found = sets(12);
    assert_eq!(found.len(), 2);
    let seen = found[0].balloons.iter().find(|b| b.data_id == balloon);
    let seen = seen.unwrap();
    assert_eq!((seen.owner_id, seen.owner_data_id), (11, achievement));
    assert_eq!(seen.meta_binary, [1, 2, 3]);
    assert!(sets(11).is_empty());

    let at = |slot| smo::BufferQueueParam {
        data_id: balloon,
        slot,
        ..Default::default()
    };
    let add = |pid: u64, slot| {
        let given = pid.to_le_bytes().to_vec();
        on!(
            &hub,
            pid,
            odyssey,
            ADD_TO_BUFFER_QUEUE,
            add_to_buffer_queue(at(slot), given)
        )
        .unwrap();
    };
    add(12, 0);
    add(12, 0);
    add(13, 0);
    let two = (vec![at(0), at(1)], vec![vec![5], vec![6]]);
    let many = on!(
        &hub,
        13,
        odyssey,
        ADD_TO_BUFFER_QUEUES,
        add_to_buffer_queues(two.0, two.1)
    );
    assert_eq!(many.unwrap(), [result::SUCCESS; 2]);
    let queue = |slot| {
        on!(
            &hub,
            11,
            odyssey,
            GET_BUFFER_QUEUE,
            get_buffer_queue(at(slot))
        )
        .unwrap()
    };
    let players = [12u64, 13].map(|pid| pid.to_le_bytes().to_vec());
    assert_eq!(queue(0), [players[0].clone(), players[1].clone(), vec![5]]);
    assert_eq!(queue(1), [[6]]);

    let mine = smo::DataStoreFetchMyInfosParam {
        balloon_data_types: vec![KINGDOM],
        ..Default::default()
    };
    let mine = on!(&hub, 11, odyssey, FETCH_MY_INFOS, fetch_my_infos(mine)).unwrap();
    let held = mine.balloons.iter().find(|b| b.data_id == balloon).unwrap();
    assert_eq!(held.buffers.len(), 2);
    assert_eq!(mine.achievement.data_id, achievement);

    let all = vec![at(0), at(1)];
    on!(
        &hub,
        11,
        odyssey,
        CLEAR_BUFFER_QUEUES,
        clear_buffer_queues(all)
    )
    .unwrap();
    let all = vec![at(0), at(1)];
    let (left, _) = on!(&hub, 11, odyssey, GET_BUFFER_QUEUES, get_buffer_queues(all)).unwrap();
    assert!(left.len() == 2 && left.iter().all(|queue| queue.is_empty()));
}

#[test]
fn a_league_team_keeps_its_best_and_is_placed_among_the_others() {
    let (hub, _players) = three(INK);
    let tag = |ids: [u64; 2]| on!(&hub, 11, tags, ACQUIRE_TAG_ID, acquire_tag_id(ids.to_vec()));
    let first = tag([900, 17]).unwrap();
    assert_eq!(tag([17, 900]).unwrap(), first);
    let second = tag([17, 1900]).unwrap();
    assert!(first != 0 && first != second);
    for (tag_id, point) in [(first, 2000), (first, 1500), (second, 2100)] {
        let info = league::LeaguePointInfo {
            tag_id,
            league_id: "made up".into(),
            point,
            ..Default::default()
        };
        on!(
            &hub,
            11,
            board,
            UPLOAD_LEAGUE_POINT,
            upload_league_point(info)
        )
        .unwrap();
    }
    let result = |tag_id: u64| {
        let name = String::from("made up");
        on!(
            &hub,
            12,
            board,
            GET_LEAGUE_RESULT,
            get_league_result(name, tag_id)
        )
        .unwrap()
    };
    let held = result(first);
    assert_eq!(
        (held.specific_rank, held.tag_num, held.match_count),
        (2, 2, 2)
    );
    assert_eq!(result(second).specific_rank, 1);
    let none = result(5);
    assert_eq!((none.specific_rank, none.league_point_info.tag_id), (0, 5));
}

#[test]
fn a_festival_counts_its_votes_and_scores() {
    let (hub, _players) = three(INK);
    for (pid, theme_id) in [(11, 0), (12, 1), (13, 1), (11, 1)] {
        let vote = league::FestivalUploadVoteParam {
            festival_id: 40,
            theme_id,
            ..Default::default()
        };
        on!(
            &hub,
            pid,
            board,
            UPLOAD_FESTIVAL_VOTE,
            upload_festival_vote(vote)
        )
        .unwrap();
        let score = league::FestivalUploadScoreParam {
            festival_id: 40,
            team_id: theme_id,
            score: 10,
            ..Default::default()
        };
        on!(
            &hub,
            pid,
            board,
            UPLOAD_FESTIVAL_SCORE,
            upload_festival_score(score)
        )
        .unwrap();
    }
    let fest = on!(
        &hub,
        11,
        board,
        GET_FESTIVAL_RESULT,
        get_festival_result(40)
    )
    .unwrap();
    assert_eq!(fest.num_participants, 3);
    assert_eq!(fest.team_participants, [0, 3, 0]);
    assert_eq!(fest.team_scores, [10, 30, 0]);
    assert_eq!(fest.team_scores_64, [10, 30, 0]);
}

#[test]
fn an_x_power_is_ranked_in_its_season_and_rule() {
    let (hub, _players) = three(INK);
    for (pid, power) in [(11, 2300), (12, 2500), (11, 2200)] {
        let param = league::XPowerUploadParam {
            season_id: "made up".into(),
            name: format!("Player {pid}"),
            rule: 2,
            power,
            ..Default::default()
        };
        on!(&hub, pid, board, UPLOAD_X_POWER, upload_x_power(param)).unwrap();
    }
    let page = |rule, size| league::XPowerRankingParam {
        season_id: "made up".into(),
        rule,
        size,
        ..Default::default()
    };
    let pages = vec![page(2, 1), page(3, 10)];
    let ranks = on!(
        &hub,
        11,
        board,
        GET_X_POWER_RANKING,
        get_x_power_ranking(pages)
    )
    .unwrap();
    assert_eq!((ranks[0].total, ranks[0].ranks.len()), (2, 1));
    assert_eq!(ranks[0].ranks[0].name, "Player 12");
    let (mine, best) = (&ranks[0].mine, &ranks[0].my_best);
    assert_eq!(
        (mine.pid, mine.rank, mine.power, best.power),
        (11, 2, 2200, 2300)
    );
    assert_eq!((ranks[1].total, ranks[1].mine.rank), (0, 0));
}

#[test]
fn a_plaza_post_is_shown_once_it_has_a_picture() {
    let (hub, _players) = three(INK);
    let picture = posted(&hub, 11, 65535);
    for (data_id, binary_data) in [(picture, vec![4; 8]), (picture + 1, vec![4; 8])] {
        let meta = coconut::CoconutMeta {
            data_id,
            binary_data,
            ..Default::default()
        };
        let url = String::new();
        on!(
            &hub,
            11,
            posts,
            COCONUT_REGISTER_META,
            coconut_register_meta(meta, url)
        )
        .unwrap();
    }
    let param = coconut::CoconutGetParam::default();
    let shown = on!(
        &hub,
        12,
        posts,
        COCONUT_GET_OBJECT_INFOS,
        coconut_get_object_infos(param)
    );
    let (infos, results) = shown.unwrap();
    assert_eq!(results, [result::SUCCESS]);
    assert_eq!((infos[0].meta.data_id, infos[0].info.size), (picture, 40));
    assert!(!infos[0].info.url.is_empty());
    let gear = on!(&hub, 12, posts, GET_ORDERED_GEAR, get_ordered_gear()).unwrap();
    assert_eq!(gear.gear_id, -1);
}

#[test]
fn a_play_log_is_uploaded_and_read_back_by_its_player() {
    let (hub, _players) = three(INK);
    let info = on!(
        &hub,
        11,
        posts,
        PREPARE_POST_PLAY_LOG,
        prepare_post_play_log()
    )
    .unwrap();
    send(&hub, &info.url, vec![9; 40]);
    let done = ds::DataStoreCompletePostParam {
        data_id: info.data_id,
        success: true,
        ..Default::default()
    };
    on!(
        &hub,
        11,
        data_store,
        COMPLETE_POST_OBJECT,
        complete_post_object(done)
    )
    .unwrap();
    let param = coconut::PlayLogPrepareGetParam {
        data_id: info.data_id,
        ..Default::default()
    };
    let read = |pid| {
        on!(
            &hub,
            pid,
            posts,
            PREPARE_GET_PLAY_LOG,
            prepare_get_play_log(param)
        )
    };
    assert_eq!(read(11).unwrap().size, 40);
    assert!(read(12).is_err());
}

#[test]
fn an_arena_keeps_one_code_and_is_found_by_it() {
    let (hub, _players) = three(SMASH);
    let gid = open_picks_session(&hub, 11, [0, 0, 0], 0);
    let code = |gid: u32| on!(&hub, 11, arena, GET_ARENA_CODE, get_arena_code(gid));
    let given = code(gid).unwrap();
    assert_eq!(given.code.len(), 5);
    assert_eq!(code(gid).unwrap().code, given.code);
    assert_eq!(code(gid + 50), Err(result::SESSION_VOID));
    let find = |code: &str| {
        let code = ArenaCode {
            code: code.into(),
            ..Default::default()
        };
        on!(
            &hub,
            12,
            arena,
            FIND_ARENA_BY_CODE,
            find_arena_by_code(code)
        )
    };
    assert_eq!(find(&given.code), Ok(gid));
    assert_eq!(find("-----"), Err(result::SESSION_VOID));
    assert_eq!(
        on!(&hub, 12, arena, GET_QUEUE_GROUP, get_queue_group(7)),
        Ok(7)
    );
}

fn acted(hub: &Arc<Hub>, pid: u64, data_id: u64, kind: i64) {
    let list = share::ShareActionList {
        actions: vec![share::ShareAction {
            base: share::ShareActionInfo {
                info: vec![("action_type".into(), Variant::Signed(kind))],
                ..Default::default()
            },
            data_id,
            ..Default::default()
        }],
        ..Default::default()
    };
    on!(
        hub,
        pid,
        shares,
        REPORT_SHARE_ACTIONS,
        report_share_actions(list)
    )
    .unwrap();
}

#[test]
fn shared_content_is_listed_and_the_hot_tab_goes_by_likes() {
    let (hub, _players) = three(SMASH);
    let ids = [2, 2, 3].map(|data_type| {
        let object = ds::DataStorePreparePostParam {
            data_type,
            ..post_param("made up", 65535)
        };
        let data_id = uploaded(&hub, 11, &object);
        let done = ds::DataStoreCompletePostParam {
            data_id,
            success: true,
            ..Default::default()
        };
        let about = share::ShareDescription {
            kind: 4,
            poster: "Player 11".into(),
            fighters: vec![1, 2],
            ..Default::default()
        };
        let code = on!(
            &hub,
            11,
            shares,
            COMPLETE_POST_SHARE,
            complete_post_share(object, done, about)
        );
        assert_eq!(code.unwrap().len(), 8);
        data_id
    });
    let browse = |data_type| {
        let param = share::BrowseShareParam {
            data_type,
            range: ResultRange {
                offset: 0,
                size: 10,
                ..Default::default()
            },
            ..Default::default()
        };
        on!(&hub, 12, shares, BROWSE_SHARES, browse_shares(param)).unwrap()
    };
    let seen = |data_type| {
        let found = browse(data_type);
        let ids = found.base.shares.iter().map(|s| s.meta.data_id);
        (ids.collect::<Vec<_>>(), found.total)
    };
    assert_eq!(seen(2), (vec![ids[1], ids[0]], 2));
    acted(&hub, 12, ids[0], 3);
    acted(&hub, 13, ids[0], 3);
    acted(&hub, 12, ids[1], 3);
    acted(&hub, 12, ids[1], 1);
    assert_eq!(seen(0xFFFF), (vec![ids[0], ids[1], ids[2]], 3));
    acted(&hub, 12, ids[1], 4);
    assert_eq!(seen(0xFFFF), (vec![ids[0], ids[2], ids[1]], 3));
    let first = &browse(0xFFFF).base.shares[0];
    assert_eq!(first.meta.ratings[0].info.total_value, 2);
    assert_eq!((first.kind, first.meta.size), (4, 40));
    assert_eq!(first.poster.name, "Player 11");
}

#[test]
fn an_event_match_is_listed_under_its_event() {
    let (hub, _players) = three(INK);
    for (event_id, label) in [(1, "a"), (2, "b"), (1, "c")] {
        let match_result = league::EventMatchResult {
            event_id,
            label: label.into(),
            ..Default::default()
        };
        let sent = on!(
            &hub,
            11,
            board,
            UPLOAD_EVENT_MATCH_RESULT,
            upload_event_match_result(match_result)
        );
        sent.unwrap();
    }
    let held = on!(
        &hub,
        12,
        board,
        GET_EVENT_MATCH_RESULT,
        get_event_match_result(1)
    )
    .unwrap();
    assert_eq!(
        held.iter().map(|m| m.label.as_str()).collect::<Vec<_>>(),
        ["c", "a"]
    );
    assert!(held[0].played != 0);
}

#[test]
fn a_strikers_start_gets_empty_answers() {
    let (hub, _players) = three(STRIKERS);
    let list = on!(&hub, 11, strikers, UNKNOWN9, unknown9());
    assert_eq!(list, Ok(Vec::new()));
    assert!(on!(&hub, 11, strikers, UNKNOWN10, unknown10()).is_ok());
}
