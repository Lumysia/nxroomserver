use super::Call;
use crate::nex::proto::datastore::{DataStoreMetaInfo, DataStoreSearchParam};
use crate::nex::proto::house::house;
use crate::nex::proto::matchmaking::PersistentGathering;
use crate::nex::wire::ResultRange;

impl house::Handler for Call<'_> {
    fn find_community_by_owner(
        &mut self,
        owner: u64,
        range: ResultRange,
    ) -> Result<Vec<PersistentGathering>, u32> {
        let gatherings = &self.state.gatherings;
        let owned = gatherings
            .store
            .values()
            .filter(|g| g.base.owner == owner)
            .filter_map(|g| g.to_community(gatherings.sessions_in(g.base.id)))
            .collect();
        Ok(range.apply(owned))
    }

    fn get_ranking_common_data(&mut self, pid: u64) -> Result<Vec<u8>, u32> {
        let common = &self.state.ranking.common_data;
        let pid = self.holder_among(pid, common.keys().map(|(pid, _)| *pid));
        Ok(common.get(&(pid, 0)).cloned().unwrap_or_default())
    }

    fn get_file(&mut self, data_id: u64) -> Result<(String, u32, Vec<u8>), u32> {
        self.file(data_id)
    }

    fn find_objects(
        &mut self,
        data_types: Vec<u16>,
        owner_ids: Vec<u64>,
    ) -> Result<Vec<DataStoreMetaInfo>, u32> {
        Ok(self.objects(DataStoreSearchParam {
            search_target: 0,
            data_types,
            owner_ids,
            ..Default::default()
        }))
    }

    fn get_persistent_objects(&mut self, owner: u64) -> Result<Vec<DataStoreMetaInfo>, u32> {
        Ok(self.persistent_objects(owner))
    }
}
