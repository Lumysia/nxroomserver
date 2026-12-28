macro_rules! on {
    ($hub:expr, $pid:expr, $($at:ident)::+, $method:ident, $name:ident($($given:expr),*)) => {
        ask(
            $hub,
            $pid,
            $($at)::+::ID,
            $($at)::+::method::$method,
            $($at)::+::request::$name($(&$given),*),
        )
        .map(|answer| $($at)::+::response::$name(&answer).unwrap())
    };
}

mod courses;
mod described;
mod own;

use std::sync::Arc;

use tokio::sync::mpsc;

use super::{Caller, call, connected};
use crate::nex::proto::datastore::{self as ds, data_store};
use crate::nex::proto::matchmaking::{
    self as mm, match_making, matchmake_extension, matchmake_referee,
};
use crate::nex::proto::matchmaking_mk8d::{
    SimpleSearchObject, SimpleSearchParam, matchmake_extension_mk8d,
};
use crate::nex::proto::messaging::{self as msg, message_delivery, messaging};
use crate::nex::proto::ranking::{self as rk, ranking};
use crate::nex::proto::ranking2::{Ranking2GetParam, Ranking2ScoreData, ranking2};
use crate::nex::proto::secure::secure_connection;
use crate::nex::proto::subscriber::{self as sub, subscriber};
use crate::nex::proto::utility::utility;
use crate::nex::result;
use crate::nex::types::StationUrl;
use crate::nex::wire::{AnyData, ResultRange};
use crate::server::{Hub, Push, SECURE_PORT};

const MK8D: u64 = 0x0100_1520_0002_2000;

fn hub_for(title: u64) -> Arc<Hub> {
    Hub::new(crate::npln::Npln::new(
        title,
        ("server.example", 443),
        ("10.0.0.1", 3478),
        b"secret",
    ))
}

fn hub() -> Arc<Hub> {
    hub_for(1)
}

fn player(hub: &Arc<Hub>, pid: u64) -> mpsc::UnboundedReceiver<Push> {
    let (push, pushed) = mpsc::unbounded_channel();
    crate::sync::lock(&hub.state)
        .accounts
        .insert(pid, pid + 0x1000);
    connected(hub, pid as u32, pid, push);
    pushed
}

fn ask(
    hub: &Arc<Hub>,
    pid: u64,
    protocol: u16,
    method: u32,
    body: Vec<u8>,
) -> Result<Vec<u8>, u32> {
    let caller = Caller {
        pid,
        cid: pid as u32,
    };
    call(hub, &caller, SECURE_PORT, protocol, method, &body)
}

fn send(hub: &Arc<Hub>, url: &str, body: Vec<u8>) {
    let upload = crate::plain::Request {
        host: String::new(),
        method: "POST".into(),
        path: url.split_once(".net").unwrap().1.to_string(),
        headers: Vec::new(),
        content_type: "application/octet-stream".into(),
        body,
    };
    let answer = crate::plain::answer(&hub.npln, upload).unwrap();
    assert_eq!(answer.code, 200);
}

fn pushed(pushes: &mut mpsc::UnboundedReceiver<Push>) -> Vec<(u16, u32, Vec<u8>)> {
    let mut out = Vec::new();
    while let Ok(Push::Call {
        protocol,
        method,
        body,
    }) = pushes.try_recv()
    {
        out.push((protocol, method, body));
    }
    out
}

fn post_param(name: &str, slot: u16) -> ds::DataStorePreparePostParam {
    ds::DataStorePreparePostParam {
        name: name.into(),
        data_type: 7,
        meta_binary: vec![1, 2, 3],
        permission: ds::DataStorePermission {
            permission: 0,
            ..Default::default()
        },
        tags: vec!["red".into(), "fast".into()],
        rating_init_param: vec![ds::DataStoreRatingInitParamWithSlot {
            slot: 0,
            ..Default::default()
        }],
        persistence_init_param: ds::DataStorePersistenceInitParam {
            persistence_id: slot,
            ..Default::default()
        },
        ..Default::default()
    }
}

