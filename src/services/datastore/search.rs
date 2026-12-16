use super::{Object, permission, status};
use crate::nex::proto::datastore::DataStoreSearchParam;

const UNSET_TIME: u64 = 671_076_024_059;
const ANY_TYPE: u16 = 65535;
const DESCENDING: u8 = 1;

mod target {
    pub const PUBLIC: u8 = 1;
    pub const SEND_FRIEND: u8 = 2;
    pub const SEND_SPECIFIED: u8 = 3;
    pub const SEND_SPECIFIED_FRIEND: u8 = 4;
    pub const SEND: u8 = 5;
    pub const FRIEND: u8 = 6;
    pub const RECEIVED_SPECIFIED: u8 = 7;
    pub const RECEIVED: u8 = 8;
    pub const PRIVATE: u8 = 9;
    pub const OWN: u8 = 10;
    pub const PUBLIC_EXCLUDE_OWN_AND_FRIENDS: u8 = 11;
    pub const OWN_PENDING: u8 = 12;
    pub const OWN_REJECTED: u8 = 13;
    pub const OWN_ALL: u8 = 14;
}

mod column {
    pub const SIZE: u8 = 1;
    pub const NAME: u8 = 2;
    pub const DATA_TYPE: u8 = 3;
    pub const CREATED: u8 = 4;
    pub const UPDATED: u8 = 5;
    pub const RATING: std::ops::Range<u8> = 64..80;
    pub const AVERAGE: std::ops::Range<u8> = 96..112;
}

fn targeted(o: &Object, kind: u8, me: u64) -> bool {
    let (own, rule) = (o.meta.owner_id == me, o.meta.permission.permission);
    let listed = o.meta.permission.recipients.contains(&me);
    let live = o.meta.status == status::NONE;
    match kind {
        target::PUBLIC => live && rule == permission::PUBLIC,
        target::SEND_FRIEND => live && own && rule == permission::FRIEND,
        target::SEND_SPECIFIED => live && own && rule == permission::SPECIFIED,
        target::SEND_SPECIFIED_FRIEND => live && own && rule == permission::SPECIFIED_FRIEND,
        target::SEND => live && own && rule != permission::PUBLIC && rule != permission::PRIVATE,
        target::FRIEND => live && !own && rule == permission::FRIEND,
        target::RECEIVED_SPECIFIED => {
            live && !own
                && listed
                && (rule == permission::SPECIFIED || rule == permission::SPECIFIED_FRIEND)
        }
        target::RECEIVED => {
            live && !own
                && (rule == permission::FRIEND
                    || listed
                        && (rule == permission::SPECIFIED || rule == permission::SPECIFIED_FRIEND))
        }
        target::PRIVATE => live && own && rule == permission::PRIVATE,
        target::OWN => live && own,
        target::PUBLIC_EXCLUDE_OWN_AND_FRIENDS => false,
        target::OWN_PENDING => own && o.meta.status == status::PENDING,
        target::OWN_REJECTED => own && o.meta.status == status::REJECTED,
        target::OWN_ALL => own,
        _ => live && o.readable_by(me, 0),
    }
}

pub fn matches(o: &Object, p: &DataStoreSearchParam, me: u64) -> bool {
    let within = |after: u64, before: u64, at: u64| {
        (after == UNSET_TIME || at >= after) && (before == UNSET_TIME || at <= before)
    };
    o.complete
        && targeted(o, p.search_target, me)
        && (p.owner_ids.is_empty() || p.owner_ids.contains(&o.meta.owner_id))
        && (p.destination_ids.is_empty()
            || p.destination_ids
                .iter()
                .any(|d| o.meta.permission.recipients.contains(d)))
        && (p.data_type == ANY_TYPE || p.data_type == o.meta.data_type)
        && (p.data_types.is_empty() || p.data_types.contains(&o.meta.data_type))
        && within(p.created_after, p.created_before, o.meta.create_time)
        && within(p.updated_after, p.updated_before, o.meta.update_time)
        && (p.refer_data_id == 0 || p.refer_data_id == o.meta.refer_data_id)
        && p.tags.iter().all(|t| o.meta.tags.contains(t))
        && (p.minimal_rating_frequency == 0
            || o.ratings
                .values()
                .any(|r| r.count >= p.minimal_rating_frequency))
}

pub fn sort(found: &mut [&Object], p: &DataStoreSearchParam) {
    let rating = |o: &Object, slot: u8| o.ratings.get(&slot).map(|r| (r.total, r.count));
    found.sort_by(|a, b| {
        let by = match p.result_order_column {
            column::SIZE => a.meta.size.cmp(&b.meta.size),
            column::NAME => a.meta.name.cmp(&b.meta.name),
            column::DATA_TYPE => a.meta.data_type.cmp(&b.meta.data_type),
            column::CREATED => a.meta.create_time.cmp(&b.meta.create_time),
            column::UPDATED => a.meta.update_time.cmp(&b.meta.update_time),
            c if column::RATING.contains(&c) => {
                let slot = c - column::RATING.start;
                rating(a, slot)
                    .map(|r| r.0)
                    .cmp(&rating(b, slot).map(|r| r.0))
            }
            c if column::AVERAGE.contains(&c) => {
                let slot = c - column::AVERAGE.start;
                let average = |o: &Object| {
                    rating(o, slot).map(|(total, count)| total as f64 / count.max(1) as f64)
                };
                average(a)
                    .partial_cmp(&average(b))
                    .unwrap_or(std::cmp::Ordering::Equal)
            }
            _ => std::cmp::Ordering::Equal,
        };
        let by = by.then(a.meta.data_id.cmp(&b.meta.data_id));
        if p.result_order == DESCENDING {
            by.reverse()
        } else {
            by
        }
    });
}
