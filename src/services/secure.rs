use super::{Caller, Handled};
use crate::nex::result;
use crate::nex::stream::{Reader, Writer};
use crate::nex::types::StationUrl;
use crate::server::Hub;

pub fn call(hub: &Hub, caller: &Caller, method: u32, r: &mut Reader, w: &mut Writer) -> Handled {
    match method {
        1 | 4 => {
            let urls = station_urls(r)?;
            let public = public_url(&urls, caller);
            set_urls(hub, caller, urls, Some(public.clone()));
            w.result(result::SUCCESS)
                .u32(caller.cid)
                .string(&public.to_string());
        }
        3 => {
            let _cid = r.u32()?;
            let pid = r.pid()?;
            let state = crate::sync::lock(&hub.state);
            let urls = state
                .cid_of(pid)
                .and_then(|cid| state.clients.get(&cid))
                .map(|c| c.urls.clone());
            w.bool(urls.is_some())
                .list(&urls.unwrap_or_default(), |w, u| {
                    w.string(&u.to_string());
                });
        }
        5 | 8 => {}
        6 => {
            let urls = station_urls(r)?;
            set_urls(hub, caller, urls, None);
        }
        7 => {
            let old = StationUrl::parse(&r.string()?);
            let new = StationUrl::parse(&r.string()?);
            let mut state = crate::sync::lock(&hub.state);
            if let Some(client) = state.clients.get_mut(&caller.cid) {
                for url in client.urls.iter_mut().filter(|u| {
                    u.get("address") == old.get("address") && u.get("port") == old.get("port")
                }) {
                    *url = new.clone();
                }
            }
        }
        _ => return Err(result::NOT_IMPLEMENTED),
    }
    Ok(())
}

fn station_urls(r: &mut Reader) -> Result<Vec<StationUrl>, u32> {
    Ok(r.list(|r| r.string())?
        .iter()
        .map(|s| StationUrl::parse(s))
        .collect())
}

fn public_url(urls: &[StationUrl], caller: &Caller) -> StationUrl {
    let mut public = urls
        .first()
        .cloned()
        .unwrap_or_else(|| StationUrl::new("prudp", &[]));
    public.set("type", 3);
    public.set("natm", 0);
    public.set("natf", 0);
    public.set("PID", caller.pid);
    public.set("RVCID", caller.cid);
    public
}

fn set_urls(hub: &Hub, caller: &Caller, mut urls: Vec<StationUrl>, public: Option<StationUrl>) {
    let mut state = crate::sync::lock(&hub.state);
    if let Some(client) = state.clients.get_mut(&caller.cid) {
        for url in &mut urls {
            url.set("PID", caller.pid);
            url.set("RVCID", caller.cid);
        }
        urls.extend(public);
        client.urls = urls;
    }
}
