use std::ffi::{CString, c_char, c_void};
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4};
use std::sync::{Mutex, Once};

use crate::natcheck::Servers;

pub type LogFn = extern "C" fn(*const c_char, *mut c_void);
pub type RecordFn = extern "C" fn(u64, *const c_char, *const u8, usize, bool, *mut c_void);

struct Sink {
    log: LogFn,
    context: usize,
}

static SINK: Mutex<Option<Sink>> = Mutex::new(None);
static RUNNING: Mutex<Option<(tokio::runtime::Runtime, crate::Server)>> = Mutex::new(None);
static LOGGER: Once = Once::new();

struct Logger;

impl log::Log for Logger {
    fn enabled(&self, metadata: &log::Metadata) -> bool {
        metadata.level() <= log::Level::Info
            && metadata.target().starts_with(env!("CARGO_CRATE_NAME"))
    }

    fn log(&self, record: &log::Record) {
        if !self.enabled(record.metadata()) {
            return;
        }
        if let Some(sink) = crate::sync::lock(&SINK).as_ref()
            && let Ok(line) = CString::new(format!("room server: {}", record.args()))
        {
            (sink.log)(line.as_ptr(), sink.context as *mut c_void);
        }
    }

    fn flush(&self) {}
}

/// Starts the server and returns its local port, 0 on failure. `record` is told every change
/// to a record that outlives the room: the account that owns it, its key, and its value or,
/// with `removed`, that it is gone.
///
/// # Safety
/// `log` and `record` are called from server threads with `context` until `roomserver_stop`
/// returns; the key and value they are given live only for the call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn roomserver_start(
    title_id: u64,
    log: Option<LogFn>,
    record: Option<RecordFn>,
    context: *mut c_void,
) -> u16 {
    LOGGER.call_once(|| {
        if log::set_logger(&Logger).is_ok() {
            log::set_max_level(log::LevelFilter::Info);
        }
    });
    *crate::sync::lock(&SINK) = log.map(|log| Sink {
        log,
        context: context as usize,
    });
    roomserver_stop();
    let Ok(runtime) = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .thread_name("roomserver")
        .enable_all()
        .build()
    else {
        return 0;
    };
    let Ok(server) = runtime.block_on(crate::start(
        SocketAddr::from((Ipv4Addr::LOCALHOST, 0)),
        title_id,
    )) else {
        runtime.shutdown_background();
        return 0;
    };
    let port = server.address.port();
    if let Some(record) = record
        && let Some(mut kept) = server.kept()
    {
        let context = context as usize;
        runtime.spawn(async move {
            while let Some(change) = kept.recv().await {
                let Ok(key) = CString::new(change.key) else {
                    continue;
                };
                let value = change.value.as_deref().unwrap_or_default();
                record(
                    change.account,
                    key.as_ptr(),
                    value.as_ptr(),
                    value.len(),
                    change.value.is_none(),
                    context as *mut c_void,
                );
            }
        });
    }
    *crate::sync::lock(&RUNNING) = Some((runtime, server));
    port
}

#[unsafe(no_mangle)]
pub extern "C" fn roomserver_stop() {
    if let Some((runtime, _)) = crate::sync::lock(&RUNNING).take() {
        runtime.shutdown_background();
    }
}

/// Gives the running server a record kept from an earlier room (`value` null removes it);
/// false when no server runs or it can't read the key or value. It is not told back.
///
/// # Safety
/// `key` is a NUL-terminated string and `value` points to `length` readable bytes or is null.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn roomserver_keep(
    account: u64,
    key: *const c_char,
    value: *const u8,
    length: usize,
) -> bool {
    let Ok(key) = unsafe { std::ffi::CStr::from_ptr(key) }.to_str() else {
        return false;
    };
    let value = (!value.is_null()).then(|| unsafe { std::slice::from_raw_parts(value, length) });
    let record = crate::kept::Record {
        account,
        key: key.to_string(),
        value: value.map(<[u8]>::to_vec),
    };
    match crate::sync::lock(&RUNNING).as_ref() {
        Some((_, server)) => server.keep(&record),
        None => false,
    }
}

/// Whether the game of `account` is shown only its own scores on every board; the others in the
/// room still see all of them. False when no server runs.
#[unsafe(no_mangle)]
pub extern "C" fn roomserver_own_scores_only(account: u64, own_only: bool) -> bool {
    match crate::sync::lock(&RUNNING).as_ref() {
        Some((_, server)) => {
            server.show_own_scores_only(account, own_only);
            true
        }
        None => false,
    }
}

