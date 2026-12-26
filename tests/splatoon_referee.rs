use std::time::Duration;

use nxroomserver::npln::proto::nn::npln::common::{ArrayValue, MapValue, Value, value::ValueType};
use nxroomserver::npln::proto::nn::npln::gamesync::v1::{
    self as gs, gamesync_client::GamesyncClient, keep_user_session_request::RequestType,
    keep_user_session_response::ResponseType, precondition::ConditionType, target::TargetType,
    write_operation::OperationType,
};
use nxroomserver::npln::proto::nn::npln::matchmaking::v1::{
    self as mm, game_session_service_client::GameSessionServiceClient,
};
use tokio::sync::mpsc::Sender;
use tokio_stream::StreamExt;
use tokio_stream::wrappers::ReceiverStream;

mod support;
use support::*;

const BATTLE: &str = "1700000000_room";

fn value(v: ValueType) -> Value {
    Value {
        value_type: Some(v),
    }
}

fn whole(n: i64) -> Value {
    value(ValueType::IntegerValue(n))
}

fn text(s: &str) -> Value {
    value(ValueType::StringValue(s.into()))
}

fn list(values: Vec<Value>) -> Value {
    value(ValueType::ArrayValue(ArrayValue { values }))
}

fn map<const N: usize>(pairs: [(&str, Value); N]) -> MapValue {
    MapValue {
        fields: pairs.map(|(k, v)| (k.to_string(), v)).into(),
    }
}

fn nested<const N: usize>(pairs: [(&str, Value); N]) -> Value {
    value(ValueType::MapValue(map(pairs)))
}

fn at<'a>(fields: &'a MapValue, path: &[&str]) -> Option<&'a Value> {
    let found = fields.fields.get(path[0])?;
    match (&found.value_type, &path[1..]) {
        (_, []) => Some(found),
        (Some(ValueType::MapValue(inner)), rest) => at(inner, rest),
        _ => None,
    }
}

struct Console {
    channel: H2,
    token: String,
    session: String,
    user: String,
    sync: Sender<gs::KeepUserSessionRequest>,
    told: tonic::Streaming<gs::KeepUserSessionResponse>,
}

impl Console {
    async fn new(player: Player, ticket: String) -> Self {
        let mut client = GamesyncClient::new(player.channel.clone());
        let token = client
            .issue_token(tonic::Request::new(gs::IssueTokenRequest {
                user_session: String::new(),
                matchmaking_id_token: ticket,
            }))
            .await
            .unwrap()
            .into_inner()
            .token
            .unwrap();
        let (sync, asked) = tokio::sync::mpsc::channel(8);
        let told = client
            .keep_user_session(gamesync_call(
                ReceiverStream::new(asked),
                &token.access_token,
            ))
            .await
            .unwrap()
            .into_inner();
        let results = gs::CollectionTarget {
            collection: "docs/@@RefereeResult".into(),
        };
        sync.send(gs::KeepUserSessionRequest {
            name: String::new(),
            request_type: Some(RequestType::UpdateTarget(gs::UpdateTargetRequest {
                target: Some(gs::Target {
                    name: "targets/1".into(),
                    target_type: Some(TargetType::Collection(results)),
                }),
            })),
        })
        .await
        .unwrap();
        Self {
            channel: player.channel,
            token: token.access_token,
            session: last(&token.user_session),
            user: last(&player.user),
            sync,
            told,
        }
    }

    async fn write(&self, name: &str, fields: MapValue) -> Result<(), tonic::Code> {
        let write = gs::UpdateDocumentRequest {
            document: Some(gs::Document {
                name: format!("docs/{name}"),
                fields: Some(fields),
                ..Default::default()
            }),
            update_mask: None,
            current_document: Some(gs::Precondition {
                condition_type: Some(ConditionType::Exists(false)),
            }),
        };
        let request = gs::WriteDocumentsRequest {
            write_operations: vec![gs::WriteOperation {
                operation_type: Some(OperationType::UpdateDocument(write)),
            }],
            ..Default::default()
        };
        GamesyncClient::new(self.channel.clone())
            .write_documents(gamesync_call(request, &self.token))
            .await
            .map(drop)
            .map_err(|e| e.code())
    }

    async fn mine(&self, kind: &str, fields: MapValue) {
        let name = format!("{kind}/{BATTLE}/User/{}", self.session);
        self.write(&name, fields).await.unwrap();
    }

    async fn verdict(&mut self) -> Option<(i64, MapValue)> {
        loop {
            let wait = tokio::time::timeout(Duration::from_millis(400), self.told.next());
            let told = wait.await.ok()?.unwrap().unwrap();
            let Some(ResponseType::DocumentChange(change)) = told.response_type else {
                continue;
            };
            let doc = change.document.unwrap();
            assert_eq!(doc.name, format!("docs/@@RefereeResult/{BATTLE}"));
            let fields = doc.fields.unwrap();
            assert_eq!(at(&fields, &["request_id"]), Some(&text(BATTLE)));
            let Some(ValueType::IntegerValue(status)) = at(&fields, &["status"])?.value_type else {
                panic!("no status");
            };
            return Some((status, fields));
        }
    }

    async fn status(&mut self) -> Option<i64> {
        self.verdict().await.map(|(status, _)| status)
    }
}

fn last(name: &str) -> String {
    name.rsplit('/').next().unwrap().to_string()
}

