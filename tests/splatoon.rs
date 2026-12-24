use std::collections::{HashMap, HashSet};
use std::time::Duration;

use nxroomserver::npln::proto::nn::npln::common::{MapValue, Value, value::ValueType as V};
use nxroomserver::npln::proto::nn::npln::toyohr::v1 as pb;
use nxroomserver::npln::proto::nn::npln::ugcstore::v1 as ugc;
use pb::initialize_attributes_request as init;
use pb::recv_message_response::Payload;
use tokio_stream::StreamExt;
use tonic::Code;
use ugc::ugcstore_client::UgcstoreClient;

mod support;
use support::*;

macro_rules! rpc {
    ($player:expr, $client:ident . $method:ident ( $message:expr )) => {
        $client
            .$method(call($message, S3, Some(&$player.access)))
            .await
            .map(tonic::Response::into_inner)
    };
}

fn map(fields: &[(&str, V)]) -> Option<MapValue> {
    let fields = fields.iter().map(|(name, value)| {
        let value = Value {
            value_type: Some(value.clone()),
        };
        (name.to_string(), value)
    });
    Some(MapValue {
        fields: fields.collect::<HashMap<_, _>>(),
    })
}

trait At {
    fn at(&self, name: &str) -> V;
}

impl At for Option<MapValue> {
    fn at(&self, name: &str) -> V {
        let fields = &self.as_ref().expect("a map").fields;
        let found = fields.get(name).unwrap_or_else(|| panic!("no {name}"));
        found.value_type.clone().expect("a value")
    }
}

fn seconds(time: &Option<prost_types::Timestamp>) -> i64 {
    time.as_ref().expect("a time").seconds
}

async fn next<T>(stream: &mut tonic::Streaming<T>) -> T {
    tokio::time::timeout(Duration::from_secs(5), stream.next())
        .await
        .expect("the stream tells in time")
        .expect("the stream stays open")
        .unwrap()
}

async fn inkling(server: &nxroomserver::Server, nsa: u64) -> Player {
    sign_in_to(S3, server.address.port(), nsa, nsa).await
}

async fn publish(player: &Player, name: &str, fields: Option<MapValue>) {
    let mut client = UgcstoreClient::new(player.channel.clone());
    let operation =
        ugc::write_operation::OperationType::UpdateDocument(ugc::UpdateDocumentRequest {
            document: Some(ugc::Document {
                name: name.into(),
                fields,
                ..Default::default()
            }),
            ..Default::default()
        });
    let commit = ugc::CommitDocumentsRequest {
        write_operations: vec![ugc::WriteOperation {
            operation_type: Some(operation),
        }],
        ..Default::default()
    };
    rpc!(player, client.commit_documents(commit)).unwrap();
}

