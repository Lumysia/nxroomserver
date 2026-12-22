mod support;

use http_body_util::{BodyExt, Full};
use rmpv::Value;
use support::{H2, connect, id_token, serve};
use tonic::codegen::Service;

async fn post(room: &mut H2, bearer: &str, path: &str, body: Value) -> (u16, Value) {
    let mut packed = Vec::new();
    rmpv::encode::write_value(&mut packed, &body).unwrap();
    let request = http::Request::post(format!("https://api.hac.lp1.acbaa.srv.nintendo.net{path}"))
        .header("content-type", "application/x-msgpack")
        .header("authorization", format!("Bearer {bearer}"))
        .body(tonic::body::Body::new(Full::new(bytes::Bytes::from(
            packed,
        ))))
        .unwrap();
    let reply = room.call(request).await.unwrap();
    assert_eq!(reply.headers()["content-type"], "application/x-msgpack");
    let code = reply.status().as_u16();
    let body = reply.into_body().collect().await.unwrap().to_bytes();
    (code, rmpv::decode::read_value(&mut &body[..]).unwrap())
}

#[tokio::test]
async fn an_island_is_registered_and_signed_in_over_the_listener() {
    let server = serve().await;
    let mut room = connect(server.address.port()).await;
    let bearer = id_token(0x4e58_0000_0000_0001, 0xaa);
    let map = |fields: Vec<(&str, Value)>| {
        Value::Map(fields.into_iter().map(|(k, v)| (k.into(), v)).collect())
    };
    let island = map(vec![
        ("name", "Reef".into()),
        ("display_id", 7.into()),
        ("in_app_id", 1234.into()),
        ("region", 1.into()),
        ("hemisphere", 0.into()),
    ]);
    let (code, land) = post(&mut room, &bearer, "/api/v1/lands", island).await;
    assert_eq!(code, 200);
    assert!(land["id"].as_u64().is_some() && land["password"].as_str().is_some());
    let islander = map(vec![("name", "Anna".into())]);
    let (code, user) = post(&mut room, &bearer, "/api/v1/users", islander).await;
    assert_eq!(code, 200);
    let (code, pass) = post(&mut room, &bearer, "/api/v1/auth_token", user).await;
    assert_eq!(code, 200);
    assert!(pass["token"].as_str().is_some() && pass["expire_at"].as_i64().is_some());
}