/// Who the friends of `account` are, by their accounts: `count` of them at `friends`, replacing
/// what was told before. A NEX DataStore search for friends' objects then finds only theirs; until
/// it is told, it finds everyone's. False when no server runs.
///
/// # Safety
/// `friends` is null or `count` readable accounts.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn roomserver_friends(
    account: u64,
    friends: *const u64,
    count: usize,
) -> bool {
    let friends = match friends.is_null() {
        true => &[],
        false => unsafe { std::slice::from_raw_parts(friends, count) },
    };
    match crate::sync::lock(&RUNNING).as_ref() {
        Some((_, server)) => {
            server.set_friends(account, friends.iter().copied());
            true
        }
        None => false,
    }
}

/// A kept record read as a score. Every score on one board shares the first `board_length` bytes
/// of its key; `name` is what the game calls the board. `lower_is_better` is -1 and `time`
/// (seconds since 1970) 0 when the record doesn't tell.
#[repr(C)]
pub struct Score {
    pub value: i64,
    pub time: u64,
    pub board_length: usize,
    pub lower_is_better: i8,
    pub name: [c_char; 128],
}

/// Reads a kept record as a score; false for a record that is something else. Needs no running
/// server.
///
/// # Safety
/// `key` is a NUL-terminated string, `value` points to `length` readable bytes, `score` is
/// writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn roomserver_read_score(
    key: *const c_char,
    value: *const u8,
    length: usize,
    score: *mut Score,
) -> bool {
    let Ok(key) = unsafe { std::ffi::CStr::from_ptr(key) }.to_str() else {
        return false;
    };
    if value.is_null() {
        return false;
    }
    let value = unsafe { std::slice::from_raw_parts(value, length) };
    let Some(read) = crate::scores::read(key, value) else {
        return false;
    };
    let mut name = [0; 128];
    let end = read.name.floor_char_boundary(name.len() - 1);
    for (to, from) in name.iter_mut().zip(read.name[..end].bytes()) {
        *to = from as c_char;
    }
    unsafe {
        *score = Score {
            value: read.value,
            time: read.time.unwrap_or(0),
            board_length: read.board.len(),
            lower_is_better: read.lower_is_better.map_or(-1, i8::from),
            name,
        };
    }
    true
}

/// Writes up to `capacity` accounts (the id token's `sub`) of players who share a game
/// session with another player and returns how many there are; 0 when no server runs.
///
/// # Safety
/// `accounts` points to `capacity` writable values (it may be null when `capacity` is 0).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn roomserver_matched(accounts: *mut u64, capacity: usize) -> usize {
    let matched = match crate::sync::lock(&RUNNING).as_ref() {
        Some((_, server)) => server.matched(),
        None => return 0,
    };
    for (index, account) in matched.iter().take(capacity).enumerate() {
        unsafe { *accounts.add(index) = *account };
    }
    matched.len()
}

/// # Safety
/// `request` points to `length` readable bytes, `reply` to `capacity` writable bytes, `source_address` and `source_port` are writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn roomserver_nat_check(
    request: *const u8,
    length: usize,
    from_address: u32,
    from_port: u16,
    to_address: u32,
    to_port: u16,
    servers: *const u32,
    reply: *mut u8,
    capacity: usize,
    source_address: *mut u32,
    source_port: *mut u16,
) -> usize {
    let request = unsafe { std::slice::from_raw_parts(request, length) };
    let servers = unsafe { std::slice::from_raw_parts(servers, 2) };
    let servers = Servers {
        primary: Ipv4Addr::from(servers[0]),
        secondary: Ipv4Addr::from(servers[1]),
    };
    let from = SocketAddrV4::new(Ipv4Addr::from(from_address), from_port);
    let to = SocketAddrV4::new(Ipv4Addr::from(to_address), to_port);
    let Some((bytes, source)) = servers.reply(request, from, to) else {
        return 0;
    };
    if bytes.len() > capacity {
        return 0;
    }
    unsafe {
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), reply, bytes.len());
        *source_address = u32::from(*source.ip());
        *source_port = source.port();
    }
    bytes.len()
}

#[repr(C)]
pub struct RelayOutput {
    pub to_room: u8,
    pub address: u32,
    pub port: u16,
    pub local_port: u16,
}

pub struct RelayHandle(Mutex<crate::stun::Relay>);

