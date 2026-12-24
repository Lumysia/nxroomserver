use nxroomserver::npln::proto::nn::npln::common::{MapValue, Value, value::ValueType};
use nxroomserver::npln::proto::nn::npln::matchmaking::v1::{
    self as pb, game_session_service_client::GameSessionServiceClient,
    matchmaker_client::MatchmakerClient, matchmaking_ticket::State,
};
use tokio_stream::StreamExt;

mod support;
use support::*;

const GAME: u64 = 0x4e58_0000_0000_0100;

async fn players(server: &nxroomserver::Server, count: u64) -> Vec<Player> {
    let mut all = Vec::new();
    for n in 0..count {
        all.push(sign_in(server.address.port(), GAME + n, 0xc0 + n).await);
    }
    all
}

fn attributes(numbers: &[(&str, i64)], word: Option<&str>) -> MapValue {
    let number = |(k, n): &(&str, i64)| (k.to_string(), ValueType::IntegerValue(*n));
    let word = word.map(|w| ("password".to_string(), ValueType::StringValue(w.into())));
    MapValue {
        fields: numbers
            .iter()
            .map(number)
            .chain(word)
            .map(|(k, v)| {
                let value_type = Some(v);
                (k, Value { value_type })
            })
            .collect(),
    }
}

fn definition(team: &str, attributes: MapValue) -> pb::UserDefinition {
    pb::UserDefinition {
        user: "tenants/current/users/current".into(),
        attributes: Some(attributes),
        team: team.into(),
        ..Default::default()
    }
}

async fn ask(player: &Player, config: &str, team: &str, attributes: MapValue) -> String {
    let request = pb::CreateMatchmakingTicketRequest {
        parent: "tenants/current".into(),
        matchmaking_ticket: Some(pb::MatchmakingTicket {
            matchmaking_config: format!("tenants/current/matchmakingConfigs/{config}"),
            user_definitions: vec![definition(team, attributes)],
            ..Default::default()
        }),
        user_delegation_tokens: Vec::new(),
    };
    MatchmakerClient::new(player.channel.clone())
        .create_matchmaking_ticket(call(request, SV, Some(&player.access)))
        .await
        .unwrap()
        .into_inner()
        .name
}

async fn now_at(player: &Player, name: &str) -> pb::MatchmakingTicket {
    let request = pb::TrackMatchmakingTicketRequest {
        name: name.into(),
        ..Default::default()
    };
    MatchmakerClient::new(player.channel.clone())
        .track_matchmaking_ticket(call(request, SV, Some(&player.access)))
        .await
        .unwrap()
        .into_inner()
        .next()
        .await
        .unwrap()
        .unwrap()
}

async fn room(player: &Player, name: &str) -> Option<String> {
    let ticket = now_at(player, name).await;
    if ticket.state != State::Succeeded as i32 {
        assert_eq!(ticket.state, State::Searching as i32);
        return None;
    }
    Some(ticket.game_session.unwrap().name)
}

#[tokio::test]
async fn a_battle_for_two_starts_with_two_and_takes_no_third() {
    let server = serve().await;
    let p = players(&server, 4).await;
    let mut tickets = Vec::new();
    for player in &p[..3] {
        tickets.push(ask(player, "NbrSingle", "main", attributes(&[], None)).await);
    }
    let first = room(&p[0], &tickets[0]).await.unwrap();
    assert_eq!(room(&p[1], &tickets[1]).await, Some(first.clone()));
    assert_eq!(room(&p[2], &tickets[2]).await, None);
    let session = now_at(&p[0], &tickets[0]).await.game_session.unwrap();
    assert_eq!(session.max_participant_count, 2);

    let last = ask(&p[3], "NbrSingle", "main", attributes(&[], None)).await;
    let second = room(&p[3], &last).await.unwrap();
    assert_eq!(room(&p[2], &tickets[2]).await, Some(second.clone()));
    assert_ne!(first, second);
}

#[tokio::test]
async fn a_battle_for_four_waits_for_all_four() {
    let server = serve().await;
    let p = players(&server, 4).await;
    let mut tickets: Vec<String> = Vec::new();
    for player in &p {
        for (player, ticket) in p.iter().zip(&tickets) {
            assert_eq!(room(player, ticket).await, None);
        }
        tickets.push(ask(player, "NbrMulti", "main", attributes(&[], None)).await);
    }
    let met = room(&p[0], &tickets[0]).await.unwrap();
    for (player, ticket) in p.iter().zip(&tickets) {
        assert_eq!(room(player, ticket).await.as_ref(), Some(&met));
    }
}

#[tokio::test]
async fn a_link_code_meets_only_the_same_link_code() {
    let server = serve().await;
    let p = players(&server, 4).await;
    let codes = [
        Some("1234 5678"),
        None,
        Some("8765 4321"),
        Some("1234 5678"),
    ];
    let mut tickets = Vec::new();
    for (player, code) in p.iter().zip(codes) {
        tickets.push(ask(player, "BoxTrade", "main", attributes(&[], code)).await);
    }
    let met = room(&p[0], &tickets[0]).await;
    assert!(met.is_some());
    assert_eq!(room(&p[3], &tickets[3]).await, met);
    assert_eq!(room(&p[1], &tickets[1]).await, None);
    assert_eq!(room(&p[2], &tickets[2]).await, None);
}

