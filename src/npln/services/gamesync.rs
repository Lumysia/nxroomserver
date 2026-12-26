mod referee;

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use log::{debug, info};
use prost::Message;
use serde_json::json;
use tokio_stream::StreamExt;
use tonic::{Request, Status, Streaming};

use super::super::call::{Caller, last, page};
use super::super::proto::nn::npln::common::value::ValueType;
use super::super::proto::nn::npln::common::{MapValue, Value};
use super::super::proto::nn::npln::gamesync::v1::{
    self as pb, Document, DocumentChange, ReadResult, TargetChange, WriteOperation, WriteResult,
    document_change, field_transform, keep_user_session_request as ask,
    keep_user_session_response as answer, precondition, read_result, target, target_change,
    write_operation, write_result,
};
use super::super::{Event, Npln, State, duration, now, timestamp, unix, values};
use super::auth::TOKEN_LIFE;
use super::{Reply, Stream, ok, stream};
pub use referee::Outcome;

pub struct Member {
    pub uid: String,
    pub gsid: String,
    pub rank: i64,
    pub team: String,
    pub attributes: Option<MapValue>,
}

#[derive(Clone)]
pub struct Doc {
    pub fields: MapValue,
    pub created: SystemTime,
    pub updated: SystemTime,
    pub version: u64,
}

#[derive(Default)]
pub struct Store {
    pub members: HashMap<String, Member>,
    pub docs: HashMap<String, BTreeMap<String, Doc>>,
    pub deferments: HashMap<String, BTreeMap<String, Vec<WriteOperation>>>,
    pub globals: HashMap<(String, String), Value>,
    pub transactions: HashSet<Vec<u8>>,
    pub battles: HashMap<String, BTreeMap<String, referee::Battle>>,
    pub version: u64,
}

impl Store {
    pub fn ranked(&self, gsid: &str) -> Vec<(&String, &Member)> {
        let mut list: Vec<_> = self
            .members
            .iter()
            .filter(|(_, m)| m.gsid == gsid)
            .collect();
        list.sort_by_key(|(_, m)| m.rank);
        list
    }
}

pub fn member_of_name(name: &str) -> Option<&str> {
    let segment = last(name);
    (segment.len() >= 8 && segment.contains('-')).then_some(segment)
}

const SETTINGS: &str = "/__gs/m";

fn target_of(op: &WriteOperation) -> Option<&str> {
    match op.operation_type.as_ref()? {
        write_operation::OperationType::UpdateDocument(u) => u.document.as_ref().map(|d| &*d.name),
        write_operation::OperationType::MergeDocument(m) => m.document.as_ref().map(|d| &*d.name),
        write_operation::OperationType::TransformDocument(t) => Some(&t.name),
        write_operation::OperationType::DeleteDocument(d) => Some(&d.name),
    }
}

fn path(field: &str) -> Vec<String> {
    field
        .split('.')
        .map(|s| s.trim_matches('`').to_string())
        .filter(|s| !s.is_empty())
        .collect()
}

fn get_path<'a>(map: &'a MapValue, path: &[String]) -> Option<&'a Value> {
    let (first, rest) = path.split_first()?;
    let value = map.fields.get(first)?;
    if rest.is_empty() {
        return Some(value);
    }
    match &value.value_type {
        Some(ValueType::MapValue(inner)) => get_path(inner, rest),
        _ => None,
    }
}

fn set_path(map: &mut MapValue, path: &[String], value: Option<Value>) {
    let Some((first, rest)) = path.split_first() else {
        return;
    };
    if rest.is_empty() {
        match value {
            Some(v) => map.fields.insert(first.clone(), v),
            None => map.fields.remove(first),
        };
        return;
    }
    let entry = map
        .fields
        .entry(first.clone())
        .or_insert_with(|| values::map(HashMap::new()));
    if !matches!(entry.value_type, Some(ValueType::MapValue(_))) {
        *entry = values::map(HashMap::new());
    }
    if let Some(ValueType::MapValue(inner)) = &mut entry.value_type {
        set_path(inner, rest, value);
    }
}

fn deep_merge(base: &mut MapValue, update: &MapValue) {
    for (k, v) in &update.fields {
        match (
            base.fields.get_mut(k).and_then(|b| b.value_type.as_mut()),
            &v.value_type,
        ) {
            (Some(ValueType::MapValue(b)), Some(ValueType::MapValue(u))) => deep_merge(b, u),
            _ => {
                base.fields.insert(k.clone(), v.clone());
            }
        }
    }
}

fn digest(map: &MapValue) -> u64 {
    let mut keys: Vec<_> = map.fields.iter().collect();
    keys.sort_by(|a, b| a.0.cmp(b.0));
    let mut h = DefaultHasher::new();
    for (k, v) in keys {
        k.hash(&mut h);
        v.encode_to_vec().hash(&mut h);
    }
    h.finish()
}

impl Npln {
    fn config_label(&self, tenant: &str, state: &State, gsid: &str) -> String {
        if let Some(name) = &self.title_for(tenant).config_name {
            return name.clone();
        }
        let room = state.sessions.rooms.get(gsid);
        room.and_then(|r| {
            values::get_str(r.session.properties.as_ref(), "_BaseConfigName").map(str::to_string)
        })
        .or_else(|| room.map(|r| last(&r.config).to_string()))
        .unwrap_or_default()
    }

    fn member_fields(state: &State, uss: &str) -> MapValue {
        let m = state.gamesync.members.get(uss);
        let rank = m.map(|m| m.rank).unwrap_or(1);
        let mut attributes = HashMap::new();
        if let Some(a) = m.and_then(|m| m.attributes.clone()) {
            attributes = a.fields;
        }
        values::fields([
            (
                "uid",
                values::string(m.map(|m| m.uid.clone()).unwrap_or_default()),
            ),
            ("ussid", values::integer(rank)),
            ("ucsid", values::integer(rank)),
            ("upcsid", values::integer(rank)),
            ("pgn", values::string("All")),
            ("st", values::integer(2)),
            (
                "tn",
                values::string(m.map(|m| m.team.clone()).unwrap_or_default()),
            ),
            ("att", values::map(attributes)),
            ("ltc", values::map(HashMap::new())),
        ])
    }