#[unsafe(no_mangle)]
pub extern "C" fn roomserver_relay_new(
    server_address: u32,
    server_port: u16,
    own_address: u32,
) -> *mut RelayHandle {
    let server = SocketAddrV4::new(Ipv4Addr::from(server_address), server_port);
    Box::into_raw(Box::new(RelayHandle(Mutex::new(crate::stun::Relay::new(
        server,
        Ipv4Addr::from(own_address),
    )))))
}

/// # Safety
/// `relay` came from `roomserver_relay_new` and is not used again.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn roomserver_relay_free(relay: *mut RelayHandle) {
    if !relay.is_null() {
        drop(unsafe { Box::from_raw(relay) });
    }
}

fn write_output(
    output: Option<crate::stun::Output>,
    out: *mut u8,
    capacity: usize,
    meta: *mut RelayOutput,
) -> usize {
    use crate::stun::Output;
    let (bytes, m) = match output {
        Some(Output::Engine {
            from,
            to_port,
            bytes,
        }) => (
            bytes,
            RelayOutput {
                to_room: 0,
                address: u32::from(*from.ip()),
                port: to_port,
                local_port: from.port(),
            },
        ),
        Some(Output::Room {
            from_port,
            to,
            bytes,
        }) => (
            bytes,
            RelayOutput {
                to_room: 1,
                address: u32::from(*to.ip()),
                port: to.port(),
                local_port: from_port,
            },
        ),
        None => return 0,
    };
    if bytes.is_empty() || bytes.len() > capacity {
        return 0;
    }
    unsafe {
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), out, bytes.len());
        *meta = m;
    }
    bytes.len()
}

/// # Safety
/// `relay` is live, `data` points to `length` readable bytes, `out` to `capacity` writable bytes, `meta` is writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn roomserver_relay_from_engine(
    relay: *const RelayHandle,
    client_port: u16,
    data: *const u8,
    length: usize,
    out: *mut u8,
    capacity: usize,
    meta: *mut RelayOutput,
) -> usize {
    let relay = unsafe { &*relay };
    let data = unsafe { std::slice::from_raw_parts(data, length) };
    let output = crate::sync::lock(&relay.0).from_engine(client_port, data);
    write_output(output, out, capacity, meta)
}

/// # Safety
/// As `roomserver_relay_from_engine`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn roomserver_relay_from_room(
    relay: *const RelayHandle,
    from_address: u32,
    from_port: u16,
    to_port: u16,
    data: *const u8,
    length: usize,
    out: *mut u8,
    capacity: usize,
    meta: *mut RelayOutput,
) -> usize {
    let relay = unsafe { &*relay };
    let data = unsafe { std::slice::from_raw_parts(data, length) };
    let from = SocketAddrV4::new(Ipv4Addr::from(from_address), from_port);
    let output = crate::sync::lock(&relay.0).from_room(from, to_port, data);
    write_output(output, out, capacity, meta)
}

/// # Safety
/// `relay` is live.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn roomserver_relay_relays(relay: *const RelayHandle, port: u16) -> bool {
    let relay = unsafe { &*relay };
    crate::sync::lock(&relay.0).relays(port)
}

#[cfg(test)]
mod tests {
    use std::ffi::CStr;

    use super::*;

    #[test]
    fn a_score_is_read_through_the_c_abi_and_a_long_name_is_cut() {
        let mut score = Score {
            value: 0,
            time: 9,
            board_length: 0,
            lower_is_better: 0,
            name: [1; 128],
        };
        let mut read = |key: &str, value: &[u8]| {
            let key = CString::new(key).unwrap();
            let done = unsafe {
                roomserver_read_score(key.as_ptr(), value.as_ptr(), value.len(), &mut score)
            };
            let name = unsafe { CStr::from_ptr(score.name.as_ptr()) };
            done.then(|| {
                (
                    name.to_str().unwrap().to_string(),
                    score.value,
                    score.board_length,
                    score.lower_is_better,
                    score.time,
                )
            })
        };
        let key = "nex/ranking2/scores/00000005/000000000000004d";
        assert_eq!(
            read(key, &900u32.to_le_bytes()),
            Some(("5".into(), 900, 28, -1, 0))
        );
        let long = format!(
            "npln/leaderboard/scores/t/categories/{}/seasons/1/scores/u",
            "\u{e9}".repeat(100)
        );
        let (name, ..) = read(&long, &[]).unwrap();
        assert_eq!(name, "\u{e9}".repeat(63));
        assert_eq!(read("nex/ranking/common/1/1", b"x"), None);
    }
}
