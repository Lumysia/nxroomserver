use std::convert::Infallible;
use std::future::Future;
use std::pin::Pin;
use std::task::{Context, Poll};

use log::info;
use serde_json::Value as Json;
use tonic::codegen::Service;
use tonic::metadata::MetadataMap;
use tonic::{Request, Status};

use super::{Npln, unix};

pub struct Caller {
    pub tenant: String,
    pub claims: Option<Json>,
}

impl Caller {
    pub fn of<T: super::rpc::Summary>(npln: &Npln, request: &Request<T>) -> Result<Self, Status> {
        let caller = Self::from_metadata(npln, request.metadata());
        super::rpc::request(
            caller
                .as_ref()
                .ok()
                .and_then(|c| c.user_id().ok())
                .unwrap_or("-"),
            request.get_ref(),
        );
        caller
    }

    pub fn from_metadata(npln: &Npln, metadata: &MetadataMap) -> Result<Self, Status> {
        let claims = metadata
            .get("authorization")
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.split_once(' ').map(|(_, t)| t.trim()).or(Some(v.trim())))
            .and_then(|token| npln.signer.verify(token, unix(super::now())));
        let tenant = metadata
            .get("npln-tenant-id")
            .and_then(|v| v.to_str().ok())
            .map(str::trim)
            .filter(|t| !t.is_empty())
            .map(str::to_string)
            .or_else(|| claims.as_ref().and_then(token_tenant))
            .ok_or_else(|| Status::unimplemented("npln-tenant-id is missing"))?;
        Ok(Self {
            tenant: format!("tenants/{tenant}"),
            claims,
        })
    }

    pub fn tenant_id(&self) -> &str {
        self.tenant.trim_start_matches("tenants/")
    }

    pub fn user_id(&self) -> Result<&str, Status> {
        let claims = self
            .claims
            .as_ref()
            .ok_or_else(|| Status::unauthenticated("no valid access token"))?;
        claims
            .get("npln")
            .and_then(|_| claims.get("sub"))
            .or_else(|| claims.get("gamesync").and_then(|g| g.get("uid")))
            .and_then(Json::as_str)
            .ok_or_else(|| Status::unauthenticated("token names no user"))
    }

    pub fn user(&self) -> Result<String, Status> {
        Ok(self.user_name(self.user_id()?))
    }

    pub fn gamesync(&self) -> Option<&Json> {
        self.claims.as_ref()?.get("gamesync")
    }

    pub fn user_name(&self, id: &str) -> String {
        format!("{}/users/{id}", self.tenant)
    }

    pub fn resolve(&self, name: &str) -> String {
        let mut out = name.trim_matches('/').to_string();
        if out == "tenants/current" || out.starts_with("tenants/current/") {
            out = format!("{}{}", self.tenant, &out["tenants/current".len()..]);
        }
        if let Ok(me) = self.user_id() {
            let needle = "/users/current";
            if let Some(at) = out.find(needle) {
                let end = at + needle.len();
                if end == out.len() || out[end..].starts_with('/') {
                    out = format!("{}/users/{me}{}", &out[..at], &out[end..]);
                }
            }
        }
        out
    }

    pub fn named(&self, collection: &str, id: &str) -> String {
        format!("{}/{collection}/{id}", self.tenant)
    }
}

fn token_tenant(claims: &Json) -> Option<String> {
    ["gamesync", "npln"]
        .iter()
        .find_map(|k| {
            claims
                .get(k)
                .and_then(|c| c.get("tid"))
                .and_then(Json::as_str)
        })
        .filter(|t| !t.is_empty())
        .map(str::to_string)
}

pub fn last(name: &str) -> &str {
    name.rsplit('/').next().unwrap_or(name)
}

pub fn user_id_of(name: &str) -> &str {
    name.split('/')
        .skip_while(|s| *s != "users")
        .nth(1)
        .unwrap_or_else(|| last(name))
}

const CODE_LETTERS: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXY";

pub fn code_in(name: &str) -> String {
    last(name).to_ascii_uppercase()
}

pub fn fresh_code(asked: &str, taken: impl Fn(&str) -> bool) -> String {
    let asked = code_in(asked);
    if !asked.is_empty() && !taken(&asked) {
        return asked;
    }
    let letter = |byte: u8| CODE_LETTERS[byte as usize % CODE_LETTERS.len()] as char;
    loop {
        let code: String = rand::random::<[u8; 6]>().map(letter).iter().collect();
        if !taken(&code) {
            return code;
        }
    }
}

pub fn new_id() -> String {
    let b: [u8; 16] = rand::random();
    format!(
        "{}-{}-{}-{}-{}",
        super::token::hex(&b[0..4]),
        super::token::hex(&b[4..6]),
        super::token::hex(&b[6..8]),
        super::token::hex(&b[8..10]),
        super::token::hex(&b[10..16])
    )
}