    fn room_fields(&self, tenant: &str, state: &State, gsid: &str, part: &str) -> Option<MapValue> {
        let room = state.sessions.rooms.get(gsid);
        let max = room
            .map(|r| r.session.max_participant_count)
            .unwrap_or(super::matchmaking::DEFAULT_CAPACITY) as i64;
        let password = room.map(|r| r.session.password.clone()).unwrap_or_default();
        let properties = room.and_then(|r| r.properties()).unwrap_or_default();
        let public = room.map(|r| r.session.is_public).unwrap_or(true);
        let count = state.gamesync.ranked(gsid).len().max(1) as i64;
        let settings = |join_max: i64| {
            values::fields([
                (
                    "cp",
                    values::boolean(room.map(|r| r.session.can_participate).unwrap_or(true)),
                ),
                ("ip", values::boolean(public)),
                ("pw", values::string(password.clone())),
                ("ebf", values::boolean(false)),
                ("bfmin", values::integer(1)),
                ("bfmax", values::integer(join_max.max(1))),
                ("prp", values::map(properties.fields.clone())),
            ])
        };
        let address = || {
            vec![
                ("gsid", values::string(gsid)),
                ("addr", values::string(self.host.clone())),
                ("p", values::integer(self.port as i64)),
                (
                    "mcn",
                    values::string(self.config_label(tenant, state, gsid)),
                ),
                ("maxu", values::integer(max)),
            ]
        };
        let fields = match part {
            "stg" => {
                let mut f: MapValue = values::fields([]);
                for (k, v) in address() {
                    f.fields.insert(k.into(), v);
                }
                let ValueType::MapValue(rs) = values::map(settings(max).fields).value_type? else {
                    return None;
                };
                f.fields.insert(
                    "rs".into(),
                    Value {
                        value_type: Some(ValueType::MapValue(rs)),
                    },
                );
                f
            }
            "f" => {
                let mut f: MapValue = values::fields([]);
                for (k, v) in address() {
                    f.fields.insert(k.into(), v);
                }
                let key = aws_lc_rs::digest::digest(
                    &aws_lc_rs::digest::SHA256,
                    format!("gs-rs:{gsid}").as_bytes(),
                );
                f.fields
                    .insert("rs".into(), values::bytes(key.as_ref().to_vec()));
                f.fields.insert(
                    "tid".into(),
                    values::string(tenant.trim_start_matches("tenants/")),
                );
                f
            }
            "m" | "s" => settings(max - 3),
            "r" => values::fields([("ipc", values::integer(count)), ("dpc", values::integer(0))]),
            "n" => values::fields([
                ("etn", values::boolean(false)),
                ("ett", values::time(now() + Duration::from_secs(24 * 3600))),
            ]),
            "ck" => values::fields([("k", values::string(password))]),
            _ => return None,
        };
        Some(fields)
    }

    fn document(
        &self,
        tenant: &str,
        state: &State,
        gsid: &str,
        stream_uss: &str,
        name: &str,
    ) -> Option<Doc> {
        let stored = state
            .gamesync
            .docs
            .get(gsid)
            .and_then(|d| d.get(name))
            .cloned();
        let member = member_of_name(name)
            .filter(|u| state.gamesync.members.contains_key(*u))
            .unwrap_or(stream_uss);
        if let Some(head) = name.strip_suffix("/__gs/s") {
            let settings = format!("{head}{SETTINGS}");
            let mut doc = self.document(tenant, state, gsid, stream_uss, &settings)?;
            let own = stored.map(|d| d.fields.fields).unwrap_or_default();
            let member = Self::member_fields(state, member).fields;
            doc.fields.fields.extend(member.into_iter().chain(own));
            return Some(doc);
        }
        let is_member_doc = name.contains("/__pus/") || name.contains("/__us/");
        let synthetic = |fields: MapValue| Doc {
            fields,
            created: now(),
            updated: now(),
            version: 0,
        };
        if let Some(mut doc) = stored {
            if is_member_doc && let Some(m) = state.gamesync.members.get(member) {
                for (key, value) in Self::member_fields(state, member).fields {
                    doc.fields.fields.entry(key).or_insert(value);
                }
                for key in ["ussid", "ucsid", "upcsid"] {
                    doc.fields
                        .fields
                        .insert(key.into(), values::integer(m.rank));
                }
            }
            return Some(doc);
        }
        if name.contains("/__stu/") {
            let uid = state
                .gamesync
                .members
                .get(member)
                .map(|m| m.uid.clone())
                .unwrap_or_default();
            return Some(synthetic(values::fields([
                ("suid", values::string(uid)),
                ("susid", values::string(member)),
                ("sussid", values::integer(1)),
                ("suscid", values::integer(1)),
                ("pl", values::bytes(Vec::new())),
            ])));
        }
        if is_member_doc {
            if member_of_name(name).is_some()
                && !state.gamesync.members.contains_key(member_of_name(name)?)
            {
                return None;
            }
            return Some(synthetic(Self::member_fields(state, member)));
        }
        if name.contains("/__stg/") {
            return self.room_fields(tenant, state, gsid, "stg").map(synthetic);
        }
        if let Some(at) = name.find("/__gs/") {
            return self
                .room_fields(tenant, state, gsid, &name[at + 6..])
                .map(synthetic);
        }
        None
    }

