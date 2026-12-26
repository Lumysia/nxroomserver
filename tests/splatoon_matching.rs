use nxroomserver::npln::proto::nn::npln::common::{MapValue, Value, value::ValueType};
use nxroomserver::npln::proto::nn::npln::matchmaking::v1::{
    self as pb, game_session_service_client::GameSessionServiceClient,
    matchmaker_client::MatchmakerClient, matchmaking_ticket::State,
};
use tokio_stream::StreamExt;

mod support;
use support::*;

async fn inklings(server: &nxroomserver::Server, count: u64) -> Vec<Player> {
    let mut all = Vec::new();
    for n in 0..count {
        let nsa = 0xd0 + n;
        all.push(sign_in_to(S3, server.address.port(), nsa, nsa).await);
    }
    all
}

fn searcher(uid: usize, rotation: i64) -> pb::UserDefinition {
    let whole = |n| ValueType::IntegerValue(n);
    let attributes = [
        ("uid", ValueType::StringValue(format!("inkling-{uid}"))),
        ("match_hash", whole(rotation)),
        ("matching_rate", whole(1000 + uid as i64)),
    ];
    let fields = attributes.map(|(k, v)| {
        let value_type = Some(v);
        (k.to_string(), Value { value_type })
    });
    pb::UserDefinition {
        user: "tenants/current/users/current".into(),
        attributes: Some(MapValue {
            fields: fields.into(),
        }),
        ..Default::default()
    }
}

async fn search(player: &Player, config: &str, uid: usize, rotation: i64) -> String {
    let request = pb::CreateMatchmakingTicketRequest {
        parent: "tenants/current".into(),
        matchmaking_ticket: Some(pb::MatchmakingTicket {
            matchmaking_config: format!("tenants/current/matchmakingConfigs/{config}"),
            user_definitions: vec![searcher(uid, rotation)],
            ..Default::default()
        }),
        user_delegation_tokens: Vec::new(),
    };
    MatchmakerClient::new(player.channel.clone())
        .create_matchmaking_ticket(call(request, S3, Some(&player.access)))
        .await
        .unwrap()
        .into_inner()
        .name
}

async fn room(player: &Player, name: &str) -> Option<pb::GameSession> {
    let request = pb::TrackMatchmakingTicketRequest {
        name: name.into(),
        ..Default::default()
    };
    let ticket = MatchmakerClient::new(player.channel.clone())
        .track_matchmaking_ticket(call(request, S3, Some(&player.access)))
        .await
        .unwrap()
        .into_inner()
        .next()
        .await
        .unwrap()
        .unwrap();
    if ticket.state != State::Succeeded as i32 {
        assert_eq!(ticket.state, State::Searching as i32);
        return None;
    }
    ticket.game_session
}

#[tokio::test]
async fn two_players_of_one_rotation_meet_and_more_join_them() {
    let server = serve().await;
    let p = inklings(&server, 4).await;
    for (config, places) in [("regular_match_config", 8), ("coop_regular_config", 4)] {
        let mut tickets: Vec<String> = Vec::new();
        for (n, rotation) in [7, 9, 7, 7].into_iter().enumerate() {
            tickets.push(search(&p[n], config, n, rotation).await);
        }
        let met = room(&p[0], &tickets[0]).await.expect("a room");
        assert_eq!(met.max_participant_count, places);
        for n in [2, 3] {
            assert_eq!(room(&p[n], &tickets[n]).await.unwrap().name, met.name);
        }
        assert_eq!(room(&p[1], &tickets[1]).await, None);
    }
}

#[tokio::test]
async fn a_battle_that_needs_eight_waits_for_eight() {
    let server = serve().await;
    let p = inklings(&server, 8).await;
    let mut tickets: Vec<String> = Vec::new();
    for (n, player) in p.iter().enumerate() {
        if n > 0 {
            assert_eq!(room(&p[0], &tickets[0]).await, None);
        }
        tickets.push(search(player, "x_match_lower_oneshot_config", n, 7).await);
    }
    let met = room(&p[0], &tickets[0]).await.expect("a room").name;
    for (player, ticket) in p.iter().zip(&tickets) {
        assert_eq!(room(player, ticket).await.unwrap().name, met);
    }
}

async fn own_room(player: &Player, config: &str) -> pb::GameSession {
    let mut host = GameSessionServiceClient::new(player.channel.clone());
    let request = pb::CreateGameSessionCreationTicketRequest {
        parent: "tenants/current".into(),
        game_session_creation_ticket: Some(pb::GameSessionCreationTicket {
            matchmaking_config: format!("tenants/current/matchmakingConfigs/{config}"),
            user_definitions: vec![searcher(0, 7)],
            ..Default::default()
        }),
        user_delegation_tokens: Vec::new(),
    };
    let made = host
        .create_game_session_creation_ticket(call(request, S3, Some(&player.access)))
        .await
        .unwrap()
        .into_inner();
    let request = pb::TrackGameSessionCreationTicketRequest {
        name: made.name,
        ..Default::default()
    };
    let mut told = host
        .track_game_session_creation_ticket(call(request, S3, Some(&player.access)))
        .await
        .unwrap()
        .into_inner();
    let mut session = None;
    while let Some(ticket) = told.next().await {
        session = ticket.unwrap().game_session;
    }
    session.expect("a room")
}

#[tokio::test]
async fn a_room_among_friends_has_the_places_its_kind_has() {
    let server = serve().await;
    let p = inklings(&server, 2).await;
    for (config, places) in [
        ("private_match_config", 10),
        ("join_room_8_no_referee_config", 8),
        ("join_room_2_no_referee_config", 2),
        ("coop_private_config", 4),
    ] {
        let made = own_room(&p[0], config).await;
        assert_eq!(made.max_participant_count, places);
        let request = pb::JoinGameSessionRequest {
            name: made.name.clone(),
            ..Default::default()
        };
        let joined = GameSessionServiceClient::new(p[1].channel.clone())
            .join_game_session(call(request, S3, Some(&p[1].access)))
            .await
            .unwrap()
            .into_inner();
        assert_eq!(joined.game_session.unwrap().current_participant_count, 2);
    }
}