#[test]
fn a_stored_object_is_found_rated_and_there_in_the_next_room() {
    let first = hub();
    let mut kept = first.npln.keeper.changes().unwrap();
    let (_a, _b) = (player(&first, 11), player(&first, 22));
    let posted = ask(
        &first,
        11,
        data_store::ID,
        data_store::method::PREPARE_POST_OBJECT,
        data_store::request::prepare_post_object(&post_param("ghost", 3)),
    )
    .unwrap();
    let info = data_store::response::prepare_post_object(&posted).unwrap();
    let path = info.url.split_once(".net").unwrap().1.to_string();
    let upload = crate::plain::Request {
        host: String::new(),
        method: "POST".into(),
        path: path.clone(),
        headers: Vec::new(),
        content_type: "application/octet-stream".into(),
        body: vec![9; 40],
    };
    assert_eq!(crate::plain::answer(&first.npln, upload).unwrap().code, 200);
    let done = ds::DataStoreCompletePostParam {
        data_id: info.data_id,
        success: true,
        ..Default::default()
    };
    ask(
        &first,
        11,
        data_store::ID,
        data_store::method::COMPLETE_POST_OBJECT,
        data_store::request::complete_post_object(&done),
    )
    .unwrap();

    let search = ds::DataStoreSearchParam {
        search_target: 1,
        tags: vec!["red".into()],
        result_option: 0x7,
        ..Default::default()
    };
    let found = ask(
        &first,
        22,
        data_store::ID,
        data_store::method::SEARCH_OBJECT,
        data_store::request::search_object(&search),
    )
    .unwrap();
    let found = data_store::response::search_object(&found).unwrap();
    assert_eq!(found.total_count, 1);
    assert_eq!(found.result[0].size, 40);
    assert_eq!(found.result[0].meta_binary, vec![1, 2, 3]);

    let target = ds::DataStoreRatingTarget {
        data_id: info.data_id,
        slot: 0,
        ..Default::default()
    };
    let rate = ds::DataStoreRateObjectParam {
        rating_value: 5,
        ..Default::default()
    };
    let rated = ask(
        &first,
        22,
        data_store::ID,
        data_store::method::RATE_OBJECT,
        data_store::request::rate_object(&target, &rate, &true),
    )
    .unwrap();
    let rated = data_store::response::rate_object(&rated).unwrap();
    assert_eq!((rated.total_value, rated.count), (5, 1));

    let mut records = Vec::new();
    while let Ok(record) = kept.try_recv() {
        records.push(record);
    }
    assert!(
        records.iter().all(|r| r.account == 0x1000 + 11),
        "an object belongs to its owner"
    );
    let second = hub();
    let _c = player(&second, 22);
    for key in ["nex/datastore/objects/", "nex/datastore/slots/"] {
        let latest = records
            .iter()
            .rev()
            .find(|r| r.key.starts_with(key))
            .unwrap();
        assert!(second.keep(latest));
    }
    let by_slot = ds::DataStorePrepareGetParam {
        persistence_target: ds::DataStorePersistenceTarget {
            owner_id: 11,
            persistence_id: 3,
            ..Default::default()
        },
        ..Default::default()
    };
    let got = ask(
        &second,
        22,
        data_store::ID,
        data_store::method::PREPARE_GET_OBJECT,
        data_store::request::prepare_get_object(&by_slot),
    )
    .unwrap();
    let got = data_store::response::prepare_get_object(&got).unwrap();
    assert_eq!((got.data_id, got.size), (info.data_id, 40));
    let download = crate::plain::Request {
        host: String::new(),
        method: "GET".into(),
        path: got.url.split_once(".net").unwrap().1.to_string(),
        headers: Vec::new(),
        content_type: String::new(),
        body: Vec::new(),
    };
    assert_eq!(
        crate::plain::answer(&second.npln, download).unwrap().body,
        vec![9; 40]
    );
    let missing = ds::DataStoreGetMetaParam {
        data_id: 1,
        ..Default::default()
    };
    assert_eq!(
        ask(
            &second,
            22,
            data_store::ID,
            data_store::method::GET_META,
            data_store::request::get_meta(&missing)
        ),
        Err(super::datastore::error::NOT_FOUND)
    );
}

fn upload(hub: &Arc<Hub>, pid: u64, score: u32, order: u8) {
    let data = rk::RankingScoreData {
        category: 4,
        score,
        order,
        groups: vec![1, 0],
        ..Default::default()
    };
    ask(
        hub,
        pid,
        ranking::ID,
        ranking::method::UPLOAD_SCORE,
        ranking::request::upload_score(&data, &0),
    )
    .unwrap();
}

#[test]
fn a_ranking_orders_scores_shares_ranks_on_ties_and_keeps_the_better_score() {
    let hub = hub();
    let _players = [player(&hub, 11), player(&hub, 22), player(&hub, 33)];
    for (pid, score) in [(11, 500), (22, 900), (33, 900), (11, 300)] {
        upload(&hub, pid, score, 1);
    }
    let order = rk::RankingOrderParam::default();
    let board = ask(
        &hub,
        11,
        ranking::ID,
        ranking::method::GET_RANKING,
        ranking::request::get_ranking(&0, &4, &order, &0, &0),
    )
    .unwrap();
    let board = ranking::response::get_ranking(&board).unwrap();
    let rows: Vec<(u64, u32, u32)> = board
        .data
        .iter()
        .map(|r| (r.pid, r.rank, r.score))
        .collect();
    assert_eq!(rows, [(22, 1, 900), (33, 1, 900), (11, 3, 500)]);
    assert_eq!(board.total, 3);

    let golf = hub_for(1);
    let _p = [player(&golf, 11), player(&golf, 22)];
    upload(&golf, 11, 70, 0);
    upload(&golf, 22, 65, 0);
    let near = ask(
        &golf,
        11,
        ranking::ID,
        ranking::method::GET_RANKING,
        ranking::request::get_ranking(&1, &4, &order, &0, &0),
    )
    .unwrap();
    let near = ranking::response::get_ranking(&near).unwrap();
    assert_eq!(near.data[0].pid, 22);
    let empty = ask(
        &golf,
        11,
        ranking::ID,
        ranking::method::GET_RANKING,
        ranking::request::get_ranking(&0, &99, &order, &0, &0),
    );
    assert_eq!(empty, Err(super::ranking::NOT_FOUND));
}

#[test]
fn a_board_and_its_chart_say_the_same_order() {
    let hub = hub();
    let _player = player(&hub, 11);
    let on_board = |method, body| ask(&hub, 11, ranking2::ID, method, body).unwrap();
    let setting = on_board(
        ranking2::method::GET_CATEGORY_SETTING,
        ranking2::request::get_category_setting(&5),
    );
    let chart = on_board(
        ranking2::method::GET_RANKING_CHART,
        ranking2::request::get_ranking_chart(&Default::default()),
    );
    let setting = ranking2::response::get_category_setting(&setting).unwrap();
    let chart = ranking2::response::get_ranking_chart(&chart).unwrap();
    assert!(setting.score_order);
    assert!(chart.score_order);
}

