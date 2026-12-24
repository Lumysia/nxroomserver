use std::collections::BTreeMap;

use super::Call;
use super::records::{Listing, hex_u64};
use crate::nex::proto::utility::{UniqueIdInfo, utility};
use crate::nex::stream::{Reader, Writer};

#[derive(Default)]
pub struct UniqueIds {
    passwords: BTreeMap<u64, u64>,
    associated: BTreeMap<u64, Vec<UniqueIdInfo>>,
}

impl UniqueIds {
    pub fn list(&self, listing: &mut Listing) {
        for (pid, infos) in &self.associated {
            let mut w = Writer::new();
            w.list(infos, |w, info| {
                w.u64(info.unique_id).u64(info.password);
            });
            listing.add(format!("ids/{pid:016x}"), *pid, w.into_bytes());
        }
    }

    pub fn take(&mut self, key: &str, value: Option<&[u8]>) -> Option<()> {
        let pid = hex_u64(key.strip_prefix("ids/")?)?;
        match value {
            Some(bytes) => {
                let infos = Reader::new(bytes)
                    .list(|r| {
                        Ok(UniqueIdInfo {
                            revision: 0,
                            unique_id: r.u64()?,
                            password: r.u64()?,
                        })
                    })
                    .ok()?;
                for info in &infos {
                    self.passwords.insert(info.unique_id, info.password);
                }
                self.associated.insert(pid, infos);
            }
            None => {
                self.associated.remove(&pid);
            }
        }
        Some(())
    }

    fn acquire(&mut self) -> UniqueIdInfo {
        let info = loop {
            let unique_id = rand::random::<u64>() >> 1;
            if unique_id != 0 && !self.passwords.contains_key(&unique_id) {
                break UniqueIdInfo {
                    revision: 0,
                    unique_id,
                    password: rand::random(),
                };
            }
        };
        self.passwords.insert(info.unique_id, info.password);
        info
    }
}

impl utility::Handler for Call<'_> {
    fn acquire_nex_unique_id(&mut self) -> Result<u64, u32> {
        Ok(self.state.utility.acquire().unique_id)
    }

    fn acquire_nex_unique_id_with_password(&mut self) -> Result<UniqueIdInfo, u32> {
        Ok(self.state.utility.acquire())
    }

    fn associate_nex_unique_id_with_my_principal_id(
        &mut self,
        info: UniqueIdInfo,
    ) -> Result<(), u32> {
        self.associate_nex_unique_ids_with_my_principal_id(vec![info])
    }

    fn associate_nex_unique_ids_with_my_principal_id(
        &mut self,
        infos: Vec<UniqueIdInfo>,
    ) -> Result<(), u32> {
        for info in &infos {
            self.state
                .utility
                .passwords
                .insert(info.unique_id, info.password);
        }
        self.state.utility.associated.insert(self.me, infos);
        Ok(())
    }

    fn get_associated_nex_unique_id_with_my_principal_id(&mut self) -> Result<UniqueIdInfo, u32> {
        Ok(self
            .get_associated_nex_unique_ids_with_my_principal_id()?
            .into_iter()
            .next()
            .unwrap_or_default())
    }

    fn get_associated_nex_unique_ids_with_my_principal_id(
        &mut self,
    ) -> Result<Vec<UniqueIdInfo>, u32> {
        Ok(self
            .state
            .utility
            .associated
            .get(&self.me)
            .cloned()
            .unwrap_or_default())
    }

    fn get_integer_settings(&mut self, index: u32) -> Result<Vec<(u16, i32)>, u32> {
        Ok(self.hub.title.integer_settings(index))
    }

    fn get_string_settings(&mut self, _index: u32) -> Result<Vec<(u16, String)>, u32> {
        Ok(Vec::new())
    }
}
