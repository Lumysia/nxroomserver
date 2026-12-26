mod handler;
mod search;

use std::collections::BTreeMap;
use std::sync::Arc;

use super::State;
use super::records::{Listing, hex_u64};
use crate::nex::proto::datastore::{
    DataStoreMetaInfo, DataStorePermission, DataStorePreparePostParam, DataStoreRatingInfo,
    DataStoreRatingInfoWithSlot, DataStoreRatingInitParam,
};
use crate::nex::stream::{Reader, Writer};
use crate::nex::types::{datetime_from_unix, datetime_now, now_unix};
use crate::nex::wire::Structure;
use crate::plain::Files;

pub const OBJECT_PATH: &str = "/nex-datastore/";
pub const OBJECT_HOST: &str = "datastore.lp1.s.n.srv.nintendo.net";

pub mod error {
    pub const INVALID_ARGUMENT: u32 = 0x8069_0002;
    pub const PERMISSION_DENIED: u32 = 0x8069_0003;
    pub const NOT_FOUND: u32 = 0x8069_0004;
    pub const OPERATION_NOT_ALLOWED: u32 = 0x8069_000B;
    pub const VALUE_NOT_EQUAL: u32 = 0x8069_000D;
}

pub mod permission {
    pub const PUBLIC: u8 = 0;
    pub const FRIEND: u8 = 1;
    pub const SPECIFIED: u8 = 2;
    pub const PRIVATE: u8 = 3;
    pub const SPECIFIED_FRIEND: u8 = 4;
}

pub mod status {
    pub const NONE: u8 = 0;
    pub const PENDING: u8 = 2;
    pub const REJECTED: u8 = 5;
}

pub const NO_SLOT: u16 = 65535;
const DAY: u64 = 86400;

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Rating {
    pub param: DataStoreRatingInitParam,
    pub total: i64,
    pub count: u32,
    pub by: BTreeMap<u64, i32>,
}