#[test]
fn a_player_shown_own_scores_only_has_the_board_alone_and_the_others_keep_it_whole() {
    let hub = hub();
    let _players = [player(&hub, 11), player(&hub, 22), player(&hub, 33)];
    for (pid, score) in [(11, 500), (22, 900)] {
        upload(&hub, pid, score, 1);
        let score = Ranking2ScoreData {
            category: 5,
            score,
            ..Default::default()
        };
        ask(
            &hub,
            pid,
            ranking2::ID,
            ranking2::method::PUT_SCORE,
            ranking2::request::put_score(&vec![score], &0),
        )
        .unwrap();
    }
    let ranked = |pid| {
        let order = rk::RankingOrderParam::default();
        ask(
            &hub,
            pid,
            ranking::ID,
            ranking::method::GET_RANKING,
            ranking::request::get_ranking(&0, &4, &order, &0, &0),
        )
        .map(|board| ranking::response::get_ranking(&board).unwrap())
        .map(|board| {
            let rows: Vec<_> = board.data.iter().map(|r| (r.pid, r.rank)).collect();
            (rows, board.total)
        })
    };
    let ranked2 = |pid| {
        let param = Ranking2GetParam {
            category: 5,
            count: 10,
            ..Default::default()
        };
        let board = ask(
            &hub,
            pid,
            ranking2::ID,
            ranking2::method::GET_RANKING,
            ranking2::request::get_ranking(&param),
        )
        .unwrap();
        let board = ranking2::response::get_ranking(&board).unwrap();
        (
            board.data.iter().map(|r| r.pid).collect::<Vec<_>>(),
            board.num_entries,
        )
    };
    for pid in [11, 33] {
        hub.npln.own_only.set(0x1000 + pid, true);
    }
    assert_eq!(ranked(11), Ok((vec![(11, 1)], 1)));
    assert_eq!(ranked2(11), (vec![11], 1));
    assert_eq!(ranked(33), Err(super::ranking::NOT_FOUND));
    assert_eq!(ranked2(33), (vec![], 0));
    assert_eq!(ranked(22), Ok((vec![(22, 1), (11, 2)], 2)));
    assert_eq!(ranked2(22), (vec![22, 11], 2));
    hub.npln.own_only.set(0x1000 + 11, false);
    assert_eq!(ranked(11), Ok((vec![(22, 1), (11, 2)], 2)));
}

#[test]
fn a_ranking2_score_is_kept_for_its_player_and_ranks_in_the_next_room() {
    let first = hub();
    let mut kept = first.npln.keeper.changes().unwrap();
    let _p = player(&first, 77);
    let score = Ranking2ScoreData {
        category: 5,
        score: 900,
        ..Default::default()
    };
    ask(
        &first,
        77,
        ranking2::ID,
        ranking2::method::PUT_SCORE,
        ranking2::request::put_score(&vec![score], &0),
    )
    .unwrap();
    let record = kept.try_recv().unwrap();
    assert_eq!(record.account, 0x1000 + 77);
    assert_eq!(record.key, "nex/ranking2/scores/00000005/000000000000004d");
    assert_eq!(record.value.as_deref(), Some(&900u32.to_le_bytes()[..]));
    let second = hub();
    let mut told = second.npln.keeper.changes().unwrap();
    assert!(second.keep(&record));
    assert_eq!(
        crate::sync::lock(&second.state).ranking2.ranked(5, None),
        vec![(77, 900)]
    );
    assert!(told.try_recv().is_err());
    assert!(!second.keep(&crate::kept::Record {
        key: "nex/ranking2/scores/zz/1".into(),
        ..record
    }));
}

#[test]
fn a_message_reaches_its_recipient_and_waits_in_the_mailbox() {
    let hub = hub();
    let (_a, mut b) = (player(&hub, 11), player(&hub, 22));
    let to = msg::MessageRecipient {
        r#type: msg::recipient_type::PRINCIPAL,
        pid: 22,
        ..Default::default()
    };
    let text = msg::TextMessage {
        base: msg::UserMessage {
            subject: "hi".into(),
            recipient: to.clone(),
            ..Default::default()
        },
        body: "see you in the lobby".into(),
        ..Default::default()
    };
    ask(
        &hub,
        11,
        messaging::ID,
        messaging::method::DELIVER_MESSAGE,
        messaging::request::deliver_message(&AnyData::of(&text)),
    )
    .unwrap();
    let delivered = pushed(&mut b);
    assert_eq!(delivered.len(), 1);
    assert_eq!((delivered[0].0, delivered[0].1), (message_delivery::ID, 1));
    let range = ResultRange::default();
    let read = |pid| {
        ask(
            &hub,
            pid,
            messaging::ID,
            messaging::method::RETRIEVE_ALL_MESSAGES_WITHIN_RANGE,
            messaging::request::retrieve_all_messages_within_range(&to, &range),
        )
    };
    let mine = messaging::response::retrieve_all_messages_within_range(&read(22).unwrap()).unwrap();
    let got: msg::TextMessage = mine[0].get().unwrap();
    assert_eq!(
        (got.base.sender, got.body.as_str()),
        (11, "see you in the lobby")
    );
    assert_eq!(read(11), Err(result::ACCESS_DENIED));
}