    fn collection(&self, state: &State, gsid: &str, collection: &str) -> Vec<String> {
        let collection = collection.trim_end_matches('/');
        let mut names = Vec::new();
        if collection.ends_with("__us") || collection.ends_with("__pus") {
            names.extend(
                state
                    .gamesync
                    .ranked(gsid)
                    .into_iter()
                    .map(|(uss, _)| format!("{collection}/{uss}")),
            );
        }
        let prefix = format!("{collection}/");
        if let Some(docs) = state.gamesync.docs.get(gsid) {
            for name in docs.keys() {
                if let Some(rest) = name.strip_prefix(&prefix)
                    && !rest.contains('/')
                    && !names.contains(name)
                {
                    names.push(name.clone());
                }
            }
        }
        names
    }

    fn precondition_holds(
        doc: Option<&Doc>,
        condition: Option<&pb::Precondition>,
    ) -> Result<(), Status> {
        match condition.and_then(|c| c.condition_type.as_ref()) {
            Some(precondition::ConditionType::Exists(true)) if doc.is_none() => {
                Err(Status::not_found("document does not exist"))
            }
            Some(precondition::ConditionType::Exists(false)) if doc.is_some() => {
                Err(Status::already_exists("document exists"))
            }
            Some(precondition::ConditionType::UpdateTime(t))
                if doc.map(|d| timestamp(d.updated)) != Some(*t) =>
            {
                Err(Status::failed_precondition("document changed"))
            }
            _ => Ok(()),
        }
    }

    fn apply(
        &self,
        state: &mut State,
        at: (&str, &str, &str),
        operations: &[WriteOperation],
    ) -> Result<Vec<WriteResult>, Status> {
        let (tenant, gsid, uss) = at;
        let mut results = Vec::new();
        let time = now();
        for op in operations {
            let served =
                target_of(op).and_then(|name| self.document(tenant, state, gsid, uss, name));
            state.gamesync.version += 1;
            let version = state.gamesync.version;
            let docs = state.gamesync.docs.entry(gsid.to_string()).or_default();
            let result = match &op.operation_type {
                Some(write_operation::OperationType::UpdateDocument(u)) => {
                    let doc = u.document.clone().unwrap_or_default();
                    Self::precondition_holds(served.as_ref(), u.current_document.as_ref())?;
                    let entry = docs.entry(doc.name.clone()).or_insert(Doc {
                        fields: served.map(|d| d.fields).unwrap_or_default(),
                        created: time,
                        updated: time,
                        version,
                    });
                    let new = doc.fields.unwrap_or_default();
                    match u
                        .update_mask
                        .as_ref()
                        .filter(|m| !m.paths.is_empty() && !m.paths.iter().any(|p| p == "*"))
                    {
                        Some(mask) => {
                            for p in &mask.paths {
                                let p = path(p);
                                set_path(&mut entry.fields, &p, get_path(&new, &p).cloned());
                            }
                        }
                        None => entry.fields = new,
                    }
                    entry.updated = time;
                    entry.version = version;
                    write_result::ResultType::UpdateResult(pb::UpdateResult {})
                }
                Some(write_operation::OperationType::MergeDocument(m)) => {
                    let doc = m.document.clone().unwrap_or_default();
                    let entry = docs.entry(doc.name.clone()).or_insert(Doc {
                        fields: served.map(|d| d.fields).unwrap_or_default(),
                        created: time,
                        updated: time,
                        version,
                    });
                    deep_merge(&mut entry.fields, &doc.fields.unwrap_or_default());
                    entry.updated = time;
                    entry.version = version;
                    write_result::ResultType::UpdateResult(pb::UpdateResult {})
                }
                Some(write_operation::OperationType::TransformDocument(t)) => {
                    let mut out = Vec::new();
                    let mut fields = docs
                        .get(&t.name)
                        .map(|d| d.fields.clone())
                        .unwrap_or_default();
                    for transform in &t.field_transforms {
                        let p = path(&transform.field_path);
                        let current = get_path(&fields, &p).and_then(|v| v.value_type.clone());
                        let value = match &transform.transform_type {
                            Some(field_transform::TransformType::SetServerValue(_)) => {
                                Some(values::time(time))
                            }
                            Some(field_transform::TransformType::Increment(v)) => {
                                v.value_type.as_ref().map(|v| Value {
                                    value_type: Some(values::add(current.as_ref(), v)),
                                })
                            }
                            Some(field_transform::TransformType::Maximum(v))
                            | Some(field_transform::TransformType::Minimum(v)) => {
                                let want_max = matches!(
                                    transform.transform_type,
                                    Some(field_transform::TransformType::Maximum(_))
                                );
                                match (&current, &v.value_type) {
                                    (Some(c), Some(n)) => {
                                        let keep_new = values::order(n, c).is_some_and(|o| {
                                            if want_max { o.is_gt() } else { o.is_lt() }
                                        });
                                        Some(if keep_new {
                                            v.clone()
                                        } else {
                                            Value {
                                                value_type: Some(c.clone()),
                                            }
                                        })
                                    }
                                    _ => Some(v.clone()),
                                }
                            }
                            Some(field_transform::TransformType::LoadGlobalValue(key)) => state
                                .gamesync
                                .globals
                                .get(&(gsid.to_string(), key.clone()))
                                .cloned()
                                .or(Some(Value::default())),
                            Some(field_transform::TransformType::StoreGlobalValue(key)) => {
                                if let Some(c) = &current {
                                    state.gamesync.globals.insert(
                                        (gsid.to_string(), key.clone()),
                                        Value {
                                            value_type: Some(c.clone()),
                                        },
                                    );
                                }
                                current.clone().map(|c| Value {
                                    value_type: Some(c),
                                })
                            }
                            Some(field_transform::TransformType::ClearGlobalValue(key)) => {
                                state
                                    .gamesync
                                    .globals
                                    .remove(&(gsid.to_string(), key.clone()));
                                current.clone().map(|c| Value {
                                    value_type: Some(c),
                                })
                            }
                            None => None,
                        };
                        out.push(value.clone().unwrap_or_default());
                        set_path(&mut fields, &p, value);
                    }
                    let docs = state.gamesync.docs.entry(gsid.to_string()).or_default();
                    let entry = docs.entry(t.name.clone()).or_insert(Doc {
                        fields: MapValue::default(),
                        created: time,
                        updated: time,
                        version,
                    });
                    entry.fields = fields;
                    entry.updated = time;
                    entry.version = version;
                    write_result::ResultType::TransformResult(pb::TransformResult { results: out })
                }
                Some(write_operation::OperationType::DeleteDocument(d)) => {
                    Self::precondition_holds(served.as_ref(), d.current_document.as_ref())?;
                    docs.remove(&d.name);
                    write_result::ResultType::DeleteResult(pb::DeleteResult {})
                }
                None => continue,
            };
            results.push(WriteResult {
                result_type: Some(result),
            });
        }
        if let Some(room) = state.sessions.rooms.get_mut(gsid) {
            let before = room.session.can_participate;
            for op in operations {
                if let Some(write_operation::OperationType::UpdateDocument(
                    pb::UpdateDocumentRequest {
                        document: Some(d), ..
                    },
                ))
                | Some(write_operation::OperationType::MergeDocument(
                    pb::MergeDocumentRequest { document: Some(d) },
                )) = &op.operation_type
                {
                    if let Some(ValueType::MapValue(prp)) = d
                        .fields
                        .as_ref()
                        .and_then(|f| f.fields.get("prp"))
                        .and_then(|v| v.value_type.as_ref())
                    {
                        let mut properties = room.session.properties.clone().unwrap_or_default();
                        values::merge(&mut properties, prp);
                        room.session.properties = Some(properties);
                    }
                    if d.name.ends_with(SETTINGS)
                        && let Some(doc) = state
                            .gamesync
                            .docs
                            .get(gsid)
                            .and_then(|docs| docs.get(&d.name))
                    {
                        let written = |key: &str| {
                            doc.fields
                                .fields
                                .get(key)
                                .and_then(|v| v.value_type.as_ref())
                        };
                        if let Some(ValueType::BooleanValue(open)) = written("cp") {
                            room.session.can_participate = *open;
                        }
                        if let Some(ValueType::BooleanValue(public)) = written("ip") {
                            room.session.is_public = *public;
                        }
                        if let Some(ValueType::StringValue(word)) = written("pw") {
                            room.session.password = word.clone();
                        }
                    }
                }
            }
            state.sessions.journal.door(room, before);
        }
        Ok(results)
    }

