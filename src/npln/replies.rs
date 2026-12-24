use std::collections::HashMap;
use std::convert::Infallible;
use std::sync::LazyLock;

use base64::Engine;
use base64::engine::general_purpose::STANDARD_NO_PAD;
use bytes::Bytes;
use http::{HeaderMap, HeaderName, HeaderValue};
use http_body::Frame;
use http_body_util::{BodyExt, Empty};
use prost::Message;
use tonic::body::Body;

use super::proto::google::rpc;
use super::proto::nn::npln::errdetails::{NError, n_error::DetailCodeType};

const KIND: HeaderName = HeaderName::from_static("npln-grpc-type");
const STATUS: HeaderName = HeaderName::from_static("grpc-status");
const MESSAGE: HeaderName = HeaderName::from_static("grpc-message");
const DETAILS: HeaderName = HeaderName::from_static("grpc-status-details-bin");

static STREAMS: LazyLock<HashMap<String, &'static str>> = LazyLock::new(|| {
    let set = prost_types::FileDescriptorSet::decode(
        &include_bytes!(concat!(env!("OUT_DIR"), "/descriptors.bin"))[..],
    )
    .expect("the build wrote valid descriptors");
    let mut streams = HashMap::new();
    for file in &set.file {
        for service in &file.service {
            for method in &service.method {
                let kind = match (method.client_streaming(), method.server_streaming()) {
                    (false, false) => continue,
                    (false, true) => "ServerStreaming",
                    (true, false) => "ClientStreaming",
                    (true, true) => "BidirectionalStreaming",
                };
                let path = format!("/{}.{}/{}", file.package(), service.name(), method.name());
                streams.insert(path, kind);
            }
        }
    }
    streams
});

fn kind(path: &str) -> &'static str {
    STREAMS.get(path).copied().unwrap_or("Unary")
}

pub fn finish(path: &str, response: http::Response<Body>) -> http::Response<Body> {
    let (mut head, body) = response.into_parts();
    head.headers
        .insert(KIND, HeaderValue::from_static(kind(path)));
    let mut trailers = HeaderMap::new();
    for name in [STATUS, MESSAGE, DETAILS] {
        if let Some(value) = head.headers.remove(&name) {
            trailers.insert(name, value);
        }
    }
    if trailers.is_empty() {
        let body = body.map_frame(|frame| match frame.into_trailers() {
            Ok(trailers) => Frame::trailers(detailed(trailers)),
            Err(frame) => frame,
        });
        return http::Response::from_parts(head, Body::new(body));
    }
    let end = std::future::ready(Some(Ok::<_, Infallible>(detailed(trailers))));
    let body = Empty::<Bytes>::new().with_trailers(end);
    http::Response::from_parts(head, Body::new(body))
}

fn detailed(mut trailers: HeaderMap) -> HeaderMap {
    let code = trailers
        .get(STATUS)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse().ok())
        .unwrap_or(0);
    let Some(detail_code_type) = detail(code) else {
        return trailers;
    };
    if trailers.contains_key(DETAILS) {
        return trailers;
    }
    let error = NError {
        trace_id: super::token::hex(&rand::random::<[u8; 16]>()),
        detail_code_type: Some(detail_code_type),
    };
    let status = rpc::Status {
        code,
        message: tonic::Status::from_header_map(&trailers)
            .map(|s| s.message().to_string())
            .unwrap_or_default(),
        details: vec![prost_types::Any {
            type_url: "type.googleapis.com/nn.npln.errdetails.NError".into(),
            value: error.encode_to_vec(),
        }],
    };
    if let Ok(value) = HeaderValue::from_str(&STANDARD_NO_PAD.encode(status.encode_to_vec())) {
        trailers.insert(DETAILS, value);
    }
    trailers
}

fn detail(code: i32) -> Option<DetailCodeType> {
    use DetailCodeType as T;
    Some(match code {
        1 => T::CancelledDetailCode(0),
        2 => T::UnknownDetailCode(0),
        3 => T::InvalidArgumentDetailCode(0),
        4 => T::DeadlineExceededDetailCode(0),
        5 => T::NotFoundDetailCode(0),
        6 => T::AlreadyExistsDetailCode(0),
        7 => T::PermissionDeniedDetailCode(0),
        8 => T::ResourceExhaustedDetailCode(0),
        9 => T::FailedPreconditionDetailCode(0),
        10 => T::AbortedDetailCode(0),
        11 => T::OutOfRangeDetailCode(0),
        12 => T::UnimplementedDetailCode(0),
        13 => T::InternalDetailCode(0),
        14 => T::UnavailableDetailCode(0),
        15 => T::DataLossDetailCode(0),
        16 => T::UnauthenticatedDetailCode(0),
        _ => return None,
    })
}
