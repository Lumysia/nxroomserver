use super::search;
use super::{NO_SLOT, OBJECT_HOST, OBJECT_PATH, Object, body_of, error, token};
use crate::nex::proto::datastore::*;
use crate::nex::result;
use crate::nex::types::datetime_now;
use crate::services::Call;

mod modify {
    pub const NAME: u32 = 0x1;
    pub const PERMISSION: u32 = 0x2;
    pub const DELETE_PERMISSION: u32 = 0x4;
    pub const PERIOD: u32 = 0x8;
    pub const META_BINARY: u32 = 0x10;
    pub const TAGS: u32 = 0x20;
    pub const UPDATED_TIME: u32 = 0x40;
    pub const DATA_TYPE: u32 = 0x80;
    pub const REFERRED_COUNT: u32 = 0x100;
    pub const STATUS: u32 = 0x200;
}

mod compare {
    pub const NAME: u32 = 0x1;
    pub const PERMISSION: u32 = 0x2;
    pub const DELETE_PERMISSION: u32 = 0x4;
    pub const PERIOD: u32 = 0x8;
    pub const META_BINARY: u32 = 0x10;
    pub const TAGS: u32 = 0x20;
    pub const DATA_TYPE: u32 = 0x40;
    pub const REFERRED_COUNT: u32 = 0x80;
    pub const STATUS: u32 = 0x100;
}

mod show {
    pub const TAGS: u8 = 0x1;
    pub const RATINGS: u8 = 0x2;
    pub const META_BINARY: u8 = 0x4;
}

mod rating {
    pub const MODIFIABLE: u8 = 0x4;
    pub const DISABLE_SELF_RATING: u8 = 0x10;
    pub const USE_RANGE_MIN: u8 = 0x2;
    pub const USE_RANGE_MAX: u8 = 0x4;
}

fn results<T>(items: impl Iterator<Item = Result<T, u32>>) -> (Vec<T>, Vec<u32>)
where
    T: Default,
{
    let mut values = Vec::new();
    let mut codes = Vec::new();
    for item in items {
        match item {
            Ok(value) => {
                values.push(value);
                codes.push(result::SUCCESS);
            }
            Err(code) => {
                values.push(T::default());
                codes.push(code);
            }
        }
    }
    (values, codes)
}

fn codes(items: impl Iterator<Item = Result<(), u32>>) -> Vec<u32> {
    items
        .map(|item| item.err().unwrap_or(result::SUCCESS))
        .collect()
}

fn url(id: u64, version: u32) -> String {
    format!("https://{OBJECT_HOST}{OBJECT_PATH}{}", token(id, version))
}

fn root_ca() -> Vec<u8> {
    crate::tls::room_ca_der().unwrap_or_default()
}