#[tokio::test]
async fn everyone_reads_the_same_stages_for_the_same_hours() {
    let server = serve().await;
    let first = inkling(&server, 0x31).await;
    let mut client = pb::schedule_client::ScheduleClient::new(first.channel.clone());
    let noon = prost_types::Timestamp {
        seconds: 1_800_000_000 / 7200 * 7200 + 1800,
        nanos: 0,
    };
    let ask = pb::SelectVsSchedulesRequest {
        current_time: Some(noon),
        ..Default::default()
    };
    let versus = rpc!(first, client.select_vs_schedules(ask.clone())).unwrap();
    assert_eq!(versus.schedules.len(), 12);
    assert!(!versus.etag.is_empty());
    let now = &versus.schedules[1];
    assert_eq!(seconds(&now.start_time) + 1800, noon.seconds);
    assert_eq!(seconds(&now.end_time), seconds(&now.start_time) + 7200);
    assert!(
        now.name
            .starts_with(&format!("tenants/{S3}/targets/default/vsSchedules/"))
    );
    for slot in &versus.schedules {
        let x = slot.x_settings.as_ref().unwrap();
        let league = slot.league_settings.as_ref().unwrap();
        let mut rules: Vec<_> = slot.bankara_settings.iter().map(|b| b.rule).collect();
        rules.extend([x.rule, league.rule]);
        rules.sort();
        assert_eq!(rules, [1, 2, 3, 4]);
        let mut stages = slot.regular_settings.as_ref().unwrap().stages.clone();
        stages.extend(slot.bankara_settings.iter().flat_map(|b| &b.stages));
        stages.extend(x.stages.iter().chain(&league.stages));
        assert_eq!(stages.len(), 10);
        assert_eq!(stages.iter().collect::<HashSet<_>>().len(), 10);
        assert!(stages.iter().all(|s| (1..=26).contains(s)));
    }

    let second = inkling(&serve().await, 0x32).await;
    let mut other = pb::schedule_client::ScheduleClient::new(second.channel.clone());
    assert_eq!(
        rpc!(second, other.select_vs_schedules(ask)).unwrap(),
        versus
    );

    let coop = pb::SelectCoopSchedulesRequest {
        target: "tenants/current/targets/default".into(),
        current_time: Some(noon),
        ..Default::default()
    };
    let coop = rpc!(first, client.select_coop_schedules(coop)).unwrap();
    assert_eq!(coop.schedules.len(), 3);
    assert!(seconds(&coop.schedules[0].start_time) <= noon.seconds);
    assert!(seconds(&coop.schedules[0].end_time) > noon.seconds);
    for shift in &coop.schedules {
        assert_eq!(shift.shift_id.len(), 14);
        let normal = shift.normal.as_ref().unwrap();
        assert_eq!(normal.main_weapons, [-1; 4]);
        assert_eq!(normal.boss, "SakelienGiant");
    }
    let season = rpc!(first, client.select_season_schedules(Default::default())).unwrap();
    assert_eq!(season.schedules.len(), 1);
    let params = rpc!(first, client.select_vs_params(Default::default())).unwrap();
    let params = params.params.unwrap();
    assert_eq!(params.attributes.at("XMatchmakeV12"), V::BooleanValue(true));
    let league = rpc!(first, client.select_league_schedules(Default::default())).unwrap();
    assert!(league.schedules.is_empty());
}

#[tokio::test]
async fn a_save_is_made_once_and_keeps_what_the_game_writes() {
    let server = serve().await;
    let player = inkling(&server, 0x41).await;
    let mut client = pb::cloud_save_client::CloudSaveClient::new(player.channel.clone());
    let name = "tenants/current/saveRecords/current";
    let get = pb::GetSaveRecordRequest { name: name.into() };
    let missing = rpc!(player, client.get_save_record(get.clone())).unwrap_err();
    assert_eq!(missing.code(), Code::NotFound);

    let create = pb::CreateSaveRecordRequest {
        parent: "tenants/current".into(),
        save_record_id: "current".into(),
        save_record: Some(pb::SaveRecord {
            save_data: map(&[
                ("UserName", V::StringValue("Agent".into())),
                ("PlayerRank", V::IntegerValue(1)),
            ]),
            ..Default::default()
        }),
    };
    let made = rpc!(player, client.create_save_record(create.clone())).unwrap();
    let id = player.user.rsplit('/').next().unwrap();
    assert_eq!(made.name, format!("tenants/{S3}/saveRecords/{id}"));
    assert_eq!(
        made.save_data.at("UserName"),
        V::StringValue("Agent".into())
    );
    assert_eq!(made.save_data.at("PlayerRank"), V::IntegerValue(3));
    assert_eq!(made.save_data.at("WeaponLicense"), V::IntegerValue(3));
    let V::MapValue(lobby) = made.save_data.at("LobbyVersus") else {
        panic!("no lobby");
    };
    assert_eq!(
        Some(lobby).at("IsWatchedAfterFirstBattle"),
        V::BooleanValue(true)
    );
    let V::StringValue(tag) = made.save_data.at("Identifier") else {
        panic!("no identifier");
    };
    assert_eq!(tag.len(), 4);
    let twice = rpc!(player, client.create_save_record(create)).unwrap_err();
    assert_eq!(twice.code(), Code::AlreadyExists);

    let renamed = pb::ChangeUserNameRequest {
        save_record: name.into(),
        user_name: "Captain".into(),
        ..Default::default()
    };
    let renamed = rpc!(player, client.change_user_name(renamed)).unwrap();
    assert_eq!(renamed.identifier, tag);
    assert!(renamed.timestamp1.is_some() && renamed.timestamp2.is_some());
    let kept = rpc!(player, client.get_save_record(get.clone())).unwrap();
    assert_eq!(
        kept.save_data.at("UserName"),
        V::StringValue("Captain".into())
    );

    let write = pb::WriteSaveRecordRequest {
        name: name.into(),
        save_record: Some(pb::SaveRecord {
            save_data: map(&[("PlayerRank", V::IntegerValue(9))]),
            ..Default::default()
        }),
        ..Default::default()
    };
    let wrote = rpc!(player, client.write_save_record(write)).unwrap();
    assert!(wrote.timestamp.is_some());
    let kept = rpc!(player, client.get_save_record(get)).unwrap();
    assert_eq!(kept.save_data.at("PlayerRank"), V::IntegerValue(9));
    rpc!(player, client.validate_save_record(Default::default())).unwrap();
}

