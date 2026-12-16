use std::net::SocketAddr;
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use hyper::client::conn::http2::SendRequest;
use hyper_util::rt::{TokioExecutor, TokioIo};
use nxroomserver::npln::proto::nn::npln::{
    auth, common, gamesync, leaderboard, matchmaking, messaging, timber, ugcstore,
};
use tokio_rustls::rustls::pki_types::pem::PemObject;
use tokio_rustls::rustls::pki_types::{CertificateDer, ServerName};
use tokio_rustls::rustls::{self, ClientConfig, RootCertStore};
use tokio_stream::StreamExt;
use tonic::codegen::Service;

const SV: &str = "t-50e39f8f-lp1";

#[derive(Clone)]
struct H2(SendRequest<tonic::body::Body>);

impl Service<http::Request<tonic::body::Body>> for H2 {
    type Response = http::Response<hyper::body::Incoming>;
    type Error = hyper::Error;
    type Future = std::pin::Pin<
        Box<dyn std::future::Future<Output = Result<Self::Response, hyper::Error>> + Send>,
    >;

    fn poll_ready(&mut self, cx: &mut Context<'_>) -> Poll<Result<(), hyper::Error>> {
        self.0.poll_ready(cx)
    }

    fn call(&mut self, mut request: http::Request<tonic::body::Body>) -> Self::Future {
        if request.uri().scheme().is_none() {
            let path = request
                .uri()
                .path_and_query()
                .map(|p| p.as_str().to_string())
                .unwrap_or_default();
            *request.uri_mut() =
                format!("https://t-50e39f8f-lp1.lp1.t.npln.srv.nintendo.net{path}")
                    .parse()
                    .unwrap();
        }
        let future = self.0.send_request(request);
        Box::pin(future)
    }
}

fn room_ca() -> RootCertStore {
    let mut roots = RootCertStore::empty();
    roots
        .add(CertificateDer::from_pem_slice(nxroomserver::tls::ROOM_CA_PEM.as_bytes()).unwrap())
        .unwrap();
    roots
}

