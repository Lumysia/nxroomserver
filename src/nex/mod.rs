pub mod dynamic;
pub mod kerberos;
pub mod proto;
pub mod prudp;
pub mod rmc;
pub mod stream;
pub mod types;
pub mod wire;

pub mod result {
    pub const NOT_IMPLEMENTED: u32 = 0x8001_0002;
    pub const ACCESS_DENIED: u32 = 0x8001_0006;
    pub const INVALID_ARGUMENT: u32 = 0x8001_000A;
    pub const INVALID_PASSWORD: u32 = 0x8003_0065;
    pub const SESSION_VOID: u32 = 0x8003_0073;
    pub const SESSION_FULL: u32 = 0x8003_00C8;
    pub const NOT_PARTICIPATED: u32 = 0x8003_00D4;
    pub const SESSION_CLOSED: u32 = 0x8003_00DB;
    pub const SUCCESS: u32 = 0x0001_0001;
}