fn session(codeword: &str) -> mm::MatchmakeSession {
    let mut s = mm::MatchmakeSession {
        game_mode: 2,
        codeword: codeword.into(),
        ..Default::default()
    };
    s.base.max_participants = 4;
    s
}

#[test]
fn a_session_changed_in_part_is_found_by_its_new_codeword_and_by_its_participant() {
    let hub = hub();
    let (mut a, _b) = (player(&hub, 11), player(&hub, 22));
    let made = ask(
        &hub,
        11,
        matchmake_extension::ID,
        matchmake_extension::method::CREATE_MATCHMAKE_SESSION_WITH_PARAM,
        matchmake_extension::request::create_matchmake_session_with_param(
            &mm::CreateMatchmakeSessionParam {
                session: session(""),
                ..Default::default()
            },
        ),
    )
    .unwrap();
    let made = matchmake_extension::response::create_matchmake_session_with_param(&made).unwrap();
    assert_eq!(made.session_key.len(), 32);
    let part = mm::UpdateMatchmakeSessionParam {
        gid: made.base.id,
        modification_flags: 0x4000,
        codeword: "K7Q2M".into(),
        ..Default::default()
    };
    ask(
        &hub,
        11,
        matchmake_extension::ID,
        matchmake_extension::method::UPDATE_MATCHMAKE_SESSION_PART,
        matchmake_extension::request::update_matchmake_session_part(&part),
    )
    .unwrap();
    let criteria = mm::MatchmakeSessionSearchCriteria {
        codeword: "K7Q2M".into(),
        game_mode: "2".into(),
        ..Default::default()
    };
    let browsed = ask(
        &hub,
        22,
        matchmake_extension::ID,
        matchmake_extension::method::BROWSE_MATCHMAKE_SESSION_NO_HOLDER_NO_RESULT_RANGE,
        matchmake_extension::request::browse_matchmake_session_no_holder_no_result_range(&criteria),
    )
    .unwrap();
    let browsed =
        matchmake_extension::response::browse_matchmake_session_no_holder_no_result_range(&browsed)
            .unwrap();
    assert_eq!(browsed.len(), 1);
    let join = mm::JoinMatchmakeSessionParam {
        gid: made.base.id,
        join_message: "hello".into(),
        ..Default::default()
    };
    ask(
        &hub,
        22,
        matchmake_extension::ID,
        matchmake_extension::method::JOIN_MATCHMAKE_SESSION_WITH_PARAM,
        matchmake_extension::request::join_matchmake_session_with_param(&join),
    )
    .unwrap();
    assert_eq!(pushed(&mut a).len(), 1);
    let by = mm::FindMatchmakeSessionByParticipantParam {
        pids: vec![22],
        ..Default::default()
    };
    let visited = ask(
        &hub,
        11,
        matchmake_extension::ID,
        matchmake_extension::method::FIND_MATCHMAKE_SESSION_BY_PARTICIPANT,
        matchmake_extension::request::find_matchmake_session_by_participant(&by),
    )
    .unwrap();
    let visited =
        matchmake_extension::response::find_matchmake_session_by_participant(&visited).unwrap();
    assert_eq!(
        (visited[0].pid, visited[0].session.num_participants),
        (22, 2)
    );
}

#[test]
fn an_invited_player_sees_the_invitation_and_joins_by_accepting() {
    let hub = hub();
    let (_a, _b) = (player(&hub, 11), player(&hub, 22));
    let gid = ask(
        &hub,
        11,
        match_making::ID,
        match_making::method::REGISTER_GATHERING,
        match_making::request::register_gathering(&AnyData::of(&session(""))),
    )
    .unwrap();
    let gid = match_making::response::register_gathering(&gid).unwrap();
    ask(
        &hub,
        11,
        match_making::ID,
        match_making::method::INVITE,
        match_making::request::invite(&gid, &vec![22], &"come".to_string()),
    )
    .unwrap();
    let received = ask(
        &hub,
        22,
        match_making::ID,
        match_making::method::GET_INVITATIONS_RECEIVED,
        Vec::new(),
    )
    .unwrap();
    let received = match_making::response::get_invitations_received(&received).unwrap();
    assert_eq!(
        (received[0].gid, received[0].message.as_str()),
        (gid, "come")
    );
    ask(
        &hub,
        22,
        match_making::ID,
        match_making::method::ACCEPT_INVITATION,
        match_making::request::accept_invitation(&gid, &String::new()),
    )
    .unwrap();
    let there = ask(
        &hub,
        11,
        match_making::ID,
        match_making::method::GET_PARTICIPANTS,
        match_making::request::get_participants(&gid),
    )
    .unwrap();
    assert_eq!(
        match_making::response::get_participants(&there).unwrap(),
        vec![22]
    );
}

