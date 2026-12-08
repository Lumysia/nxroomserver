use std::collections::BTreeMap;
use std::sync::Arc;

use tonic::{Request, Status};

use super::super::call::{Caller, last, new_id, page, user_id_of};
use super::super::proto::google::rpc::Status as RpcStatus;
use super::super::proto::nn::npln::common::value::ValueType;
use super::super::proto::nn::npln::hydro::v1::{self as pb, Content, field_transform};
use super::super::{Event, Npln, now, timestamp, values};
use super::{KEEP_ALIVE, Reply, Stream, next_event, ok, stream};

#[derive(Default)]
pub struct Contents {
    pub by_name: BTreeMap<String, Content>,
    pub version: u64,
}

const STORE: &str = "hydro";

fn rpc_status(result: Result<(), Status>) -> RpcStatus {
    match result {
        Ok(()) => RpcStatus::default(),
        Err(s) => RpcStatus {
            code: s.code() as i32,
            message: s.message().to_string(),
            details: Vec::new(),
        },
    }
}

impl Npln {
    fn create_content(
        &self,
        caller: &Caller,
        parent: &str,
        mut content: Content,
    ) -> Result<Content, Status> {
        let me = caller.user_id()?.to_string();
        let parent = if parent.is_empty() {
            caller.tenant.clone()
        } else {
            caller.resolve(parent)
        };
        let id = if content.name.is_empty() {
            new_id()
        } else {
            last(&content.name).to_string()
        };
        content.name = format!("{}/contents/{id}", parent.trim_end_matches('/'));
        if content.user.is_empty() {
            content.user = caller.user_name(&me);
        }
        let time = timestamp(now());
        content.create_time = Some(time);
        content.update_time = Some(time);
        let mut state = self.state();
        state.hydro.version += 1;
        content.etag = state.hydro.version.to_string();
        state
            .hydro
            .by_name
            .insert(content.name.clone(), content.clone());
        Ok(content)
    }

    fn delete_content(
        &self,
        caller: &Caller,
        request: &pb::DeleteContentRequest,
    ) -> Result<(), Status> {
        let me = caller.user_id()?.to_string();
        let name = caller.resolve(&request.name);
        let mut state = self.state();
        let content = state
            .hydro
            .by_name
            .get(&name)
            .ok_or_else(|| Status::not_found("content not found"))?;
        if user_id_of(&content.user) != me {
            return Err(Status::permission_denied("content belongs to another user"));
        }
        if !request.etag.is_empty() && request.etag != content.etag {
            return Err(Status::aborted("etag mismatch"));
        }
        state.hydro.by_name.remove(&name);
        Ok(())
    }

    fn transform_content(
        &self,
        caller: &Caller,
        request: &pb::TransformContentRequest,
    ) -> Result<(), Status> {
        let name = caller.resolve(&request.name);
        let mut state = self.state();
        state.hydro.version += 1;
        let version = state.hydro.version.to_string();
        let content = state
            .hydro
            .by_name
            .get_mut(&name)
            .ok_or_else(|| Status::not_found("content not found"))?;
        if !request.etag.is_empty() && request.etag != content.etag {
            return Err(Status::aborted("etag mismatch"));
        }
        for t in &request.field_transforms {
            let value = match &t.transform_type {
                Some(field_transform::TransformType::Set(v))
                | Some(field_transform::TransformType::Increment(v)) => v.value_type.as_ref(),
                None => None,
            };
            let increment = matches!(
                t.transform_type,
                Some(field_transform::TransformType::Increment(_))
            );
            match (t.field_path.trim_matches('`'), value) {
                ("payload", Some(ValueType::BytesValue(b))) => content.payload = b.clone(),
                (path, Some(v)) => {
                    let key = path
                        .trim_start_matches("attributes.")
                        .parse::<i32>()
                        .map_err(|_| Status::invalid_argument("unknown field"))?;
                    let n = values::number(v).unwrap_or(0.0) as i32;
                    let slot = content.attributes.entry(key).or_insert(0);
                    *slot = if increment { slot.saturating_add(n) } else { n };
                }
                (_, None) => {}
            }
        }
        content.etag = version;
        content.update_time = Some(timestamp(now()));
        Ok(())
    }
}

pub struct DatastoreService(pub Arc<Npln>);

#[tonic::async_trait]
impl pb::datastore_server::Datastore for DatastoreService {
    async fn create_content(&self, request: Request<pb::CreateContentRequest>) -> Reply<Content> {
        let caller = Caller::of(&self.0, &request)?;
        let r = request.into_inner();
        let content = self
            .0
            .create_content(&caller, &r.parent, r.content.unwrap_or_default())?;
        self.0.emit(Event::Store(STORE));
        ok(content)
    }

    async fn get_content(&self, request: Request<pb::GetContentRequest>) -> Reply<Content> {
        let caller = Caller::of(&self.0, &request)?;
        let name = caller.resolve(&request.get_ref().name);
        let state = self.0.state();
        state
            .hydro
            .by_name
            .get(&name)
            .cloned()
            .map(tonic::Response::new)
            .ok_or_else(|| Status::not_found("content not found"))
    }

    async fn delete_content(&self, request: Request<pb::DeleteContentRequest>) -> Reply<()> {
        let caller = Caller::of(&self.0, &request)?;
        self.0.delete_content(&caller, request.get_ref())?;
        self.0.emit(Event::Store(STORE));
        ok(())
    }

