use std::time::Duration;

use nxroomserver::npln::proto::nn::npln::timber::v1::{
    self as pb, competition_service_client::CompetitionServiceClient,
    track_trade_box_response::News, trade_box_service_client::TradeBoxServiceClient,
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
async fn current_names_the_player_who_asks() {
    let server = serve().await;
    let port = server.address.port();
    let scarlet = sign_in(port, 0x4e58_0000_0000_0041, 0xaa).await;
    let violet = sign_in(port, 0x4e58_0000_0000_0042, 0xbb).await;
    let current = "tenants/current/competitionUsers/current";
    for (player, area) in [(&scarlet, 3), (&violet, 9)] {
        let mut client = CompetitionServiceClient::new(player.channel.clone());
        let wanted = pb::GetCompetitionUserRequest {
            name: current.into(),
            read_mask: None,
        };
        let early = rpc!(player, client.get_competition_user(wanted));
        assert_eq!(early.unwrap_err().code(), Code::NotFound);
        rpc!(
            player,
            client.update_competition_user(pb::UpdateCompetitionUserRequest {
                competition_user: Some(pb::CompetitionUser {
                    name: current.into(),
                    area,
                    ..Default::default()
                }),
                update_mask: mask(&["area"]),
            })
        )
        .unwrap();
    }
    for (player, area) in [(&scarlet, 3), (&violet, 9)] {
        let mut client = CompetitionServiceClient::new(player.channel.clone());
        let id = player.user.rsplit('/').next().unwrap();
        let name = format!("tenants/{SV}/competitionUsers/{id}");
        for asked in [current, name.as_str()] {
            let wanted = pb::GetCompetitionUserRequest {
                name: asked.into(),
                read_mask: None,
            };
            let user = rpc!(player, client.get_competition_user(wanted)).unwrap();
            assert_eq!((user.name.as_str(), user.area), (name.as_str(), area));
        }
    }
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
    let id = scarlet.user.rsplit('/').next().unwrap();
    assert_eq!(user.name, format!("tenants/{SV}/competitionUsers/{id}"));
    let changed = rpc!(
        scarlet,
        client.update_competition_user(pb::UpdateCompetitionUserRequest {
            competition_user: Some(pb::CompetitionUser {
                name: format!("tenants/current/competitionUsers/{id}"),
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
    let Some(News::TradeBox(waiting)) = next(&mut tracked).await.unwrap().news else {
        panic!("the box as it stands comes first");
    };
    assert_eq!(waiting.state, pb::trade_box::State::Trading as i32);
    let matched = rpc!(violet, theirs.create_trade_box(offer(b"c"))).unwrap();
    assert_eq!(matched.state, pb::trade_box::State::Traded as i32);
    assert_eq!(matched.payload, b"a");
    assert_eq!(matched.signature, b"a-signed");
    let Some(News::TradeBox(got)) = next(&mut tracked).await.unwrap().news else {
        panic!("the traded box ends the stream");
    };
    assert_eq!(got.state, pb::trade_box::State::Traded as i32);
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
    assert_eq!(
        next(&mut nothing).await.unwrap().news,
        Some(News::Absent(true))
    );
}