#[test]
fn a_round_reported_by_a_player_counts_in_the_stats() {
    let hub = hub();
    let (_a, mut b) = (player(&hub, 11), player(&hub, 22));
    let gid = crate::sync::lock(&hub.state)
        .gatherings
        .register(crate::services::matchmaking::Held::session(session("")), 11);
    for pid in [11, 22] {
        crate::services::matchmaking::join(&mut crate::sync::lock(&hub.state), gid, pid, &[], "")
            .unwrap();
        let init = mm::MatchmakeRefereeStatsInitParam {
            category: 1,
            initial_rating: 1500,
            ..Default::default()
        };
        ask(
            &hub,
            pid,
            matchmake_referee::ID,
            matchmake_referee::method::GET_OR_CREATE_STATS,
            matchmake_referee::request::get_or_create_stats(&init),
        )
        .unwrap();
    }
    pushed(&mut b);
    let start = mm::MatchmakeRefereeStartRoundParam {
        personal_data_category: 1,
        gid,
        pids: vec![11, 22],
        ..Default::default()
    };
    let round = ask(
        &hub,
        11,
        matchmake_referee::ID,
        matchmake_referee::method::START_ROUND,
        matchmake_referee::request::start_round(&start),
    )
    .unwrap();
    let round = matchmake_referee::response::start_round(&round).unwrap();
    assert_eq!(pushed(&mut b).len(), 1);
    let result = |pid, outcome, change| mm::MatchmakeRefereePersonalRoundResult {
        pid,
        round_win_loss: outcome,
        rating_change: change,
        ..Default::default()
    };
    let end = mm::MatchmakeRefereeEndRoundParam {
        round_id: round,
        results: vec![result(11, 1, 20), result(22, 2, -20)],
        ..Default::default()
    };
    ask(
        &hub,
        11,
        matchmake_referee::ID,
        matchmake_referee::method::END_ROUND,
        matchmake_referee::request::end_round(&end),
    )
    .unwrap();
    let target = mm::MatchmakeRefereeStatsTarget {
        pid: 22,
        category: 1,
        ..Default::default()
    };
    let stats = ask(
        &hub,
        11,
        matchmake_referee::ID,
        matchmake_referee::method::GET_STATS_PRIMARY,
        matchmake_referee::request::get_stats_primary(&target),
    )
    .unwrap();
    let stats = matchmake_referee::response::get_stats_primary(&stats).unwrap();
    assert_eq!((stats.total_loss, stats.rating_value), (1, 1480));
}

#[test]
fn a_unique_id_stays_with_the_player_it_was_associated_with() {
    let hub = hub();
    let _a = player(&hub, 11);
    let info = ask(
        &hub,
        11,
        utility::ID,
        utility::method::ACQUIRE_NEX_UNIQUE_ID_WITH_PASSWORD,
        Vec::new(),
    )
    .unwrap();
    let info = utility::response::acquire_nex_unique_id_with_password(&info).unwrap();
    ask(
        &hub,
        11,
        utility::ID,
        utility::method::ASSOCIATE_NEX_UNIQUE_ID_WITH_MY_PRINCIPAL_ID,
        utility::request::associate_nex_unique_id_with_my_principal_id(&info),
    )
    .unwrap();
    let mine = ask(
        &hub,
        11,
        utility::ID,
        utility::method::GET_ASSOCIATED_NEX_UNIQUE_ID_WITH_MY_PRINCIPAL_ID,
        Vec::new(),
    )
    .unwrap();
    assert_eq!(
        utility::response::get_associated_nex_unique_id_with_my_principal_id(&mine).unwrap(),
        info
    );
}

#[test]
fn a_games_own_methods_answer_only_for_that_game() {
    let search = matchmake_extension_mk8d::request::search_simple_search_object(
        &SimpleSearchParam::default(),
    );
    let method = matchmake_extension_mk8d::method::SEARCH_SIMPLE_SEARCH_OBJECT;
    let other = hub();
    let _a = player(&other, 11);
    assert_eq!(
        ask(&other, 11, matchmake_extension::ID, method, search.clone()),
        Err(result::NOT_IMPLEMENTED)
    );
    let kart = hub_for(MK8D);
    let _b = player(&kart, 11);
    let cup = SimpleSearchObject {
        attributes: vec![3, 150],
        ..Default::default()
    };
    let made = ask(
        &kart,
        11,
        matchmake_extension::ID,
        matchmake_extension_mk8d::method::CREATE_COMPETITION,
        matchmake_extension_mk8d::request::create_competition(&cup),
    )
    .unwrap();
    let made = matchmake_extension_mk8d::response::create_competition(&made).unwrap();
    assert_eq!(made.community_code.len(), 12);
    let by_code = SimpleSearchParam {
        community_code: made.community_code.clone(),
        ..Default::default()
    };
    let found = ask(
        &kart,
        11,
        matchmake_extension::ID,
        method,
        matchmake_extension_mk8d::request::search_simple_search_object(&by_code),
    )
    .unwrap();
    let found = matchmake_extension_mk8d::response::search_simple_search_object(&found).unwrap();
    assert_eq!(found, vec![made]);
}

#[test]
fn a_request_from_an_older_game_without_the_newer_fields_is_read() {
    let hub = hub();
    let _a = player(&hub, 11);
    let full = matchmake_extension::request::create_matchmake_session(
        &AnyData::of(&session("")),
        &"hi".into(),
        &1,
    );
    let older = full[..full.len() - 2].to_vec();
    let made = ask(
        &hub,
        11,
        matchmake_extension::ID,
        matchmake_extension::method::CREATE_MATCHMAKE_SESSION,
        older,
    )
    .unwrap();
    let (gid, key) = matchmake_extension::response::create_matchmake_session(&made).unwrap();
    assert_eq!((gid, key.len()), (1, 32));
    assert_eq!(
        ask(&hub, 11, matchmake_extension::ID, 999, Vec::new()),
        Err(result::NOT_IMPLEMENTED)
    );
}

