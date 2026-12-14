use std::net::SocketAddr;

#[tokio::main]
async fn main() {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();
    let listen: SocketAddr = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "127.0.0.1:0".into())
        .parse()
        .expect("listen address");
    let title_id = std::env::args()
        .nth(2)
        .and_then(|t| u64::from_str_radix(&t, 16).ok())
        .unwrap_or(0);
    let server = nxroomserver::start(listen, title_id).await.expect("start");
    println!("{}", server.address.port());
    tokio::signal::ctrl_c().await.ok();
}
