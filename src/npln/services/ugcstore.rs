use std::cmp::Ordering;
use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;
use std::time::SystemTime;

use tokio_stream::StreamExt;
use tonic::{Request, Status, Streaming};

use super::super::call::{Caller, code_in, fresh_code, new_id};
use super::super::proto::nn::npln::common::value::ValueType;
use super::super::proto::nn::npln::common::{MapValue, Value};
use super::super::proto::nn::npln::ugcstore::v1::{
    self as pb, Document, DocumentShortAlias, field_transform, precondition,
    structured_query as query, write_operation,
};
use super::super::{Npln, now, timestamp, values};
use super::{Reply, Stream, ok, stream};

pub struct Attachment {
    pub mime: String,
    pub body: Vec<u8>,
}

#[derive(Default)]
pub struct Store {
    pub documents: BTreeMap<String, (MapValue, SystemTime, SystemTime)>,
    pub attachments: HashMap<String, Attachment>,
    pub links: HashMap<String, String>,
    pub uploads: HashMap<String, Option<Attachment>>,
    pub aliases: HashMap<String, DocumentShortAlias>,
    pub reports: Vec<pb::Report>,
}

impl Store {
    fn alias(&self, name: &str) -> Option<&DocumentShortAlias> {
        self.aliases.get(&code_in(name))
    }
}

impl crate::blocks::Documents for Store {
    fn read(&self, name: &str) -> Option<Document> {
        self.documents.get(name).map(|entry| document(name, entry))
    }

    fn write(&mut self, name: &str, fields: MapValue) -> Document {
        let time = now();
        let made = self.documents.get(name).map_or(time, |held| held.1);
        let entry = (fields, made, time);
        let written = document(name, &entry);
        self.documents.insert(name.to_string(), entry);
        written
    }

    fn under(&self, folder: &str) -> Vec<Document> {
        let prefix = format!("{folder}/");
        let from = self.documents.range(prefix.clone()..);
        from.take_while(|(name, _)| name.starts_with(&prefix))
            .map(|(name, entry)| document(name, entry))
            .collect()
    }
}

pub const ATTACHMENT_PATH: &str = "/npln-ugc/";

fn document(name: &str, entry: &(MapValue, SystemTime, SystemTime)) -> Document {
    Document {
        name: name.to_string(),
        fields: Some(entry.0.clone()),
        create_time: Some(timestamp(entry.1)),
        update_time: Some(timestamp(entry.2)),
    }
}

fn field<'a>(fields: &'a MapValue, path: &str) -> Option<&'a ValueType> {
    let mut current = fields;
    let parts: Vec<&str> = path.split('.').map(|p| p.trim_matches('`')).collect();
    for (i, part) in parts.iter().enumerate() {
        let value = current.fields.get(*part)?.value_type.as_ref()?;
        if i + 1 == parts.len() {
            return Some(value);
        }
        match value {
            ValueType::MapValue(m) => current = m,
            _ => return None,
        }
    }
    None
}