const SCORE_BASED: u32 = 5;

fn open_picks_session(hub: &Arc<Hub>, pid: u64, picks: [u32; 3], target: u32) -> u32 {
    let gid = search_for_pick(hub, pid, picks, target, [0, 1]);
    ask(
        hub,
        pid,
        matchmake_extension::ID,
        matchmake_extension::method::OPEN_PARTICIPATION,
        matchmake_extension::request::open_participation(&gid),
    )
    .unwrap();
    gid
}

fn picks_session_not_opened_yet(hub: &Arc<Hub>, pid: u64, picks: [u32; 3], target: u32) -> u32 {
    search_for_pick(hub, pid, picks, target, [0, 1])
}

fn search_for_pick(
    hub: &Arc<Hub>,
    pid: u64,
    picks: [u32; 3],
    target: u32,
    slots: [usize; 2],
) -> u32 {
    let mut wanted = session("");
    wanted.attribs = picks.iter().copied().chain([0; 3]).collect();
    wanted.open_participation = false;
    let search_criteria = slots
        .iter()
        .map(|slot| {
            let mut attribs = vec![String::new(); 6];
            attribs[*slot] = target.to_string();
            mm::MatchmakeSessionSearchCriteria {
                attribs,
                game_mode: "2".into(),
                selection_method: SCORE_BASED,
                ..Default::default()
            }
        })
        .collect();
    let param = mm::AutoMatchmakeParam {
        session: wanted,
        search_criteria,
        ..Default::default()
    };
    let joined = ask(
        hub,
        pid,
        matchmake_extension::ID,
        matchmake_extension::method::AUTO_MATCHMAKE_WITH_PARAM_POSTPONE,
        matchmake_extension::request::auto_matchmake_with_param_postpone(&param),
    )
    .unwrap();
    matchmake_extension::response::auto_matchmake_with_param_postpone(&joined)
        .unwrap()
        .base
        .id
}

fn browsed_picks(hub: &Arc<Hub>, pid: u64) -> Vec<Vec<u32>> {
    let any = mm::MatchmakeSessionSearchCriteria {
        attribs: vec![String::new(); 6],
        game_mode: "2".into(),
        vacant_only: true,
        exclude_locked: true,
        ..Default::default()
    };
    let found = ask(
        hub,
        pid,
        matchmake_extension::ID,
        matchmake_extension::method::BROWSE_MATCHMAKE_SESSION_NO_HOLDER_NO_RESULT_RANGE,
        matchmake_extension::request::browse_matchmake_session_no_holder_no_result_range(&any),
    )
    .unwrap();
    matchmake_extension::response::browse_matchmake_session_no_holder_no_result_range(&found)
        .unwrap()
        .into_iter()
        .map(|s| s.attribs[..3].to_vec())
        .collect()
}

#[test]
fn a_search_for_a_game_the_other_player_did_not_pick_stays_out_of_their_session() {
    for (first, second, target) in [
        ([1, 2, 3], [13, 2, 14], 13),
        ([2, 13, 14], [1, 2, 3], 1),
        ([1, 2, 3], [4, 5, 6], 5),
    ] {
        let hub = hub();
        let _players = (player(&hub, 11), player(&hub, 22));
        let waiting = open_picks_session(&hub, 11, first, first[0]);
        let own = search_for_pick(&hub, 22, second, target, [0, 1]);
        assert_ne!(own, waiting, "{second:?} for {target} joined {first:?}");
    }
}

#[test]
fn players_who_share_a_pick_meet_on_it_whoever_searches_first() {
    for (first, second) in [([1, 2, 3], [2, 13, 14]), ([2, 13, 14], [1, 2, 3])] {
        for make_session in [open_picks_session, picks_session_not_opened_yet] {
            let hub = hub();
            let _players = (player(&hub, 11), player(&hub, 22));
            let waiting = make_session(&hub, 11, first, first[0]);
            assert_eq!(browsed_picks(&hub, 22), [first.to_vec()]);
            let shared = 2;
            let slot = first.iter().position(|pick| *pick == shared).unwrap();
            let joined = search_for_pick(&hub, 22, second, shared, [slot, (slot + 1) % 3]);
            assert_eq!(joined, waiting);
        }
    }
}

#[test]
fn a_games_settings_reach_it_and_other_games_get_an_empty_table() {
    let settings = |title: u64| {
        let hub = hub_for(title);
        let _p = player(&hub, 11);
        let body = utility::request::get_integer_settings(&0);
        let method = utility::method::GET_INTEGER_SETTINGS;
        let given = ask(&hub, 11, utility::ID, method, body).unwrap();
        utility::response::get_integer_settings(&given).unwrap()
    };
    assert_eq!(
        settings(0x0100_6FE0_1347_2000),
        [(0, 1000), (1, 1000), (2, 500), (3, 250), (4, 20), (5, 1)]
    );
    assert!(settings(1).is_empty());
}