    fn defer(state: &mut State, uss: &str, operations: &[pb::DefermentOperation]) {
        let list = state
            .gamesync
            .deferments
            .entry(uss.to_string())
            .or_default();
        for op in operations {
            match &op.operation_type {
                Some(pb::deferment_operation::OperationType::UpdateDeferment(u)) => {
                    if let Some(d) = &u.deferment {
                        list.insert(d.name.clone(), d.write_operations.clone());
                    }
                }
                Some(pb::deferment_operation::OperationType::DeleteDeferment(d)) => {
                    list.remove(&d.name);
                }
                None => {}
            }
        }
    }

    fn write(
        &self,
        caller: &Caller,
        operations: &[WriteOperation],
        deferments: &[pb::DefermentOperation],
    ) -> Result<Vec<WriteResult>, Status> {
        let (gsid, uss) = session_of(caller)?;
        let results = {
            let mut state = self.state();
            let at = (&*caller.tenant, &*gsid, &*uss);
            let results = self.apply(&mut state, at, operations);
            for name in operations.iter().filter_map(target_of) {
                self.referee_reads(&mut state, at, name);
            }
            if results.is_ok() {
                Self::defer(&mut state, &uss, deferments);
            }
            results
        };
        self.emit(Event::Document(gsid));
        results
    }

    fn leave_gamesync(&self, uss: &str) {
        let gone = {
            let mut state = self.state();
            let Some(member) = state.gamesync.members.remove(uss) else {
                return;
            };
            let deferred: Vec<WriteOperation> = state
                .gamesync
                .deferments
                .remove(uss)
                .into_iter()
                .flat_map(|d| d.into_values())
                .flatten()
                .collect();
            let _ = self.apply(&mut state, ("", &member.gsid, uss), &deferred);
            if let Some(docs) = state.gamesync.docs.get_mut(&member.gsid) {
                docs.retain(|name, _| {
                    member_of_name(name) != Some(uss) || name.contains("/__stu/")
                });
            }
            Self::referee_misses(&mut state, &member.gsid);
            state.sessions.leave(&member.gsid, &member.uid);
            member
        };
        info!("NPLN {} left game session {}", gone.uid, gone.gsid);
        self.emit(Event::Document(gone.gsid.clone()));
        self.emit(Event::Session(gone.gsid));
    }

    fn gamesync_token(&self, claims: &serde_json::Value) -> pb::Token {
        let now = unix(now());
        let mut claims = claims.clone();
        claims["iat"] = json!(now);
        claims["exp"] = json!(now + TOKEN_LIFE.as_secs() as i64);
        let user_session = format!(
            "userSessions/{}",
            claims["gamesync"]["usid"].as_str().unwrap_or_default()
        );
        let token = self.signer.sign(None, &claims);
        pb::Token {
            user_session,
            access_token: token.clone(),
            refresh_token: token,
            ttl: Some(duration(TOKEN_LIFE)),
        }
    }
}

fn session_of(caller: &Caller) -> Result<(String, String), Status> {
    let g = caller
        .gamesync()
        .ok_or_else(|| Status::unauthenticated("no gamesync token"))?;
    let gsid = g["gsid"].as_str().unwrap_or_default().to_string();
    let uss = g["usid"].as_str().unwrap_or_default().to_string();
    if gsid.is_empty() {
        return Err(Status::unauthenticated("gamesync token names no session"));
    }
    Ok((gsid, uss))
}