fn holds(fields: &MapValue, filter: Option<&query::Filter>) -> bool {
    use query::field_filter::Operator as Op;
    let Some(filter) = filter.and_then(|f| f.filter_type.as_ref()) else {
        return true;
    };
    match filter {
        query::filter::FilterType::CompositeFilter(c) => {
            c.filters.iter().all(|f| holds(fields, Some(f)))
        }
        query::filter::FilterType::FieldFilter(f) => {
            let have = field(
                fields,
                f.field
                    .as_ref()
                    .map(|r| r.field_path.as_str())
                    .unwrap_or_default(),
            );
            let want = f.value.as_ref().and_then(|v| v.value_type.as_ref());
            let list = |v: Option<&ValueType>| match v {
                Some(ValueType::ArrayValue(a)) => a
                    .values
                    .iter()
                    .filter_map(|v| v.value_type.clone())
                    .collect(),
                _ => Vec::new(),
            };
            let cmp = || have.zip(want).and_then(|(h, w)| values::order(h, w));
            match Op::try_from(f.op).unwrap_or(Op::Unspecified) {
                Op::LessThan => cmp() == Some(Ordering::Less),
                Op::LessThanOrEqual => matches!(cmp(), Some(Ordering::Less | Ordering::Equal)),
                Op::GreaterThan => cmp() == Some(Ordering::Greater),
                Op::GreaterThanOrEqual => {
                    matches!(cmp(), Some(Ordering::Greater | Ordering::Equal))
                }
                Op::Equal => have == want,
                Op::NotEqual => have != want,
                Op::ArrayContains => want.is_some_and(|w| list(have).contains(w)),
                Op::In => have.is_some_and(|h| list(want).contains(h)),
                Op::ArrayContainsAny => list(have).iter().any(|h| list(want).contains(h)),
                Op::NotIn => have.is_none_or(|h| !list(want).contains(h)),
                Op::Unspecified => true,
            }
        }
        query::filter::FilterType::UnaryFilter(u) => {
            let path = match &u.operand_type {
                Some(query::unary_filter::OperandType::Field(f)) => f.field_path.as_str(),
                None => "",
            };
            let have = field(fields, path);
            match query::unary_filter::Operator::try_from(u.op)
                .unwrap_or(query::unary_filter::Operator::Unspecified)
            {
                query::unary_filter::Operator::IsNan => {
                    matches!(have, Some(ValueType::DoubleValue(d)) if d.is_nan())
                }
                query::unary_filter::Operator::IsNull => {
                    matches!(have, None | Some(ValueType::NullValue(_)))
                }
                query::unary_filter::Operator::Unspecified => true,
            }
        }
    }
}

impl Npln {
    pub fn attachment(&self, token: &str) -> Option<(String, Vec<u8>)> {
        let state = self.state();
        let name = state.ugc.links.get(token)?;
        state
            .ugc
            .attachments
            .get(name)
            .map(|a| (a.mime.clone(), a.body.clone()))
    }

    pub fn upload(&self, token: &str, mime: &str, body: Vec<u8>) -> bool {
        let mut state = self.state();
        match state.ugc.uploads.get_mut(token) {
            Some(slot) => {
                *slot = Some(Attachment {
                    mime: mime.to_string(),
                    body,
                });
                true
            }
            None => false,
        }
    }

    fn link(&self, path: &str) -> String {
        format!("https://ugc.npln.srv.nintendo.net{ATTACHMENT_PATH}{path}")
    }

