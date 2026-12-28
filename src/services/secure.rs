use super::Call;
use crate::nex::proto::secure::{ConnectionData, secure_connection};
use crate::nex::result;
use crate::nex::types::StationUrl;
use crate::nex::wire::AnyData;

impl Call<'_> {
    fn own_url(&self, url: &str) -> StationUrl {
        let mut url = StationUrl::parse(url);
        url.set("PID", self.me);
        url.set("RVCID", self.cid);
        url
    }

    fn register_urls(&mut self, urls: &[String]) -> String {
        let mut urls: Vec<StationUrl> = urls.iter().map(|url| self.own_url(url)).collect();
        let Some(public) = urls.first_mut() else {
            return String::new();
        };
        public.set("type", StationUrl::DIRECT);
        let public = public.to_string();
        if let Some(client) = self.state.clients.get_mut(&self.cid) {
            client.urls = urls;
        }
        public
    }

    fn urls_of(&self, pid: u64) -> Option<Vec<String>> {
        let cid = self.state.cid_of(pid)?;
        let client = self.state.clients.get(&cid)?;
        Some(client.urls.iter().map(ToString::to_string).collect())
    }
}

impl secure_connection::Handler for Call<'_> {
    fn register(&mut self, urls: Vec<String>) -> Result<(u32, u32, String), u32> {
        let public = self.register_urls(&urls);
        Ok((result::SUCCESS, self.cid, public))
    }

    fn request_connection_data(
        &mut self,
        _cid: u32,
        pid: u64,
    ) -> Result<(bool, Vec<ConnectionData>), u32> {
        let cid = self.state.cid_of(pid).unwrap_or(0);
        let data: Vec<ConnectionData> = self
            .urls_of(pid)
            .unwrap_or_default()
            .into_iter()
            .map(|station| ConnectionData {
                revision: 0,
                station,
                connection_id: cid,
            })
            .collect();
        Ok((!data.is_empty(), data))
    }

    fn request_urls(&mut self, _cid: u32, pid: u64) -> Result<(bool, Vec<String>), u32> {
        let urls = self.urls_of(pid);
        Ok((urls.is_some(), urls.unwrap_or_default()))
    }

    fn register_ex(
        &mut self,
        urls: Vec<String>,
        _login_data: AnyData,
    ) -> Result<(u32, u32, String), u32> {
        let public = self.register_urls(&urls);
        Ok((result::SUCCESS, self.cid, public))
    }

    fn test_connectivity(&mut self) -> Result<(), u32> {
        Ok(())
    }

    fn update_urls(&mut self, urls: Vec<String>) -> Result<(), u32> {
        self.register_urls(&urls);
        Ok(())
    }

    fn replace_url(&mut self, url: String, new: String) -> Result<(), u32> {
        let (old, mut new) = (StationUrl::parse(&url), self.own_url(&new));
        if let Some(client) = self.state.clients.get_mut(&self.cid) {
            for url in client.urls.iter_mut().filter(|u| {
                u.get("address") == old.get("address") && u.get("port") == old.get("port")
            }) {
                new.set("type", url.number("type"));
                *url = new.clone();
            }
        }
        Ok(())
    }

    fn send_report(&mut self, report_id: u32, data: Vec<u8>) -> Result<(), u32> {
        log::debug!(
            "report {report_id} from {:#x} ({} bytes)",
            self.me,
            data.len()
        );
        Ok(())
    }
}