fn to_document(name: &str, doc: &Doc) -> Document {
    Document {
        name: name.to_string(),
        fields: Some(doc.fields.clone()),
        create_time: Some(timestamp(doc.created)),
        update_time: Some(timestamp(doc.updated)),
    }
}

enum Watch {
    Documents(Vec<String>),
    Collection(String),
}

pub struct GamesyncService(pub Arc<Npln>);

#[tonic::async_trait]
impl pb::gamesync_server::Gamesync for GamesyncService {
    async fn issue_token(
        &self,
        request: Request<pb::IssueTokenRequest>,
    ) -> Reply<pb::IssueTokenResponse> {
        let r = request.get_ref();
        let claims = self
            .0
            .signer
            .verify(&r.matchmaking_id_token, unix(now()))
            .filter(|c| c.get("gamesync").is_some())
            .ok_or_else(|| Status::unauthenticated("matchmaking id token not recognised"))?;
        let g = &claims["gamesync"];
        let uid = g["uid"].as_str().unwrap_or_default().to_string();
        let gsid = g["gsid"].as_str().unwrap_or_default().to_string();
        let uss = g["usid"]
            .as_str()
            .map(str::to_string)
            .filter(|u| !u.is_empty())
            .unwrap_or_else(|| last(&r.user_session).to_string());
        {
            let mut state = self.0.state();
            let order = state
                .sessions
                .rooms
                .get(&gsid)
                .and_then(|room| room.members.iter().position(|m| last(&m.name) == uss));
            let attributes = state
                .sessions
                .rooms
                .get(&gsid)
                .and_then(|room| room.members.iter().find(|m| last(&m.name) == uss))
                .and_then(|m| m.attributes.clone());
            let store = &mut state.gamesync;
            let abandoned: Vec<String> = store
                .members
                .iter()
                .filter(|(k, m)| **k != uss && m.uid == uid)
                .map(|(k, _)| k.clone())
                .collect();
            for old in abandoned {
                store.members.remove(&old);
            }
            let taken: BTreeSet<i64> = store
                .members
                .iter()
                .filter(|(k, m)| m.gsid == gsid && **k != uss)
                .map(|(_, m)| m.rank)
                .collect();
            let rank = store.members.get(&uss).map(|m| m.rank).unwrap_or_else(|| {
                let wanted = order.map(|i| i as i64 + 1).unwrap_or(1);
                (wanted..).find(|r| !taken.contains(r)).unwrap_or(wanted)
            });
            store.members.insert(
                uss.clone(),
                Member {
                    uid: uid.clone(),
                    gsid: gsid.clone(),
                    rank,
                    team: g["team"].as_str().unwrap_or_default().to_string(),
                    attributes,
                },
            );
            crate::npln::rpc::request(&uid, r);
            crate::npln::rpc::detail(|| format!("station={rank} session={gsid}"));
        }
        self.0.emit(Event::Document(gsid));
        let mut claims = claims;
        claims["gamesync"]["usid"] = json!(uss);
        ok(pb::IssueTokenResponse {
            token: Some(self.0.gamesync_token(&claims)),
        })
    }

    async fn refresh_token(
        &self,
        request: Request<pb::RefreshTokenRequest>,
    ) -> Reply<pb::RefreshTokenResponse> {
        let claims = self
            .0
            .signer
            .verify(&request.get_ref().refresh_token, unix(now()))
            .filter(|c| c.get("gamesync").is_some())
            .ok_or_else(|| Status::unauthenticated("refresh token not recognised"))?;
        ok(pb::RefreshTokenResponse {
            token: Some(self.0.gamesync_token(&claims)),
        })
    }

    async fn get_document(&self, request: Request<pb::GetDocumentRequest>) -> Reply<Document> {
        let caller = Caller::of(&self.0, &request)?;
        let (gsid, uss) = session_of(&caller)?;
        let name = request.get_ref().name.clone();
        let state = self.0.state();
        let doc = self
            .0
            .document(&caller.tenant, &state, &gsid, &uss, &name)
            .ok_or_else(|| Status::not_found("document not found"))?;
        ok(to_document(&name, &doc))
    }

    async fn read_documents(
        &self,
        request: Request<pb::ReadDocumentsRequest>,
    ) -> Reply<pb::ReadDocumentsResponse> {
        let caller = Caller::of(&self.0, &request)?;
        let (gsid, uss) = session_of(&caller)?;
        let state = self.0.state();
        let results = request
            .get_ref()
            .documents
            .iter()
            .map(|name| ReadResult {
                result: Some(
                    match self.0.document(&caller.tenant, &state, &gsid, &uss, name) {
                        Some(doc) => read_result::Result::Found(to_document(name, &doc)),
                        None => read_result::Result::Missing(name.clone()),
                    },
                ),
            })
            .collect();
        ok(pb::ReadDocumentsResponse {
            results,
            read_time: Some(timestamp(now())),
        })
    }

    async fn list_documents(
        &self,
        request: Request<pb::ListDocumentsRequest>,
    ) -> Reply<pb::ListDocumentsResponse> {
        let caller = Caller::of(&self.0, &request)?;
        let (gsid, uss) = session_of(&caller)?;
        let r = request.get_ref();
        let state = self.0.state();
        let all: Vec<Document> = self
            .0
            .collection(&state, &gsid, &r.parent)
            .iter()
            .filter_map(|n| {
                self.0
                    .document(&caller.tenant, &state, &gsid, &uss, n)
                    .map(|d| to_document(n, &d))
            })
            .collect();
        let (documents, next_page_token) = page(&all, r.page_size, &r.page_token);
        crate::npln::rpc::detail(|| {
            let station = state.gamesync.members.get(&uss).map_or(0, |m| m.rank);
            let participants = state
                .sessions
                .rooms
                .get(&gsid)
                .map_or(0, |room| room.members.len());
            let ranks: Vec<_> = documents
                .iter()
                .take(16)
                .filter_map(|doc| values::get_int(doc.fields.as_ref(), "upcsid"))
                .collect();
            format!(
                "station={station} participants={participants} total={} upcsid={ranks:?}",
                all.len()
            )
        });
        ok(pb::ListDocumentsResponse {
            documents,
            next_page_token,
        })
    }