#[test]
fn subscriber_contents_are_found_by_topic_and_statuses_by_player() {
    let hub = hub();
    let _players = [player(&hub, 11), player(&hub, 22)];
    let say = |pid, method, body| ask(&hub, pid, subscriber::ID, method, body);
    let post = |pid, topic: &str, message: &str| {
        let param = sub::SubscriberPostContentParam {
            topics: vec![topic.into()],
            message: message.into(),
            ..Default::default()
        };
        let body = subscriber::request::post_content(&param);
        let given = say(pid, subscriber::method::POST_CONTENT, body).unwrap();
        subscriber::response::post_content(&given).unwrap()
    };
    let first = post(11, "red", "one");
    post(11, "blue", "two");
    let last = post(22, "red", "three");
    let param = |minimum| sub::SubscriberGetContentParam {
        topic: "red".into(),
        size: 10,
        minimum_content_id: minimum,
        ..Default::default()
    };
    let read = |minimum| {
        let body = subscriber::request::get_content(&param(minimum));
        let given = say(22, subscriber::method::GET_CONTENT, body).unwrap();
        let found = subscriber::response::get_content(&given).unwrap();
        found.iter().map(|c| c.content_id).collect::<Vec<_>>()
    };
    assert_eq!(read(0), [last, first]);
    assert_eq!(read(last), [last]);
    let delete = |pid| {
        let body = subscriber::request::delete_content(&vec!["red".into()], &first);
        say(pid, subscriber::method::DELETE_CONTENT, body)
    };
    assert_eq!(delete(22), Err(result::ACCESS_DENIED));
    delete(11).unwrap();
    assert_eq!(read(0), [last]);

    let value = |bytes: &[u8]| sub::SubscriberUserStatusParam {
        revision: 0,
        value: bytes.to_vec(),
    };
    let update = |keys: Vec<u8>| {
        let body = subscriber::request::update_user_status(&vec![value(b"a"), value(b"b")], &keys);
        say(11, subscriber::method::UPDATE_USER_STATUS, body)
    };
    update(vec![0, 7]).unwrap();
    assert_eq!(update(vec![0, 8]), Err(result::INVALID_ARGUMENT));
    let friends = |pid| {
        let body = subscriber::request::get_friend_user_statuses(&vec![7, 3]);
        let given = say(pid, subscriber::method::GET_FRIEND_USER_STATUSES, body).unwrap();
        subscriber::response::get_friend_user_statuses(&given).unwrap()
    };
    let seen = friends(22);
    assert_eq!(seen.len(), 1);
    assert_eq!(
        (seen[0].pid, &seen[0].values),
        (11, &vec![b"b".to_vec(), vec![]])
    );
    assert!(friends(11).is_empty());
}

#[test]
fn a_player_named_by_account_finds_their_card_and_a_friend_finds_it_in_the_next_room() {
    let first = hub();
    let mut kept = first.npln.keeper.changes().unwrap();
    let _a = player(&first, 11);
    let slot_of = |hub: &Arc<Hub>, me: u64, owner: u64| {
        let answer = ask(
            hub,
            me,
            data_store::ID,
            data_store::method::GET_PERSISTENCE_INFOS,
            data_store::request::get_persistence_infos(&owner, &vec![0]),
        )
        .unwrap();
        data_store::response::get_persistence_infos(&answer).unwrap()
    };
    assert_eq!(
        slot_of(&first, 11, 0x1000 + 11).1,
        [super::datastore::error::NOT_FOUND]
    );
    let card = ds::DataStorePreparePostParam {
        name: "card".into(),
        data_type: 0,
        meta_binary: vec![7; 72],
        permission: ds::DataStorePermission {
            permission: 0,
            ..Default::default()
        },
        period: 90,
        persistence_init_param: ds::DataStorePersistenceInitParam {
            persistence_id: 0,
            delete_last_object: true,
            ..Default::default()
        },
        ..Default::default()
    };
    let posted = ask(
        &first,
        11,
        data_store::ID,
        data_store::method::POST_META_BINARY,
        data_store::request::post_meta_binary(&card),
    )
    .unwrap();
    let id = data_store::response::post_meta_binary(&posted).unwrap();
    let (infos, codes) = slot_of(&first, 11, 0x1000 + 11);
    assert_eq!((infos[0].data_id, codes[0]), (id, result::SUCCESS));

    let newer = ds::DataStoreChangeMetaParam {
        data_id: infos[0].data_id,
        modifies_flag: 0x70,
        meta_binary: vec![8; 72],
        persistence_target: ds::DataStorePersistenceTarget {
            persistence_id: 65535,
            ..Default::default()
        },
        ..Default::default()
    };
    ask(
        &first,
        11,
        data_store::ID,
        data_store::method::CHANGE_META,
        data_store::request::change_meta(&newer),
    )
    .unwrap();

    let second = hub();
    let _b = player(&second, 22);
    while let Ok(record) = kept.try_recv() {
        assert!(second.keep(&record));
    }
    let search = |owner_ids: Vec<u64>| {
        let param = ds::DataStoreSearchParam {
            search_target: 1,
            owner_type: 1,
            owner_ids,
            data_types: vec![0],
            result_order_column: 6,
            result_order: 1,
            result_option: 4,
            result_range: ResultRange {
                offset: 0,
                size: 40,
                ..Default::default()
            },
            ..Default::default()
        };
        let found = ask(
            &second,
            22,
            data_store::ID,
            data_store::method::SEARCH_OBJECT,
            data_store::request::search_object(&param),
        )
        .unwrap();
        let found = data_store::response::search_object(&found).unwrap().result;
        found
            .into_iter()
            .map(|o| (o.data_id, o.meta_binary))
            .collect::<Vec<_>>()
    };
    let there = vec![(id, vec![8; 72])];
    assert_eq!(search(Vec::new()), there);
    assert_eq!(search(vec![0x1000 + 11]), there);
    assert_eq!(search(vec![11]), there);
    assert_eq!(search(vec![0x1000 + 22]), Vec::new());
    assert_eq!(slot_of(&second, 22, 0x1000 + 11).0[0].data_id, id);
    crate::sync::lock(&second.state)
        .friends
        .insert(0x1000 + 22, [0x1000 + 33].into());
    assert_eq!(search(Vec::new()), Vec::new());
    crate::sync::lock(&second.state)
        .friends
        .insert(0x1000 + 22, [0x1000 + 11].into());
    assert_eq!(search(Vec::new()), there);
}

