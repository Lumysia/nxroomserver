use super::*;
use crate::nex::proto::datastore_smm2 as smm2;
use smm2::data_store_smm2::{ID, method, request, response};

const MAKER: u64 = 0x0100_9B90_006D_C000;

macro_rules! call {
    ($hub:expr, $pid:expr, $method:ident, $name:ident($($given:expr),*)) => {
        ask($hub, $pid, ID, method::$method, request::$name($(&$given),*))
            .map(|answer| response::$name(&answer).unwrap())
    };
}

fn makers() -> (Arc<Hub>, Vec<mpsc::UnboundedReceiver<Push>>) {
    let hub = hub_for(MAKER);
    let players = [11, 12, 13].map(|pid| player(&hub, pid));
    for (pid, country) in [(11, "FR"), (12, "JP"), (13, "US")] {
        let param = smm2::RegisterUserParam {
            name: format!("Player {pid}"),
            country: country.into(),
            unk2: vec![pid as u8; 4],
            ..Default::default()
        };
        call!(&hub, pid, REGISTER_USER, register_user(param)).unwrap();
    }
    (hub, players.into())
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

fn range(offset: u32, size: u32) -> ResultRange {
    ResultRange {
        offset,
        size,
        ..Default::default()
    }
}

fn thumbnail(hub: &Arc<Hub>, pid: u64, kind: u32, size: usize) -> String {
    let param = smm2::PreparePostRelationObjectParam {
        r#type: kind,
        size: size as u32,
        ..Default::default()
    };
    let info = call!(
        hub,
        pid,
        PREPARE_POST_RELATION_OBJECT,
        prepare_post_relation_object(param)
    );
    let info = info.unwrap();
    send(hub, &info.url, vec![1; size]);
    let done = smm2::CompletePostRelationObjectParam {
        data_id: info.data_id.clone(),
        success: true,
        ..Default::default()
    };
    call!(
        hub,
        pid,
        COMPLETE_POST_RELATION_OBJECT,
        complete_post_relation_object(done)
    )
    .unwrap();
    info.data_id
}

fn published(hub: &Arc<Hub>, pid: u64, name: &str, style: u8) -> u64 {
    let course = smm2::PreparePostCourseParam {
        name: name.into(),
        game_style: style,
        course_theme: 2,
        clear_check_time: 9000,
        meta: vec![7; 48],
        size: 64,
        ..Default::default()
    };
    let info = call!(
        hub,
        pid,
        PREPARE_POST_OBJECT_COURSE,
        prepare_post_object_course(course)
    );
    let info = info.unwrap();
    send(hub, &info.url, vec![5; 64]);
    let done = smm2::CompletePostObjectsCourseParam {
        relation1: thumbnail(hub, pid, 1, 20),
        relation2: thumbnail(hub, pid, 2, 30),
        data_id: info.data_id,
        course: smm2::PreparePostCourseParam {
            description: "made up".into(),
            ..course
        },
        ..Default::default()
    };
    call!(
        hub,
        pid,
        COMPLETE_POST_OBJECTS_COURSE,
        complete_post_objects_course(done)
    )
    .unwrap();
    info.data_id
}

fn course(hub: &Arc<Hub>, pid: u64, id: u64) -> smm2::CourseInfo {
    let param = smm2::GetCoursesParam {
        data_ids: vec![id],
        ..Default::default()
    };
    let (courses, results) = call!(hub, pid, GET_COURSES, get_courses(param)).unwrap();
    assert_eq!(results, [result::SUCCESS]);
    courses.into_iter().next().unwrap()
}

fn user(hub: &Arc<Hub>, pid: u64) -> smm2::UserInfo {
    let param = smm2::GetUsersParam {
        pids: vec![pid],
        ..Default::default()
    };
    let (users, _) = call!(hub, 11, GET_USERS, get_users(param)).unwrap();
    users.into_iter().next().unwrap()
}

fn play(hub: &Arc<Hub>, pid: u64, id: u64, attempts: u32, time: Option<u32>) {
    let param = smm2::PostPlayResultParam {
        data_id: id,
        attempts,
        time: time.unwrap_or(u32::MAX),
        result: time.is_some() as u8,
        death: smm2::DeathPositionInfo {
            data_id: if time.is_none() { id } else { 0 },
            x: 40,
            ..Default::default()
        },
        ..Default::default()
    };
    call!(hub, pid, POST_PLAY_RESULT, post_play_result(param)).unwrap();
}

fn rate(hub: &Arc<Hub>, pid: u64, id: u64, rating: u8) {
    let info = smm2::RatingInfo {
        data_id: id,
        rating,
        ..Default::default()
    };
    call!(hub, pid, POST_RATING_INFO, post_rating_info(info)).unwrap();
}

fn latest(hub: &Arc<Hub>, offset: u32, size: u32) -> (Vec<u64>, bool) {
    let param = smm2::SearchCoursesLatestParam {
        range: range(offset, size),
        ..Default::default()
    };
    let found = call!(hub, 12, SEARCH_COURSES_LATEST, search_courses_latest(param));
    let (courses, last) = found.unwrap();
    (courses.iter().map(|c| c.data_id).collect(), last)
}

#[test]
fn a_maker_is_registered_found_by_code_and_changes_only_what_is_flagged() {
    let (hub, _players) = makers();
    let param = smm2::GetUsersParam {
        pids: vec![12, 99],
        ..Default::default()
    };
    let (users, results) = call!(&hub, 11, GET_USERS, get_users(param)).unwrap();
    assert_eq!(results, [result::SUCCESS, 0x8069_0004]);
    let [held] = &users[..] else { panic!() };
    assert_eq!((held.pid, held.name.as_str()), (12, "Player 12"));
    assert_eq!((held.code.len(), held.region, held.unk16), (9, 0, true));
    assert_eq!([11, 13].map(|pid| user(&hub, pid).region), [2, 1]);

    let sync = |unk6, unk4| {
        let param = smm2::SyncUserProfileParam {
            username: "New name".into(),
            country: "BR".into(),
            unk4,
            unk6,
            ..Default::default()
        };
        call!(&hub, 12, SYNC_USER_PROFILE, sync_user_profile(param)).unwrap()
    };
    let kept = sync(0, false);
    assert_eq!((kept.pid, kept.unk4, kept.unk5), (12, 1, true));
    assert!(!sync(0x20, false).unk5);

    let find = |code: &str| {
        let param = smm2::GetUserOrCourseParam {
            code: code.into(),
            ..Default::default()
        };
        call!(&hub, 11, GET_USER_OR_COURSE, get_user_or_course(param))
    };
    let id = published(&hub, 11, "Bridge", 0);
    let (maker, none) = find(&held.code).unwrap();
    assert_eq!((maker.name.as_str(), none.data_id), ("New name", 0));
    let (nobody, found) = find(&course(&hub, 11, id).code).unwrap();
    assert_eq!((nobody.pid, found.data_id), (0, id));
    assert_eq!(find("000000000").unwrap_err(), 0x8069_0004);
}

#[test]
fn a_published_course_is_listed_with_its_files_and_there_in_the_next_room() {
    let (hub, _players) = makers();
    let mut kept = hub.npln.keeper.changes().unwrap();
    let ids = ["One", "Two", "Three"].map(|name| published(&hub, 11, name, 1));
    assert_eq!(latest(&hub, 0, 2), (vec![ids[2], ids[1]], false));
    assert_eq!(latest(&hub, 2, 2), (vec![ids[0]], true));
    let held = course(&hub, 12, ids[1]);
    assert_eq!((held.name.as_str(), held.owner_id), ("Two", 11));
    assert_eq!(
        (held.description.as_str(), held.unk3.len()),
        ("made up", 48)
    );
    assert_eq!(held.time_stats.upload_time, 9000);
    let sizes = [&held.one_screen_thumbnail, &held.entire_thumbnail].map(|t| t.size);
    assert_eq!(sizes, [20, 30]);
    assert!(held.entire_thumbnail.url.starts_with("https://"));
    let user = user(&hub, 11);
    assert_eq!(user.unk9, [(0, 3), (1, 100)]);

    let get = ds::DataStorePrepareGetParam {
        data_id: ids[1],
        ..Default::default()
    };
    let get = data_store::request::prepare_get_object(&get);
    let get = ask(&hub, 12, ID, data_store::method::PREPARE_GET_OBJECT, get).unwrap();
    let get = data_store::response::prepare_get_object(&get).unwrap();
    assert_eq!(get.size, 64);

    let delete = |pid| {
        let param = ds::DataStoreDeleteParam {
            data_id: ids[0],
            ..Default::default()
        };
        let body = data_store::request::delete_object(&param);
        ask(&hub, pid, ID, data_store::method::DELETE_OBJECT, body)
    };
    assert_eq!(delete(12), Err(result::ACCESS_DENIED));
    delete(11).unwrap();
    assert_eq!(latest(&hub, 0, 9).0, [ids[2], ids[1]]);

    let next = hub_for(MAKER);
    while let Ok(change) = kept.try_recv() {
        assert!(super::super::take(&next, &change), "{}", change.key);
    }
    let _players = [player(&next, 11), player(&next, 12)];
    assert_eq!(latest(&next, 0, 9).0, [ids[2], ids[1]]);
    assert_eq!(course(&next, 12, ids[1]).code, held.code);
    assert_eq!(course(&next, 12, ids[1]).one_screen_thumbnail.size, 20);
}

#[test]
fn a_play_counts_for_the_course_and_its_players_and_tells_the_maker() {
    let (hub, _players) = makers();
    let id = published(&hub, 11, "Bridge", 0);
    play(&hub, 12, id, 3, None);
    let seen = course(&hub, 12, id);
    assert_eq!((seen.unk9, seen.unk10), (2, 2));
    play(&hub, 12, id, 2, Some(8000));
    play(&hub, 13, id, 1, Some(7000));
    play(&hub, 13, id, 1, Some(7500));
    play(&hub, 11, id, 1, Some(100));
    let seen = course(&hub, 12, id);
    let stats = [(0, 3), (1, 8), (2, 0), (3, 4), (4, 0)];
    assert_eq!(seen.play_stats, stats);
    let times = &seen.time_stats;
    assert_eq!(
        (times.first_completion, times.world_record_holder),
        (12, 13)
    );
    assert_eq!((times.world_record, seen.unk9), (7000, 3));
    let positions = call!(&hub, 12, GET_DEATH_POSITIONS, get_death_positions(id)).unwrap();
    assert_eq!(positions.iter().map(|p| p.x).collect::<Vec<_>>(), [40]);

    rate(&hub, 12, id, 1);
    rate(&hub, 12, id, 2);
    rate(&hub, 11, id, 1);
    let seen = course(&hub, 12, id);
    assert_eq!((seen.ratings[0], seen.unk4[0]), ((0, 1), (0, 1)));
    assert_eq!((seen.unk10, course(&hub, 13, id).unk10), (3, 2));
    let maker = user(&hub, 11);
    assert_eq!(maker.maker_stats, [(0, 1), (1, 110)]);
    let player = user(&hub, 12);
    assert_eq!(player.play_stats, [(0, 1), (1, 1), (2, 5), (3, 1)]);
    assert_eq!(player.unk8, [(0, 1), (1, 0)]);

    let news = || {
        let param = smm2::GetNotificationParam::default();
        call!(&hub, 11, GET_NOTIFICATION, get_notification(param)).unwrap()
    };
    let held = news().courses;
    let kinds: Vec<u8> = held.iter().map(|n| n.kind).collect();
    assert_eq!(kinds, [0, 3, 3, 2]);
    assert!(held.iter().all(|n| n.subject == id && !n.is_read));
    let read = smm2::ReadNotificationParam {
        id1: held[1].id.clone(),
        ..Default::default()
    };
    call!(&hub, 11, READ_NOTIFICATION, read_notification(read)).unwrap();
    let read: Vec<bool> = news().courses.iter().map(|n| n.is_read).collect();
    assert_eq!(read, [false, true, false, false]);
}

#[test]
fn courses_are_searched_and_ranked_by_what_is_asked() {
    let (hub, _players) = makers();
    let ids = [0, 1, 1].map(|style| published(&hub, 11, "Made up", style));
    rate(&hub, 12, ids[1], 1);
    rate(&hub, 13, ids[1], 1);
    rate(&hub, 13, ids[2], 1);
    let search = |game_style, reject_regions: Vec<u8>, sort| {
        let param = smm2::SearchCoursesAdvancedParam {
            range: range(0, 10),
            difficulty: 255,
            game_style,
            course_theme: 255,
            reject_regions,
            sort,
            ..Default::default()
        };
        let found = call!(
            &hub,
            12,
            SEARCH_COURSES_ADVANCED,
            search_courses_advanced(param)
        );
        let (found, last) = found.unwrap();
        assert!(last);
        found.iter().map(|c| c.data_id).collect::<Vec<u64>>()
    };
    assert_eq!(search(255, vec![], 0), [ids[1], ids[2], ids[0]]);
    assert_eq!(search(1, vec![], 1), [ids[2], ids[1]]);
    assert!(search(255, vec![2], 1).is_empty());
    let param = smm2::SearchCoursesPointRankingParam {
        range: range(1, 5),
        difficulty: 1,
        ..Default::default()
    };
    let found = call!(
        &hub,
        12,
        SEARCH_COURSES_POINT_RANKING,
        search_courses_point_ranking(param)
    );
    let (found, ranks, _) = found.unwrap();
    assert_eq!((found[0].data_id, ranks), (ids[2], vec![2, 3]));
    let param = smm2::SearchUsersUserPointParam {
        range: range(0, 5),
        ..Default::default()
    };
    let found = call!(
        &hub,
        12,
        SEARCH_USERS_USER_POINT,
        search_users_user_point(param)
    );
    let (users, ranks, last) = found.unwrap();
    assert_eq!((users[0].pid, ranks, last), (11, vec![1], true));
    let param = smm2::SearchCoursesPositiveRatedByParam {
        pid: 13,
        count: 5,
        ..Default::default()
    };
    let liked = |pid| {
        let found = call!(
            &hub,
            pid,
            SEARCH_COURSES_POSITIVE_RATED_BY,
            search_courses_positive_rated_by(param)
        );
        found.unwrap().len()
    };
    assert_eq!([13, 12].map(liked), [2, 0]);
}

#[test]
fn comments_are_listed_and_removed_by_their_writer_or_the_maker() {
    let (hub, _players) = makers();
    let id = published(&hub, 11, "Bridge", 0);
    let base = smm2::PostCommentParam {
        data_id: id,
        x: 5,
        ..Default::default()
    };
    let text = smm2::PostCommentTextParam {
        base: base.clone(),
        text: "Nice".into(),
        ..Default::default()
    };
    let text = call!(&hub, 12, POST_COMMENT_TEXT, post_comment_text(text)).unwrap();
    let picture = smm2::PreparePostCommentPictureParam {
        base,
        size: 12,
        ..Default::default()
    };
    let picture = call!(
        &hub,
        13,
        PREPARE_POST_OBJECT_COMMENT_PICTURE,
        prepare_post_object_comment_picture(picture)
    );
    let picture = picture.unwrap();
    let listed = || call!(&hub, 11, SEARCH_COMMENTS, search_comments(id)).unwrap();
    assert_eq!(listed().len(), 1);
    send(&hub, &picture.url, vec![3; 12]);
    let done = smm2::CompletePostCommentPictureParam {
        comment_id: picture.data_id.clone(),
        success: true,
        ..Default::default()
    };
    call!(
        &hub,
        13,
        COMPLETE_POST_OBJECT_COMMENT_PICTURE,
        complete_post_object_comment_picture(done)
    )
    .unwrap();
    let held = listed();
    let held: Vec<_> = held.iter().map(|c| (c.unk4, c.unk5, c.unk6)).collect();
    assert_eq!(held, [(0, 13, 5), (1, 12, 5)]);
    assert_eq!(listed()[0].picture.filename, picture.data_id);
    assert!(!listed()[0].picture.url.is_empty());
    assert_eq!(course(&hub, 11, id).comment_stats, [(0, 2)]);
    let delete = |pid, id: &String| call!(&hub, pid, DELETE_COMMENT, delete_comment(id));
    assert_eq!(delete(13, &text), Err(result::ACCESS_DENIED));
    delete(12, &text).unwrap();
    delete(11, &picture.data_id).unwrap();
    assert!(listed().is_empty());
}

#[test]
fn an_endless_run_keeps_its_lives_and_its_high_score() {
    let (hub, _players) = makers();
    let ids = [0, 1].map(|style| published(&hub, 11, "Made up", style));
    let next = || {
        let param = smm2::SearchCoursesEndlessModeParam {
            count: 5,
            difficulty: 1,
            ..Default::default()
        };
        let found = call!(
            &hub,
            12,
            SEARCH_COURSES_ENDLESS_MODE,
            search_courses_endless_mode(param)
        );
        let mut found: Vec<u64> = found.unwrap().iter().map(|c| c.data_id).collect();
        found.sort_unstable();
        found
    };
    let begin = smm2::EndlessModeParam {
        difficulty: 1,
        ..Default::default()
    };
    call!(&hub, 12, INIT_ENDLESS_MODE, init_endless_mode(begin)).unwrap();
    let mut sorted = ids.to_vec();
    sorted.sort_unstable();
    assert_eq!(next(), sorted);
    let start = |data_id| {
        let param = smm2::EndlessModeCourseParam {
            difficulty: 1,
            data_id,
            ..Default::default()
        };
        let record = call!(
            &hub,
            12,
            START_ENDLESS_MODE_COURSE,
            start_endless_mode_course(param)
        );
        record.unwrap().lives
    };
    assert_eq!([ids[0], ids[0]].map(start), [5, 4]);
    let won = smm2::DominateEndlessModeCourseParam {
        difficulty: 1,
        data_id: ids[0],
        lives: 2,
        ..Default::default()
    };
    let won = call!(
        &hub,
        12,
        DOMINATE_ENDLESS_MODE_COURSE,
        dominate_endless_mode_course(won)
    );
    let won = won.unwrap();
    assert_eq!((won.lives, won.score), (6, 1));
    assert_eq!(next(), [ids[1]]);
    start(ids[1]);
    let status = || call!(&hub, 12, GET_ENDLESS_MODE_STATUS, get_endless_mode_status()).unwrap();
    let held = status();
    let lives: Vec<u8> = held.runs.iter().map(|(_, run)| run.lives).collect();
    assert_eq!(lives, [5, 6, 15, 30]);
    let info = call!(
        &hub,
        12,
        GET_ENDLESS_MODE_PLAY_INFO,
        get_endless_mode_play_info()
    );
    let info = info.unwrap().courses;
    assert_eq!((info[0].0, info[0].1[0].data_id), (1, ids[1]));
    call!(&hub, 12, FINISH_ENDLESS_MODE, finish_endless_mode(begin)).unwrap();
    call!(&hub, 12, INIT_ENDLESS_MODE, init_endless_mode(begin)).unwrap();
    let held = status();
    assert_eq!((held.runs[1].1.score, held.high_scores[1].1.score), (0, 1));
    let rank = |pid| call!(&hub, pid, GET_ENDLESS_MODE_RANK, get_endless_mode_rank(1)).unwrap();
    assert_eq!([12, 13].map(rank), [1, 2]);
}

#[test]
fn a_versus_match_moves_the_rating_and_leaving_one_costs_points_once() {
    let (hub, _players) = makers();
    let start = || {
        let param = smm2::StartBattleModeParam::default();
        call!(&hub, 12, START_BATTLE_MODE, start_battle_mode(param)).unwrap()
    };
    let end = |result| {
        let param = smm2::EndBattleModeParam {
            results: vec![(11, 0), (12, result)],
            ..Default::default()
        };
        let (before, after) = call!(&hub, 12, END_BATTLE_MODE, end_battle_mode(param)).unwrap();
        (before.rating, after.rating)
    };
    start();
    assert_eq!(end(1), (0, 60));
    start();
    assert_eq!(end(0), (60, 40));
    let held = || call!(&hub, 12, GET_BATTLE_MODE_RATING, get_battle_mode_rating()).unwrap();
    let rating = |(left, before, after): (bool, smm2::BattleModeRating, _)| {
        let after: smm2::BattleModeRating = after;
        (left, before.rating, after.rating, after.rank)
    };
    assert_eq!(rating(held()), (false, 40, 40, 1));
    start();
    assert_eq!(rating(held()), (true, 40, 0, 1));
    assert_eq!(rating(held()), (false, 0, 0, 1));
    let stats = user(&hub, 12).multiplayer_stats;
    assert_eq!(&stats[2..5], [(2, 2), (3, 1), (4, 1)]);
    assert_eq!(stats[7], (7, 1));
}

#[test]
fn a_super_world_is_published_played_and_replaced() {
    let (hub, _players) = makers();
    let id = published(&hub, 11, "Bridge", 0);
    let publish = || {
        let param = smm2::RegisterWorldMapParam {
            map: vec![4; 6],
            data_ids: vec![id],
            thumbnail: thumbnail(&hub, 11, 20, 15),
            worlds: 1,
            ..Default::default()
        };
        call!(&hub, 11, REGISTER_WORLD_MAP, register_world_map(param)).unwrap();
        user(&hub, 11).unk14
    };
    let world = publish();
    let progress = || {
        let param = smm2::GetWorldMapProgressParam {
            id: world.clone(),
            ..Default::default()
        };
        call!(
            &hub,
            12,
            GET_WORLD_MAP_PROGRESS,
            get_world_map_progress(param)
        )
    };
    assert_eq!(progress().unwrap_err(), 0x8069_0004);
    let played = smm2::UpdateWorldMapProgressParam {
        id: world.clone(),
        state: 2,
        lives: 8,
        data: vec![1, 2],
        ..Default::default()
    };
    call!(
        &hub,
        12,
        UPDATE_WORLD_MAP_PROGRESS,
        update_world_map_progress(played)
    )
    .unwrap();
    let held = progress().unwrap();
    assert_eq!(
        (held.id, held.lives, held.data),
        (world.clone(), 8, vec![1, 2])
    );
    assert_eq!(user(&hub, 12).unk15, [(0, 1)]);
    let seen = || {
        let param = smm2::SearchWorldMapPlayedByParam {
            unk2: 5,
            ..Default::default()
        };
        call!(
            &hub,
            12,
            SEARCH_WORLD_MAP_PLAYED_BY,
            search_world_map_played_by(param)
        )
        .unwrap()
    };
    let map = seen().remove(0);
    assert_eq!(
        (map.id, map.levels, map.thumbnail.size),
        (world.clone(), 1, 15)
    );
    assert_ne!(publish(), world);
    let param = smm2::GetWorldMapParam {
        ids: vec![world.clone()],
        ..Default::default()
    };
    let (maps, results) = call!(&hub, 12, GET_WORLD_MAP, get_world_map(param)).unwrap();
    assert_eq!((maps.len(), results), (0, vec![0x8069_0004]));
}

#[test]
fn followed_makers_are_listed_and_told_once() {
    let (hub, _players) = makers();
    let follow = |pid| call!(&hub, 12, FOLLOW_USER, follow_user(pid));
    assert_eq!(follow(99).unwrap_err(), 0x8069_0004);
    follow(11).unwrap();
    follow(11).unwrap();
    let param = smm2::GetNotificationParam::default();
    let told = call!(&hub, 11, GET_NOTIFICATION, get_notification(param)).unwrap();
    let told: Vec<_> = told.players.iter().map(|n| (n.kind, n.subject)).collect();
    assert_eq!(told, [(4, 12)]);
    let followed = || {
        let param = smm2::SearchUsersFolloweeParam {
            range: range(0, 5),
            ..Default::default()
        };
        let found = call!(
            &hub,
            12,
            SEARCH_USERS_FOLLOWEE,
            search_users_followee(param)
        );
        let (users, _) = found.unwrap();
        users.iter().map(|u| u.pid).collect::<Vec<u64>>()
    };
    assert_eq!(followed(), [11]);
    call!(&hub, 12, UNFOLLOW_USER, unfollow_user(11)).unwrap();
    assert!(followed().is_empty());
}
