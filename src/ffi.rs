use std::ffi::{CString, c_char, c_void};
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4};
use std::sync::{Mutex, Once};

use crate::natcheck::Servers;

pub type LogFn = extern "C" fn(*const c_char, *mut c_void);

struct Sink {
    log: LogFn,
    context: usize,
}

static SINK: Mutex<Option<Sink>> = Mutex::new(None);
static RUNTIME: Mutex<Option<tokio::runtime::Runtime>> = Mutex::new(None);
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
        if let Some(sink) = SINK.lock().unwrap().as_ref()
            && let Ok(line) = CString::new(format!("room server: {}", record.args()))
        {
            (sink.log)(line.as_ptr(), sink.context as *mut c_void);
        }
    }

    fn flush(&self) {}
}

/// # Safety
/// `log` is called from server threads with `context` until `roomserver_stop` returns.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn roomserver_start(
    title_id: u64,
    log: Option<LogFn>,
    context: *mut c_void,
) -> u16 {
    LOGGER.call_once(|| {
        if log::set_logger(&Logger).is_ok() {
            log::set_max_level(log::LevelFilter::Info);
        }
    });
    *SINK.lock().unwrap() = log.map(|log| Sink {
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
    let title = crate::titles::find(title_id);
    let port = runtime
        .block_on(crate::start(
            SocketAddr::from((Ipv4Addr::LOCALHOST, 0)),
            title,
        ))
        .map(|a| a.port());
    *RUNTIME.lock().unwrap() = Some(runtime);
    port.unwrap_or(0)
}

#[unsafe(no_mangle)]
pub extern "C" fn roomserver_stop() {
    if let Some(runtime) = RUNTIME.lock().unwrap().take() {
        runtime.shutdown_background();
    }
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
    let output = relay
        .0
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .from_engine(client_port, data);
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
    let output = relay
        .0
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .from_room(from, to_port, data);
    write_output(output, out, capacity, meta)
}

/// # Safety
/// `relay` is live.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn roomserver_relay_relays(relay: *const RelayHandle, port: u16) -> bool {
    let relay = unsafe { &*relay };
    relay
        .0
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .relays(port)
}