    async fn query_collection_ids(
        &self,
        request: Request<pb::QueryCollectionIdsRequest>,
    ) -> Reply<pb::QueryCollectionIdsResponse> {
        let caller = Caller::of(&self.0, &request)?;
        let (gsid, _) = session_of(&caller)?;
        let r = request.get_ref();
        let prefix = format!("{}/", r.document.trim_end_matches('/'));
        let state = self.0.state();
        let ids: BTreeSet<String> = state
            .gamesync
            .docs
            .get(&gsid)
            .into_iter()
            .flat_map(|d| d.keys())
            .filter_map(|n| {
                n.strip_prefix(&prefix)
                    .and_then(|rest| rest.split('/').next())
                    .map(str::to_string)
            })
            .collect();
        let ids: Vec<String> = ids.into_iter().collect();
        let (collection_ids, next_page_token) = page(&ids, r.page_size, &r.page_token);
        ok(pb::QueryCollectionIdsResponse {
            collection_ids,
            next_page_token,
        })
    }

    async fn write_documents(
        &self,
        request: Request<pb::WriteDocumentsRequest>,
    ) -> Reply<pb::WriteDocumentsResponse> {
        let caller = Caller::of(&self.0, &request)?;
        debug!("NPLN gamesync write {:?}", request.get_ref());
        let r = request.get_ref();
        let write_results = self
            .0
            .write(&caller, &r.write_operations, &r.deferment_operations)?;
        ok(pb::WriteDocumentsResponse {
            write_results,
            commit_time: Some(timestamp(now())),
        })
    }

    async fn lazy_write_documents(
        &self,
        request: Request<pb::LazyWriteDocumentsRequest>,
    ) -> Reply<pb::LazyWriteDocumentsResponse> {
        let caller = Caller::of(&self.0, &request)?;
        let operations: Vec<WriteOperation> = request
            .get_ref()
            .write_operations
            .iter()
            .filter_map(|op| {
                Some(WriteOperation {
                    operation_type: Some(match op.operation_type.clone()? {
                        pb::lazy_write_operation::OperationType::MergeDocument(m) => {
                            write_operation::OperationType::MergeDocument(m)
                        }
                        pb::lazy_write_operation::OperationType::TransformDocument(t) => {
                            write_operation::OperationType::TransformDocument(t)
                        }
                    }),
                })
            })
            .collect();
        self.0.write(&caller, &operations, &[])?;
        ok(pb::LazyWriteDocumentsResponse {
            commit_time: Some(timestamp(now())),
        })
    }

    async fn begin_transaction(
        &self,
        request: Request<pb::BeginTransactionRequest>,
    ) -> Reply<pb::BeginTransactionResponse> {
        let caller = Caller::of(&self.0, &request)?;
        session_of(&caller)?;
        let transaction = rand::random::<[u8; 16]>().to_vec();
        self.0
            .state()
            .gamesync
            .transactions
            .insert(transaction.clone());
        ok(pb::BeginTransactionResponse { transaction })
    }

    async fn commit_transaction(
        &self,
        request: Request<pb::CommitTransactionRequest>,
    ) -> Reply<pb::CommitTransactionResponse> {
        let caller = Caller::of(&self.0, &request)?;
        let r = request.get_ref();
        if !r.transaction.is_empty() && !self.0.state().gamesync.transactions.remove(&r.transaction)
        {
            return Err(Status::aborted("transaction not found"));
        }
        let write_results = self
            .0
            .write(&caller, &r.write_operations, &r.deferment_operations)?;
        ok(pb::CommitTransactionResponse {
            write_results,
            commit_time: Some(timestamp(now())),
        })
    }

    async fn rollback_transaction(
        &self,
        request: Request<pb::RollbackTransactionRequest>,
    ) -> Reply<()> {
        Caller::of(&self.0, &request)?;
        self.0
            .state()
            .gamesync
            .transactions
            .remove(&request.get_ref().transaction);
        ok(())
    }

    type KeepUserSessionStream = Stream<pb::KeepUserSessionResponse>;

