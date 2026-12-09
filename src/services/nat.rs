use super::{Caller, Handled, protocol};
use crate::nex::result;
use crate::nex::stream::{Reader, Writer};
use crate::nex::types::StationUrl;
use crate::server::{Hub, Push};

pub fn call(hub: &Hub, _caller: &Caller, method: u32, r: &mut Reader, w: &mut Writer) -> Handled {
    match method {
        1 | 3 => {
            let targets: Vec<StationUrl> = r
                .list(|r| r.string())?
                .iter()
                .map(|s| StationUrl::parse(s))
                .collect();
            let probe = if method == 3 {
                r.string()?
            } else {
                targets.first().map(ToString::to_string).unwrap_or_default()
            };
            let mut body = Writer::new();
            body.string(&probe);
            let state = crate::sync::lock(&hub.state);
            for target in &targets {
                let cid = target.number("RVCID") as u32;
                if let Some(client) = state.clients.get(&cid) {
                    let _ = client.push.send(Push::Call {
                        protocol: protocol::NAT_TRAVERSAL,
                        method: 2,
                        body: body.bytes.clone(),
                    });
                }
            }
        }
        2 | 4 | 5 | 7 => {}
        6 => {
            w.i32(0).u64(0).string("").u16(0).i32(0).u32(0);
        }
        _ => return Err(result::NOT_IMPLEMENTED),
    }
    Ok(())
}
