use std::collections::BTreeMap;

use super::Call;
use crate::nex::proto::aauser::{ApplicationInfo, aa_user};
use crate::nex::proto::account::{AccountData, BasicAccountInfo, account};
use crate::nex::proto::debug::{ApiCall, ApiCallSummary, debug};
use crate::nex::proto::health::health;
use crate::nex::proto::monitoring::monitoring;
use crate::nex::proto::remotelog::remote_log_device;
use crate::nex::proto::screening::{
    ScreeningDataStoreContentParam, ScreeningUgcViolationParam, screening,
};
use crate::nex::result;
use crate::nex::types::datetime_now;
use crate::nex::wire::{AnyData, ResultRange};

#[derive(Default)]
pub struct Misc {
    custom_data: BTreeMap<u64, (AnyData, AnyData)>,
    statuses: BTreeMap<u64, String>,
    applications: BTreeMap<u64, Vec<ApplicationInfo>>,
    recording: bool,
    pub profile_names: BTreeMap<u64, String>,
}

impl Call<'_> {
    fn name_of(&self, pid: u64) -> String {
        self.state.account_of(pid).unwrap_or(pid).to_string()
    }

    fn accounts_named(&self, wanted: &str, range: &ResultRange) -> Vec<BasicAccountInfo> {
        let wanted = wanted.trim_matches('%');
        let found = self
            .state
            .players()
            .into_iter()
            .map(|pid| BasicAccountInfo {
                revision: 0,
                pid,
                name: self.name_of(pid),
            })
            .filter(|info| info.name.contains(wanted))
            .collect();
        range.apply(found)
    }
}

impl health::Handler for Call<'_> {
    fn ping_daemon(&mut self) -> Result<bool, u32> {
        Ok(true)
    }
    fn ping_database(&mut self) -> Result<bool, u32> {
        Ok(true)
    }
    fn run_sanity_check(&mut self) -> Result<bool, u32> {
        Ok(true)
    }
    fn fix_sanity_errors(&mut self) -> Result<bool, u32> {
        Ok(true)
    }
}

impl monitoring::Handler for Call<'_> {
    fn ping_daemon(&mut self) -> Result<bool, u32> {
        Ok(true)
    }
    fn get_cluster_members(&mut self) -> Result<Vec<String>, u32> {
        Ok(Vec::new())
    }
}

impl debug::Handler for Call<'_> {
    fn enable_api_recorder(&mut self) -> Result<(), u32> {
        self.state.misc.recording = true;
        Ok(())
    }
    fn disable_api_recorder(&mut self) -> Result<(), u32> {
        self.state.misc.recording = false;
        Ok(())
    }
    fn is_api_recorder_enabled(&mut self) -> Result<bool, u32> {
        Ok(self.state.misc.recording)
    }
    fn get_api_calls(
        &mut self,
        _pids: Vec<u64>,
        _start: u64,
        _end: u64,
    ) -> Result<Vec<ApiCall>, u32> {
        Ok(Vec::new())
    }
    fn get_api_call_summary(
        &mut self,
        _pid: u64,
        _start: u64,
        _end: u64,
        _only_limit_exceeded: bool,
    ) -> Result<Vec<ApiCallSummary>, u32> {
        Ok(Vec::new())
    }
}

impl remote_log_device::Handler for Call<'_> {
    fn log(&mut self, message: String) -> Result<(), u32> {
        log::info!("{:#x} says: {message}", self.me);
        Ok(())
    }
}

impl screening::Handler for Call<'_> {
    fn report_data_store_content(
        &mut self,
        content_param: ScreeningDataStoreContentParam,
        violation_param: ScreeningUgcViolationParam,
    ) -> Result<(), u32> {
        log::info!(
            "{:#x} reported stored object {} (category {})",
            self.me,
            content_param.data_id,
            violation_param.category
        );
        Ok(())
    }
}

impl aa_user::Handler for Call<'_> {
    fn register_application(&mut self, title_id: u64) -> Result<(), u32> {
        let list = self.state.misc.applications.entry(self.me).or_default();
        if !list.iter().any(|a| a.title_id == title_id) {
            list.push(ApplicationInfo {
                revision: 0,
                title_id,
                title_version: 0,
            });
        }
        Ok(())
    }
    fn unregister_application(&mut self, title_id: u64) -> Result<(), u32> {
        if let Some(list) = self.state.misc.applications.get_mut(&self.me) {
            list.retain(|a| a.title_id != title_id);
        }
        Ok(())
    }
    fn set_application_info(&mut self, application_info: Vec<ApplicationInfo>) -> Result<(), u32> {
        self.state
            .misc
            .applications
            .insert(self.me, application_info);
        Ok(())
    }
    fn get_application_info(&mut self) -> Result<Vec<ApplicationInfo>, u32> {
        Ok(self
            .state
            .misc
            .applications
            .get(&self.me)
            .cloned()
            .unwrap_or_default())
    }
}