#[tokio::test]
async fn a_save_and_a_shared_replay_are_there_in_the_next_room() {
    let first = serve().await;
    let mut kept = first.kept().unwrap();
    let player = inkling(&first, 0x42).await;
    let mut client = pb::cloud_save_client::CloudSaveClient::new(player.channel.clone());
    let create = pb::CreateSaveRecordRequest {
        save_record: Some(Default::default()),
        ..Default::default()
    };
    let made = rpc!(player, client.create_save_record(create)).unwrap();
    let mut replays = pb::replay_client::ReplayClient::new(player.channel.clone());
    let replay = "tenants/current/users/current/documents/replay-1";
    publish(&player, replay, map(&[("size", V::IntegerValue(7))])).await;
    let shared = pb::ReplayRegisterDocumentRequest {
        name: replay.into(),
    };
    let code = rpc!(player, replays.register_document(shared.clone()))
        .unwrap()
        .code
        .unwrap();
    let again = rpc!(player, replays.register_document(shared)).unwrap();
    assert_eq!(again.code.unwrap().name, code.name);
    let short = code.name.rsplit('/').next().unwrap();
    assert!(short.len() == 16 && short.starts_with('R'));

    let second = serve().await;
    while let Ok(record) = kept.try_recv() {
        assert!(second.keep(&record));
    }
    let player = inkling(&second, 0x42).await;
    let mut client = pb::cloud_save_client::CloudSaveClient::new(player.channel.clone());
    let get = pb::GetSaveRecordRequest {
        name: made.name.clone(),
    };
    assert_eq!(rpc!(player, client.get_save_record(get)).unwrap(), made);
    let mut replays = pb::replay_client::ReplayClient::new(player.channel.clone());
    let resolve = |code: &str| pb::ResolveReplayCodeRequest {
        name: format!("tenants/current/replayCodes/{code}"),
    };
    let found = rpc!(player, replays.resolve_replay_code(resolve(short))).unwrap();
    let document = found.document.unwrap();
    assert_eq!(document.name, code.document);
    assert_eq!(document.fields.at("size"), V::IntegerValue(7));
    let wrong = rpc!(player, replays.resolve_replay_code(resolve("RWRONG"))).unwrap_err();
    assert_eq!(wrong.code(), Code::NotFound);
}

