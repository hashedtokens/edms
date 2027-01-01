//! A small stand-in for the signaling server, with the rules Umesh described:
//! rooms of 6 to 32 lowercase letters and digits, at most 2 in a room, one room
//! per connection, `signal` goes to the other one in the room untouched, and a
//! message over 64 KB closes the connection. Used by the tests and by
//! `cargo run --example signaling_standin`.

use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use tokio::net::TcpListener;
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::Message;

type Peers = Vec<(u64, mpsc::UnboundedSender<String>)>;
type Rooms = Arc<Mutex<HashMap<String, Peers>>>;

fn valid_room(room: &str) -> bool {
    (6..=32).contains(&room.len()) && room.chars().all(|c| c.is_ascii_digit() || c.is_ascii_lowercase())
}

pub async fn run(listener: TcpListener) {
    let rooms: Rooms = Arc::default();
    let mut next_id = 0u64;
    while let Ok((stream, _)) = listener.accept().await {
        next_id += 1;
        tokio::spawn(connection(stream, next_id, rooms.clone()));
    }
}

async fn connection(stream: tokio::net::TcpStream, id: u64, rooms: Rooms) {
    let Ok(mut socket) = tokio_tungstenite::accept_async(stream).await else { return };
    let (tx, mut rx) = mpsc::unbounded_channel::<String>();
    let mut room: Option<String> = None;
    let error = |text: &str| json!({ "type": "error", "message": text }).to_string();
    loop {
        tokio::select! {
            incoming = socket.next() => {
                let Some(Ok(Message::Text(text))) = incoming else { break };
                if text.len() > 64 * 1024 {
                    break;
                }
                let Ok(message) = serde_json::from_str::<Value>(&text) else {
                    let _ = socket.send(Message::Text(error("bad message"))).await;
                    continue;
                };
                match message["type"].as_str() {
                    Some("join") => {
                        let wanted = message["room"].as_str().unwrap_or("");
                        let reply = if room.is_some() {
                            error("already in a room")
                        } else if !valid_room(wanted) {
                            error("invalid room id")
                        } else {
                            let mut all = rooms.lock().unwrap();
                            let peers = all.entry(wanted.to_string()).or_default();
                            if peers.len() >= 2 {
                                error("room is full")
                            } else {
                                for (_, other) in peers.iter() {
                                    let _ = other.send(json!({ "type": "peer-joined" }).to_string());
                                }
                                peers.push((id, tx.clone()));
                                room = Some(wanted.to_string());
                                json!({ "type": "joined", "peers": peers.len() }).to_string()
                            }
                        };
                        let _ = socket.send(Message::Text(reply)).await;
                    }
                    Some("signal") => match &room {
                        None => {
                            let _ = socket.send(Message::Text(error("join a room first"))).await;
                        }
                        Some(name) => {
                            let all = rooms.lock().unwrap();
                            for (other_id, other) in all.get(name).into_iter().flatten() {
                                if *other_id != id {
                                    let _ = other.send(text.to_string());
                                }
                            }
                        }
                    },
                    _ => {
                        let _ = socket.send(Message::Text(error("type must be join or signal"))).await;
                    }
                }
            }
            outgoing = rx.recv() => match outgoing {
                Some(text) => { if socket.send(Message::Text(text)).await.is_err() { break } }
                None => break,
            },
        }
    }
    if let Some(name) = room {
        let mut all = rooms.lock().unwrap();
        if let Some(peers) = all.get_mut(&name) {
            peers.retain(|(other, _)| *other != id);
            for (_, other) in peers.iter() {
                let _ = other.send(json!({ "type": "peer-left" }).to_string());
            }
            if peers.is_empty() {
                all.remove(&name);
            }
        }
    }
}