impl Call<'_> {
    pub fn file(&self, id: u64) -> Result<(String, u32, Vec<u8>), u32> {
        let object = self.state.datastore.objects.get(&id);
        let object = object.filter(|o| o.complete && o.meta.size != 0);
        let object = object.ok_or(error::NOT_FOUND)?;
        Ok((url(id, object.version), object.meta.size, root_ca()))
    }

    pub fn objects(&self, mut param: DataStoreSearchParam) -> Vec<DataStoreMetaInfo> {
        param.result_option = u8::MAX;
        param.result_range.size = u32::MAX;
        self.search(&param).result
    }

    pub fn persistent_objects(&self, owner: u64) -> Vec<DataStoreMetaInfo> {
        let slots = &self.state.datastore.slots;
        let held = slots.range((owner, 0)..=(owner, NO_SLOT));
        held.filter_map(|(_, id)| Some(self.meta(self.readable(*id, 0).ok()?, u8::MAX)))
            .collect()
    }

    fn resolve(&self, id: u64, target: &DataStorePersistenceTarget) -> Result<u64, u32> {
        if target.persistence_id == NO_SLOT {
            return Ok(id);
        }
        self.held(target.owner_id, target.persistence_id)
    }

    fn held(&self, owner: u64, slot: u16) -> Result<u64, u32> {
        let store = &self.state.datastore;
        let at = |pid: u64| store.slots.get(&(pid, slot)).copied();
        let mine = owner == 0 || self.state.account_of(self.me) == Some(owner);
        let found = if mine { at(self.me) } else { at(owner) };
        found
            .or_else(|| {
                let others = self.state.players_of(owner).filter(|_| !mine);
                others
                    .filter_map(at)
                    .max_by_key(|id| store.objects.get(id).map(|o| o.meta.update_time))
            })
            .ok_or(error::NOT_FOUND)
    }

    fn readable(&self, id: u64, password: u64) -> Result<&Object, u32> {
        let object = self
            .state
            .datastore
            .objects
            .get(&id)
            .filter(|o| o.complete)
            .ok_or(error::NOT_FOUND)?;
        if !object.readable_by(self.me, password) {
            return Err(error::PERMISSION_DENIED);
        }
        Ok(object)
    }

    fn writable(&mut self, id: u64, password: u64) -> Result<&mut Object, u32> {
        let me = self.me;
        let object = self
            .state
            .datastore
            .objects
            .get_mut(&id)
            .ok_or(error::NOT_FOUND)?;
        if !object.writable_by(me, password) {
            return Err(error::PERMISSION_DENIED);
        }
        Ok(object)
    }

    fn meta(&self, object: &Object, option: u8) -> DataStoreMetaInfo {
        let mut meta = object.meta.clone();
        if option & show::TAGS == 0 {
            meta.tags.clear();
        }
        if option & show::META_BINARY == 0 {
            meta.meta_binary.clear();
        }
        if option & show::RATINGS != 0 {
            meta.ratings = object.rating_infos();
        }
        meta
    }

    fn meta_for(&self, id: u64, param: &DataStoreGetMetaParam) -> Result<DataStoreMetaInfo, u32> {
        let id = self.resolve(id, &param.persistence_target)?;
        let object = self.readable(id, param.access_password)?;
        Ok(self.meta(object, param.result_option))
    }

    fn create(
        &mut self,
        id: Option<u64>,
        param: &DataStorePreparePostParam,
        complete: bool,
    ) -> Result<u64, u32> {
        self.state.datastore.expire();
        let id = id.unwrap_or_else(|| self.state.datastore.fresh_id());
        if self.state.datastore.objects.contains_key(&id) {
            return Err(error::OPERATION_NOT_ALLOWED);
        }
        let mut object = Object::new(id, self.me, param);
        object.complete = complete;
        self.state.datastore.objects.insert(id, object);
        let slot = &param.persistence_init_param;
        if slot.persistence_id != NO_SLOT {
            self.state
                .datastore
                .persist(self.me, slot.persistence_id, id, slot.delete_last_object);
        }
        Ok(id)
    }

    fn post(&mut self, param: &DataStorePreparePostParam) -> Result<DataStoreReqPostInfo, u32> {
        let id = self.create(None, param, false)?;
        self.state.datastore.files.expect(&token(id, 1));
        Ok(DataStoreReqPostInfo {
            revision: 0,
            data_id: id,
            url: url(id, 1),
            headers: Vec::new(),
            form: vec![DataStoreKeyValue {
                revision: 0,
                key: "key".into(),
                value: token(id, 1),
            }],
            root_ca_cert: root_ca(),
        })
    }

    fn complete(&mut self, id: u64, success: bool) -> Result<(), u32> {
        let me = self.me;
        let store = &mut self.state.datastore;
        let object = store.objects.get_mut(&id).ok_or(error::NOT_FOUND)?;
        if object.meta.owner_id != me {
            return Err(error::PERMISSION_DENIED);
        }
        let body = body_of(&store.files, id, object.version);
        match (success, body) {
            (true, Some(body)) => {
                object.meta.size = body.len() as u32;
                object.complete = true;
            }
            (true, None) if object.meta.size == 0 => object.complete = true,
            _ if !object.complete => store.drop_object(id),
            _ => {}
        }
        Ok(())
    }

    fn get(&mut self, param: &DataStorePrepareGetParam) -> Result<DataStoreReqGetInfo, u32> {
        let id = self.resolve(param.data_id, &param.persistence_target)?;
        self.readable(id, param.access_password)?;
        let store = &mut self.state.datastore;
        let object = store.objects.get_mut(&id).ok_or(error::NOT_FOUND)?;
        object.meta.referred_count += 1;
        object.meta.referred_time = datetime_now();
        Ok(DataStoreReqGetInfo {
            revision: 0,
            url: url(id, object.version),
            headers: Vec::new(),
            size: object.meta.size,
            root_ca_cert: root_ca(),
            data_id: id,
        })
    }

    fn change(&mut self, param: &DataStoreChangeMetaParam, checked: bool) -> Result<(), u32> {
        let id = self.resolve(param.data_id, &param.persistence_target)?;
        let object = self.writable(id, param.update_password)?;
        let (meta, c) = (&mut object.meta, &param.compare_param);
        let differs =
            |flag: u32, differs: bool| checked && c.comparison_flag & flag != 0 && differs;
        if differs(compare::NAME, c.name != meta.name)
            || differs(compare::PERMISSION, c.permission != meta.permission)
            || differs(
                compare::DELETE_PERMISSION,
                c.delete_permission != meta.delete_permission,
            )
            || differs(compare::PERIOD, c.period != meta.period)
            || differs(compare::META_BINARY, c.meta_binary != meta.meta_binary)
            || differs(compare::TAGS, c.tags != meta.tags)
            || differs(compare::DATA_TYPE, c.data_type != meta.data_type)
            || differs(
                compare::REFERRED_COUNT,
                c.referred_count != meta.referred_count,
            )
            || differs(compare::STATUS, c.status != meta.status)
        {
            return Err(error::VALUE_NOT_EQUAL);
        }
        let has = |flag: u32| param.modifies_flag & flag != 0;
        if has(modify::NAME) {
            meta.name = param.name.clone();
        }
        if has(modify::PERMISSION) {
            meta.permission = param.permission.clone();
        }
        if has(modify::DELETE_PERMISSION) {
            meta.delete_permission = param.delete_permission.clone();
        }
        if has(modify::PERIOD) {
            meta.period = param.period;
        }
        if has(modify::META_BINARY) {
            meta.meta_binary = param.meta_binary.clone();
        }
        if has(modify::TAGS) {
            meta.tags = param.tags.clone();
        }
        if has(modify::DATA_TYPE) {
            meta.data_type = param.data_type;
        }
        if has(modify::REFERRED_COUNT) {
            meta.referred_count = param.referred_count;
        }
        if has(modify::STATUS) {
            meta.status = param.status;
        }
        if has(modify::UPDATED_TIME) || param.modifies_flag != 0 {
            object.touch();
        }
        Ok(())
    }

    fn rate(
        &mut self,
        target: &DataStoreRatingTarget,
        param: &DataStoreRateObjectParam,
    ) -> Result<DataStoreRatingInfo, u32> {
        self.readable(target.data_id, param.access_password)?;
        let me = self.me;
        let object = self
            .state
            .datastore
            .objects
            .get_mut(&target.data_id)
            .ok_or(error::NOT_FOUND)?;
        let owner = object.meta.owner_id;
        let slot = object
            .ratings
            .get_mut(&(target.slot as u8))
            .ok_or(error::INVALID_ARGUMENT)?;
        let init = &slot.param;
        if init.flag & rating::DISABLE_SELF_RATING != 0 && owner == me {
            return Err(error::OPERATION_NOT_ALLOWED);
        }
        let low =
            init.internal_flag & rating::USE_RANGE_MIN != 0 && param.rating_value < init.range_min;
        let high =
            init.internal_flag & rating::USE_RANGE_MAX != 0 && param.rating_value > init.range_max;
        if low || high {
            return Err(error::INVALID_ARGUMENT);
        }
        match slot.by.get(&me).copied() {
            Some(previous) if init.flag & rating::MODIFIABLE != 0 => {
                slot.total += (param.rating_value - previous) as i64;
            }
            Some(_) if init.lock_type != 0 => return Err(error::OPERATION_NOT_ALLOWED),
            _ => {
                slot.total += param.rating_value as i64;
                slot.count += 1;
            }
        }
        slot.by.insert(me, param.rating_value);
        Ok(slot.info())
    }

    fn rating(
        &self,
        target: &DataStoreRatingTarget,
        password: u64,
    ) -> Result<DataStoreRatingInfo, u32> {
        let object = self.readable(target.data_id, password)?;
        object
            .ratings
            .get(&(target.slot as u8))
            .map(|r| r.info())
            .ok_or(error::INVALID_ARGUMENT)
    }

    fn reset(&mut self, id: u64, slot: Option<u8>, password: u64) -> Result<(), u32> {
        let object = self.writable(id, password)?;
        for (_, rating) in object
            .ratings
            .iter_mut()
            .filter(|(s, _)| slot.is_none_or(|slot| slot == **s))
        {
            rating.total = rating.param.initial_value;
            rating.count = 0;
            rating.by.clear();
        }
        Ok(())
    }

    fn delete(&mut self, param: &DataStoreDeleteParam) -> Result<(), u32> {
        self.writable(param.data_id, param.update_password)?;
        self.state.datastore.drop_object(param.data_id);
        Ok(())
    }

    fn persistence(&self, owner: u64, slot: u16) -> Result<DataStorePersistenceInfo, u32> {
        let owner = if owner == 0 { self.me } else { owner };
        let id = self.held(owner, slot)?;
        Ok(DataStorePersistenceInfo {
            revision: 0,
            owner_id: owner,
            slot_id: slot,
            data_id: id,
        })
    }

    fn passwords(&self, id: u64) -> Result<DataStorePasswordInfo, u32> {
        let object = self
            .state
            .datastore
            .objects
            .get(&id)
            .ok_or(error::NOT_FOUND)?;
        if object.meta.owner_id != self.me {
            return Err(error::PERMISSION_DENIED);
        }
        Ok(DataStorePasswordInfo {
            revision: 0,
            data_id: id,
            access_password: object.access_password,
            update_password: object.update_password,
        })
    }

    fn search(&self, param: &DataStoreSearchParam) -> DataStoreSearchResult {
        let named = param.owner_ids.iter();
        let players: Vec<u64> = named.flat_map(|id| self.state.players_of(*id)).collect();
        let mut wanted = param.clone();
        wanted.owner_ids.extend(players);
        let mut found: Vec<&Object> = self
            .state
            .datastore
            .objects
            .values()
            .filter(|o| search::matches(o, &wanted, self.me))
            .collect();
        search::sort(&mut found, param);
        let total = found.len() as u32;
        let shown = param.result_range.apply(found);
        DataStoreSearchResult {
            revision: 0,
            total_count: if param.total_count_enabled { total } else { 0 },
            result: shown
                .into_iter()
                .map(|o| self.meta(o, param.result_option))
                .collect(),
            total_count_type: if param.total_count_enabled { 0 } else { 3 },
        }
    }
}

