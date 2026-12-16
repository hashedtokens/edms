//! `cargo run --example signaling_standin [port]`: the signaling server's rules,
//! for trying the Relay without the real one. Listens on all addresses.

#[path = "../tests/common/signaling_server.rs"]
mod signaling_server;

#[tokio::main]
async fn main() {
    let port = std::env::args().nth(1).unwrap_or_else(|| "8090".into());
    let listener = tokio::net::TcpListener::bind(format!("0.0.0.0:{port}")).await.expect("port is taken");
    println!("signaling stand-in on ws://0.0.0.0:{port}/ws");
    signaling_server::run(listener).await;
}