impl account::Handler for Call<'_> {
    fn create_account(
        &mut self,
        _name: String,
        _key: String,
        _groups: u32,
        _email: String,
    ) -> Result<u32, u32> {
        Err(result::ACCESS_DENIED)
    }
    fn delete_account(&mut self, _pid: u64) -> Result<(), u32> {
        Err(result::ACCESS_DENIED)
    }
    fn disable_account(&mut self, _pid: u64, _until: u64, _message: String) -> Result<u32, u32> {
        Err(result::ACCESS_DENIED)
    }
    fn change_password(&mut self, _new_key: String) -> Result<bool, u32> {
        Ok(true)
    }
    fn test_capability(&mut self, _capability: u32) -> Result<bool, u32> {
        Ok(true)
    }
    fn get_name(&mut self, pid: u64) -> Result<String, u32> {
        Ok(self.name_of(pid))
    }
    fn get_account_data(&mut self) -> Result<(u32, AccountData), u32> {
        Ok((result::SUCCESS, self.retrieve_account()?.0))
    }
    fn get_private_data(&mut self) -> Result<(bool, AnyData), u32> {
        let data = self.state.misc.custom_data.get(&self.me);
        Ok((
            data.is_some(),
            data.map(|d| d.1.clone()).unwrap_or_default(),
        ))
    }
    fn get_public_data(&mut self, pid: u64) -> Result<(bool, AnyData), u32> {
        let data = self.state.misc.custom_data.get(&pid);
        Ok((
            data.is_some(),
            data.map(|d| d.0.clone()).unwrap_or_default(),
        ))
    }
    fn get_multiple_public_data(&mut self, pids: Vec<u64>) -> Result<(bool, Vec<AnyData>), u32> {
        let data = &self.state.misc.custom_data;
        let found: Vec<AnyData> = pids
            .iter()
            .filter_map(|pid| data.get(pid).map(|d| d.0.clone()))
            .collect();
        Ok((found.len() == pids.len(), found))
    }
    fn update_account_name(&mut self, _name: String) -> Result<u32, u32> {
        Ok(result::SUCCESS)
    }
    fn update_account_email(&mut self, _email: String) -> Result<u32, u32> {
        Ok(result::SUCCESS)
    }
    fn update_custom_data(
        &mut self,
        public_data: AnyData,
        private_data: AnyData,
    ) -> Result<u32, u32> {
        self.state
            .misc
            .custom_data
            .insert(self.me, (public_data, private_data));
        Ok(result::SUCCESS)
    }
    fn find_by_name_like(
        &mut self,
        _groups: u32,
        like: String,
        range: ResultRange,
    ) -> Result<Vec<BasicAccountInfo>, u32> {
        Ok(self.accounts_named(&like, &range))
    }
    fn update_account_expiry_date(
        &mut self,
        _pid: u64,
        _expiry: u64,
        _message: String,
    ) -> Result<(), u32> {
        Err(result::ACCESS_DENIED)
    }
    fn update_account_effective_date(
        &mut self,
        _pid: u64,
        _effective_from: u64,
        _message: String,
    ) -> Result<(), u32> {
        Err(result::ACCESS_DENIED)
    }
    fn update_status(&mut self, status: String) -> Result<(), u32> {
        self.state.misc.statuses.insert(self.me, status);
        Ok(())
    }
    fn get_status(&mut self, pid: u64) -> Result<String, u32> {
        Ok(self
            .state
            .misc
            .statuses
            .get(&pid)
            .cloned()
            .unwrap_or_default())
    }
    fn get_last_connection_stats(&mut self, _pid: u64) -> Result<(u64, u64, u64), u32> {
        let now = datetime_now();
        Ok((now, now, now))
    }
    fn reset_password(&mut self) -> Result<bool, u32> {
        Ok(true)
    }
    fn create_account_with_custom_data(
        &mut self,
        _name: String,
        _key: String,
        _groups: u32,
        _email: String,
        _public_data: AnyData,
        _private_data: AnyData,
    ) -> Result<(), u32> {
        Err(result::ACCESS_DENIED)
    }
    fn retrieve_account(&mut self) -> Result<(AccountData, AnyData, AnyData), u32> {
        let (public, private) = self
            .state
            .misc
            .custom_data
            .get(&self.me)
            .cloned()
            .unwrap_or_default();
        let account = AccountData {
            revision: 0,
            pid: self.me,
            name: self.name_of(self.me),
            groups: 0,
            email: String::new(),
            creation_date: datetime_now(),
            effective_date: datetime_now(),
            not_effective_message: String::new(),
            expiry_date: 0,
            expired_message: String::new(),
        };
        Ok((account, public, private))
    }
    fn update_account(
        &mut self,
        _key: String,
        _email: String,
        public_data: AnyData,
        private_data: AnyData,
    ) -> Result<(), u32> {
        self.update_custom_data(public_data, private_data)
            .map(|_| ())
    }
    fn change_password_by_guest(
        &mut self,
        _name: String,
        _email: String,
        _key: String,
    ) -> Result<(), u32> {
        Err(result::ACCESS_DENIED)
    }
    fn custom_create_account(
        &mut self,
        _name: String,
        _key: String,
        _groups: u32,
        _email: String,
        _auth_data: AnyData,
    ) -> Result<u64, u32> {
        Ok(self.me)
    }
    fn nintendo_create_account(
        &mut self,
        _name: String,
        _key: String,
        _groups: u32,
        _email: String,
        _auth_data: AnyData,
    ) -> Result<(u64, String), u32> {
        Ok((self.me, String::new()))
    }
    fn lookup_or_create_account(
        &mut self,
        _name: String,
        _key: String,
        _groups: u32,
        _email: String,
        _auth_data: AnyData,
    ) -> Result<u64, u32> {
        Ok(self.me)
    }
    fn disconnect_principal(&mut self, _pid: u64) -> Result<bool, u32> {
        Err(result::ACCESS_DENIED)
    }
    fn disconnect_all_principals(&mut self) -> Result<bool, u32> {
        Err(result::ACCESS_DENIED)
    }
}
