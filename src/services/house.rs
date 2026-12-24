use super::Call;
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
        Ok(common.get(&(pid, 0)).cloned().unwrap_or_default())
    }

    fn get_file(&mut self, data_id: u64) -> Result<(String, u32, Vec<u8>), u32> {
        self.file(data_id)
    }
}
