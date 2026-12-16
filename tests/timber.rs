use std::time::Duration;

use nxroomserver::npln::proto::nn::npln::timber::v1::{
    self as pb, competition_notification::Notification,
    competition_service_client::CompetitionServiceClient,
    trade_box_service_client::TradeBoxServiceClient,
};
use tokio_stream::StreamExt;
use tonic::Code;

mod support;
use support::*;

macro_rules! rpc {
    ($player:expr, $client:ident . $method:ident ( $message:expr )) => {
        $client
            .$method(call($message, SV, Some(&$player.access)))
            .await
            .map(tonic::Response::into_inner)
    };
}

fn mask(paths: &[&str]) -> Option<prost_types::FieldMask> {
    Some(prost_types::FieldMask {
        paths: paths.iter().map(|p| p.to_string()).collect(),
    })
}

async fn next<T>(stream: &mut tonic::Streaming<T>) -> Result<T, tonic::Status> {
    tokio::time::timeout(Duration::from_secs(5), stream.next())
        .await
        .expect("the stream tells in time")
        .expect("the stream stays open")
}

#[tokio::test]
async fn a_link_battle_code_brings_two_players_to_one_key() {
    let server = serve().await;
    let port = server.address.port();
    let scarlet = sign_in(port, 0x4e58_0000_0000_0011, 0xaa).await;
    let violet = sign_in(port, 0x4e58_0000_0000_0012, 0xbb).await;
    let mut host = CompetitionServiceClient::new(scarlet.channel.clone());
    let mut guest = CompetitionServiceClient::new(violet.channel.clone());

    let hosted = rpc!(
        scarlet,
        host.host_competition(pb::HostCompetitionRequest {
            tenant: String::new(),
            competition: Some(pb::Competition {
                competition_type: pb::CompetitionType::Friendly as i32,
                searchable: true,
                max_participant_count: 2,
                ..Default::default()
            }),
            competition_participant: Some(pb::CompetitionParticipant::default()),
        })
    )
    .unwrap();
    let competition = hosted.competition.unwrap();
    let mine = hosted.participant.unwrap();
    assert!(
        competition
            .name
            .starts_with(&format!("tenants/{SV}/competitions/"))
    );
    assert_eq!(competition.competition_alias.len(), 8);
    assert!(
        competition
            .competition_alias
            .chars()
            .all(|c| c.is_ascii_digit())
    );
    assert_eq!(
        competition.matching_key_creator,
        pb::competition::MatchingKeyCreator::Server as i32
    );
    assert_eq!(competition.owner_participant, mine.name);
    assert_eq!(competition.participant_count, 1);
    assert!(competition.create_time.is_some());
    assert_eq!(competition.create_time, competition.update_time);
    let scarlet_id = scarlet.user.rsplit('/').next().unwrap();
    assert_eq!(
        mine.name,
        format!("{}/participants/{scarlet_id}", competition.name)
    );
    assert_eq!(
        mine.state,
        pb::competition_participant::State::Accepted as i32
    );
    assert!(mine.create_time.is_some());

    let alias = rpc!(
        violet,
        guest.get_competition_alias(pb::GetCompetitionAliasRequest {
            name: format!(
                "tenants/current/competitionAliases/{}",
                competition.competition_alias
            ),
        })
    )
    .unwrap();
    assert_eq!(alias.competition, competition.name);
    assert_eq!(
        alias.name,
        format!(
            "tenants/{SV}/competitionAliases/{}",
            competition.competition_alias
        )
    );
    let unknown = rpc!(
        violet,
        guest.get_competition_alias(pb::GetCompetitionAliasRequest {
            name: "tenants/current/competitionAliases/x".into(),
        })
    );
    assert_eq!(unknown.unwrap_err().code(), Code::NotFound);

    let theirs = rpc!(
        violet,
        guest.create_competition_participant(pb::CreateCompetitionParticipantRequest {
            parent: competition.name.clone(),
            competition_participant: None,
        })
    )
    .unwrap();
    let nowhere = rpc!(
        violet,
        guest.create_competition_participant(pb::CreateCompetitionParticipantRequest {
            parent: format!("tenants/{SV}/competitions/none"),
            competition_participant: None,
        })
    );
    assert_eq!(nowhere.unwrap_err().code(), Code::NotFound);
    let seen = rpc!(
        violet,
        guest.get_competition(pb::GetCompetitionRequest {
            name: competition.name.clone(),
            view: 0,
        })
    )
    .unwrap();
    assert_eq!(seen.participant_count, 2);

    let mut told_host = rpc!(
        scarlet,
        host.receive_competition_notification(pb::ReceiveCompetitionNotificationRequest {
            name: format!("{}/notification", mine.name),
        })
    )
    .unwrap();
    let mut told_guest = rpc!(
        violet,
        guest.receive_competition_notification(pb::ReceiveCompetitionNotificationRequest {
            name: format!("{}/notification", theirs.name),
        })
    )
    .unwrap();
    next(&mut told_host).await.unwrap();
    next(&mut told_guest).await.unwrap();

    let active = rpc!(
        scarlet,
        host.activate_competition_participant(pb::ParticipantChange {
            name: mine.name.clone(),
            participant_binary: Some(b"team".to_vec()),
        })
    )
    .unwrap();
    assert_eq!(
        active.state,
        pb::competition_participant::State::Active as i32
    );
    assert_eq!(active.participant_binary, b"team");
    assert!(active.activate_time.is_some());
    let waiting = rpc!(
        scarlet,
        host.get_competition_notification(pb::GetCompetitionNotificationRequest {
            name: format!("{}/notification", mine.name),
        })
    )
    .unwrap();
    assert_eq!(waiting.notification, None);
    assert!(!waiting.etag.is_empty());

    let joined = rpc!(
        violet,
        guest.activate_competition_participant(pb::ParticipantChange {
            name: theirs.name.clone(),
            participant_binary: None,
        })
    )
    .unwrap();
    assert!(joined.participant_binary.is_empty());
    next(&mut told_host).await.unwrap();
    next(&mut told_guest).await.unwrap();
    let key_of = |n: pb::CompetitionNotification| match n.notification {
        Some(Notification::MatchingKey(key)) => key,
        other => panic!("no matching key: {other:?}"),
    };
    let host_note = rpc!(
        scarlet,
        host.get_competition_notification(pb::GetCompetitionNotificationRequest {
            name: format!("{}/notification", mine.name),
        })
    )
    .unwrap();
    assert_ne!(host_note.etag, waiting.etag);
    let guest_note = rpc!(
        violet,
        guest.get_competition_notification(pb::GetCompetitionNotificationRequest {
            name: format!("{}/notification", theirs.name),
        })
    )
    .unwrap();
    let key = key_of(host_note);
    assert!(!key.is_empty());
    assert_eq!(key, key_of(guest_note.clone()));

    let stale = rpc!(
        violet,
        guest.invalidate_competition_notification(pb::InvalidateCompetitionNotificationRequest {
            name: guest_note.name.clone(),
            e_tag: "stale".into(),
        })
    );
    assert_eq!(stale.unwrap_err().code(), Code::Aborted);
    let invalid = rpc!(
        violet,
        guest.invalidate_competition_notification(pb::InvalidateCompetitionNotificationRequest {
            name: guest_note.name.clone(),
            e_tag: guest_note.etag.clone(),
        })
    )
    .unwrap();
    assert!(matches!(
        invalid.notification,
        Some(Notification::Invalid(_))
    ));
    assert_ne!(invalid.etag, guest_note.etag);

    let left = rpc!(
        scarlet,
        host.deactivate_competition_participant(pb::ParticipantChange {
            name: mine.name.clone(),
            participant_binary: None,
        })
    )
    .unwrap();
    assert_eq!(
        left.state,
        pb::competition_participant::State::Inactive as i32
    );
    assert_eq!(left.participant_binary, b"team");
    assert!(left.deactivate_time.is_some());
    let cleared = rpc!(
        scarlet,
        host.get_competition_notification(pb::GetCompetitionNotificationRequest {
            name: format!("{}/notification", mine.name),
        })
    )
    .unwrap();
    assert_eq!(cleared.notification, None);

    let schedule = Notification::Schedule(
        pb::competition_notification::CompetitionScheduleNotification {
            start_battle_time: None,
        },
    );
    let written = rpc!(
        scarlet,
        host.update_competition_notification(pb::UpdateCompetitionNotificationRequest {
            competition_notification: Some(pb::CompetitionNotification {
                name: format!("{}/notification", mine.name),
                notification: Some(schedule.clone()),
                ..Default::default()
            }),
            update_mask: None,
        })
    )
    .unwrap();
    assert_eq!(written.notification, Some(schedule));
    assert_ne!(written.etag, cleared.etag);
    next(&mut told_host).await.unwrap();

    let finalized = rpc!(
        scarlet,
        host.finalize_competition(pb::FinalizeCompetitionRequest {
            name: competition.name.clone(),
            force: false,
        })
    )
    .unwrap();
    assert!(finalized.finalize_time.is_some());
    let member = rpc!(
        violet,
        guest.get_competition_participant(pb::GetCompetitionParticipantRequest {
            name: theirs.name.clone(),
        })
    )
    .unwrap();
    assert!(member.finalized);

    rpc!(
        scarlet,
        host.delete_competition(pb::DeleteCompetitionRequest {
            name: competition.name.clone(),
            force: false,
        })
    )
    .unwrap();
    for gone in [
        rpc!(
            violet,
            guest.get_competition(pb::GetCompetitionRequest {
                name: competition.name.clone(),
                view: 0,
            })
        )
        .map(|_| ()),
        rpc!(
            violet,
            guest.get_competition_participant(pb::GetCompetitionParticipantRequest {
                name: theirs.name.clone(),
            })
        )
        .map(|_| ()),
        rpc!(
            violet,
            guest.get_competition_alias(pb::GetCompetitionAliasRequest {
                name: format!(
                    "tenants/current/competitionAliases/{}",
                    competition.competition_alias
                ),
            })
        )
        .map(|_| ()),
    ] {
        assert_eq!(gone.unwrap_err().code(), Code::NotFound);
    }
}