    async fn keep_user_session(
        &self,
        request: Request<Streaming<pb::KeepUserSessionRequest>>,
    ) -> Reply<Self::KeepUserSessionStream> {
        let caller = Caller::of(&self.0, &request)?;
        let (gsid, uss) = session_of(&caller)?;
        let mut inbound = request.into_inner();
        let npln = self.0.clone();
        let mut events = npln.subscribe();
        ok(stream(move |tx| async move {
            let mut targets: BTreeMap<String, Watch> = BTreeMap::new();
            let mut sent: HashMap<(String, String), (u64, u64)> = HashMap::new();
            let change = |tid: &str,
                          kind: document_change::DocumentChangeType,
                          name: &str,
                          doc: Option<&Doc>| pb::KeepUserSessionResponse {
                response_type: Some(answer::ResponseType::DocumentChange(DocumentChange {
                    target_id: tid.to_string(),
                    document_change_type: kind as i32,
                    document: Some(doc.map(|d| to_document(name, d)).unwrap_or(Document {
                        name: name.to_string(),
                        ..Document::default()
                    })),
                })),
            };
            let target_change =
                |tid: &str, kind: target_change::TargetChangeType| pb::KeepUserSessionResponse {
                    response_type: Some(answer::ResponseType::TargetChange(TargetChange {
                        target_id: tid.to_string(),
                        target_change_type: kind as i32,
                        cause: None,
                    })),
                };
            loop {
                let mut out = Vec::new();
                tokio::select! {
                    message = inbound.next() => {
                        let Some(Ok(message)) = message else { break };
                        debug!("NPLN gamesync {uss} <- {message:?}");
                        match message.request_type {
                            Some(ask::RequestType::Echo(e)) => out.push(pb::KeepUserSessionResponse { response_type: Some(answer::ResponseType::Echo(e)) }),
                            Some(ask::RequestType::UpdateTarget(u)) => {
                                let Some(t) = u.target else { continue };
                                let tid = last(&t.name).to_string();
                                let watch = match t.target_type {
                                    Some(target::TargetType::Documents(d)) => Watch::Documents(d.documents),
                                    Some(target::TargetType::Collection(c)) => Watch::Collection(c.collection),
                                    None => Watch::Documents(Vec::new()),
                                };
                                out.push(target_change(&tid, target_change::TargetChangeType::Updated));
                                {
                                    let state = npln.state();
                                    let names = match &watch {
                                        Watch::Documents(d) => d.clone(),
                                        Watch::Collection(c) => npln.collection(&state, &gsid, c),
                                    };
                                    sent.retain(|(t, _), _| *t != tid);
                                    for name in names {
                                        if let Some(doc) = npln.document(&caller.tenant, &state, &gsid, &uss, &name) {
                                            sent.insert((tid.clone(), name.clone()), (doc.version, digest(&doc.fields)));
                                            out.push(change(&tid, document_change::DocumentChangeType::Exist, &name, Some(&doc)));
                                        }
                                    }
                                }
                                out.push(target_change(&tid, target_change::TargetChangeType::Listed));
                                targets.insert(tid, watch);
                            }
                            Some(ask::RequestType::DeleteTarget(d)) => {
                                let tid = last(&d.name).to_string();
                                targets.remove(&tid);
                                sent.retain(|(t, _), _| *t != tid);
                                out.push(target_change(&tid, target_change::TargetChangeType::Deleted));
                            }
                            None => {}
                        }
                    }
                    event = events.recv() => {
                        match event {
                            Ok(Event::Document(g)) | Ok(Event::Session(g)) if g == gsid => {}
                            Ok(_) => continue,
                            Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {}
                            Err(_) => break,
                        }
                        let state = npln.state();
                        for (tid, watch) in &targets {
                            let names = match watch {
                                Watch::Documents(d) => d.clone(),
                                Watch::Collection(c) => npln.collection(&state, &gsid, c),
                            };
                            for name in &names {
                                match npln.document(&caller.tenant, &state, &gsid, &uss, name) {
                                    Some(doc) => {
                                        let mark = (doc.version, digest(&doc.fields));
                                        let key = (tid.clone(), name.clone());
                                        if sent.get(&key) != Some(&mark) {
                                            sent.insert(key, mark);
                                            out.push(change(tid, document_change::DocumentChangeType::Updated, name, Some(&doc)));
                                        }
                                    }
                                    None => {
                                        if sent.remove(&(tid.clone(), name.clone())).is_some() {
                                            out.push(change(tid, document_change::DocumentChangeType::Deleted, name, None));
                                        }
                                    }
                                }
                            }
                            let gone: Vec<String> = sent.keys().filter(|(t, n)| t == tid && !names.contains(n)).map(|(_, n)| n.clone()).collect();
                            for name in gone {
                                sent.remove(&(tid.clone(), name.clone()));
                                out.push(change(tid, document_change::DocumentChangeType::Deleted, &name, None));
                            }
                        }
                    }
                }
                for message in out {
                    debug!("NPLN gamesync {uss} -> {message:?}");
                    if tx.send(Ok(message)).await.is_err() {
                        npln.leave_gamesync(&uss);
                        return;
                    }
                }
            }
            npln.leave_gamesync(&uss);
        }))
    }

