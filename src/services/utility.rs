use super::{Caller, Handled};
use crate::nex::result;
use crate::nex::stream::{Reader, Writer};
use crate::server::Hub;

pub fn call(_hub: &Hub, caller: &Caller, method: u32, _r: &mut Reader, w: &mut Writer) -> Handled {
    match method {
        1 => {
            w.u64(rand::random::<u64>() >> 1);
        }
        2 => {
            w.structure(0, |w| {
                w.u64(rand::random::<u64>() >> 1).u64(rand::random());
            });
        }
        3 | 4 => {}
        5 => {
            w.structure(0, |w| {
                w.u64(caller.pid).u64(0);
            });
        }
        6 => {
            w.u32(0);
        }
        7 | 8 => {
            w.u32(0);
        }
        _ => return Err(result::NOT_IMPLEMENTED),
    }
    Ok(())
}
