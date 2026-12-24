mod support;

use http_body_util::{BodyExt, Full};
use support::{connect, serve};
use tonic::codegen::Service;

#[tokio::test]
async fn a_game_reaches_the_validation_service_over_the_listener() {
    let server = serve().await;
    let mut room = connect(server.address.port()).await;
    let mut post = async |path: &str, body: Vec<u8>| {
        let request = http::Request::post(format!("https://v3-lp1.vp.n.srv.nintendo.net{path}"))
            .body(tonic::body::Body::new(Full::new(bytes::Bytes::from(body))))
            .unwrap();
        let reply = room.call(request).await.unwrap();
        let code = reply.status().as_u16();
        (code, reply.into_body().collect().await.unwrap().to_bytes())
    };
    let (code, key) = post("/v1/public_key", b"token\0".to_vec()).await;
    assert_eq!(code, 200);
    let mut question = b"token\0".to_vec();
    question.extend(&key[..2]);
    question.extend([0, 50, 0, 1, 0, 1]);
    question.extend([5; 0x148]);
    let (code, verdict) = post("/v1/validate", question).await;
    assert_eq!((code, verdict[0], verdict.len()), (200, 0, 11 + 256));
}
