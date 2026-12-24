#![allow(dead_code)]

use std::net::SocketAddr;
use std::sync::Arc;
use std::task::{Context, Poll};

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use hyper::client::conn::http2::SendRequest;
use hyper_util::rt::{TokioExecutor, TokioIo};
use nxroomserver::npln::proto::nn::npln::auth;
use tokio_rustls::rustls::pki_types::pem::PemObject;
use tokio_rustls::rustls::pki_types::{CertificateDer, ServerName};
use tokio_rustls::rustls::{self, ClientConfig, RootCertStore};
use tonic::codegen::Service;

pub const SV: &str = "t-50e39f8f-lp1";
pub const S3: &str = "t-dce9377b-lp1";

#[derive(Clone)]
pub struct H2(pub SendRequest<tonic::body::Body>);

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

pub fn room_ca() -> RootCertStore {
    let mut roots = RootCertStore::empty();
    roots
        .add(CertificateDer::from_pem_slice(nxroomserver::tls::ROOM_CA_PEM.as_bytes()).unwrap())
        .unwrap();
    roots
}

pub async fn connect(port: u16) -> H2 {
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

pub async fn serve() -> nxroomserver::Server {
    let endpoints = nxroomserver::Endpoints {
        server: ("127.0.0.1".into(), 443),
        ice: ("127.0.0.1".into(), 3478),
    };
    let addr: SocketAddr = "127.0.0.1:0".parse().unwrap();
    nxroomserver::start_with(addr, 0, endpoints).await.unwrap()
}

pub fn id_token(nsa: u64, device: u64) -> String {
    let claims = format!(r#"{{"sub":"{nsa:016x}","di":"{device:016x}","typ":"id_token"}}"#);
    format!(
        "{}.{}.{}",
        URL_SAFE_NO_PAD.encode(r#"{"alg":"RS256"}"#),
        URL_SAFE_NO_PAD.encode(claims),
        URL_SAFE_NO_PAD.encode([0u8; 8])
    )
}

pub fn gamesync_call<T>(message: T, token: &str) -> tonic::Request<T> {
    let mut request = tonic::Request::new(message);
    request
        .metadata_mut()
        .insert("authorization", format!("Bearer {token}").parse().unwrap());
    request
}

pub fn call<T>(message: T, tenant: &str, token: Option<&str>) -> tonic::Request<T> {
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

pub struct Player {
    pub channel: H2,
    pub access: String,
    pub user: String,
}

pub async fn sign_in(port: u16, nsa: u64, device: u64) -> Player {
    sign_in_to(SV, port, nsa, device).await
}

pub async fn sign_in_to(tenant: &str, port: u16, nsa: u64, device: u64) -> Player {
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
            tenant,
            None,
        ))
        .await
        .unwrap()
        .into_inner()
        .token
        .unwrap();
    assert!(
        token
            .user
            .starts_with(&format!("tenants/{tenant}/users/u-"))
    );
    let payload: serde_json::Value = serde_json::from_slice(
        &URL_SAFE_NO_PAD
            .decode(token.access_token.split('.').nth(1).unwrap())
            .unwrap(),
    )
    .unwrap();
    assert_eq!(payload["npln"]["authorization"]["allow"][0], "**");
    assert_eq!(payload["npln"]["tid"], tenant);
    Player {
        channel,
        access: token.access_token,
        user: token.user,
    }
}
