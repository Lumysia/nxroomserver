use crate::nex::proto::matchmaking::PersistentGathering;
use crate::nex::proto::matchmaking_mhxx::{
    FriendUserInfo, FriendUserParam, matchmake_extension_mhxx,
};
use crate::nex::wire::ResultRange;
use crate::services::Call;

const ONLINE: u32 = 1;

impl Call<'_> {
    fn friend(&self, pid: u64) -> FriendUserInfo {
        FriendUserInfo {
            revision: 0,
            pid,
            name: self
                .state
                .misc
                .profile_names
                .get(&pid)
                .cloned()
                .unwrap_or_default(),
            presence: if self.state.cid_of(pid).is_some() {
                ONLINE
            } else {
                0
            },
        }
    }
}

impl matchmake_extension_mhxx::Handler for Call<'_> {
    fn update_friend_user_profile(&mut self, param: FriendUserParam) -> Result<(), u32> {
        self.state.misc.profile_names.insert(self.me, param.name);
        Ok(())
    }

    fn get_friend_user_profiles(&mut self, pids: Vec<u64>) -> Result<Vec<FriendUserInfo>, u32> {
        Ok(pids.iter().map(|pid| self.friend(*pid)).collect())
    }

    fn get_friends(&mut self) -> Result<Vec<FriendUserInfo>, u32> {
        let players = self.state.players();
        Ok(players
            .into_iter()
            .filter(|pid| *pid != self.me)
            .map(|pid| self.friend(pid))
            .collect())
    }

    fn add_friends(&mut self, _pids: Vec<u64>) -> Result<(), u32> {
        Ok(())
    }

    fn remove_friend(&mut self, _pid: u64) -> Result<(), u32> {
        Ok(())
    }

    fn find_community_by_owner(
        &mut self,
        id: u64,
        range: ResultRange,
    ) -> Result<Vec<PersistentGathering>, u32> {
        let gatherings = &self.state.gatherings;
        let owned = gatherings
            .store
            .values()
            .filter(|g| g.base.owner == id)
            .filter_map(|g| g.to_community(gatherings.sessions_in(g.base.id)))
            .collect();
        Ok(range.apply(owned))
    }
}
