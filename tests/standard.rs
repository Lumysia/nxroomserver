use std::collections::HashMap;

use nxroomserver::npln::proto::nn::npln::common::{Value, value::ValueType};
use nxroomserver::npln::proto::nn::npln::{
    appconfig::v1 as appconfig, globalcounter::v1 as globalcounter, hydro::v1 as hydro,
    leaderboard::v1 as leaderboard,
};
use tonic::Code;

mod support;
use support::*;

const PARTY: &str = "t-3f0a-made-up";
const FASTEST_FIRST: &str = "t-a8f1d737-lp1";

macro_rules! rpc {
    ($player:expr, $tenant:expr, $client:ident . $method:ident ( $message:expr )) => {
        $client
            .$method(call($message, $tenant, Some(&$player.access)))
            .await
            .expect(stringify!($method))
            .into_inner()
    };
}

#[tokio::test]
async fn an_application_config_is_found_and_holds_no_settings() {
    let server = serve().await;
    let player = sign_in_to(PARTY, server.address.port(), 1, 1).await;
    let mut client = appconfig::appconfig_client::AppconfigClient::new(player.channel.clone());
    let config = rpc!(
        player,
        PARTY,
        client.find_application_config(appconfig::FindApplicationConfigRequest {
            tenant: "tenants/current".into(),
            application_config: "Network".into(),
            ..Default::default()
        })
    )
    .application_config
    .expect("a config");
    assert_eq!(
        config.name,
        format!("tenants/{PARTY}/applicationConfigs/Network")
    );
    assert!(config.fields.unwrap().fields.is_empty());
    assert!(config.update_time.is_some());
}

fn increment(name: &str, by: i64) -> hydro::TransformContentRequest {
    hydro::TransformContentRequest {
        name: name.into(),
        field_transforms: vec![hydro::FieldTransform {
            field_path: "attributes.3".into(),
            transform_type: Some(hydro::field_transform::TransformType::Increment(Value {
                value_type: Some(ValueType::IntegerValue(by)),
            })),
        }],
        ..Default::default()
    }
}

#[tokio::test]
async fn a_batch_transforms_each_content_and_reports_each_failure() {
    let server = serve().await;
    let player = sign_in(server.address.port(), 1, 1).await;
    let mut client = hydro::datastore_client::DatastoreClient::new(player.channel.clone());
    let content = rpc!(
        player,
        SV,
        client.create_content(hydro::CreateContentRequest {
            parent: "tenants/current".into(),
            content: Some(hydro::Content {
                attributes: HashMap::from([(3, 10)]),
                ..Default::default()
            }),
        })
    );
    let responses = rpc!(
        player,
        SV,
        client.batch_transform_content(hydro::BatchTransformContentRequest {
            parent: "tenants/current".into(),
            requests: vec![
                increment(&content.name, 5),
                increment("tenants/current/contents/nowhere", 5),
                increment(&content.name, 7),
            ],
        })
    )
    .responses;
    let codes: Vec<i32> = responses
        .into_iter()
        .map(|r| r.status.unwrap().code)
        .collect();
    assert_eq!(codes, [0, Code::NotFound as i32, 0]);
    let changed = rpc!(
        player,
        SV,
        client.get_content(hydro::GetContentRequest { name: content.name })
    );
    assert_eq!(changed.attributes[&3], 22);
}

#[tokio::test]
async fn a_counter_season_is_running_now() {
    let server = serve().await;
    let player = sign_in_to(S3, server.address.port(), 1, 1).await;
    let mut client = globalcounter::global_counter_service_client::GlobalCounterServiceClient::new(
        player.channel.clone(),
    );
    let season = rpc!(
        player,
        S3,
        client.get_season(globalcounter::NameRequest {
            name: "tenants/current/counters/eggs/seasons/4".into(),
        })
    );
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64;
    assert!(season.season_start_time.unwrap().seconds < now);
    assert!(season.season_end_time.unwrap().seconds > now);
    assert_eq!(season.count, 0);
}

type Board = leaderboard::leaderboard_service_client::LeaderboardServiceClient<H2>;

async fn finish(player: &Player, time: i64, force: bool) -> leaderboard::Score {
    let mut client = Board::new(player.channel.clone());
    rpc!(
        player,
        FASTEST_FIRST,
        client.register_score(leaderboard::RegisterScoreRequest {
            score: Some(leaderboard::Score {
                name: "tenants/current/categories/run/seasons/1".into(),
                holder: "tenants/current/holders/default".into(),
                score: time,
                ..Default::default()
            }),
            force,
        })
    )
}

#[tokio::test]
async fn a_title_ranks_the_lowest_first_and_default_is_the_caller() {
    use leaderboard::browse_leaderboard_request::{Filter, Range};
    let server = serve().await;
    let mut players = Vec::new();
    for (id, name) in [(1, "Slow"), (2, "Fast"), (3, "Middle")] {
        let player = sign_in_to(FASTEST_FIRST, server.address.port(), id, id).await;
        let mut client = Board::new(player.channel.clone());
        let holder = rpc!(
            player,
            FASTEST_FIRST,
            client.update_holder(leaderboard::UpdateHolderRequest {
                holder: Some(leaderboard::Holder {
                    name: "tenants/current/holders/default".into(),
                    display_name: name.into(),
                    ..Default::default()
                }),
                update_mask: None,
            })
        );
        assert_eq!(holder.owner, player.user);
        players.push(player);
    }
    finish(&players[0], 9000, false).await;
    finish(&players[1], 3000, false).await;
    finish(&players[2], 5000, false).await;
    let slower = finish(&players[1], 4000, false).await;
    assert_eq!((slower.score, slower.rank.unwrap().rank), (3000, 1));
    let faster = finish(&players[0], 4000, false).await;
    assert_eq!((faster.score, faster.rank.unwrap().rank), (4000, 2));

    let mut client = Board::new(players[0].channel.clone());
    let mut browse = async |offset, page_token: String| {
        rpc!(
            players[0],
            FASTEST_FIRST,
            client.browse_leaderboard(leaderboard::BrowseLeaderboardRequest {
                season: "tenants/current/categories/run/seasons/1".into(),
                filter: Some(Filter::Range(Range {
                    offset,
                    page_size: 2,
                    page_token,
                    ..Default::default()
                })),
            })
        )
        .leaderboard
        .unwrap()
    };
    let names = |board: &leaderboard::Leaderboard| -> Vec<String> {
        let names = board.scores.iter().map(|s| s.holder_detail.clone());
        names.map(|h| h.unwrap().display_name).collect()
    };
    let first = browse(0, String::new()).await;
    assert_eq!(names(&first), ["Fast", "Slow"]);
    assert!(first.score_order_asc && first.prev_page_token.is_empty());
    let second = browse(0, first.next_page_token).await;
    assert_eq!(names(&second), ["Middle"]);
    assert!(second.next_page_token.is_empty() && !second.prev_page_token.is_empty());
}
