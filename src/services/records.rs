use std::collections::HashMap;

use super::{Caller, Handled, protocol};
use crate::nex::result;
use crate::nex::stream::{Reader, Writer};
use crate::nex::types::datetime_now;
use crate::server::Hub;

const DATASTORE_NOT_FOUND: u32 = 0x8069_0004;
const RANKING_NOT_FOUND: u32 = 0x8067_0005;

#[derive(Default)]
pub struct Records {
    scores: HashMap<u32, HashMap<u64, u32>>,
    common_data: HashMap<u64, Vec<u8>>,
}

impl Records {
    fn ranked(&self, category: u32) -> Vec<(u64, u32)> {
        let mut rows: Vec<(u64, u32)> = self
            .scores
            .get(&category)
            .map(|s| s.iter().map(|(p, s)| (*p, *s)).collect())
            .unwrap_or_default();
        rows.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
        rows
    }

    fn write_rank_data(&self, w: &mut Writer, rows: &[(usize, u64, u32)]) {
        w.u32(rows.len() as u32);
        for (rank, pid, score) in rows {
            w.structure(0, |w| {
                w.u64(0).u64(0).pid(*pid).u32(*rank as u32 + 1).u32(*score);
                self.write_common_data(w, *pid);
            });
        }
    }

    fn write_common_data(&self, w: &mut Writer, pid: u64) {
        match self.common_data.get(&pid) {
            Some(raw) => {
                w.raw(raw);
            }
            None => {
                w.structure(0, |w| {
                    w.string("").qbuffer(&[]).qbuffer(&[]);
                });
            }
        }
    }

    fn write_info(&self, w: &mut Writer, rows: Vec<(usize, u64, u32)>, total: usize) {
        w.structure(0, |w| {
            self.write_rank_data(w, &rows);
            w.u32(total as u32).u32(total as u32).i32(0);
        });
    }
}

pub fn call(
    hub: &Hub,
    caller: &Caller,
    protocol: u16,
    method: u32,
    r: &mut Reader,
    w: &mut Writer,
) -> Handled {
    let mut state = crate::sync::lock(&hub.state);
    let records = &mut state.records;
    match (protocol, method) {
        (protocol::RANKING2, 1) => {
            let scores = r.list(|r| r.structure(|r, _| Ok((r.u64()?, r.u32()?, r.u32()?))))?;
            for (_, category, score) in scores {
                records
                    .scores
                    .entry(category)
                    .or_default()
                    .insert(caller.pid, score);
            }
        }
        (protocol::RANKING2, 2) => {
            r.u32()?;
            let pid = r.pid()?;
            records.write_common_data(w, if pid == 0 { caller.pid } else { pid });
        }
        (protocol::RANKING2, 3) => {
            let (version, body) = r.structure_raw()?;
            let mut raw = Writer::new();
            raw.u8(version).buffer(body);
            records.common_data.insert(caller.pid, raw.into_bytes());
        }
        (protocol::RANKING2, 4) => {
            records.common_data.remove(&caller.pid);
        }
        (protocol::RANKING2, 5) => {
            let (pid, category, offset, count, mode) = r.structure(|r, _| {
                r.u64()?;
                let pid = r.pid()?;
                let category = r.u32()?;
                let offset = r.u32()? as usize;
                let count = r.u32()? as usize;
                r.u32()?;
                r.u32()?;
                Ok((pid, category, offset, count, r.u8()?))
            })?;
            let ranked = records.ranked(category);
            let start = match mode {
                1 => ranked
                    .iter()
                    .position(|(p, _)| *p == if pid == 0 { caller.pid } else { pid })
                    .map(|i| i.saturating_sub(count / 2))
                    .unwrap_or(0),
                _ => offset,
            };
            let rows = ranked
                .iter()
                .enumerate()
                .skip(start)
                .take(count.max(1))
                .map(|(i, (p, s))| (i, *p, *s))
                .collect();
            records.write_info(w, rows, ranked.len());
        }
        (protocol::RANKING2, 6) => {
            let category = r.structure(|r, _| r.u32())?;
            let pids = r.list(|r| r.pid())?;
            let ranked = records.ranked(category);
            let rows = ranked
                .iter()
                .enumerate()
                .filter(|(_, (p, _))| pids.contains(p))
                .map(|(i, (p, s))| (i, *p, *s))
                .collect();
            records.write_info(w, rows, ranked.len());
        }
        (protocol::RANKING2, 7) => {
            w.structure(0, |w| {
                w.u32(0)
                    .u32(u32::MAX)
                    .u32(1000)
                    .u16(0)
                    .u8(0)
                    .u8(0)
                    .u8(0)
                    .u8(0)
                    .bool(false);
            });
        }
        (protocol::RANKING2, 10) => {
            let (category, score) = r.structure(|r, _| {
                let category = r.u32()?;
                r.u8()?;
                Ok((category, r.u32()?))
            })?;
            let ranked = records.ranked(category);
            let rank = ranked.iter().filter(|(_, s)| *s > score).count() as u32 + 1;
            w.structure(0, |w| {
                w.u32(rank)
                    .u32(ranked.len() as u32)
                    .u32(score)
                    .u32(category)
                    .i32(0)
                    .u8(0);
            });
        }
        (protocol::RANKING, 1..=5 | 7 | 8) => {}
        (protocol::RANKING, 6) => return Err(RANKING_NOT_FOUND),
        (protocol::RANKING, 9 | 12 | 13 | 14) => {
            w.structure(0, |w| {
                w.u32(0).u32(0).u64(datetime_now());
            });
        }
        (protocol::RANKING, 10) => {
            w.u32(0);
        }
        (protocol::DATA_STORE, 8 | 16 | 25 | 29 | 33 | 34) => return Err(DATASTORE_NOT_FOUND),
        (protocol::DATA_STORE, 12 | 46) => {
            w.structure(0, |w| {
                w.u32(0).u32(0).u8(0);
            });
        }
        (protocol::DATA_STORE, 20 | 28) => {
            w.u32(0);
        }
        (protocol::DATA_STORE, 9 | 30 | 35 | 36 | 45) => {
            w.u32(0).u32(0);
        }
        (protocol::DATA_STORE, 14 | 27) => {
            w.u32(0).bool(false);
        }
        (protocol::DATA_STORE, 22 | 31 | 32) => {}
        (protocol::HEALTH, 1..=4) => {
            w.bool(true);
        }
        _ => return Err(result::NOT_IMPLEMENTED),
    }
    Ok(())
}