    async fn create_round(&self, request: Request<pb::CreateRoundRequest>) -> Reply<pb::Round> {
        let caller = Caller::of(&self.0, &request)?;
        session_of(&caller)?;
        let mut round = request.into_inner().round.unwrap_or_default();
        if round.unk1.is_empty() {
            round.unk1 = super::super::call::new_id();
        }
        ok(round)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn int(v: i64) -> Value {
        values::integer(v)
    }

    #[test]
    fn a_whole_mask_write_keeps_the_fields_and_the_member_defaults() {
        let npln = Npln::new(
            0x0100A3D008C5C000,
            ("10.13.0.1", 443),
            ("10.13.0.1", 3478),
            b"k",
        );
        let name = "docs/__pus/u1";
        let mut state = npln.state();
        state.gamesync.members.insert(
            "u1".into(),
            Member {
                uid: "u-me".into(),
                gsid: "g".into(),
                rank: 1,
                team: String::new(),
                attributes: None,
            },
        );
        let fields = values::fields([
            ("uid", values::string("u-me")),
            ("pgn", values::string("All")),
            ("ussid", int(1)),
            ("ucsid", int(1)),
            ("upcsid", int(0)),
        ]);
        let transform = |t| pb::FieldTransform {
            field_path: "`upcsid`".into(),
            transform_type: Some(t),
        };
        let ops = [
            WriteOperation {
                operation_type: Some(write_operation::OperationType::UpdateDocument(
                    pb::UpdateDocumentRequest {
                        document: Some(Document {
                            name: name.into(),
                            fields: Some(fields),
                            ..Default::default()
                        }),
                        update_mask: Some(prost_types::FieldMask {
                            paths: vec!["*".into()],
                        }),
                        current_document: None,
                    },
                )),
            },
            WriteOperation {
                operation_type: Some(write_operation::OperationType::TransformDocument(
                    pb::TransformDocumentRequest {
                        name: name.into(),
                        field_transforms: vec![
                            transform(field_transform::TransformType::LoadGlobalValue(
                                "__n".into(),
                            )),
                            transform(field_transform::TransformType::Maximum(int(20000))),
                            transform(field_transform::TransformType::Increment(int(1))),
                            transform(field_transform::TransformType::StoreGlobalValue(
                                "__n".into(),
                            )),
                        ],
                    },
                )),
            },
        ];
        npln.apply(&mut state, ("tenants/t", "g", "u1"), &ops)
            .unwrap();
        let stored = &state.gamesync.docs["g"][name].fields.fields;
        assert_eq!(
            values::get_str(Some(&state.gamesync.docs["g"][name].fields), "uid"),
            Some("u-me")
        );
        assert_eq!(stored.get("pgn"), Some(&values::string("All")));
        assert_eq!(stored.get("upcsid"), Some(&int(20001)));
        let read = npln.document("tenants/t", &state, "g", "u1", name).unwrap();
        for key in ["uid", "pgn", "st", "tn", "att", "ltc"] {
            assert!(read.fields.fields.contains_key(key), "{key} missing");
        }
        assert_eq!(read.fields.fields.get("ucsid"), Some(&int(1)));
    }

    #[test]
    fn a_write_that_needs_a_served_document_finds_it() {
        let npln = Npln::new(
            0x0100A3D008C5C000,
            ("10.13.0.1", 443),
            ("10.13.0.1", 3478),
            b"k",
        );
        let mut state = npln.state();
        for (uss, rank) in [("aaaa-host", 1), ("bbbb-guest", 2)] {
            state.gamesync.members.insert(
                uss.into(),
                Member {
                    uid: format!("u-{uss}"),
                    gsid: "g".into(),
                    rank,
                    team: String::new(),
                    attributes: None,
                },
            );
        }
        let must_exist = Some(pb::Precondition {
            condition_type: Some(precondition::ConditionType::Exists(true)),
        });
        let update = |name: &str| WriteOperation {
            operation_type: Some(write_operation::OperationType::UpdateDocument(
                pb::UpdateDocumentRequest {
                    document: Some(Document {
                        name: name.into(),
                        fields: Some(values::fields([("pl", values::bytes(vec![1, 2, 3]))])),
                        ..Default::default()
                    }),
                    update_mask: Some(prost_types::FieldMask {
                        paths: vec!["pl".into()],
                    }),
                    current_document: must_exist,
                },
            )),
        };
        let mailbox = "docs/__pgn/All/__stu/aaaa-host";
        npln.apply(
            &mut state,
            ("tenants/t", "g", "bbbb-guest"),
            &[update(mailbox)],
        )
        .unwrap();
        let stored = &state.gamesync.docs["g"][mailbox].fields.fields;
        assert_eq!(stored.get("pl"), Some(&values::bytes(vec![1, 2, 3])));
        assert_eq!(stored.get("susid"), Some(&values::string("aaaa-host")));
        let missing = npln
            .apply(
                &mut state,
                ("tenants/t", "g", "bbbb-guest"),
                &[update("docs/nobody")],
            )
            .unwrap_err();
        assert_eq!(missing.code(), tonic::Code::NotFound);
    }

    #[test]
    fn everyone_reads_the_settings_the_host_writes() {
        let npln = Npln::new(
            0x0100A3D008C5C000,
            ("10.13.0.1", 443),
            ("10.13.0.1", 3478),
            b"k",
        );
        let mut state = npln.state();
        state.sessions.rooms.insert(
            "g".into(),
            crate::npln::services::matchmaking::Room {
                session: crate::npln::proto::nn::npln::matchmaking::v1::GameSession {
                    password: "word".into(),
                    can_participate: true,
                    max_participant_count: 4,
                    ..Default::default()
                },
                members: Vec::new(),
                config: String::new(),
                matched: false,
                rule: None,
            },
        );
        for (uss, rank) in [("host", 1), ("guest", 2)] {
            state.gamesync.members.insert(
                uss.into(),
                Member {
                    uid: format!("u-{uss}"),
                    gsid: "g".into(),
                    rank,
                    team: String::new(),
                    attributes: None,
                },
            );
        }
        let seen = |state: &State| {
            let doc = npln
                .document("tenants/t", state, "g", "guest", "docs/__gs/s")
                .unwrap();
            let open = |key: &str| doc.fields.fields[key] == values::boolean(true);
            let own = values::get_str(Some(&doc.fields), "uid") == Some("u-guest");
            let word = values::get_str(Some(&doc.fields), "pw") == Some("word");
            assert!(own && word && doc.fields.fields.contains_key("prp"));
            (open("cp"), open("ip"))
        };
        assert_eq!(seen(&state), (true, false));
        for open in [true, false] {
            let document = Some(Document {
                name: "docs/__gs/m".into(),
                fields: Some(values::fields([
                    ("cp", values::boolean(open)),
                    ("ip", values::boolean(open)),
                ])),
                ..Default::default()
            });
            let masked =
                write_operation::OperationType::UpdateDocument(pb::UpdateDocumentRequest {
                    document: document.clone(),
                    update_mask: Some(prost_types::FieldMask {
                        paths: vec!["cp".into(), "ip".into()],
                    }),
                    ..Default::default()
                });
            let merged = write_operation::OperationType::MergeDocument(pb::MergeDocumentRequest {
                document,
            });
            for operation in [merged, masked] {
                let operation = WriteOperation {
                    operation_type: Some(operation),
                };
                npln.apply(&mut state, ("tenants/t", "g", "host"), &[operation])
                    .unwrap();
                assert_eq!(seen(&state), (open, open));
                let session = &state.sessions.rooms["g"].session;
                assert_eq!((session.can_participate, session.is_public), (open, open));
                assert_eq!(session.password, "word");
            }
        }
    }
}