fn v1_post(param: DataStorePreparePostParamV1) -> DataStorePreparePostParam {
    DataStorePreparePostParam {
        revision: 0,
        size: param.size,
        name: param.name,
        data_type: param.data_type,
        meta_binary: param.meta_binary,
        permission: param.permission,
        delete_permission: param.delete_permission,
        flag: param.flag,
        period: param.period,
        refer_data_id: param.refer_data_id,
        tags: param.tags,
        rating_init_param: param.rating_init_param,
        ..Default::default()
    }
}

fn v1_change(param: DataStoreChangeMetaParamV1) -> DataStoreChangeMetaParam {
    DataStoreChangeMetaParam {
        revision: 0,
        data_id: param.data_id,
        modifies_flag: param.modifies_flag,
        name: param.name,
        permission: param.permission,
        delete_permission: param.delete_permission,
        period: param.period,
        meta_binary: param.meta_binary,
        tags: param.tags,
        update_password: param.update_password,
        ..Default::default()
    }
}

impl data_store::Handler for Call<'_> {
    fn prepare_get_object_v1(
        &mut self,
        param: DataStorePrepareGetParamV1,
    ) -> Result<DataStoreReqGetInfoV1, u32> {
        let info = self.get(&DataStorePrepareGetParam {
            data_id: param.data_id as u64,
            lock_id: param.lock_id,
            ..Default::default()
        })?;
        Ok(DataStoreReqGetInfoV1 {
            revision: 0,
            url: info.url,
            headers: info.headers,
            size: info.size,
            root_ca_cert: info.root_ca_cert,
        })
    }

    fn prepare_post_object_v1(
        &mut self,
        param: DataStorePreparePostParamV1,
    ) -> Result<DataStoreReqPostInfoV1, u32> {
        let info = self.post(&v1_post(param))?;
        Ok(DataStoreReqPostInfoV1 {
            revision: 0,
            data_id: info.data_id as u32,
            url: info.url,
            headers: info.headers,
            form: info.form,
            root_ca_cert: info.root_ca_cert,
        })
    }

    fn complete_post_object_v1(&mut self, param: DataStoreCompletePostParamV1) -> Result<(), u32> {
        self.complete(param.data_id as u64, param.success)
    }

    fn delete_object(&mut self, param: DataStoreDeleteParam) -> Result<(), u32> {
        self.delete(&param)
    }

    fn delete_objects(
        &mut self,
        param: Vec<DataStoreDeleteParam>,
        _transactional: bool,
    ) -> Result<Vec<u32>, u32> {
        Ok(codes(param.iter().map(|p| self.delete(p))))
    }

    fn change_meta_v1(&mut self, param: DataStoreChangeMetaParamV1) -> Result<(), u32> {
        self.change(&v1_change(param), false)
    }

    fn change_metas_v1(
        &mut self,
        data_ids: Vec<u64>,
        param: Vec<DataStoreChangeMetaParamV1>,
        _transactional: bool,
    ) -> Result<Vec<u32>, u32> {
        Ok(codes(data_ids.iter().zip(param).map(|(id, p)| {
            let mut p = v1_change(p);
            p.data_id = *id;
            self.change(&p, false)
        })))
    }

    fn get_meta(&mut self, param: DataStoreGetMetaParam) -> Result<DataStoreMetaInfo, u32> {
        self.meta_for(param.data_id, &param)
    }

    fn get_metas(
        &mut self,
        data_ids: Vec<u64>,
        param: DataStoreGetMetaParam,
    ) -> Result<(Vec<DataStoreMetaInfo>, Vec<u32>), u32> {
        Ok(results(
            data_ids.iter().map(|id| self.meta_for(*id, &param)),
        ))
    }

    fn prepare_update_object(
        &mut self,
        param: DataStorePrepareUpdateParam,
    ) -> Result<DataStoreReqUpdateInfo, u32> {
        let object = self.writable(param.data_id, param.update_password)?;
        let version = object.version + 1;
        self.state
            .datastore
            .files
            .expect(&token(param.data_id, version));
        Ok(DataStoreReqUpdateInfo {
            revision: 0,
            version,
            url: url(param.data_id, version),
            headers: Vec::new(),
            form: vec![DataStoreKeyValue {
                revision: 0,
                key: "key".into(),
                value: token(param.data_id, version),
            }],
            root_ca_cert: root_ca(),
        })
    }

    fn complete_update_object(&mut self, param: DataStoreCompleteUpdateParam) -> Result<(), u32> {
        let files = self.state.datastore.files.clone();
        let uploaded = body_of(&files, param.data_id, param.version);
        let object = self.writable(param.data_id, 0)?;
        match uploaded {
            Some(body) if param.success => {
                files.remove(&token(param.data_id, object.version));
                object.version = param.version;
                object.meta.size = body.len() as u32;
                object.touch();
            }
            _ => files.remove(&token(param.data_id, param.version)),
        }
        Ok(())
    }

    fn search_object(&mut self, param: DataStoreSearchParam) -> Result<DataStoreSearchResult, u32> {
        Ok(self.search(&param))
    }

    fn get_notification_url(
        &mut self,
        _param: DataStoreGetNotificationUrlParam,
    ) -> Result<DataStoreReqGetNotificationUrlInfo, u32> {
        Ok(DataStoreReqGetNotificationUrlInfo::default())
    }

    fn get_new_arrived_notifications_v1(
        &mut self,
        _param: DataStoreGetNewArrivedNotificationsParam,
    ) -> Result<(Vec<DataStoreNotificationV1>, bool), u32> {
        Ok((Vec::new(), false))
    }

    fn rate_object(
        &mut self,
        target: DataStoreRatingTarget,
        param: DataStoreRateObjectParam,
        _fetch_ratings: bool,
    ) -> Result<DataStoreRatingInfo, u32> {
        self.rate(&target, &param)
    }

    fn get_rating(
        &mut self,
        target: DataStoreRatingTarget,
        access_password: u64,
    ) -> Result<DataStoreRatingInfo, u32> {
        self.rating(&target, access_password)
    }

    fn get_ratings(
        &mut self,
        data_ids: Vec<u64>,
        access_password: u64,
    ) -> Result<(Vec<Vec<DataStoreRatingInfoWithSlot>>, Vec<u32>), u32> {
        Ok(results(data_ids.iter().map(|id| {
            self.readable(*id, access_password)
                .map(Object::rating_infos)
        })))
    }

    fn reset_rating(
        &mut self,
        target: DataStoreRatingTarget,
        update_password: u64,
    ) -> Result<(), u32> {
        self.reset(target.data_id, Some(target.slot as u8), update_password)
    }

    fn reset_ratings(&mut self, data_ids: Vec<u64>, _transactional: bool) -> Result<Vec<u32>, u32> {
        Ok(codes(data_ids.iter().map(|id| self.reset(*id, None, 0))))
    }

    fn get_specific_meta_v1(
        &mut self,
        param: DataStoreGetSpecificMetaParamV1,
    ) -> Result<Vec<DataStoreSpecificMetaInfoV1>, u32> {
        Ok(param
            .data_ids
            .iter()
            .filter_map(|id| self.readable(*id as u64, 0).ok())
            .map(|o| DataStoreSpecificMetaInfoV1 {
                revision: 0,
                data_id: o.meta.data_id as u32,
                owner_id: o.meta.owner_id,
                size: o.meta.size,
                data_type: o.meta.data_type,
                version: o.version as u16,
            })
            .collect())
    }

    fn post_meta_binary(&mut self, param: DataStorePreparePostParam) -> Result<u64, u32> {
        self.create(None, &param, true)
    }

    fn touch_object(&mut self, param: DataStoreTouchObjectParam) -> Result<(), u32> {
        self.readable(param.data_id, param.access_password)?;
        if let Some(object) = self.state.datastore.objects.get_mut(&param.data_id) {
            object.meta.referred_count += 1;
            object.meta.referred_time = datetime_now();
        }
        Ok(())
    }

    fn get_rating_with_log(
        &mut self,
        target: DataStoreRatingTarget,
        access_password: u64,
    ) -> Result<(DataStoreRatingInfo, DataStoreRatingLog), u32> {
        let info = self.rating(&target, access_password)?;
        let mine = self
            .readable(target.data_id, access_password)?
            .ratings
            .get(&(target.slot as u8))
            .and_then(|r| r.by.get(&self.me).copied());
        let log = DataStoreRatingLog {
            revision: 0,
            is_rated: mine.is_some(),
            pid: self.me,
            rating_value: mine.unwrap_or(0),
            lock_expiration_time: 0,
        };
        Ok((info, log))
    }

    fn prepare_post_object(
        &mut self,
        param: DataStorePreparePostParam,
    ) -> Result<DataStoreReqPostInfo, u32> {
        self.post(&param)
    }

    fn prepare_get_object(
        &mut self,
        param: DataStorePrepareGetParam,
    ) -> Result<DataStoreReqGetInfo, u32> {
        self.get(&param)
    }

    fn complete_post_object(&mut self, param: DataStoreCompletePostParam) -> Result<(), u32> {
        self.complete(param.data_id, param.success)
    }

    fn get_new_arrived_notifications(
        &mut self,
        _param: DataStoreGetNewArrivedNotificationsParam,
    ) -> Result<(Vec<DataStoreNotification>, bool), u32> {
        Ok((Vec::new(), false))
    }

    fn get_specific_meta(
        &mut self,
        param: DataStoreGetSpecificMetaParam,
    ) -> Result<Vec<DataStoreSpecificMetaInfo>, u32> {
        Ok(param
            .data_ids
            .iter()
            .filter_map(|id| self.readable(*id, 0).ok())
            .map(|o| DataStoreSpecificMetaInfo {
                revision: 0,
                data_id: o.meta.data_id,
                owner_id: o.meta.owner_id,
                size: o.meta.size,
                data_type: o.meta.data_type,
                version: o.version,
            })
            .collect())
    }

    fn get_persistence_info(
        &mut self,
        owner_id: u64,
        slot_id: u16,
    ) -> Result<DataStorePersistenceInfo, u32> {
        self.persistence(owner_id, slot_id)
    }

    fn get_persistence_infos(
        &mut self,
        owner_id: u64,
        slot_ids: Vec<u16>,
    ) -> Result<(Vec<DataStorePersistenceInfo>, Vec<u32>), u32> {
        Ok(results(
            slot_ids
                .iter()
                .map(|slot| self.persistence(owner_id, *slot)),
        ))
    }

    fn perpetuate_object(
        &mut self,
        persistence_slot_id: u16,
        data_id: u64,
        delete_last_object: bool,
    ) -> Result<(), u32> {
        self.writable(data_id, 0)?;
        self.state
            .datastore
            .persist(self.me, persistence_slot_id, data_id, delete_last_object);
        Ok(())
    }

    fn unperpetuate_object(
        &mut self,
        persistence_slot_id: u16,
        delete_last_object: bool,
    ) -> Result<(), u32> {
        let held = self
            .state
            .datastore
            .slots
            .remove(&(self.me, persistence_slot_id))
            .ok_or(error::NOT_FOUND)?;
        if delete_last_object {
            self.state.datastore.drop_object(held);
        }
        Ok(())
    }

    fn prepare_get_object_or_meta_binary(
        &mut self,
        param: DataStorePrepareGetParam,
    ) -> Result<(DataStoreReqGetInfo, DataStoreReqGetAdditionalMeta), u32> {
        let info = self.get(&param)?;
        let object = self.readable(info.data_id, param.access_password)?;
        let additional = DataStoreReqGetAdditionalMeta {
            revision: 0,
            owner_id: object.meta.owner_id,
            data_type: object.meta.data_type,
            version: object.version as u16,
            meta_binary: object.meta.meta_binary.clone(),
        };
        Ok((info, additional))
    }

    fn get_password_info(&mut self, data_id: u64) -> Result<DataStorePasswordInfo, u32> {
        self.passwords(data_id)
    }

    fn get_password_infos(
        &mut self,
        data_ids: Vec<u64>,
    ) -> Result<(Vec<DataStorePasswordInfo>, Vec<u32>), u32> {
        Ok(results(data_ids.iter().map(|id| self.passwords(*id))))
    }

    fn get_metas_multiple_param(
        &mut self,
        params: Vec<DataStoreGetMetaParam>,
    ) -> Result<(Vec<DataStoreMetaInfo>, Vec<u32>), u32> {
        Ok(results(params.iter().map(|p| self.meta_for(p.data_id, p))))
    }

    fn complete_post_objects(&mut self, data_ids: Vec<u64>) -> Result<(), u32> {
        for id in data_ids {
            self.complete(id, true)?;
        }
        Ok(())
    }

    fn change_meta(&mut self, param: DataStoreChangeMetaParam) -> Result<(), u32> {
        self.change(&param, true)
    }

    fn change_metas(
        &mut self,
        data_ids: Vec<u64>,
        param: Vec<DataStoreChangeMetaParam>,
        _transactional: bool,
    ) -> Result<Vec<u32>, u32> {
        Ok(codes(data_ids.iter().zip(param).map(|(id, mut p)| {
            p.data_id = *id;
            self.change(&p, true)
        })))
    }

    fn rate_objects(
        &mut self,
        targets: Vec<DataStoreRatingTarget>,
        param: Vec<DataStoreRateObjectParam>,
        _transactional: bool,
        _fetch_ratings: bool,
    ) -> Result<(Vec<DataStoreRatingInfo>, Vec<u32>), u32> {
        Ok(results(
            targets.iter().zip(&param).map(|(t, p)| self.rate(t, p)),
        ))
    }

    fn post_meta_binary_with_data_id(
        &mut self,
        data_id: u64,
        param: DataStorePreparePostParam,
    ) -> Result<(), u32> {
        self.create(Some(data_id), &param, true).map(|_| ())
    }

    fn post_meta_binaries_with_data_id(
        &mut self,
        data_ids: Vec<u64>,
        param: Vec<DataStorePreparePostParam>,
        _transactional: bool,
    ) -> Result<Vec<u32>, u32> {
        Ok(codes(data_ids.iter().zip(&param).map(|(id, p)| {
            self.create(Some(*id), p, true).map(|_| ())
        })))
    }

    fn rate_object_with_posting(
        &mut self,
        target: DataStoreRatingTarget,
        rate_param: DataStoreRateObjectParam,
        post_param: DataStorePreparePostParam,
        _fetch_ratings: bool,
    ) -> Result<DataStoreRatingInfo, u32> {
        if !self.state.datastore.objects.contains_key(&target.data_id) {
            self.create(Some(target.data_id), &post_param, true)?;
        }
        self.rate(&target, &rate_param)
    }

    fn rate_objects_with_posting(
        &mut self,
        targets: Vec<DataStoreRatingTarget>,
        rate_param: Vec<DataStoreRateObjectParam>,
        post_param: Vec<DataStorePreparePostParam>,
        _transactional: bool,
        _fetch_ratings: bool,
    ) -> Result<(Vec<DataStoreRatingInfo>, Vec<u32>), u32> {
        let each = targets.iter().zip(&rate_param).zip(&post_param);
        Ok(results(each.map(|((target, rate), post)| {
            if !self.state.datastore.objects.contains_key(&target.data_id) {
                self.create(Some(target.data_id), post, true)?;
            }
            self.rate(target, rate)
        })))
    }

    fn get_object_infos(
        &mut self,
        data_ids: Vec<u64>,
    ) -> Result<(Vec<DataStoreReqGetInfo>, Vec<u32>), u32> {
        Ok(results(data_ids.iter().map(|id| {
            self.get(&DataStorePrepareGetParam {
                data_id: *id,
                ..Default::default()
            })
        })))
    }

    fn search_object_light(
        &mut self,
        param: DataStoreSearchParam,
    ) -> Result<DataStoreSearchResult, u32> {
        Ok(self.search(&param))
    }
}