#[tokio::test]
async fn powers_start_once_and_are_not_reset_by_asking_again() {
    let server = serve().await;
    let player = inkling(&server, 0x51).await;
    let mut client = pb::game_record_client::GameRecordClient::new(player.channel.clone());
    let ask = || pb::InitializeAttributesRequest {
        user: "tenants/current/users/current".into(),
        ..Default::default()
    };
    let mut vs = ask();
    vs.initial_vs = Some(init::InitialVs {
        season_id: 5,
        initial_rate: 1800.0,
        transferred: false,
    });
    let first = rpc!(player, client.initialize_attributes(vs)).unwrap();
    assert_eq!(first.attributes.at("season_id"), V::IntegerValue(5));
    assert_eq!(first.attributes.at("mmr_rate_tw"), V::DoubleValue(1800.0));
    assert_eq!(first.attributes.at("udemae"), V::IntegerValue(0));
    assert_eq!(
        first.document,
        format!(
            "tenants/{S3}/documents/services/GameRecord/users/{}/VsUserAttribute/Data",
            player.user.rsplit('/').next().unwrap()
        )
    );
    let mut changed = first.attributes.clone().unwrap();
    changed.fields.insert(
        "udemae".into(),
        Value {
            value_type: Some(V::IntegerValue(4)),
        },
    );
    publish(&player, &first.document, Some(changed)).await;
    let mut x = ask();
    x.x_power_clam = Some(init::XPowerClam {});
    let x = rpc!(player, client.initialize_attributes(x)).unwrap();
    assert_eq!(x.attributes.at("x_power_cl"), V::DoubleValue(2000.0));
    assert_eq!(x.attributes.at("mmr_rate_tw"), V::DoubleValue(1800.0));
    assert_eq!(x.attributes.at("udemae"), V::IntegerValue(4));
    assert_eq!(x.document, first.document);
    let mut shift = ask();
    shift.coop_shift = Some(init::CoopShift {
        shift_id: "20260101000000".into(),
        job_type: String::new(),
    });
    let coop = rpc!(player, client.initialize_attributes(shift)).unwrap();
    assert!(coop.document.ends_with("/CoopUserAttribute/Data"));
    assert_eq!(
        coop.attributes.at("shift_id"),
        V::StringValue("20260101000000".into())
    );
    let reset = pb::ResetUdemaeRequest {
        season_id: 6,
        ..Default::default()
    };
    let reset = rpc!(player, client.reset_udemae(reset)).unwrap();
    assert_eq!(reset.udemae, 3);
    assert_eq!(reset.attributes.at("season_id"), V::IntegerValue(6));

    let weapon = pb::PrepareWeaponPowerMeasurementRequest {
        weapon_id: 40,
        ..Default::default()
    };
    let weapon = rpc!(player, client.prepare_weapon_power_measurement(weapon))
        .unwrap()
        .measurement
        .unwrap();
    assert_eq!(
        weapon.name,
        format!("{}/weaponPowerMeasurements/40", player.user)
    );
    assert_eq!(weapon.fields.at("weapon_id"), V::IntegerValue(40));
    assert!(weapon.create_time.is_some());
    let bankara = pb::PrepareBankaraPowerMeasurementRequest {
        rule: 2,
        ..Default::default()
    };
    let bankara = rpc!(player, client.prepare_bankara_power_measurement(bankara))
        .unwrap()
        .measurement
        .unwrap();
    assert!(bankara.name.ends_with("_2"));
    let challenge = pb::CreateBankaraChallengeRequest {
        bankara_challenge: Some(pb::BankaraChallenge {
            fields: map(&[("rule", V::IntegerValue(3))]),
            ..Default::default()
        }),
        ..Default::default()
    };
    let one = rpc!(player, client.create_bankara_challenge(challenge.clone())).unwrap();
    let two = rpc!(player, client.create_bankara_challenge(challenge)).unwrap();
    assert_ne!(one.name, two.name);
    assert_eq!(one.fields.at("rule"), V::IntegerValue(3));
    assert_eq!(one.fields.at("win_count"), V::IntegerValue(0));
    let fest = rpc!(
        player,
        client.create_fest_power_measurement(Default::default())
    );
    assert_eq!(
        fest.unwrap().fields.at("fest_power_rate"),
        V::DoubleValue(1500.0)
    );
    let league = rpc!(
        player,
        client.prepare_league_power_measurement(Default::default())
    );
    assert!(league.unwrap().measurement.is_some());
}