#[tokio::test]
async fn ranked_players_of_different_standing_meet() {
    let server = serve().await;
    let p = players(&server, 2).await;
    let standing = |rate| {
        let numbers = [
            ("lose_flag", rate % 2),
            ("rank", rate / 300),
            ("rate", rate),
        ];
        attributes(&numbers, None)
    };
    let one = ask(&p[0], "RankBattle", "main", standing(1500)).await;
    let two = ask(&p[1], "RankBattle", "main", standing(1801)).await;
    let met = room(&p[0], &one).await;
    assert!(met.is_some());
    assert_eq!(room(&p[1], &two).await, met);
}

#[tokio::test]
async fn a_new_search_replaces_the_one_a_player_left_behind() {
    let server = serve().await;
    let p = players(&server, 2).await;
    for config in ["NbrSingle", "AnyMeeting2"] {
        let old = ask(&p[0], config, "", attributes(&[], None)).await;
        let new = ask(&p[0], config, "", attributes(&[], None)).await;
        assert_eq!(now_at(&p[0], &old).await.state, State::Cancelled as i32);
        assert_eq!(room(&p[0], &new).await, None);
        let other = ask(&p[1], config, "", attributes(&[], None)).await;
        let met = room(&p[1], &other).await;
        assert!(met.is_some());
        assert_eq!(room(&p[0], &new).await, met);
    }
}

const RAID: [(&str, i64); 6] = [
    ("progress", 5),
    ("difficulty", 5),
    ("mons_no", 25),
    ("gem_type", 3),
    ("is_distributed", 0),
    ("rom_version", 4),
];

async fn raids(player: &Player, difficulty: i64, distributed: i64) -> Vec<pb::GameSession> {
    let asked = [("difficulty", difficulty), ("is_distributed", distributed)];
    let request = pb::QueryGameSessionsRequest {
        tenant: "tenants/current".into(),
        game_session_search_config: "tenants/current/gameSessionSearchConfigs/RaidPublicSearch"
            .into(),
        properties: Some(attributes(&asked, None)),
        ..Default::default()
    };
    GameSessionServiceClient::new(player.channel.clone())
        .query_game_sessions(call(request, SV, Some(&player.access)))
        .await
        .unwrap()
        .into_inner()
        .game_sessions
}

#[tokio::test]
async fn a_raid_opens_with_its_owner_and_fills_with_participants() {
    let server = serve().await;
    let p = players(&server, 6).await;
    let any = |level| attributes(&[("progress", level)], None);
    let mut early = Vec::new();
    for player in &p[1..3] {
        early.push(ask(player, "RaidPublic", "participant", any(6)).await);
    }
    assert_eq!(room(&p[1], &early[0]).await, None);
    let low = ask(&p[3], "RaidPublic", "participant", any(4)).await;

    let owner = ask(&p[0], "RaidPublic", "owner", attributes(&RAID, None)).await;
    let raid = room(&p[0], &owner).await.unwrap();
    assert_eq!(room(&p[1], &early[0]).await.as_ref(), Some(&raid));
    assert_eq!(room(&p[2], &early[1]).await.as_ref(), Some(&raid));
    assert_eq!(room(&p[3], &low).await, None);

    let found = raids(&p[4], 6, 0).await;
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].name, raid);
    let shown = &found[0].properties.as_ref().unwrap().fields;
    assert_eq!(
        shown["mons_no"].value_type,
        Some(ValueType::IntegerValue(25))
    );
    assert!(raids(&p[4], 4, 0).await.is_empty());
    assert!(raids(&p[4], 6, 1).await.is_empty());

    let mut other = RAID;
    other[2].1 = 26;
    let wrong = ask(&p[4], "RaidPublic", "participant", attributes(&other, None)).await;
    assert_eq!(room(&p[4], &wrong).await, None);
    let mut chosen = RAID.to_vec();
    chosen.extend([("mons_no_min", 25), ("mons_no_max", 25)]);
    let right = attributes(&chosen, None);
    let right = ask(&p[4], "RaidPublic", "participant", right).await;
    assert_eq!(room(&p[4], &right).await.as_ref(), Some(&raid));
    assert!(raids(&p[5], 6, 0).await.is_empty());
    let fifth = ask(&p[5], "RaidPublic", "participant", any(6)).await;
    assert_eq!(room(&p[5], &fifth).await, None);
}

#[tokio::test]
async fn a_raid_made_as_a_room_is_found_the_same_way() {
    let server = serve().await;
    let p = players(&server, 2).await;
    let request = pb::CreateGameSessionCreationTicketRequest {
        parent: "tenants/current".into(),
        game_session_creation_ticket: Some(pb::GameSessionCreationTicket {
            matchmaking_config: "tenants/current/matchmakingConfigs/RaidPublic".into(),
            user_definitions: vec![definition("owner", attributes(&RAID, None))],
            ..Default::default()
        }),
        user_delegation_tokens: Vec::new(),
    };
    let waiting = attributes(&[("progress", 5)], None);
    let waiting = ask(&p[1], "RaidPublic", "participant", waiting).await;
    GameSessionServiceClient::new(p[0].channel.clone())
        .create_game_session_creation_ticket(call(request, SV, Some(&p[0].access)))
        .await
        .unwrap();
    let found = raids(&p[1], 6, 0).await;
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].max_participant_count, 4);
    assert_eq!(room(&p[1], &waiting).await, Some(found[0].name.clone()));
}
