use std::convert::Infallible;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};

use prost::Message;
use prost_reflect::{DescriptorPool, DynamicMessage, MessageDescriptor, MethodDescriptor, Value};
use tonic::codec::{Codec, DecodeBuf, Decoder, EncodeBuf, Encoder};
use tonic::codegen::Service;
use tonic::server::{Grpc, ServerStreamingService, UnaryService};
use tonic::{Request, Response, Status};

use super::call::{Caller, new_id};
use super::rpc::{self, Summary};
use super::services::{KEEP_ALIVE, State, Stream, next_event, stream};
use super::{Event, Npln};
use crate::blocks::{self, Asked, Described, Look, Names};

pub fn bundled() -> Vec<Described> {
    let pool =
        DescriptorPool::decode(&include_bytes!(concat!(env!("OUT_DIR"), "/descriptors.bin"))[..])
            .expect("the build wrote valid descriptors");
    let read = |text: &&str| Described::read(text, &pool).expect("a bundled description is valid");
    crate::titles::DESCRIPTIONS.iter().flat_map(read).collect()
}

impl Names for Caller {
    fn tenant(&self) -> String {
        self.tenant.clone()
    }

    fn user(&self) -> Option<String> {
        self.user_id().ok().map(str::to_string)
    }

    fn user_name(&self, id: &str) -> String {
        Caller::user_name(self, id)
    }

    fn resolve(&self, name: &str) -> String {
        Caller::resolve(self, name)
    }

    fn fresh_id(&self) -> String {
        new_id()
    }
}

struct Shown<'a>(&'a DynamicMessage);

impl Summary for Shown<'_> {
    fn summary(&self) -> String {
        let shown = self.0.fields().filter_map(|(field, value)| {
            let text = match value {
                Value::String(s) if ["name", "parent"].contains(&field.name()) => rpc::short(s),
                Value::Bool(b) => b.to_string(),
                Value::I32(n) | Value::EnumNumber(n) => n.to_string(),
                Value::I64(n) => n.to_string(),
                Value::U32(n) => n.to_string(),
                Value::U64(n) => n.to_string(),
                Value::List(items) => items.len().to_string(),
                _ => return None,
            };
            Some(format!("{}={text}", field.name()))
        });
        shown.collect::<Vec<_>>().join(" ")
    }
}

#[derive(Clone)]
struct Dynamic(MessageDescriptor);

impl Codec for Dynamic {
    type Encode = DynamicMessage;
    type Decode = DynamicMessage;
    type Encoder = Self;
    type Decoder = Self;

    fn encoder(&mut self) -> Self {
        self.clone()
    }

    fn decoder(&mut self) -> Self {
        self.clone()
    }
}

impl Encoder for Dynamic {
    type Item = DynamicMessage;
    type Error = Status;

    fn encode(&mut self, item: DynamicMessage, dst: &mut EncodeBuf<'_>) -> Result<(), Status> {
        item.encode(dst)
            .map_err(|e| Status::internal(e.to_string()))
    }
}

impl Decoder for Dynamic {
    type Item = DynamicMessage;
    type Error = Status;

    fn decode(&mut self, src: &mut DecodeBuf<'_>) -> Result<Option<DynamicMessage>, Status> {
        let decoded = DynamicMessage::decode(self.0.clone(), src);
        decoded
            .map(Some)
            .map_err(|e| Status::invalid_argument(e.to_string()))
    }
}

#[derive(Clone)]
struct Handler {
    npln: Arc<Npln>,
    title: usize,
    method: MethodDescriptor,
}

type Answer<T> = Pin<Box<dyn Future<Output = Result<Response<T>, Status>> + Send>>;

impl Handler {
    fn parts(&self) -> (&Described, &blocks::Call) {
        let title = &self.npln.described[self.title];
        let service = self.method.parent_service().full_name().to_string();
        let found = title.method(&service, self.method.name());
        (title, found.expect("routed by this method").1)
    }