#[tokio::test]
async fn a_pair_has_one_tag_whoever_asks() {
    let server = serve().await;
    let one = inkling(&server, 0x61).await;
    let two = inkling(&server, 0x62).await;
    let mut first = pb::game_record_client::GameRecordClient::new(one.channel.clone());
    let mut second = pb::game_record_client::GameRecordClient::new(two.channel.clone());
    let ask = |users: [&Player; 2]| pb::PrepareTagRequest {
        users: users.map(|p| p.user.clone()).to_vec(),
        ..Default::default()
    };
    let tag = rpc!(one, first.prepare_tag(ask([&one, &two])))
        .unwrap()
        .tag
        .unwrap();
    let same = rpc!(two, second.prepare_tag(ask([&two, &one])))
        .unwrap()
        .tag
        .unwrap();
    assert_eq!(same.name, tag.name);
    let get = pb::GetTagRequest { name: tag.name };
    rpc!(two, second.get_tag(get)).unwrap();
    let start = pb::InitializeTagRequest {
        users: vec![one.user.clone(), two.user.clone()],
        league_schedule: "tenants/current/leagueSchedules/1".into(),
        game_rule: 2,
        ..Default::default()
    };
    rpc!(one, first.initialize_tag(start.clone())).unwrap();
    rpc!(two, second.initialize_tag(start)).unwrap();
    rpc!(one, first.select_tags(Default::default())).unwrap();
}

#[tokio::test]
async fn posts_are_shown_and_get_one_fresh_from_each_player() {
    let server = serve().await;
    let author = inkling(&server, 0x71).await;
    let fan = inkling(&server, 0x72).await;
    let folder = "tenants/current/documents/services/toyohr/interfaces/locker/lockerPosts";
    for post in 0..3 {
        let fields = map(&[("IkasuNum", V::IntegerValue(0))]);
        publish(&author, &format!("{folder}/p{post}"), fields).await;
    }
    let mut client = pb::locker_client::LockerClient::new(fan.channel.clone());
    let ask = |kind: &str, limit| pb::SelectDocumentsRequest {
        r#type: kind.into(),
        params: map(&[("limit", V::IntegerValue(limit))]),
        ..Default::default()
    };
    let shown = rpc!(fan, client.select_documents(ask("locker", 2))).unwrap();
    assert_eq!(shown.documents.len(), 2);
    let photos = rpc!(fan, client.select_documents(ask("PhotoPost", 2))).unwrap();
    assert!(photos.documents.is_empty());
    let post = format!("{folder}/p1");
    let like = pb::IkasuDocumentRequest { name: post.clone() };
    rpc!(fan, client.ikasu_document(like.clone())).unwrap();
    rpc!(fan, client.ikasu_document(like.clone())).unwrap();
    rpc!(author, client.ikasu_document(like)).unwrap();
    let all = rpc!(fan, client.select_documents(ask("", 9))).unwrap();
    let liked = all.documents.iter().find(|d| d.name.ends_with("/p1"));
    assert_eq!(liked.unwrap().fields.at("IkasuNum"), V::IntegerValue(2));
    let absent = pb::IkasuDocumentRequest {
        name: format!("{folder}/none"),
    };
    let absent = rpc!(fan, client.ikasu_document(absent)).unwrap_err();
    assert_eq!(absent.code(), Code::NotFound);
    let register = pb::LockerRegisterDocumentRequest { name: post };
    rpc!(author, client.register_document(register)).unwrap();

    let mut canola = pb::canola_client::CanolaClient::new(fan.channel.clone());
    let decks = rpc!(fan, canola.select_documents(ask("deck", 5))).unwrap();
    assert!(decks.documents.is_empty());
}

