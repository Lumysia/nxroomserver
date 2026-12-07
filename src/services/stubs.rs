use super::{Caller, Handled};
use crate::nex::result;
use crate::nex::stream::{Reader, Writer};
use crate::server::Hub;

pub fn call(
    _hub: &Hub,
    _caller: &Caller,
    _protocol: u16,
    _method: u32,
    _r: &mut Reader,
    _w: &mut Writer,
) -> Handled {
    Err(result::NOT_IMPLEMENTED)
}