impl Rating {
    pub fn info(&self) -> DataStoreRatingInfo {
        DataStoreRatingInfo {
            revision: 0,
            total_value: self.total,
            count: self.count,
            initial_value: self.param.initial_value,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Object {
    pub meta: DataStoreMetaInfo,
    pub ratings: BTreeMap<u8, Rating>,
    pub access_password: u64,
    pub update_password: u64,
    pub version: u32,
    pub complete: bool,
}

fn named(ids: &[u64], pid: u64, state: &State) -> bool {
    let person = state.person(pid);
    ids.iter().any(|id| state.person(*id) == person)
}

impl Object {
    pub fn new(id: u64, owner: u64, param: &DataStorePreparePostParam) -> Self {
        let now = now_unix();
        let ratings = param
            .rating_init_param
            .iter()
            .map(|init| {
                let rating = Rating {
                    param: init.param.clone(),
                    total: init.param.initial_value,
                    ..Rating::default()
                };
                (init.slot as u8, rating)
            })
            .collect();
        Self {
            meta: DataStoreMetaInfo {
                revision: 0,
                data_id: id,
                owner_id: owner,
                size: param.size,
                name: param.name.clone(),
                data_type: param.data_type,
                meta_binary: param.meta_binary.clone(),
                permission: param.permission.clone(),
                delete_permission: param.delete_permission.clone(),
                create_time: datetime_from_unix(now),
                update_time: datetime_from_unix(now),
                period: param.period,
                status: status::NONE,
                referred_count: 0,
                refer_data_id: param.refer_data_id,
                flag: param.flag,
                referred_time: datetime_from_unix(now),
                expire_time: datetime_from_unix(now + param.period as u64 * DAY),
                tags: param.tags.clone(),
                ratings: Vec::new(),
            },
            ratings,
            access_password: 0,
            update_password: 0,
            version: 1,
            complete: false,
        }
    }

    pub fn allows(&self, rule: &DataStorePermission, pid: u64, state: &State) -> bool {
        pid == self.meta.owner_id
            || match rule.permission {
                permission::PUBLIC | permission::FRIEND => true,
                permission::SPECIFIED | permission::SPECIFIED_FRIEND => {
                    named(&rule.recipients, pid, state)
                }
                _ => false,
            }
    }

    pub fn readable_by(&self, pid: u64, password: u64, state: &State) -> bool {
        self.allows(&self.meta.permission, pid, state)
            || (self.access_password != 0 && self.access_password == password)
    }

    pub fn writable_by(&self, pid: u64, password: u64, state: &State) -> bool {
        self.allows(&self.meta.delete_permission, pid, state)
            || (self.update_password != 0 && self.update_password == password)
    }

    pub fn rating_infos(&self) -> Vec<DataStoreRatingInfoWithSlot> {
        self.ratings
            .iter()
            .map(|(slot, rating)| DataStoreRatingInfoWithSlot {
                revision: 0,
                slot: *slot,
                info: rating.info(),
            })
            .collect()
    }

    pub fn touch(&mut self) {
        self.meta.update_time = datetime_now();
    }

    fn bytes(&self, body: Option<Vec<u8>>) -> Vec<u8> {
        let mut w = Writer::new();
        self.meta.write(&mut w);
        w.u64(self.access_password)
            .u64(self.update_password)
            .u32(self.version);
        let ratings: Vec<(&u8, &Rating)> = self.ratings.iter().collect();
        w.list(&ratings, |w, (slot, rating)| {
            w.u8(**slot);
            rating.param.write(w);
            w.i64(rating.total).u32(rating.count);
            let by: Vec<(&u64, &i32)> = rating.by.iter().collect();
            w.list(&by, |w, (pid, value)| {
                w.u64(**pid).i32(**value);
            });
        });
        w.bool(body.is_some()).buffer(&body.unwrap_or_default());
        w.into_bytes()
    }

    fn parse(bytes: &[u8]) -> Option<(Self, Option<Vec<u8>>)> {
        let mut r = Reader::new(bytes);
        let meta = DataStoreMetaInfo::read(&mut r).ok()?;
        let mut object = Self {
            meta,
            access_password: r.u64().ok()?,
            update_password: r.u64().ok()?,
            version: r.u32().ok()?,
            complete: true,
            ..Self::default()
        };
        let ratings = r
            .list(|r| {
                let slot = r.u8()?;
                let param = DataStoreRatingInitParam::read(r)?;
                let (total, count) = (r.i64()?, r.u32()?);
                let by = r.list(|r| Ok((r.u64()?, r.i32()?)))?;
                let rating = Rating {
                    param,
                    total,
                    count,
                    by: by.into_iter().collect(),
                };
                Ok((slot, rating))
            })
            .ok()?;
        object.ratings = ratings.into_iter().collect();
        let has_body = r.bool().ok()?;
        let body = r.buffer().ok()?.to_vec();
        Some((object, has_body.then_some(body)))
    }
}

#[derive(Default)]
pub struct Store {
    pub objects: BTreeMap<u64, Object>,
    pub slots: BTreeMap<(u64, u16), u64>,
    pub files: Arc<Files>,
}

pub fn token(id: u64, version: u32) -> String {
    format!("{id:016x}-{version}")
}

pub fn body_of(files: &Files, id: u64, version: u32) -> Option<Vec<u8>> {
    files.get(&token(id, version))
}

impl Store {
    pub fn list(&self, listing: &mut Listing) {
        for (id, object) in self.objects.iter().filter(|(_, o)| o.complete) {
            let body = body_of(&self.files, *id, object.version);
            listing.add(
                format!("objects/{id:016x}"),
                object.meta.owner_id,
                object.bytes(body),
            );
        }
        for ((owner, slot), id) in &self.slots {
            listing.add(
                format!("slots/{owner:016x}/{slot:04x}"),
                *owner,
                id.to_le_bytes().to_vec(),
            );
        }
    }

    pub fn take(&mut self, key: &str, value: Option<&[u8]>) -> Option<()> {
        if let Some(id) = key.strip_prefix("objects/") {
            let id = hex_u64(id)?;
            match value {
                Some(bytes) => {
                    let (object, body) = Object::parse(bytes)?;
                    if let Some(body) = body {
                        self.files.put(&token(id, object.version), body);
                    }
                    self.objects.insert(id, object);
                }
                None => self.drop_object(id),
            }
        } else {
            let (owner, slot) = key.strip_prefix("slots/")?.split_once('/')?;
            let at = (hex_u64(owner)?, u16::from_str_radix(slot, 16).ok()?);
            match value {
                Some(bytes) => {
                    self.slots
                        .insert(at, u64::from_le_bytes(bytes.try_into().ok()?));
                }
                None => {
                    self.slots.remove(&at);
                }
            }
        }
        Some(())
    }

    pub fn owner_of(&self, key: &str) -> Option<u64> {
        if let Some(id) = key.strip_prefix("objects/") {
            return Some(self.objects.get(&hex_u64(id)?)?.meta.owner_id);
        }
        hex_u64(key.strip_prefix("slots/")?.split_once('/')?.0)
    }

    pub fn fresh_id(&self) -> u64 {
        loop {
            let id = (rand::random::<u32>() >> 1) as u64;
            if id != 0 && !self.objects.contains_key(&id) {
                return id;
            }
        }
    }

    pub fn drop_object(&mut self, id: u64) {
        if let Some(object) = self.objects.remove(&id) {
            self.files.remove(&token(id, object.version));
        }
        self.slots.retain(|_, held| *held != id);
    }

    pub fn persist(&mut self, owner: u64, slot: u16, id: u64, delete_last: bool) {
        if let Some(last) = self.slots.insert((owner, slot), id)
            && delete_last
            && last != id
        {
            self.drop_object(last);
        }
    }

    pub fn expire(&mut self) {
        let now = now_unix();
        let expired: Vec<u64> = self
            .objects
            .iter()
            .filter(|(id, o)| {
                o.meta.period != 0
                    && crate::nex::types::datetime_to_unix(o.meta.expire_time) < now
                    && !self.slots.values().any(|held| held == *id)
            })
            .map(|(id, _)| *id)
            .collect();
        for id in expired {
            self.drop_object(id);
        }
    }
}