    fn asked<'a>(&'a self, who: &'a Caller, request: &'a DynamicMessage) -> Asked<'a> {
        let (title, call) = self.parts();
        Asked {
            title,
            who,
            method: &self.method,
            call,
            request,
        }
    }

    fn caller(&self, request: &Request<DynamicMessage>) -> Result<Caller, Status> {
        let caller = Caller::from_metadata(&self.npln, request.metadata());
        let user = caller.as_ref().ok().and_then(|c| c.user_id().ok());
        rpc::request(user.unwrap_or("-"), &Shown(request.get_ref()));
        caller
    }

    fn unary(&self, request: Request<DynamicMessage>) -> Result<Response<DynamicMessage>, Status> {
        let caller = self.caller(&request)?;
        let asked = self.asked(&caller, request.get_ref());
        let reply = {
            let mut state = self.npln.state();
            let State { described, ugc, .. } = &mut *state;
            let store = described.entry(asked.title.package.clone()).or_default();
            blocks::run(&asked, store, ugc)?
        };
        if asked.call.block.documents() {
            self.npln.keep_ugc(&caller);
        }
        if !asked.call.block.reads() {
            self.npln.keep_records(&caller, asked.title);
            self.npln.emit(Event::Records);
        }
        rpc::response(&Shown(&reply));
        Ok(Response::new(reply))
    }

    fn watch(
        self,
        request: Request<DynamicMessage>,
    ) -> Result<Response<Stream<DynamicMessage>>, Status> {
        let caller = self.caller(&request)?;
        let mut events = self.npln.subscribe();
        let request = request.into_inner();
        Ok(Response::new(stream(move |tx| async move {
            let mut seen: Option<String> = None;
            loop {
                let looked = {
                    let asked = self.asked(&caller, &request);
                    let mut state = self.npln.state();
                    let State { described, ugc, .. } = &mut *state;
                    let store = described.entry(asked.title.package.clone()).or_default();
                    blocks::look(&asked, store, ugc, seen.as_deref())
                };
                match looked {
                    Ok(Look::Changed(version, told)) => {
                        seen = Some(version);
                        if tx.send(Ok(told)).await.is_err() {
                            return;
                        }
                        continue;
                    }
                    Ok(Look::Same(version)) => seen = Some(version),
                    Ok(Look::Done(last)) => {
                        let _ = tx.send(Ok(last)).await;
                        return;
                    }
                    Err(status) => {
                        let _ = tx.send(Err(status)).await;
                        return;
                    }
                }
                if next_event(&mut events, KEEP_ALIVE).await.is_some() {
                    continue;
                }
                let alive = blocks::idle(&self.asked(&caller, &request), seen.as_deref());
                let gone = match alive {
                    Some(alive) => tx.send(Ok(alive)).await.is_err(),
                    None => tx.is_closed(),
                };
                if gone {
                    return;
                }
            }
        })))
    }
}

impl UnaryService<DynamicMessage> for Handler {
    type Response = DynamicMessage;
    type Future = Answer<DynamicMessage>;

    fn call(&mut self, request: Request<DynamicMessage>) -> Self::Future {
        let this = self.clone();
        Box::pin(async move { this.unary(request) })
    }
}

impl ServerStreamingService<DynamicMessage> for Handler {
    type Response = DynamicMessage;
    type ResponseStream = Stream<DynamicMessage>;
    type Future = Answer<Stream<DynamicMessage>>;

    fn call(&mut self, request: Request<DynamicMessage>) -> Self::Future {
        let this = self.clone();
        Box::pin(async move { this.watch(request) })
    }
}

#[derive(Clone)]
pub struct Router<S> {
    inner: S,
    npln: Arc<Npln>,
}

impl<S> Router<S> {
    pub fn new(inner: S, npln: Arc<Npln>) -> Self {
        Self { inner, npln }
    }
}

type Body = tonic::body::Body;

impl<S, B> Service<http::Request<B>> for Router<S>
where
    S: Service<http::Request<B>, Response = http::Response<Body>, Error = Infallible>,
    S::Future: Send + 'static,
    B: http_body::Body<Data = bytes::Bytes> + Send + 'static,
    B::Error: Into<Box<dyn std::error::Error + Send + Sync>> + Send,
{
    type Response = http::Response<Body>;
    type Error = Infallible;
    type Future = Pin<Box<dyn Future<Output = Result<Self::Response, Infallible>> + Send>>;

    fn poll_ready(&mut self, cx: &mut Context<'_>) -> Poll<Result<(), Infallible>> {
        self.inner.poll_ready(cx)
    }

    fn call(&mut self, request: http::Request<B>) -> Self::Future {
        let mut path = request.uri().path().trim_start_matches('/').splitn(2, '/');
        let (service, method) = (
            path.next().unwrap_or_default(),
            path.next().unwrap_or_default(),
        );
        let titles = self.npln.described.iter().enumerate();
        let found = titles
            .clone()
            .find_map(|(at, title)| Some((at, title.method(service, method)?.0)));
        let Some((title, method)) = found else {
            return Box::pin(self.inner.call(request));
        };
        let handler = Handler {
            npln: self.npln.clone(),
            title,
            method,
        };
        Box::pin(async move {
            let mut grpc = Grpc::new(Dynamic(handler.method.input()));
            Ok(match handler.method.is_server_streaming() {
                true => grpc.server_streaming(handler, request).await,
                false => grpc.unary(handler, request).await,
            })
        })
    }
}