#[tokio::test]
async fn a_friend_hears_messages_and_catches_up_after_a_break() {
    let server = serve().await;
    let sender = inkling(&server, 0x81).await;
    let friend = inkling(&server, 0x82).await;
    let mut out = pb::lobby_messaging_client::LobbyMessagingClient::new(sender.channel.clone());
    let mut inbox = pb::lobby_messaging_client::LobbyMessagingClient::new(friend.channel.clone());
    let lobby = "tenants/current/lobbies/square";
    let listen = |token: String| pb::RecvMessageRequest {
        user: "tenants/current/users/current".into(),
        lobby: lobby.into(),
        message_resume_token: token,
        lang: String::new(),
    };
    let mut stream = rpc!(friend, inbox.recv_message(listen(String::new()))).unwrap();
    let Some(Payload::KeepAlive(alive)) = next(&mut stream).await.payload else {
        panic!("the stream opens with a keep alive");
    };
    assert_eq!(alive.idle_timeout.unwrap().seconds, 60);
    assert!(alive.message_resume_token.starts_with("{\"v\":1"));
    let body = |kind: &str| {
        Some(pb::MessageBody {
            message_request_id: "1".into(),
            message_type: kind.into(),
            fields: None,
        })
    };
    let direct = |kind: &str| pb::SendMessageRequest {
        receiver_users: vec![friend.user.clone()],
        message_body: body(kind),
        ..Default::default()
    };
    rpc!(sender, out.send_message(direct("invite"))).unwrap();
    let Some(Payload::Message(got)) = next(&mut stream).await.payload else {
        panic!("a message");
    };
    assert_eq!(got.sender_user, sender.user);
    assert_eq!(got.message_body.unwrap().message_type, "invite");
    drop(stream);
    rpc!(sender, out.send_message(direct("later"))).unwrap();
    let shout = pb::SendLobbyMessageRequest {
        lobby: lobby.into(),
        message_body: body("shout"),
        ..Default::default()
    };
    rpc!(sender, out.send_lobby_message(shout)).unwrap();
    let again = listen(got.message_resume_token);
    let mut stream = rpc!(friend, inbox.recv_message(again)).unwrap();
    let mut heard = Vec::new();
    while heard.len() < 2 {
        if let Some(Payload::Message(message)) = next(&mut stream).await.payload {
            heard.push(message.message_body.unwrap().message_type);
        }
    }
    assert_eq!(heard, ["later", "shout"]);
}

#[tokio::test]
async fn no_splatfest_runs_and_the_game_is_told_so() {
    let server = serve().await;
    let player = inkling(&server, 0x91).await;
    let mut client = pb::fest_service_client::FestServiceClient::new(player.channel.clone());
    let schedule = rpc!(player, client.select_fest_schedule(Default::default()))
        .unwrap()
        .schedule
        .unwrap();
    let table = schedule.timetable.unwrap();
    let now = std::time::UNIX_EPOCH.elapsed().unwrap().as_secs() as i64;
    assert!(seconds(&table.open_time) > now + 300 * 86400);
    assert!(seconds(&table.open_time) < seconds(&table.start_time));
    assert_eq!(schedule.fest_publishments.len(), 4);
    let entry = rpc!(player, client.create_fest_entry(Default::default())).unwrap_err();
    assert_eq!(entry.code(), Code::FailedPrecondition);
    let result = rpc!(player, client.get_fest_result(Default::default())).unwrap_err();
    assert_eq!(result.code(), Code::NotFound);
    let news = rpc!(player, client.select_fest_breaking_news(Default::default())).unwrap();
    assert!(news.breaking_news.is_empty());
}

#[tokio::test]
async fn reports_are_taken_and_a_missing_snapshot_is_not_found() {
    let server = serve().await;
    let player = inkling(&server, 0xa1).await;
    let mut client = pb::user_screening_client::UserScreeningClient::new(player.channel.clone());
    let report = pb::CreateReportRequest {
        report: Some(pb::Report {
            category: "name".into(),
            weight: 1.5,
            ..Default::default()
        }),
        ..Default::default()
    };
    let report = rpc!(player, client.create_report(report)).unwrap();
    assert!(report.name.starts_with(&format!("tenants/{S3}/reports/")));
    assert_eq!((report.category.as_str(), report.weight), ("name", 1.5));
    let none = rpc!(player, client.select_snapshot(Default::default())).unwrap_err();
    assert_eq!(none.code(), Code::NotFound);
    let id = player.user.rsplit('/').next().unwrap();
    let folder = format!(
        "tenants/current/documents/services/toyohr/interfaces/userscreening/users/{id}/shot"
    );
    let fields = map(&[("string_value", V::StringValue("hello".into()))]);
    publish(&player, &folder, fields).await;
    let shot = rpc!(player, client.select_snapshot(Default::default())).unwrap();
    assert_eq!(shot.name, format!("{}/snapshots/shot", player.user));
    assert_eq!(shot.string_value, "hello");
}