async fn battle_room(server: &nxroomserver::Server, count: u64) -> Vec<Console> {
    let mut consoles = Vec::new();
    let mut room = String::new();
    for n in 0..count {
        let player = sign_in_to(S3, server.address.port(), 0xe0 + n, 0xe0 + n).await;
        let mut client = GameSessionServiceClient::new(player.channel.clone());
        let access = Some(player.access.as_str());
        let seats = if n == 0 {
            let request = mm::CreateGameSessionCreationTicketRequest {
                parent: "tenants/current".into(),
                game_session_creation_ticket: Some(mm::GameSessionCreationTicket {
                    matchmaking_config: "tenants/current/matchmakingConfigs/private_match_config"
                        .into(),
                    ..Default::default()
                }),
                user_delegation_tokens: Vec::new(),
            };
            let made = client
                .create_game_session_creation_ticket(call(request, S3, access))
                .await
                .unwrap()
                .into_inner();
            let request = mm::TrackGameSessionCreationTicketRequest {
                name: made.name,
                ..Default::default()
            };
            let ticket = client
                .track_game_session_creation_ticket(call(request, S3, access))
                .await
                .unwrap()
                .into_inner()
                .filter_map(|t| t.ok().filter(|t| t.game_session.is_some()))
                .next()
                .await
                .unwrap();
            room = ticket.game_session.unwrap().name;
            ticket.matched_user_sessions
        } else {
            let request = mm::JoinGameSessionRequest {
                name: room.clone(),
                ..Default::default()
            };
            client
                .join_game_session(call(request, S3, access))
                .await
                .unwrap()
                .into_inner()
                .matched_user_sessions
        };
        let ticket = seats[0].matchmaking_id_token.clone();
        consoles.push(Console::new(player, ticket).await);
    }
    consoles
}

fn asked(players: &[Console]) -> MapValue {
    map([
        ("battle_id", text(BATTLE)),
        ("game_mode", whole(4)),
        ("game_rule", whole(1)),
        (
            "users",
            list(players.iter().map(|c| text(&c.user)).collect()),
        ),
    ])
}

fn report(teams: &[(&str, i64)], winner: i64) -> MapValue {
    let players = teams.iter().map(|(user, team)| {
        let entry = nested([("npln_user_id", text(user)), ("team", whole(*team))]);
        (user.to_string(), entry)
    });
    map([
        ("team_result", nested([("winner", whole(winner))])),
        (
            "personal_result",
            value(ValueType::MapValue(MapValue {
                fields: players.collect(),
            })),
        ),
    ])
}

#[tokio::test]
async fn a_battle_is_accepted_started_and_decided_once_everyone_is_heard() {
    let server = serve().await;
    let mut all = battle_room(&server, 3).await;
    let request = format!("@@RefereeRequest/{BATTLE}");
    let fields = asked(&all[..2]);
    all[0].write(&request, fields.clone()).await.unwrap();
    for console in &mut all {
        let (status, verdict) = console.verdict().await.unwrap();
        assert_eq!(status, -1);
        for key in ["game_mode", "game_rule", "users"] {
            assert_eq!(at(&verdict, &[key]), at(&fields, &[key]), "{key}");
        }
    }
    let again = all[1].write(&request, fields).await;
    assert_eq!(again, Err(tonic::Code::AlreadyExists));
    assert_eq!(all[1].status().await, Some(-1));

    all[0].mine("@@Profile", MapValue::default()).await;
    assert_eq!(all[1].status().await, Some(-1));
    all[1].mine("@@Profile", MapValue::default()).await;
    assert_eq!(all[1].status().await, Some(0));

    let users = [all[0].user.clone(), all[1].user.clone()];
    let teams = [(users[0].as_str(), 1), (users[1].as_str(), 2)];
    all[1].mine("@@RefereeReport", report(&teams, 2)).await;
    assert_eq!(all[1].status().await, Some(0));
    all[0].mine("@@RefereeReport", report(&teams, 2)).await;
    let (status, verdict) = all[1].verdict().await.unwrap();
    assert_eq!(status, 1);
    for (user, deemed) in [(&users[0], 1), (&users[1], 0)] {
        let path = ["personal_result", user, "deemed_result"];
        assert_eq!(at(&verdict, &path), Some(&whole(deemed)));
    }
    assert_eq!(all[1].verdict().await, None);
}

#[tokio::test]
async fn a_battle_goes_on_without_a_player_who_left() {
    let server = serve().await;
    let mut all = battle_room(&server, 2).await;
    let request = format!("@@RefereeRequest/{BATTLE}");
    all[0].write(&request, asked(&all)).await.unwrap();
    assert_eq!(all[0].status().await, Some(-1));
    all[0].mine("@@Profile", MapValue::default()).await;
    assert_eq!(all[0].status().await, Some(-1));
    let gone = all.pop().unwrap();
    drop((gone.sync, gone.told));
    assert_eq!(all[0].status().await, Some(0));
    let user = all[0].user.clone();
    all[0]
        .mine("@@RefereeReport", report(&[(&user, 1)], 0x63))
        .await;
    let (status, verdict) = all[0].verdict().await.unwrap();
    assert_eq!(status, 1);
    let path = ["personal_result", &user, "deemed_result"];
    assert_eq!(at(&verdict, &path), Some(&whole(4)));
}
