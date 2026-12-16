use super::Call;
use crate::nex::proto::secure::{ConnectionData, secure_connection};
use crate::nex::result;
use crate::nex::types::StationUrl;
use crate::nex::wire::AnyData;

impl Call<'_> {
    fn register_urls(&mut self, urls: &[String], with_public: bool) -> String {
        let mut urls: Vec<StationUrl> = urls.iter().map(|u| StationUrl::parse(u)).collect();
        let mut public = urls
            .first()
            .cloned()
            .unwrap_or_else(|| StationUrl::new("prudp", &[]));
        public.set("type", 3);
        public.set("natm", 0);
        public.set("natf", 0);
        for url in urls.iter_mut().chain(std::iter::once(&mut public)) {
            url.set("PID", self.me);
            url.set("RVCID", self.cid);
        }
        if with_public {
            urls.push(public.clone());
        }
        if let Some(client) = self.state.clients.get_mut(&self.cid) {
            client.urls = urls;
        }
        public.to_string()
    }

    fn urls_of(&self, pid: u64) -> Option<Vec<String>> {
        let cid = self.state.cid_of(pid)?;
        let client = self.state.clients.get(&cid)?;
        Some(client.urls.iter().map(ToString::to_string).collect())
    }
}

impl secure_connection::Handler for Call<'_> {
    fn register(&mut self, urls: Vec<String>) -> Result<(u32, u32, String), u32> {
        let public = self.register_urls(&urls, true);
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
        let public = self.register_urls(&urls, true);
        Ok((result::SUCCESS, self.cid, public))
    }

    fn test_connectivity(&mut self) -> Result<(), u32> {
        Ok(())
    }

    fn update_urls(&mut self, urls: Vec<String>) -> Result<(), u32> {
        self.register_urls(&urls, false);
        Ok(())
    }

    fn replace_url(&mut self, url: String, new: String) -> Result<(), u32> {
        let (old, new) = (StationUrl::parse(&url), StationUrl::parse(&new));
        if let Some(client) = self.state.clients.get_mut(&self.cid) {
            for url in client.urls.iter_mut().filter(|u| {
                u.get("address") == old.get("address") && u.get("port") == old.get("port")
            }) {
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