    async fn search_content(
        &self,
        request: Request<pb::SearchContentRequest>,
    ) -> Reply<pb::SearchContentResponse> {
        let caller = Caller::of(&self.0, &request)?;
        let r = request.into_inner();
        let user = (!r.user.is_empty()).then(|| user_id_of(&caller.resolve(&r.user)).to_string());
        let params: Vec<(i32, i64)> = r
            .params
            .iter()
            .flat_map(|p| p.fields.iter())
            .filter_map(|(k, v)| {
                Some((
                    k.parse().ok()?,
                    values::number(v.value_type.as_ref()?)? as i64,
                ))
            })
            .collect();
        let state = self.0.state();
        let found: Vec<Content> = state
            .hydro
            .by_name
            .values()
            .filter(|c| c.name.starts_with(&caller.tenant))
            .filter(|c| user.as_deref().is_none_or(|u| user_id_of(&c.user) == u))
            .filter(|c| {
                params
                    .iter()
                    .all(|(k, v)| c.attributes.get(k).map(|a| *a as i64) == Some(*v))
            })
            .cloned()
            .collect();
        drop(state);
        let (contents, next_page_token) = page(&found, r.page_size, &r.page_token);
        ok(pb::SearchContentResponse {
            contents,
            next_page_token,
        })
    }

    type TrackContentStream = Stream<pb::TrackContentResponse>;

    async fn track_content(
        &self,
        request: Request<pb::TrackContentRequest>,
    ) -> Reply<Self::TrackContentStream> {
        let caller = Caller::of(&self.0, &request)?;
        let targets: Vec<(String, String)> = request
            .into_inner()
            .targets
            .into_iter()
            .map(|(name, etag)| (caller.resolve(&name), etag))
            .collect();
        let npln = self.0.clone();
        let mut events = npln.subscribe();
        ok(stream(move |tx| async move {
            let mut seen: Vec<String> = targets.iter().map(|(_, etag)| etag.clone()).collect();
            loop {
                let now: Vec<String> = {
                    let state = npln.state();
                    targets
                        .iter()
                        .map(|(name, _)| {
                            state
                                .hydro
                                .by_name
                                .get(name)
                                .map(|c| c.etag.clone())
                                .unwrap_or_default()
                        })
                        .collect()
                };
                if now != seen {
                    seen = now;
                    if tx.send(Ok(pb::TrackContentResponse {})).await.is_err() {
                        return;
                    }
                }
                loop {
                    match next_event(&mut events, KEEP_ALIVE).await {
                        Some(Event::Store(STORE)) => break,
                        Some(_) => continue,
                        None if tx.is_closed() => return,
                        None => continue,
                    }
                }
            }
        }))
    }

    async fn transform_content(
        &self,
        request: Request<pb::TransformContentRequest>,
    ) -> Reply<pb::TransformContentResponse> {
        let caller = Caller::of(&self.0, &request)?;
        let status = rpc_status(self.0.transform_content(&caller, request.get_ref()));
        self.0.emit(Event::Store(STORE));
        ok(pb::TransformContentResponse {
            status: Some(status),
        })
    }

    async fn batch_create_content(
        &self,
        request: Request<pb::BatchCreateContentRequest>,
    ) -> Reply<pb::BatchCreateContentResponse> {
        let caller = Caller::of(&self.0, &request)?;
        let r = request.into_inner();
        let mut contents = Vec::new();
        for c in r.requests {
            let parent = if c.parent.is_empty() {
                r.parent.clone()
            } else {
                c.parent
            };
            contents.push(self.0.create_content(
                &caller,
                &parent,
                c.content.unwrap_or_default(),
            )?);
        }
        self.0.emit(Event::Store(STORE));
        ok(pb::BatchCreateContentResponse { contents })
    }

    async fn batch_delete_content(
        &self,
        request: Request<pb::BatchDeleteContentRequest>,
    ) -> Reply<()> {
        let caller = Caller::of(&self.0, &request)?;
        for d in &request.get_ref().requests {
            self.0.delete_content(&caller, d)?;
        }
        self.0.emit(Event::Store(STORE));
        ok(())
    }

    async fn bulk_delete_content(
        &self,
        request: Request<pb::BulkDeleteContentRequest>,
    ) -> Reply<pb::BulkDeleteContentResponse> {
        let caller = Caller::of(&self.0, &request)?;
        let status = request
            .get_ref()
            .requests
            .iter()
            .map(|d| rpc_status(self.0.delete_content(&caller, d)))
            .collect();
        self.0.emit(Event::Store(STORE));
        ok(pb::BulkDeleteContentResponse { status })
    }

    async fn batch_transform_content(
        &self,
        request: Request<pb::BatchTransformContentRequest>,
    ) -> Reply<pb::BatchTransformContentResponse> {
        let caller = Caller::of(&self.0, &request)?;
        let responses = request
            .get_ref()
            .requests
            .iter()
            .flat_map(|batch| batch.requests.iter())
            .map(|_| pb::TransformContentResponse {
                status: Some(rpc_status(Err(Status::unimplemented(
                    "nested batch transform",
                )))),
            })
            .collect();
        drop(caller);
        ok(pb::BatchTransformContentResponse { responses })
    }

    async fn bulk_transform_content(
        &self,
        request: Request<pb::BulkTransformContentRequest>,
    ) -> Reply<pb::BulkTransformContentResponse> {
        let caller = Caller::of(&self.0, &request)?;
        let status = request
            .get_ref()
            .requests
            .iter()
            .map(|t| rpc_status(self.0.transform_content(&caller, t)))
            .collect();
        self.0.emit(Event::Store(STORE));
        ok(pb::BulkTransformContentResponse { status })
    }
}