#[test]
fn an_object_sent_to_an_account_reaches_that_player_on_any_device() {
    let hub = hub();
    let _a = player(&hub, 11);
    let sent = ds::DataStorePreparePostParam {
        permission: ds::DataStorePermission {
            permission: 2,
            recipients: vec![0x1000 + 22],
            ..Default::default()
        },
        ..Default::default()
    };
    let posted = ask(
        &hub,
        11,
        data_store::ID,
        data_store::method::POST_META_BINARY,
        data_store::request::post_meta_binary(&sent),
    )
    .unwrap();
    let id = data_store::response::post_meta_binary(&posted).unwrap();
    let _b = player(&hub, 22);
    let _c = player(&hub, 33);
    let _other = player(&hub, 44);
    crate::sync::lock(&hub.state)
        .accounts
        .insert(44, 0x1000 + 22);
    let sees = |pid: u64| {
        let body = data_store::request::get_meta(&ds::DataStoreGetMetaParam {
            data_id: id,
            persistence_target: ds::DataStorePersistenceTarget {
                persistence_id: 65535,
                ..Default::default()
            },
            ..Default::default()
        });
        ask(
            &hub,
            pid,
            data_store::ID,
            data_store::method::GET_META,
            body,
        )
        .is_ok()
    };
    assert_eq!([22, 44, 33].map(sees), [true, true, false]);
}

#[test]
fn a_score_and_a_session_are_found_by_the_players_account() {
    let hub = hub();
    let _players = (player(&hub, 11), player(&hub, 22), player(&hub, 33));
    let score = |pid: u64, score: u32| {
        let data = rk::RankingScoreData {
            category: 5,
            score,
            ..Default::default()
        };
        let body = ranking::request::upload_score(&data, &0);
        ask(&hub, pid, ranking::ID, ranking::method::UPLOAD_SCORE, body).unwrap();
    };
    score(11, 100);
    score(33, 300);
    crate::sync::lock(&hub.state)
        .accounts
        .insert(99, 0x1000 + 11);
    let order = rk::RankingOrderParam {
        count: 10,
        ..Default::default()
    };
    let listed = |pids: Vec<u64>| -> Vec<u64> {
        let body = ranking::request::get_ranking_by_pid_list(&pids, &0, &5, &order, &0);
        let method = ranking::method::GET_RANKING_BY_PID_LIST;
        let answer = ask(&hub, 22, ranking::ID, method, body).unwrap();
        let found = ranking::response::get_ranking_by_pid_list(&answer).unwrap();
        found.data.iter().map(|row| row.pid).collect()
    };
    assert_eq!(listed(vec![0x1000 + 11]), [11]);
    assert_eq!(listed(vec![99]), [11]);
    assert_eq!(listed(vec![33]), [33]);
    assert!(listed(vec![0x1000 + 22]).is_empty());

    let body = matchmake_extension::request::create_matchmake_session(
        &AnyData::of(&session("")),
        &"".into(),
        &1,
    );
    let method = matchmake_extension::method::CREATE_MATCHMAKE_SESSION;
    ask(&hub, 11, matchmake_extension::ID, method, body).unwrap();
    let body = matchmake_extension::request::get_playing_session(&vec![0x1000 + 11, 0x1000 + 22]);
    let method = matchmake_extension::method::GET_PLAYING_SESSION;
    let answer = ask(&hub, 22, matchmake_extension::ID, method, body).unwrap();
    let playing = matchmake_extension::response::get_playing_session(&answer).unwrap();
    assert_eq!(playing.iter().map(|p| p.pid).collect::<Vec<_>>(), [11]);
}

#[test]
fn a_players_own_address_is_direct_and_carries_the_connection_id_the_game_gave_it() {
    let hub = hub();
    let (_a, _b) = (player(&hub, 11), player(&hub, 22));
    let local = "prudps:/address=10.13.0.1;port=50000;natf=0;natm=0;type=0".to_string();
    let public = on!(&hub, 11, secure_connection, REGISTER, register(vec![local]))
        .unwrap()
        .2;
    let station = StationUrl::parse(&public);
    assert_eq!(
        (station.get("address"), station.number("type")),
        (Some("10.13.0.1"), 2)
    );

    let mut chosen = station.clone();
    chosen.set("CID", 77);
    chosen.set("port", 50001);
    let mut asked = chosen.clone();
    asked.set("type", 0);
    on!(
        &hub,
        11,
        secure_connection,
        REPLACE_URL,
        replace_url(public, asked.to_string())
    )
    .unwrap();

    let gid = on!(
        &hub,
        11,
        match_making,
        REGISTER_GATHERING,
        register_gathering(AnyData::of(&session("")))
    )
    .unwrap();
    let urls = on!(
        &hub,
        22,
        match_making,
        GET_SESSION_URLS,
        get_session_urls(gid)
    )
    .unwrap();
    assert_eq!(urls, [chosen.to_string()]);
}