#[tokio::test]
async fn competitions_are_searched_changed_and_invited_to() {
    let server = serve().await;
    let scarlet = sign_in(server.address.port(), 0x4e58_0000_0000_0021, 0xaa).await;
    let mut client = CompetitionServiceClient::new(scarlet.channel.clone());

    let created = rpc!(
        scarlet,
        client.create_competition(pb::CreateCompetitionRequest {
            parent: String::new(),
            competition: Some(pb::Competition {
                competition_type: pb::CompetitionType::Friendly as i32,
                searchable: true,
                season: 3,
                ..Default::default()
            }),
            competition_id: "cup".into(),
        })
    )
    .unwrap();
    assert_eq!(created.name, format!("tenants/{SV}/competitions/cup"));
    assert_eq!(created.competition_alias.len(), 8);

    let search = |types: Vec<pb::CompetitionType>| pb::SearchCompetitionsRequest {
        competition_types: types.into_iter().map(|t| t as i32).collect(),
        ..Default::default()
    };
    let friendly = rpc!(
        scarlet,
        client.search_competitions(search(vec![pb::CompetitionType::Friendly]))
    )
    .unwrap();
    assert_eq!(friendly.competitions, vec![created.clone()]);
    let ranked = rpc!(
        scarlet,
        client.search_competitions(search(vec![pb::CompetitionType::RankedSingles]))
    )
    .unwrap();
    assert_eq!(ranked.competitions.len(), 1);
    let ladder = &ranked.competitions[0];
    assert_eq!(ladder.season, 1);
    assert_eq!(ladder.max_participant_count, 100_000);
    assert_eq!(ladder.min_participant_count, 2);
    assert!(ladder.searchable);
    assert!(
        ladder.end_battle_time.as_ref().unwrap().seconds
            > ladder.start_battle_time.as_ref().unwrap().seconds
    );
    assert_eq!(
        ladder.matching_key_creator,
        pb::competition::MatchingKeyCreator::Server as i32
    );
    let again = rpc!(
        scarlet,
        client.search_competitions(search(vec![pb::CompetitionType::RankedSingles]))
    )
    .unwrap();
    assert_eq!(again.competitions, ranked.competitions);
    let all = rpc!(scarlet, client.search_competitions(search(vec![]))).unwrap();
    assert_eq!(all.competitions.len(), 2);
    let paged = rpc!(
        scarlet,
        client.search_competitions(pb::SearchCompetitionsRequest {
            page_size: 1,
            ..Default::default()
        })
    )
    .unwrap();
    assert_eq!(paged.competitions.len(), 1);
    assert_eq!(paged.next_page_token, "1");

    let changed = rpc!(
        scarlet,
        client.update_competition(pb::UpdateCompetitionRequest {
            competition: Some(pb::Competition {
                name: created.name.clone(),
                searchable: false,
                season: 9,
                competition_alias: "other".into(),
                ..Default::default()
            }),
            update_mask: mask(&["searchable", "season"]),
        })
    )
    .unwrap();
    assert!(!changed.searchable);
    assert_eq!(changed.season, 3);
    assert_eq!(changed.competition_alias, created.competition_alias);
    assert_eq!(changed.create_time, created.create_time);
    let replaced = rpc!(
        scarlet,
        client.update_competition(pb::UpdateCompetitionRequest {
            competition: Some(pb::Competition {
                name: created.name.clone(),
                season: 9,
                competition_alias: "other".into(),
                ..Default::default()
            }),
            update_mask: None,
        })
    )
    .unwrap();
    assert_eq!(replaced.season, 9);
    assert_eq!(replaced.competition_alias, created.competition_alias);
    assert_eq!(replaced.create_time, created.create_time);
    let missing = rpc!(
        scarlet,
        client.update_competition(pb::UpdateCompetitionRequest {
            competition: Some(pb::Competition {
                name: "tenants/current/competitions/none".into(),
                ..Default::default()
            }),
            update_mask: None,
        })
    );
    assert_eq!(missing.unwrap_err().code(), Code::NotFound);

    let invitation = |id: &str| pb::CreateCompetitionInvitationRequest {
        parent: String::new(),
        competition_invitation: Some(pb::CompetitionInvitation {
            invitee_type: pb::competition_invitation::InviteeType::Player as i32,
            ..Default::default()
        }),
        competition_invitation_id: id.into(),
    };
    let first = rpc!(
        scarlet,
        client.create_competition_invitation(pb::CreateCompetitionInvitationRequest {
            parent: created.name.clone(),
            ..invitation("a")
        })
    )
    .unwrap();
    assert_eq!(first.name, format!("{}/invitations/a", created.name));
    assert!(first.create_time.is_some());
    let batch = rpc!(
        scarlet,
        client.batch_create_competition_invitations(pb::BatchCreateCompetitionInvitationsRequest {
            parent: created.name.clone(),
            requests: vec![invitation("b"), invitation("")],
        })
    )
    .unwrap();
    assert_eq!(batch.competition_invitations.len(), 2);
    assert_eq!(
        batch.competition_invitations[0].name,
        format!("{}/invitations/b", created.name)
    );
    let listed = rpc!(
        scarlet,
        client.list_competition_invitations(pb::ListCompetitionInvitationsRequest {
            parent: created.name.clone(),
            page_size: 2,
            page_token: String::new(),
        })
    )
    .unwrap();
    assert_eq!(listed.competition_invitations.len(), 2);
    assert_eq!(listed.next_page_token, "2");
    rpc!(
        scarlet,
        client.delete_competition_invitation(pb::DeleteCompetitionInvitationRequest {
            name: first.name.clone(),
        })
    )
    .unwrap();
    let fetched = rpc!(
        scarlet,
        client.get_competition_invitation(pb::GetCompetitionInvitationRequest { name: first.name })
    );
    assert_eq!(fetched.unwrap_err().code(), Code::NotFound);
}