pub fn page<T: Clone>(items: &[T], size: i32, token: &str) -> (Vec<T>, String) {
    let start = token.parse::<usize>().unwrap_or(0).min(items.len());
    let size = if size <= 0 { 100 } else { size as usize };
    let end = (start + size).min(items.len());
    let next = if end < items.len() {
        end.to_string()
    } else {
        String::new()
    };
    (items[start..end].to_vec(), next)
}

#[derive(Clone)]
pub struct Logged<S> {
    inner: S,
    npln: std::sync::Arc<Npln>,
}

impl<S> Logged<S> {
    pub fn new(inner: S, npln: std::sync::Arc<Npln>) -> Self {
        Self { inner, npln }
    }
}

fn plain(code: u16, mime: &str, body: Vec<u8>) -> http::Response<Body> {
    http::Response::builder()
        .status(code)
        .header(
            "content-type",
            if mime.is_empty() {
                "application/octet-stream"
            } else {
                mime
            },
        )
        .body(Body::new(http_body_util::Full::new(bytes::Bytes::from(
            body,
        ))))
        .unwrap_or_default()
}

type Body = tonic::body::Body;

impl<S, B> Service<http::Request<B>> for Logged<S>
where
    S: Service<http::Request<B>, Response = http::Response<Body>, Error = Infallible>
        + Clone
        + Send
        + 'static,
    S::Future: Send + 'static,
    B: http_body::Body<Data = bytes::Bytes> + Send + 'static,
    B::Error: std::fmt::Display,
{
    type Response = http::Response<Body>;
    type Error = Infallible;
    type Future = Pin<Box<dyn Future<Output = Result<Self::Response, Infallible>> + Send>>;

    fn poll_ready(&mut self, cx: &mut Context<'_>) -> Poll<Result<(), Infallible>> {
        self.inner.poll_ready(cx)
    }

    fn call(&mut self, request: http::Request<B>) -> Self::Future {
        let path = request.uri().path().to_string();
        let grpc = request
            .headers()
            .get("content-type")
            .and_then(|v| v.to_str().ok())
            .is_some_and(|v| v.starts_with("application/grpc"));
        if !grpc {
            let npln = self.npln.clone();
            return Box::pin(async move { Ok(plain_request(&npln, request).await) });
        }
        let started = std::time::Instant::now();
        let npln = self.npln.clone();
        let future = self.inner.call(request);
        Box::pin(super::rpc::CALL.scope(Default::default(), async move {
            let response = future.await?;
            let short = path.trim_start_matches("/nn.npln.").to_string();
            npln.rpc_log.finish(short, response.headers(), started);
            Ok(super::replies::finish(&path, response))
        }))
    }
}

async fn plain_request<B>(npln: &Npln, request: http::Request<B>) -> http::Response<Body>
where
    B: http_body::Body<Data = bytes::Bytes>,
    B::Error: std::fmt::Display,
{
    use http_body_util::BodyExt;
    let path = request.uri().path().to_string();
    let method = request.method().clone();
    let host = request.uri().host().unwrap_or_default().to_string();
    let content_type = request
        .headers()
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default()
        .to_string();
    let headers = request
        .headers()
        .iter()
        .map(|(name, value)| {
            (
                name.to_string(),
                value.to_str().unwrap_or_default().to_string(),
            )
        })
        .collect();
    log::debug!("plain HTTP/2 {method} {path} for {host}: headers received, reading the body");
    let body = match request.into_body().collect().await {
        Ok(body) => body.to_bytes().to_vec(),
        Err(e) => {
            info!("plain HTTP/2 {method} {path} failed: {e}");
            return plain(400, "", Vec::new());
        }
    };
    let asked = crate::plain::Request {
        host: host.clone(),
        method: method.to_string(),
        path: path.clone(),
        headers,
        content_type,
        body,
    };
    match crate::plain::answer(npln, asked) {
        Some(reply) => {
            info!("plain HTTP/2 {method} {path} -> {}", reply.code);
            let mime = reply.mime().to_string();
            plain(reply.code, &mime, reply.body)
        }
        None => {
            info!("plain HTTP/2 {method} {path} for {host}, answered 503");
            plain(503, "", Vec::new())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_and_pages() {
        assert_eq!(user_id_of("tenants/t-1/users/u-abc/presences/x"), "u-abc");
        assert_eq!(last("tenants/t/gameSessions/g1"), "g1");
        let (first, next) = page(&[1, 2, 3], 2, "");
        assert_eq!((first, next.as_str()), (vec![1, 2], "2"));
        let (rest, next) = page(&[1, 2, 3], 2, "2");
        assert_eq!((rest, next.as_str()), (vec![3], ""));
    }
}