async fn connect(port: u16) -> H2 {
    let mut config = ClientConfig::builder_with_provider(Arc::new(
        rustls::crypto::aws_lc_rs::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .unwrap()
    .with_root_certificates(room_ca())
    .with_no_client_auth();
    config.alpn_protocols = vec![b"grpc-exp".to_vec(), b"h2".to_vec()];
    let tcp = tokio::net::TcpStream::connect(("127.0.0.1", port))
        .await
        .unwrap();
    let name = ServerName::try_from("t-50e39f8f-lp1.lp1.t.npln.srv.nintendo.net").unwrap();
    let tls = tokio_rustls::TlsConnector::from(Arc::new(config))
        .connect(name, tcp)
        .await
        .unwrap();
    assert_eq!(tls.get_ref().1.alpn_protocol(), Some(&b"h2"[..]));
    let (send, connection) =
        hyper::client::conn::http2::handshake(TokioExecutor::new(), TokioIo::new(tls))
            .await
            .unwrap();
    tokio::spawn(connection);
    H2(send)
}

async fn serve() -> nxroomserver::Server {
    let endpoints = nxroomserver::Endpoints {
        server: ("127.0.0.1".into(), 443),
        ice: ("127.0.0.1".into(), 3478),
    };
    let addr: SocketAddr = "127.0.0.1:0".parse().unwrap();
    nxroomserver::start_with(addr, 0, endpoints).await.unwrap()
}

fn id_token(nsa: u64, device: u64) -> String {
    let claims = format!(r#"{{"sub":"{nsa:016x}","di":"{device:016x}","typ":"id_token"}}"#);
    format!(
        "{}.{}.{}",
        URL_SAFE_NO_PAD.encode(r#"{"alg":"RS256"}"#),
        URL_SAFE_NO_PAD.encode(claims),
        URL_SAFE_NO_PAD.encode([0u8; 8])
    )
}

fn gamesync_call<T>(message: T, token: &str) -> tonic::Request<T> {
    let mut request = tonic::Request::new(message);
    request
        .metadata_mut()
        .insert("authorization", format!("Bearer {token}").parse().unwrap());
    request
}

fn call<T>(message: T, tenant: &str, token: Option<&str>) -> tonic::Request<T> {
    let mut request = tonic::Request::new(message);
    request
        .metadata_mut()
        .insert("npln-tenant-id", tenant.parse().unwrap());
    if let Some(token) = token {
        request
            .metadata_mut()
            .insert("authorization", format!("Bearer {token}").parse().unwrap());
    }
    request
}

struct Player {
    channel: H2,
    access: String,
    user: String,
}

async fn sign_in(port: u16, nsa: u64, device: u64) -> Player {
    let channel = connect(port).await;
    let mut client = auth::v1::auth_client::AuthClient::new(channel.clone());
    let token = client
        .issue_token(call(
            auth::v1::IssueTokenRequest {
                user: "tenants/current/users/current".into(),
                external_id_token: Some(auth::v1::ExternalIdToken {
                    token: Some(auth::v1::external_id_token::Token::NsaIdToken(id_token(
                        nsa, device,
                    ))),
                }),
            },
            SV,
            None,
        ))
        .await
        .unwrap()
        .into_inner()
        .token
        .unwrap();
    assert!(token.user.starts_with(&format!("tenants/{SV}/users/u-")));
    let payload: serde_json::Value = serde_json::from_slice(
        &URL_SAFE_NO_PAD
            .decode(token.access_token.split('.').nth(1).unwrap())
            .unwrap(),
    )
    .unwrap();
    assert_eq!(payload["npln"]["authorization"]["allow"][0], "**");
    assert_eq!(payload["npln"]["tid"], SV);
    Player {
        channel,
        access: token.access_token,
        user: token.user,
    }
}

fn integer(value: Option<&common::Value>) -> Option<i64> {
    match value?.value_type.as_ref()? {
        common::value::ValueType::IntegerValue(n) => Some(*n),
        _ => None,
    }
}

#[tokio::test]
async fn scarlet_and_violet_meet_trade_and_sync() {
    let server = serve().await;
    let port = server.address.port();
    let account = 0x4e58_0000_0000_0001;
    let scarlet = sign_in(port, account, 0xaa).await;
    let violet = sign_in(port, 0x4e58_0000_0000_0002, 0xbb).await;
    let mut ugc = ugcstore::v1::ugcstore_client::UgcstoreClient::new(scarlet.channel.clone());
    ugc.commit_documents(call(
        ugcstore::v1::CommitDocumentsRequest {
            write_operations: vec![ugcstore::v1::WriteOperation {
                operation_type: Some(
                    ugcstore::v1::write_operation::OperationType::UnsetAttachment(
                        ugcstore::v1::UnsetAttachmentRequest {
                            parent: "tenants/current/users/current/documents/profile".into(),
                            force: false,
                        },
                    ),
                ),
            }],
            ..Default::default()
        },
        SV,
        Some(&scarlet.access),
    ))
    .await
    .expect("unsetting an attachment that was never set is not an error");

    let mut no_tenant = auth::v1::auth_client::AuthClient::new(scarlet.channel.clone());
    let refused = no_tenant
        .validate_token(tonic::Request::new(()))
        .await
        .unwrap_err();
    assert_eq!(refused.code(), tonic::Code::Unimplemented);

    let mut host = matchmaking::v1::game_session_service_client::GameSessionServiceClient::new(
        scarlet.channel.clone(),
    );
    let pending = host
        .create_game_session_creation_ticket(call(
            matchmaking::v1::CreateGameSessionCreationTicketRequest {
                parent: "tenants/current".into(),
                game_session_creation_ticket: Some(matchmaking::v1::GameSessionCreationTicket {
                    matchmaking_config: "UnionCircle".into(),
                    game_session: Some(matchmaking::v1::GameSession::default()),
                    ..Default::default()
                }),
                user_delegation_tokens: Vec::new(),
            },
            SV,
            Some(&scarlet.access),
        ))
        .await
        .unwrap()
        .into_inner();
    let mut track = host
        .track_game_session_creation_ticket(call(
            matchmaking::v1::TrackGameSessionCreationTicketRequest {
                name: pending.name.clone(),
                ..Default::default()
            },
            SV,
            Some(&scarlet.access),
        ))
        .await
        .unwrap()
        .into_inner();
    let mut created = None;
    while let Some(t) = track.next().await {
        created = Some(t.unwrap());
    }
    let created = created.unwrap();
    assert_eq!(
        created.state,
        matchmaking::v1::game_session_creation_ticket::State::Succeeded as i32
    );
    let session = created.game_session.unwrap();
    assert_eq!(session.max_participant_count, 4);
    assert_eq!((session.host.as_str(), session.port), ("127.0.0.1", 443));
    let host_token = created.matched_user_sessions[0]
        .matchmaking_id_token
        .clone();

    let alias = host
        .create_game_session_short_alias(call(
            matchmaking::v1::CreateGameSessionShortAliasRequest {
                parent: "tenants/current".into(),
                game_session_short_alias: Some(matchmaking::v1::GameSessionShortAlias {
                    game_session: session.name.clone(),
                    ..Default::default()
                }),
            },
            SV,
            Some(&scarlet.access),
        ))
        .await
        .unwrap()
        .into_inner();

    let mut guest = matchmaking::v1::game_session_service_client::GameSessionServiceClient::new(
        violet.channel.clone(),
    );
    let alternate = no_tenant
        .issue_prearranged_user_token(call(
            auth::v1::IssuePrearrangedUserTokenRequest {
                tenant: "tenants/current".into(),
                user_index: 1,
                external_id_token: Some(auth::v1::ExternalIdToken {
                    token: Some(auth::v1::external_id_token::Token::NsaIdToken(id_token(
                        account, 0xaa,
                    ))),
                }),
            },
            SV,
            None,
        ))
        .await
        .unwrap()
        .into_inner()
        .token
        .unwrap();
    assert_ne!(alternate.user, scarlet.user);
    assert!(!session.is_public);
    let access = Some(violet.access.as_str());
    for (users, token, expected) in [
        (vec![alternate.user], access, vec![session.clone()]),
        (vec![], access, vec![session.clone()]),
        (vec![violet.user.clone()], access, vec![]),
        (vec![scarlet.user.clone()], None, vec![]),
    ] {
        let result = guest
            .query_game_sessions(call(
                matchmaking::v1::QueryGameSessionsRequest {
                    users,
                    min_vacancy_count: 1,
                    ..Default::default()
                },
                SV,
                token,
            ))
            .await
            .unwrap()
            .into_inner();
        assert_eq!(result.game_sessions, expected);
    }
    let code = alias.name.rsplit('/').next().unwrap().to_ascii_lowercase();
    let found = guest
        .get_game_session_short_alias(call(
            matchmaking::v1::GetGameSessionShortAliasRequest {
                name: format!("tenants/current/GameSessionShortAliases/{code}"),
            },
            SV,
            Some(&violet.access),
        ))
        .await
        .unwrap()
        .into_inner();
    assert_eq!(found.game_session, session.name);
    assert!(server.matched().is_empty());
    let joined = guest
        .join_game_session(call(
            matchmaking::v1::JoinGameSessionRequest {
                name: found.game_session.clone(),
                ..Default::default()
            },
            SV,
            Some(&violet.access),
        ))
        .await
        .unwrap()
        .into_inner();
    assert_eq!(joined.game_session.unwrap().current_participant_count, 2);
    assert_eq!(
        server.matched().into_iter().collect::<Vec<_>>(),
        [account, 0x4e58_0000_0000_0002]
    );
    let guest_token = joined.matched_user_sessions[0].matchmaking_id_token.clone();

    let gs_token = |channel: H2, token: String| async move {
        let mut client = gamesync::v1::gamesync_client::GamesyncClient::new(channel);
        client
            .issue_token(tonic::Request::new(gamesync::v1::IssueTokenRequest {
                user_session: String::new(),
                matchmaking_id_token: token,
            }))
            .await
            .unwrap()
            .into_inner()
            .token
            .unwrap()
    };
    let host_gs = gs_token(scarlet.channel.clone(), host_token).await;
    let host_uss = host_gs.user_session.strip_prefix("userSessions/").unwrap();
    assert!(
        !host_uss.is_empty() && !host_uss.contains('/'),
        "{}",
        host_gs.user_session
    );
    let mut host_sync = gamesync::v1::gamesync_client::GamesyncClient::new(scarlet.channel.clone());
    let (tx, rx) = tokio::sync::mpsc::channel(8);
    let mut watch = host_sync
        .keep_user_session(gamesync_call(
            tokio_stream::wrappers::ReceiverStream::new(rx),
            &host_gs.access_token,
        ))
        .await
        .unwrap()
        .into_inner();
    tx.send(gamesync::v1::KeepUserSessionRequest {
        name: String::new(),
        request_type: Some(
            gamesync::v1::keep_user_session_request::RequestType::UpdateTarget(
                gamesync::v1::UpdateTargetRequest {
                    target: Some(gamesync::v1::Target {
                        name: "targets/1".into(),
                        target_type: Some(gamesync::v1::target::TargetType::Collection(
                            gamesync::v1::CollectionTarget {
                                collection: "docs/__pgn/All/__pus".into(),
                            },
                        )),
                    }),
                },
            ),
        ),
    })
    .await
    .unwrap();
    let mut stations = Vec::new();
    loop {
        let message = tokio::time::timeout(Duration::from_secs(5), watch.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        match message.response_type.unwrap() {
            gamesync::v1::keep_user_session_response::ResponseType::DocumentChange(c) => stations
                .push(integer(c.document.unwrap().fields.unwrap().fields.get("upcsid")).unwrap()),
            gamesync::v1::keep_user_session_response::ResponseType::TargetChange(t)
                if t.target_change_type
                    == gamesync::v1::target_change::TargetChangeType::Listed as i32 =>
            {
                break;
            }
            _ => {}
        }
    }
    assert_eq!(stations, vec![1]);

    let guest_gs = gs_token(violet.channel.clone(), guest_token).await;
    let joined_station = loop {
        let message = tokio::time::timeout(Duration::from_secs(5), watch.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        if let Some(gamesync::v1::keep_user_session_response::ResponseType::DocumentChange(c)) =
            message.response_type
        {
            let fields = c.document.unwrap().fields.unwrap();
            if integer(fields.fields.get("upcsid")) == Some(2) {
                break 2;
            }
        }
    };
    assert_eq!(joined_station, 2);

    let mut guest_sync = gamesync::v1::gamesync_client::GamesyncClient::new(violet.channel.clone());
    let mailbox = format!("docs/__pgn/All/__stu/{host_uss}");
    tx.send(gamesync::v1::KeepUserSessionRequest {
        name: String::new(),
        request_type: Some(
            gamesync::v1::keep_user_session_request::RequestType::UpdateTarget(
                gamesync::v1::UpdateTargetRequest {
                    target: Some(gamesync::v1::Target {
                        name: "targets/2".into(),
                        target_type: Some(gamesync::v1::target::TargetType::Documents(
                            gamesync::v1::DocumentsTarget {
                                documents: vec![mailbox.clone()],
                            },
                        )),
                    }),
                },
            ),
        ),
    })
    .await
    .unwrap();
    let mut fields = common::MapValue::default();
    fields.fields.insert(
        "pl".into(),
        common::Value {
            value_type: Some(common::value::ValueType::BytesValue(vec![1, 2, 3])),
        },
    );
    let write = |fields: common::MapValue| gamesync::v1::WriteDocumentsRequest {
        write_operations: vec![gamesync::v1::WriteOperation {
            operation_type: Some(
                gamesync::v1::write_operation::OperationType::UpdateDocument(
                    gamesync::v1::UpdateDocumentRequest {
                        document: Some(gamesync::v1::Document {
                            name: mailbox.clone(),
                            fields: Some(fields),
                            ..Default::default()
                        }),
                        ..Default::default()
                    },
                ),
            ),
        }],
        deferment_operations: Vec::new(),
    };
    guest_sync
        .write_documents(call(
            write(fields.clone()),
            SV,
            Some(&guest_gs.access_token),
        ))
        .await
        .unwrap();
    guest_sync
        .write_documents(call(write(fields), SV, Some(&guest_gs.access_token)))
        .await
        .unwrap();
    let mut deliveries = 0;
    while deliveries < 2 {
        let message = tokio::time::timeout(Duration::from_secs(5), watch.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        if let Some(gamesync::v1::keep_user_session_response::ResponseType::DocumentChange(c)) =
            message.response_type
            && c.target_id == "2"
            && c.document_change_type
                == gamesync::v1::document_change::DocumentChangeType::Updated as i32
        {
            deliveries += 1;
        }
    }

    let ticket = |channel: H2, access: String| async move {
        let mut mm = matchmaking::v1::matchmaker_client::MatchmakerClient::new(channel);
        let mut attributes = common::MapValue::default();
        attributes.fields.insert(
            "code".into(),
            common::Value {
                value_type: Some(common::value::ValueType::IntegerValue(1234_5678)),
            },
        );
        let t = mm
            .create_matchmaking_ticket(call(
                matchmaking::v1::CreateMatchmakingTicketRequest {
                    parent: "tenants/current".into(),
                    matchmaking_ticket: Some(matchmaking::v1::MatchmakingTicket {
                        matchmaking_config: "LinkTrade2".into(),
                        user_definitions: vec![matchmaking::v1::UserDefinition {
                            user: "tenants/current/users/current".into(),
                            attributes: Some(attributes),
                            ..Default::default()
                        }],
                        ..Default::default()
                    }),
                    user_delegation_tokens: Vec::new(),
                },
                SV,
                Some(&access),
            ))
            .await
            .unwrap()
            .into_inner();
        (mm, t.name)
    };
    let (mut mm_a, name_a) = ticket(scarlet.channel.clone(), scarlet.access.clone()).await;
    let (_, _) = ticket(violet.channel.clone(), violet.access.clone()).await;
    let mut tracked = mm_a
        .track_matchmaking_ticket(call(
            matchmaking::v1::TrackMatchmakingTicketRequest {
                name: name_a,
                ..Default::default()
            },
            SV,
            Some(&scarlet.access),
        ))
        .await
        .unwrap()
        .into_inner();
    let mut last = None;
    while let Some(t) = tokio::time::timeout(Duration::from_secs(5), tracked.next())
        .await
        .unwrap()
    {
        last = Some(t.unwrap());
    }
    let matched = last.unwrap();
    assert_eq!(
        matched.state,
        matchmaking::v1::matchmaking_ticket::State::Succeeded as i32
    );
    assert_eq!(matched.game_session.unwrap().user_sessions.len(), 2);

    let trade = |channel: H2, access: String, payload: Vec<u8>| async move {
        let mut tb = timber::v1::trade_box_service_client::TradeBoxServiceClient::new(channel);
        let created = tb
            .create_trade_box(call(
                timber::v1::CreateTradeBoxRequest {
                    parent: String::new(),
                    trade_box: Some(timber::v1::TradeBox {
                        payload,
                        ..Default::default()
                    }),
                    trade_box_id: String::new(),
                },
                SV,
                Some(&access),
            ))
            .await
            .unwrap()
            .into_inner();
        (tb, created.name)
    };
    let (mut tb_a, box_a) = trade(
        scarlet.channel.clone(),
        scarlet.access.clone(),
        b"sprigatito".to_vec(),
    )
    .await;
    let (_, _) = trade(
        violet.channel.clone(),
        violet.access.clone(),
        b"fuecoco".to_vec(),
    )
    .await;
    let mut box_stream = tb_a
        .track_trade_box(call(
            timber::v1::TrackTradeBoxRequest { name: box_a },
            SV,
            Some(&scarlet.access),
        ))
        .await
        .unwrap()
        .into_inner();
    let got = tokio::time::timeout(Duration::from_secs(5), box_stream.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert_eq!(got.trade_box.unwrap().payload, b"fuecoco");

    let mut other_title =
        timber::v1::trade_box_service_client::TradeBoxServiceClient::new(scarlet.channel.clone());
    let served = other_title
        .create_trade_box(call(
            timber::v1::CreateTradeBoxRequest {
                parent: String::new(),
                trade_box: Some(timber::v1::TradeBox {
                    payload: b"any tenant".to_vec(),
                    ..Default::default()
                }),
                trade_box_id: String::new(),
            },
            "t-0000beef-lp1",
            Some(&scarlet.access),
        ))
        .await
        .unwrap()
        .into_inner();
    assert!(!served.name.is_empty());

    let mut inbox = messaging::v1::messaging_client::MessagingClient::new(violet.channel.clone());
    let mut messages = inbox
        .recv_message(call(
            messaging::v1::RecvMessageRequest {
                user: "tenants/current/users/current".into(),
                ..Default::default()
            },
            SV,
            Some(&violet.access),
        ))
        .await
        .unwrap()
        .into_inner();
    let mut outbox = messaging::v1::messaging_client::MessagingClient::new(scarlet.channel.clone());
    outbox
        .send_message(call(
            messaging::v1::SendMessageRequest {
                user: scarlet.user.clone(),
                receiver_users: vec![violet.user.clone()],
                message_body: Some(messaging::v1::MessageBody {
                    message_type: "invite".into(),
                    ..Default::default()
                }),
            },
            SV,
            Some(&scarlet.access),
        ))
        .await
        .unwrap();
    let got = tokio::time::timeout(Duration::from_secs(5), messages.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    match got.reply.unwrap() {
        messaging::v1::recv_message_response::Reply::Message(m) => {
            assert_eq!(m.sender_user, scarlet.user)
        }
        other => panic!("{other:?}"),
    }

    let mut board = leaderboard::v1::leaderboard_service_client::LeaderboardServiceClient::new(
        scarlet.channel.clone(),
    );
    let holder = board
        .update_holder(call(
            leaderboard::v1::UpdateHolderRequest {
                holder: Some(leaderboard::v1::Holder {
                    name: "tenants/current/holders/first-visit".into(),
                    display_name: "Kawaii".into(),
                    ..Default::default()
                }),
                update_mask: None,
            },
            SV,
            Some(&scarlet.access),
        ))
        .await
        .expect("a first update of a player's holder creates it")
        .into_inner();
    assert_eq!(holder.display_name, "Kawaii");
    assert_eq!(holder.owner, scarlet.user);
    let season = "tenants/current/categories/rank/seasons/1";
    for (who, score) in [(&scarlet, 1500), (&violet, 1700)] {
        board
            .register_score(call(
                leaderboard::v1::RegisterScoreRequest {
                    score: Some(leaderboard::v1::Score {
                        name: format!("{season}/scores/{}", who.user.rsplit('/').next().unwrap()),
                        holder: who.user.clone(),
                        score,
                        ..Default::default()
                    }),
                    force: false,
                },
                SV,
                Some(&who.access),
            ))
            .await
            .unwrap();
    }
    let top = board
        .browse_leaderboard(call(
            leaderboard::v1::BrowseLeaderboardRequest {
                season: season.into(),
                filter: None,
            },
            SV,
            Some(&scarlet.access),
        ))
        .await
        .unwrap()
        .into_inner()
        .leaderboard
        .unwrap();
    assert_eq!(
        top.scores.iter().map(|s| s.score).collect::<Vec<_>>(),
        vec![1700, 1500]
    );
    assert_eq!(top.scores[0].rank.unwrap().rank, 1);

    drop(tx);
}

async fn rank_scores(player: &Player) -> Vec<i64> {
    leaderboard::v1::leaderboard_service_client::LeaderboardServiceClient::new(
        player.channel.clone(),
    )
    .browse_leaderboard(call(
        leaderboard::v1::BrowseLeaderboardRequest {
            season: "tenants/current/categories/rank/seasons/1".into(),
            filter: None,
        },
        SV,
        Some(&player.access),
    ))
    .await
    .unwrap()
    .into_inner()
    .leaderboard
    .unwrap()
    .scores
    .iter()
    .map(|s| s.score)
    .collect()
}

#[tokio::test]
async fn a_score_kept_from_one_room_is_on_the_board_of_the_next() {
    let first = serve().await;
    let mut kept = first.kept().unwrap();
    let scarlet = sign_in(first.address.port(), 0x1111, 0xa).await;
    let mut board = leaderboard::v1::leaderboard_service_client::LeaderboardServiceClient::new(
        scarlet.channel.clone(),
    );
    board
        .update_holder(call(
            leaderboard::v1::UpdateHolderRequest {
                holder: Some(leaderboard::v1::Holder {
                    name: "tenants/current/holders/first-visit".into(),
                    display_name: "Kawaii".into(),
                    ..Default::default()
                }),
                update_mask: None,
            },
            SV,
            Some(&scarlet.access),
        ))
        .await
        .unwrap();
    board
        .register_score(call(
            leaderboard::v1::RegisterScoreRequest {
                score: Some(leaderboard::v1::Score {
                    name: format!(
                        "tenants/current/categories/rank/seasons/1/scores/{}",
                        scarlet.user.rsplit('/').next().unwrap()
                    ),
                    holder: scarlet.user.clone(),
                    score: 1500,
                    ..Default::default()
                }),
                force: false,
            },
            SV,
            Some(&scarlet.access),
        ))
        .await
        .unwrap();
    let records: Vec<_> = std::iter::from_fn(|| kept.try_recv().ok()).collect();
    assert_eq!(records.len(), 2);
    assert!(
        records
            .iter()
            .all(|r| r.account == 0x1111 && r.value.is_some())
    );

    let second = serve().await;
    let mut told = second.kept().unwrap();
    for record in &records {
        assert!(second.keep(record));
    }
    assert!(!second.keep(&nxroomserver::kept::Record {
        account: 0x1111,
        key: "npln/unknown/1".into(),
        value: Some(vec![1]),
    }));
    let violet = sign_in(second.address.port(), 0x2222, 0xb).await;
    assert_eq!(rank_scores(&violet).await, vec![1500]);
    assert!(told.try_recv().is_err());

    for record in &records {
        assert!(second.keep(&nxroomserver::kept::Record {
            value: None,
            ..record.clone()
        }));
    }
    assert!(rank_scores(&violet).await.is_empty());
}

#[tokio::test]
async fn plain_http_over_h2_is_not_grpc() {
    let port = serve().await.address.port();
    let mut channel = connect(port).await;
    let request = http::Request::get("https://api-lp1.znc.srv.nintendo.net/v1/Game")
        .body(tonic::body::Body::empty())
        .unwrap();
    let response = channel.call(request).await.unwrap();
    assert_eq!(response.status(), 503);
}

#[tokio::test]
async fn every_routed_name_verifies_against_the_room_ca() {
    let port = serve().await.address.port();
    let mut config = ClientConfig::builder_with_provider(Arc::new(
        rustls::crypto::aws_lc_rs::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .unwrap()
    .with_root_certificates(room_ca())
    .with_no_client_auth();
    config.alpn_protocols = vec![b"h2".to_vec()];
    let connector = tokio_rustls::TlsConnector::from(Arc::new(config));
    for name in [
        "t-50e39f8f-lp1.lp1.t.npln.srv.nintendo.net",
        "gamesync.lp1.npln.srv.nintendo.net",
        "g1234abcd-lp1.s.n.srv.nintendo.net",
        "e0d67c509fb203858ebcb2fe3f88c2aa.baas.nintendo.com",
        "Accounts.Nintendo.co.jp",
    ] {
        let tcp = tokio::net::TcpStream::connect(("127.0.0.1", port))
            .await
            .unwrap();
        let tls = connector
            .connect(ServerName::try_from(name).unwrap().to_owned(), tcp)
            .await
            .unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_eq!(tls.get_ref().1.alpn_protocol(), Some(&b"h2"[..]), "{name}");
    }
}

#[tokio::test]
async fn a_switch_tls_client_with_only_p256_completes_the_handshake() {
    let port = serve().await.address.port();
    let mut provider = rustls::crypto::aws_lc_rs::default_provider();
    provider.kx_groups = vec![rustls::crypto::aws_lc_rs::kx_group::SECP256R1];
    let algorithms = provider.signature_verification_algorithms;
    let p256: &'static [_] = Box::leak(
        algorithms
            .mapping
            .iter()
            .filter(|(scheme, _)| *scheme == rustls::SignatureScheme::ECDSA_NISTP256_SHA256)
            .cloned()
            .collect::<Vec<_>>()
            .into_boxed_slice(),
    );
    provider.signature_verification_algorithms = rustls::crypto::WebPkiSupportedAlgorithms {
        all: p256[0].1,
        mapping: p256,
    };
    let mut config = ClientConfig::builder_with_provider(Arc::new(provider))
        .with_protocol_versions(&[&rustls::version::TLS12])
        .unwrap()
        .with_root_certificates(room_ca())
        .with_no_client_auth();
    config.alpn_protocols = vec![b"grpc-exp".to_vec(), b"h2".to_vec()];
    let tcp = tokio::net::TcpStream::connect(("127.0.0.1", port))
        .await
        .unwrap();
    let name = ServerName::try_from("t-50e39f8f-lp1.lp1.t.npln.srv.nintendo.net").unwrap();
    let tls = tokio_rustls::TlsConnector::from(Arc::new(config))
        .connect(name, tcp)
        .await
        .unwrap();
    assert_eq!(tls.get_ref().1.alpn_protocol(), Some(&b"h2"[..]));
}
