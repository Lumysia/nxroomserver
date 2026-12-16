use std::time::Duration;

use nxroomserver::npln::proto::nn::npln::timber::v1::{
    self as pb, competition_notification::Notification,
    competition_service_client::CompetitionServiceClient,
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