#[tokio::test]
async fn a_finished_battle_counts_for_its_player() {
    let server = serve().await;
    let scarlet = sign_in(server.address.port(), 0x4e58_0000_0000_0031, 0xaa).await;
    let mut client = CompetitionServiceClient::new(scarlet.channel.clone());

    let user = rpc!(
        scarlet,
        client.create_competition_user(pb::CreateCompetitionUserRequest {
            parent: String::new(),
            competition_user: Some(pb::CompetitionUser {
                language_code: "en".into(),
                ..Default::default()
            }),
        })
    )
    .unwrap();
    assert_eq!(user.name, format!("{}/competitionUser", scarlet.user));
    let changed = rpc!(
        scarlet,
        client.update_competition_user(pb::UpdateCompetitionUserRequest {
            competition_user: Some(pb::CompetitionUser {
                name: "tenants/current/users/current/competitionUser".into(),
                area: 7,
                language_code: "fr".into(),
                ..Default::default()
            }),
            update_mask: mask(&["area"]),
        })
    )
    .unwrap();
    assert_eq!((changed.area, changed.language_code.as_str()), (7, "en"));

    let record = rpc!(
        scarlet,
        client.create_competition_user_battle_record(
            pb::CreateCompetitionUserBattleRecordRequest {
                parent: user.name.clone(),
                competition_user_battle_record: None,
            }
        )
    )
    .unwrap();
    assert!(
        record
            .name
            .starts_with(&format!("{}/battleRecords/", user.name))
    );
    rpc!(
        scarlet,
        client.update_competition_user_battle_record(
            pb::UpdateCompetitionUserBattleRecordRequest {
                competition_user_battle_record: Some(pb::CompetitionUserBattleRecord {
                    name: record.name.clone(),
                    disconnect: true,
                }),
                update_mask: None,
            }
        )
    )
    .unwrap();
    let finished = rpc!(
        scarlet,
        client.finish_competition_user_battle_record(
            pb::FinishCompetitionUserBattleRecordRequest {
                name: record.name.clone(),
            }
        )
    )
    .unwrap();
    assert!(finished.disconnect);
    let gone = rpc!(
        scarlet,
        client.get_competition_user_battle_record(pb::GetCompetitionUserBattleRecordRequest {
            name: record.name,
        })
    );
    assert_eq!(gone.unwrap_err().code(), Code::NotFound);
    let stats = rpc!(
        scarlet,
        client.get_competition_user(pb::GetCompetitionUserRequest {
            name: user.name,
            read_mask: None,
        })
    )
    .unwrap()
    .battle_stats
    .unwrap();
    assert_eq!((stats.battle_count, stats.disconnect_count), (1, 1));
}