    fn run_query(&self, caller: &Caller, parent: &str, q: &pb::StructuredQuery) -> Vec<Document> {
        let parent = caller.resolve(parent);
        let state = self.state();
        let mut found: Vec<Document> = state
            .ugc
            .documents
            .iter()
            .filter(|(name, _)| {
                let Some(rest) = name.strip_prefix(&format!("{}/", parent.trim_end_matches('/')))
                else {
                    return false;
                };
                let parts: Vec<&str> = rest.split('/').collect();
                q.from.is_empty()
                    || q.from.iter().any(|f| {
                        let collection = parts.len().checked_sub(2).map(|i| parts[i]);
                        collection == Some(f.collection_id.as_str())
                            && (f.all_descendants || parts.len() == 2)
                    })
            })
            .filter(|(_, entry)| holds(&entry.0, q.r#where.as_ref()))
            .map(|(name, entry)| document(name, entry))
            .collect();
        found.sort_by(|a, b| {
            for order in &q.order_by {
                let path = order
                    .field
                    .as_ref()
                    .map(|f| f.field_path.as_str())
                    .unwrap_or_default();
                let (x, y) = (
                    a.fields.as_ref().and_then(|f| field(f, path)),
                    b.fields.as_ref().and_then(|f| field(f, path)),
                );
                let mut o = match (x, y) {
                    (Some(x), Some(y)) => values::order(x, y).unwrap_or(Ordering::Equal),
                    (None, Some(_)) => Ordering::Less,
                    (Some(_), None) => Ordering::Greater,
                    (None, None) => Ordering::Equal,
                };
                if order.direction == query::order::Direction::Descending as i32 {
                    o = o.reverse();
                }
                if o != Ordering::Equal {
                    return o;
                }
            }
            a.name.cmp(&b.name)
        });
        let skip = q.offset.max(0) as usize;
        let take = q
            .limit
            .filter(|l| *l > 0)
            .map(|l| l as usize)
            .unwrap_or(usize::MAX);
        let mut out: Vec<Document> = found.into_iter().skip(skip).take(take).collect();
        if let Some(select) = &q.select
            && !select.fields.is_empty()
        {
            for d in &mut out {
                if let Some(fields) = &mut d.fields {
                    fields.fields.retain(|k, _| {
                        select.fields.iter().any(|f| {
                            f.field_path.trim_matches('`') == k || f.field_path == "__name__"
                        })
                    });
                }
            }
        }
        out
    }

    fn commit_ugc(
        &self,
        caller: &Caller,
        operations: &[pb::WriteOperation],
    ) -> Result<Vec<pb::WriteResult>, Status> {
        let time = now();
        let mut state = self.state();
        let store = &mut state.ugc;
        let mut results = Vec::new();
        for op in operations {
            let mut transform_results = Vec::new();
            match &op.operation_type {
                Some(write_operation::OperationType::UpdateDocument(u)) => {
                    let doc = u.document.clone().unwrap_or_default();
                    let name = caller.resolve(&doc.name);
                    check(
                        store.documents.get(&name).map(|e| e.2),
                        u.current_document.as_ref(),
                    )?;
                    let entry =
                        store
                            .documents
                            .entry(name)
                            .or_insert((MapValue::default(), time, time));
                    let new = doc.fields.unwrap_or_default();
                    match u.update_mask.as_ref().filter(|m| !m.paths.is_empty()) {
                        Some(mask) => {
                            for p in &mask.paths {
                                let key = p.trim_matches('`');
                                match new.fields.get(key) {
                                    Some(v) => entry.0.fields.insert(key.to_string(), v.clone()),
                                    None => entry.0.fields.remove(key),
                                };
                            }
                        }
                        None => entry.0 = new,
                    }
                    entry.2 = time;
                }
                Some(write_operation::OperationType::DeleteDocument(d)) => {
                    let name = caller.resolve(&d.name);
                    check(
                        store.documents.get(&name).map(|e| e.2),
                        d.current_document.as_ref(),
                    )?;
                    store.documents.remove(&name);
                    store.attachments.remove(&name);
                    store.aliases.retain(|_, alias| alias.document != name);
                }
                Some(write_operation::OperationType::TransformDocument(t)) => {
                    let name = caller.resolve(&t.name);
                    let entry =
                        store
                            .documents
                            .entry(name)
                            .or_insert((MapValue::default(), time, time));
                    for transform in &t.field_transforms {
                        let key = transform.field_path.trim_matches('`').to_string();
                        let current = entry.0.fields.get(&key).and_then(|v| v.value_type.clone());
                        let value = match &transform.transform_type {
                            Some(field_transform::TransformType::SetServerValue(_)) => {
                                Some(values::time(time))
                            }
                            Some(field_transform::TransformType::Increment(v))
                            | Some(field_transform::TransformType::BufferedIncrement(v)) => {
                                v.value_type.as_ref().map(|v| Value {
                                    value_type: Some(values::add(current.as_ref(), v)),
                                })
                            }
                            Some(field_transform::TransformType::Maximum(v))
                            | Some(field_transform::TransformType::Minimum(v)) => {
                                let max = matches!(
                                    transform.transform_type,
                                    Some(field_transform::TransformType::Maximum(_))
                                );
                                match (&current, &v.value_type) {
                                    (Some(c), Some(n))
                                        if !values::order(n, c).is_some_and(|o| {
                                            if max { o.is_gt() } else { o.is_lt() }
                                        }) =>
                                    {
                                        Some(Value {
                                            value_type: Some(c.clone()),
                                        })
                                    }
                                    _ => Some(v.clone()),
                                }
                            }
                            None => None,
                        };
                        if let Some(value) = value {
                            transform_results.push(value.clone());
                            entry.0.fields.insert(key, value);
                        }
                    }
                    for transform in &t.buffered_field_transforms {
                        let key = transform.field_path.trim_matches('`').to_string();
                        let current = entry.0.fields.get(&key).and_then(|v| v.value_type.clone());
                        if let Some(pb::buffered_field_transform::TransformType::Increment(v)) =
                            &transform.transform_type
                            && let Some(v) = &v.value_type
                        {
                            entry.0.fields.insert(
                                key,
                                Value {
                                    value_type: Some(values::add(current.as_ref(), v)),
                                },
                            );
                        }
                    }
                    entry.2 = time;
                }
                Some(write_operation::OperationType::SetAttachment(a)) => {
                    let name = caller.resolve(&a.parent);
                    if let Some(pb::set_attachment_request::Precondition::Exists(exists)) =
                        a.precondition
                        && exists != store.attachments.contains_key(&name)
                    {
                        return Err(Status::failed_precondition(
                            "attachment precondition failed",
                        ));
                    }
                    store.attachments.insert(
                        name,
                        Attachment {
                            mime: a.mime_type.clone(),
                            body: a.body.clone(),
                        },
                    );
                }
                Some(write_operation::OperationType::UnsetAttachment(a)) => {
                    store.attachments.remove(&caller.resolve(&a.parent));
                }
                Some(write_operation::OperationType::ImportAttachment(a)) => {
                    let token = a.uri.rsplit('/').next().unwrap_or_default().to_string();
                    let upload = store
                        .uploads
                        .remove(&token)
                        .flatten()
                        .ok_or_else(|| Status::not_found("nothing was uploaded to this uri"))?;
                    let mime = if a.mime_type.is_empty() {
                        upload.mime
                    } else {
                        a.mime_type.clone()
                    };
                    store.attachments.insert(
                        caller.resolve(&a.parent),
                        Attachment {
                            mime,
                            body: upload.body,
                        },
                    );
                }
                None => continue,
            }
            results.push(pb::WriteResult {
                update_time: Some(timestamp(time)),
                transform_results,
            });
        }
        Ok(results)
    }

    fn attachment_uri(&self, caller: &Caller, parent: &str) -> Option<String> {
        let name = caller.resolve(parent);
        let mut state = self.state();
        if !state.ugc.attachments.contains_key(&name) {
            return None;
        }
        let token = new_id();
        state.ugc.links.insert(token.clone(), name);
        drop(state);
        Some(self.link(&token))
    }
}

fn check(updated: Option<SystemTime>, condition: Option<&pb::Precondition>) -> Result<(), Status> {
    match condition.and_then(|c| c.condition_type.as_ref()) {
        Some(precondition::ConditionType::Exists(true)) if updated.is_none() => {
            Err(Status::not_found("document does not exist"))
        }
        Some(precondition::ConditionType::Exists(false)) if updated.is_some() => {
            Err(Status::already_exists("document exists"))
        }
        Some(precondition::ConditionType::UpdateTime(t)) if updated.map(timestamp) != Some(*t) => {
            Err(Status::failed_precondition("document changed"))
        }
        _ => Ok(()),
    }
}

pub struct UgcstoreService(pub Arc<Npln>);

#[tonic::async_trait]
impl pb::ugcstore_server::Ugcstore for UgcstoreService {
    async fn get_document(&self, request: Request<pb::GetDocumentRequest>) -> Reply<Document> {
        let caller = Caller::of(&self.0, &request)?;
        let name = caller.resolve(&request.get_ref().name);
        let state = self.0.state();
        state
            .ugc
            .documents
            .get(&name)
            .map(|e| tonic::Response::new(document(&name, e)))
            .ok_or_else(|| Status::not_found("document not found"))
    }

    type BulkGetDocumentsStream = Stream<pb::BulkGetDocumentsResponse>;

    async fn bulk_get_documents(
        &self,
        request: Request<pb::BulkGetDocumentsRequest>,
    ) -> Reply<Self::BulkGetDocumentsStream> {
        let caller = Caller::of(&self.0, &request)?;
        let replies: Vec<pb::BulkGetDocumentsResponse> = {
            let state = self.0.state();
            request
                .get_ref()
                .names
                .iter()
                .map(|n| {
                    let name = caller.resolve(n);
                    let result = match state.ugc.documents.get(&name) {
                        Some(e) => {
                            pb::bulk_get_documents_response::Result::Found(document(&name, e))
                        }
                        None => pb::bulk_get_documents_response::Result::Missing(name),
                    };
                    pb::BulkGetDocumentsResponse {
                        result: Some(result),
                        read_time: Some(timestamp(now())),
                    }
                })
                .collect()
        };
        ok(stream(move |tx| async move {
            for reply in replies {
                if tx.send(Ok(reply)).await.is_err() {
                    return;
                }
            }
        }))
    }

    type RunQueryStream = Stream<pb::RunQueryResponse>;

    async fn run_query(
        &self,
        request: Request<pb::RunQueryRequest>,
    ) -> Reply<Self::RunQueryStream> {
        let caller = Caller::of(&self.0, &request)?;
        let r = request.get_ref();
        let documents = match &r.query_type {
            Some(pb::run_query_request::QueryType::StructuredQuery(q)) => {
                self.0.run_query(&caller, &r.parent, q)
            }
            None => Vec::new(),
        };
        ok(stream(move |tx| async move {
            if documents.is_empty() {
                let _ = tx
                    .send(Ok(pb::RunQueryResponse {
                        document: None,
                        read_time: Some(timestamp(now())),
                        skipped_results: 0,
                    }))
                    .await;
            }
            for d in documents {
                if tx
                    .send(Ok(pb::RunQueryResponse {
                        document: Some(d),
                        read_time: Some(timestamp(now())),
                        skipped_results: 0,
                    }))
                    .await
                    .is_err()
                {
                    return;
                }
            }
        }))
    }

    async fn commit_documents(
        &self,
        request: Request<pb::CommitDocumentsRequest>,
    ) -> Reply<pb::CommitDocumentsResponse> {
        let caller = Caller::of(&self.0, &request)?;
        caller.user_id()?;
        let write_results = self
            .0
            .commit_ugc(&caller, &request.get_ref().write_operations)?;
        self.0.keep_ugc(&caller);
        ok(pb::CommitDocumentsResponse {
            write_results,
            commit_time: Some(timestamp(now())),
        })
    }

    async fn issue_attachment_uri(
        &self,
        request: Request<pb::IssueAttachmentUriRequest>,
    ) -> Reply<pb::IssueAttachmentUriResponse> {
        let caller = Caller::of(&self.0, &request)?;
        let uri = self
            .0
            .attachment_uri(&caller, &request.get_ref().parent)
            .ok_or_else(|| Status::not_found("no attachment"))?;
        ok(pb::IssueAttachmentUriResponse { uri })
    }

    type BulkIssueAttachmentUriStream = Stream<pb::IssueAttachmentUriResponse>;

    async fn bulk_issue_attachment_uri(
        &self,
        request: Request<Streaming<pb::IssueAttachmentUriRequest>>,
    ) -> Reply<Self::BulkIssueAttachmentUriStream> {
        let caller = Caller::of(&self.0, &request)?;
        let mut inbound = request.into_inner();
        let npln = self.0.clone();
        ok(stream(move |tx| async move {
            while let Some(Ok(r)) = inbound.next().await {
                let reply = npln
                    .attachment_uri(&caller, &r.parent)
                    .map(|uri| pb::IssueAttachmentUriResponse { uri })
                    .ok_or_else(|| Status::not_found("no attachment"));
                if tx.send(reply).await.is_err() {
                    return;
                }
            }
        }))
    }

    async fn issue_upload_uri(
        &self,
        request: Request<pb::IssueUploadUriRequest>,
    ) -> Reply<pb::IssueUploadUriResponse> {
        Caller::of(&self.0, &request)?.user_id()?;
        let token = new_id();
        self.0.state().ugc.uploads.insert(token.clone(), None);
        ok(pb::IssueUploadUriResponse {
            uri: self.0.link(&format!("upload/{token}")),
        })
    }

    async fn create_document_short_alias(
        &self,
        request: Request<pb::CreateDocumentShortAliasRequest>,
    ) -> Reply<DocumentShortAlias> {
        let caller = Caller::of(&self.0, &request)?;
        let r = request.into_inner();
        let mut alias = r.document_short_alias.unwrap_or_default();
        alias.document = caller.resolve(&alias.document);
        let parent = match r.parent.trim_matches('/') {
            "" => caller.tenant.clone(),
            parent => caller.resolve(parent),
        };
        let alias = {
            let aliases = &mut self.0.state().ugc.aliases;
            let known = aliases.values().find(|a| a.document == alias.document);
            match known.cloned() {
                Some(known) => known,
                None => {
                    let code = fresh_code(&alias.name, |code| aliases.contains_key(code));
                    alias.name = format!("{parent}/documentShortAliases/{code}");
                    aliases.insert(code, alias.clone());
                    alias
                }
            }
        };
        self.0.keep_ugc(&caller);
        ok(alias)
    }

    async fn get_document_short_alias(
        &self,
        request: Request<pb::GetDocumentShortAliasRequest>,
    ) -> Reply<DocumentShortAlias> {
        Caller::of(&self.0, &request)?;
        self.0
            .state()
            .ugc
            .alias(&request.get_ref().name)
            .cloned()
            .map(tonic::Response::new)
            .ok_or_else(|| Status::not_found("alias not found"))
    }

    async fn bulk_get_document_short_aliases(
        &self,
        request: Request<pb::BulkGetDocumentShortAliasesRequest>,
    ) -> Reply<pb::BulkGetDocumentShortAliasesResponse> {
        Caller::of(&self.0, &request)?;
        let state = self.0.state();
        let results = request
            .get_ref()
            .requests
            .iter()
            .map(|r| pb::BulkGetDocumentShortAliasesResult {
                result: Some(match state.ugc.alias(&r.name) {
                    Some(a) => pb::bulk_get_document_short_aliases_result::Result::Found(a.clone()),
                    None => {
                        pb::bulk_get_document_short_aliases_result::Result::Missing(r.name.clone())
                    }
                }),
            })
            .collect();
        ok(pb::BulkGetDocumentShortAliasesResponse { results })
    }
}

pub struct ScreeningService(pub Arc<Npln>);

#[tonic::async_trait]
impl pb::screening_server::Screening for ScreeningService {
    async fn create_report(&self, request: Request<pb::CreateReportRequest>) -> Reply<pb::Report> {
        let caller = Caller::of(&self.0, &request)?;
        let r = request.into_inner();
        let mut report = r.report.unwrap_or_default();
        report.name = format!(
            "{}/reports/{}",
            caller.resolve(&r.parent).trim_end_matches('/'),
            new_id()
        );
        report.create_time = Some(timestamp(now()));
        self.0.state().ugc.reports.push(report.clone());
        ok(report)
    }

    async fn issue_upload_uri(
        &self,
        request: Request<pb::IssueUploadUriRequest>,
    ) -> Reply<pb::IssueUploadUriResponse> {
        Caller::of(&self.0, &request)?.user_id()?;
        let token = new_id();
        self.0.state().ugc.uploads.insert(token.clone(), None);
        ok(pb::IssueUploadUriResponse {
            uri: self.0.link(&format!("upload/{token}")),
        })
    }
}
