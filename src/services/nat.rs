use super::Call;
use crate::nex::proto::nattraversal::nat_traversal;
use crate::nex::types::{StationUrl, datetime_now};

impl Call<'_> {
    fn probe(&self, targets: &[String], probe: &str) {
        let body = nat_traversal::request::initiate_probe(&probe.to_string());
        for target in targets {
            let cid = StationUrl::parse(target).number("RVCID") as u32;
            if let Some(client) = self.state.clients.get(&cid) {
                self.state.push(
                    client.pid,
                    nat_traversal::ID,
                    nat_traversal::method::INITIATE_PROBE,
                    &body,
                );
            }
        }
    }
}

impl nat_traversal::Handler for Call<'_> {
    fn request_probe_initiation(&mut self, target_urls: Vec<String>) -> Result<(), u32> {
        let probe = target_urls.first().cloned().unwrap_or_default();
        self.probe(&target_urls, &probe);
        Ok(())
    }

    fn initiate_probe(&mut self, _station_to_probe: String) -> Result<(), u32> {
        Ok(())
    }

    fn request_probe_initiation_ext(
        &mut self,
        target_urls: Vec<String>,
        station_to_probe: String,
    ) -> Result<(), u32> {
        self.probe(&target_urls, &station_to_probe);
        Ok(())
    }

    fn report_nat_traversal_result(&mut self, _cid: u32, _result: bool) -> Result<(), u32> {
        Ok(())
    }

    fn report_nat_properties(&mut self, _natm: u32, _natf: u32, _rtt: u32) -> Result<(), u32> {
        Ok(())
    }

    fn get_relay_signature_key(&mut self) -> Result<(i32, u64, String, u16, i32, u32), u32> {
        Ok((0, datetime_now(), String::new(), 0, 0, 0))
    }

    fn report_nat_traversal_result_detail(
        &mut self,
        _cid: u32,
        _result: bool,
        _detail: i32,
        _rtt: u32,
    ) -> Result<(), u32> {
        Ok(())
    }
}