#[tokio::test]
async fn a_surprise_trade_box_is_cancelled_only_while_it_waits() {
    let server = serve().await;
    let port = server.address.port();
    let scarlet = sign_in(port, 0x4e58_0000_0000_0041, 0xaa).await;
    let violet = sign_in(port, 0x4e58_0000_0000_0042, 0xbb).await;
    let mut mine = TradeBoxServiceClient::new(scarlet.channel.clone());
    let mut theirs = TradeBoxServiceClient::new(violet.channel.clone());
    let offer = |payload: &[u8]| pb::CreateTradeBoxRequest {
        parent: String::new(),
        trade_box: Some(pb::TradeBox {
            payload: payload.to_vec(),
            signature: [payload, b"-signed"].concat(),
            ..Default::default()
        }),
        trade_box_id: String::new(),
    };

    let first = rpc!(scarlet, mine.create_trade_box(offer(b"a"))).unwrap();
    assert!(
        first
            .name
            .starts_with(&format!("{}/tradeBoxes/", scarlet.user))
    );
    assert_eq!(first.state, pb::trade_box::State::Trading as i32);
    let second = rpc!(scarlet, mine.create_trade_box(offer(b"b"))).unwrap();
    assert_eq!(second.state, pb::trade_box::State::Trading as i32);
    rpc!(
        scarlet,
        mine.cancel_trade_box(pb::CancelTradeBoxRequest {
            name: second.name.clone(),
        })
    )
    .unwrap();
    let again = rpc!(
        scarlet,
        mine.cancel_trade_box(pb::CancelTradeBoxRequest { name: second.name })
    );
    assert_eq!(again.unwrap_err().code(), Code::NotFound);

    let mut tracked = rpc!(
        scarlet,
        mine.track_trade_box(pb::TrackTradeBoxRequest {
            name: first.name.clone(),
        })
    )
    .unwrap();
    let matched = rpc!(violet, theirs.create_trade_box(offer(b"c"))).unwrap();
    assert_eq!(matched.state, pb::trade_box::State::Traded as i32);
    assert_eq!(matched.payload, b"a");
    assert_eq!(matched.signature, b"a-signed");
    let told = next(&mut tracked).await.unwrap();
    assert!(told.traded);
    let got = told.trade_box.unwrap();
    assert_eq!(
        (got.payload.as_slice(), got.signature.as_slice()),
        (&b"c"[..], &b"c-signed"[..])
    );
    assert!(tracked.next().await.is_none());

    let late = rpc!(
        scarlet,
        mine.cancel_trade_box(pb::CancelTradeBoxRequest {
            name: first.name.clone(),
        })
    );
    assert_eq!(late.unwrap_err().code(), Code::FailedPrecondition);
    rpc!(
        scarlet,
        mine.delete_trade_box(pb::DeleteTradeBoxRequest {
            name: first.name.clone()
        })
    )
    .unwrap();
    let mut nothing = rpc!(
        scarlet,
        mine.track_trade_box(pb::TrackTradeBoxRequest { name: first.name })
    )
    .unwrap();
    assert_eq!(next(&mut nothing).await.unwrap_err().code(), Code::NotFound);
}
