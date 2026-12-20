//! Sharing through a room on the signaling server.
//!
//! No cloud in the middle: the sender makes a random room and gives its name to
//! the receiver some other way (chat, email). Both sides join that room, the
//! signaling server passes their connection details to each other, and the file
//! goes straight between the two Relays over WebRTC, through TURN when it must.
//!
//! - sender: `POST /rooms/send` exports the item, waits in the room, and once
//!   the receiver is there both sides show a check code. The sender confirms
//!   (`POST /rooms/:id/confirm`) when the two codes are the same, then it is sent.
//! - receiver: `POST /rooms/join` with the room. The zip lands in EDMS's import
//!   folder, and is not imported until the user does so.
//!
//! One share at a time, because a room holds only two sides and a Relay has one
//! connection to the signaling server.

use axum::{
    extract::{Path, State},
    http::StatusCode,
    Json,
};
use rand::RngCore;
use relay_compute::share::{control_dir, valid_room, valid_server, RoomSignal, ShareMeta, ShareRequest, Turn};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use crate::cloud::{audit, client, deliver, edms_get, export};
use crate::{jobs::Status, AppState};

const TYPES: [&str; 3] = ["collection", "repo", "webview"];

#[derive(Clone, Default)]
pub struct Rooms {
    items: Arc<Mutex<HashMap<String, Item>>>,
}

/// One share this Relay is part of.
#[derive(Clone, Serialize)]
struct Item {
    share_id: String,
    /// "send" or "receive".
    role: &'static str,
    /// waiting, preparing, comparing, sending, receiving, delivering, done, failed or stopped.
    stage: String,
    error: Option<String>,
    /// Both sides show the same eight digits; the sender confirms them.
    code: Option<String>,
    #[serde(rename = "type")]
    share_type: Option<String>,
    name: Option<String>,
    size_bytes: Option<u64>,
    /// The zip: in the outbox when sending, in EDMS's import folder when received.
    file: Option<String>,
    /// The sender's room name, to hand to the other side.
    room: Option<String>,
    cancelled: bool,
    started_at: u64,
    #[serde(skip)]
    server: String,
}

impl Rooms {
    fn get(&self, id: &str) -> Option<Item> {
        self.items.lock().unwrap().get(id).cloned()
    }

    fn update(&self, id: &str, change: impl FnOnce(&mut Item)) {
        if let Some(item) = self.items.lock().unwrap().get_mut(id) {
            change(item);
        }
    }

    fn busy(&self) -> bool {
        self.items.lock().unwrap().values().any(|i| !matches!(i.stage.as_str(), "done" | "failed" | "stopped"))
    }
}

type Answer = (StatusCode, Json<Value>);

fn refuse(status: StatusCode, error: impl Into<String>) -> Answer {
    (status, Json(json!({ "ok": false, "error": error.into() })))
}

fn random_hex(bytes: usize) -> String {
    let mut buffer = vec![0u8; bytes];
    rand::thread_rng().fill_bytes(&mut buffer);
    buffer.iter().map(|b| format!("{b:02x}")).collect()
}

fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

fn start(state: &AppState, role: &'static str, server: &str, room: Option<String>) -> Result<String, Answer> {
    if !valid_server(server) {
        return Err(refuse(StatusCode::BAD_REQUEST, "server must be written ws://host:port"));
    }
    let mut items = state.rooms.items.lock().unwrap();
    // one at a time: a room holds two sides and this Relay one connection to the server
    if items.values().any(|i| !matches!(i.stage.as_str(), "done" | "failed" | "stopped")) {
        return Err(refuse(
            StatusCode::CONFLICT,
            "another share is still going: let it finish or cancel it first (GET /rooms)",
        ));
    }
    let share_id = format!("room-{}", random_hex(6));
    items.insert(
        share_id.clone(),
        Item {
            share_id: share_id.clone(),
            role,
            stage: "waiting".into(),
            error: None,
            code: None,
            share_type: None,
            name: None,
            size_bytes: None,
            file: None,
            room,
            cancelled: false,
            started_at: now(),
            server: server.to_string(),
        },
    );
    Ok(share_id)
}

#[derive(Deserialize)]
pub struct SendBody {
    #[serde(rename = "type")]
    share_type: String,
    name: String,
    /// The signaling server, `ws://host:port`.
    server: String,
    #[serde(default)]
    relay_only: bool,
}

/// POST /rooms/send: shares something. Answers with the room to give the other side.
pub async fn send(State(state): State<AppState>, Json(body): Json<SendBody>) -> Answer {
    if !TYPES.contains(&body.share_type.as_str()) {
        return refuse(StatusCode::BAD_REQUEST, "type is collection, repo or webview");
    }
    if body.name.trim().is_empty() || body.name.len() > 200 {
        return refuse(StatusCode::BAD_REQUEST, "name is 1 to 200 characters");
    }
    // EDMS says how big it is and whether it exists, before anything is started
    let query = [("type", body.share_type.as_str()), ("name", body.name.as_str())];
    let size = match edms_get(&state, "/share/meta", &query).await {
        Ok(reply) => reply["share"]["size_bytes"].as_u64().unwrap_or(0),
        Err((status, e)) => return refuse(status, e),
    };
    let limit = state.share.max_share_mb * 1024 * 1024;
    if size > limit {
        return refuse(StatusCode::PAYLOAD_TOO_LARGE, format!("it is {size} bytes, more than the {limit} allowed"));
    }
    let room = random_hex(16);
    let id = match start(&state, "send", &body.server, Some(room.clone())) {
        Ok(id) => id,
        Err(answer) => return answer,
    };
    state.rooms.update(&id, |i| {
        i.share_type = Some(body.share_type.clone());
        i.name = Some(body.name.clone());
        i.size_bytes = Some(size);
        i.stage = "preparing".into();
    });
    tokio::spawn(run_send(state, id.clone(), body, room.clone()));
    (StatusCode::CREATED, Json(json!({ "ok": true, "share_id": id, "room": room, "size_bytes": size })))
}

#[derive(Deserialize)]
pub struct JoinBody {
    room: String,
    server: String,
    #[serde(default)]
    relay_only: bool,
}

/// POST /rooms/join: takes what the other side is sharing. Giving the room is the "yes".
pub async fn join(State(state): State<AppState>, Json(body): Json<JoinBody>) -> Answer {
    let room = body.room.trim().to_string();
    if !valid_room(&room) {
        return refuse(StatusCode::BAD_REQUEST, "a room is 6 to 32 lowercase letters and digits");
    }
    let id = match start(&state, "receive", &body.server, None) {
        Ok(id) => id,
        Err(answer) => return answer,
    };
    tokio::spawn(run_receive(state, id.clone(), room, body.relay_only));
    (StatusCode::CREATED, Json(json!({ "ok": true, "share_id": id })))
}

/// GET /rooms
pub async fn list(State(state): State<AppState>) -> Answer {
    let mut items: Vec<Item> = state.rooms.items.lock().unwrap().values().cloned().collect();
    items.sort_by(|a, b| b.started_at.cmp(&a.started_at));
    // a finished share no longer needs its room name shown
    for item in &mut items {
        if matches!(item.stage.as_str(), "done" | "failed" | "stopped") {
            item.room = None;
        }
    }
    (StatusCode::OK, Json(json!({ "ok": true, "busy": state.rooms.busy(), "shares": items })))
}

/// POST /rooms/:id/confirm or /cancel `{}`. Only the sender confirms: it is the
/// one that decides whether the file goes.
pub async fn act(State(state): State<AppState>, Path((id, action)): Path<(String, String)>, Json(_): Json<Value>) -> Answer {
    let Some(item) = state.rooms.get(&id) else { return refuse(StatusCode::NOT_FOUND, "no such share") };
    let dir = control_dir(&state.share.work_dir, &id);
    match action.as_str() {
        "confirm" => {
            if item.role != "send" || item.stage != "comparing" {
                return refuse(StatusCode::CONFLICT, "there is nothing to confirm: only the sender does, once both show a code");
            }
            if std::fs::write(dir.join("go"), "").is_err() {
                return refuse(StatusCode::INTERNAL_SERVER_ERROR, "couldn't note the confirmation");
            }
            (StatusCode::OK, Json(json!({ "ok": true })))
        }
        "cancel" => {
            if matches!(item.stage.as_str(), "done" | "failed" | "stopped") {
                return refuse(StatusCode::CONFLICT, "it is already over");
            }
            state.rooms.update(&id, |i| i.cancelled = true);
            let _ = std::fs::create_dir_all(&dir);
            let _ = std::fs::write(dir.join("stop"), "");
            (StatusCode::OK, Json(json!({ "ok": true })))
        }
        _ => refuse(StatusCode::NOT_FOUND, "the action is confirm or cancel"),
    }
}

/// TURN from the signaling server (a login that lasts an hour), else our own
/// turn.yaml. `None` means a direct connection only.
async fn turn_for(state: &AppState, server: &str) -> Result<(Option<Turn>, Vec<String>), String> {
    let url = format!("{}/api/ice", server.replacen("ws://", "http://", 1).trim_end_matches('/'));
    let fetched = async {
        let reply = client().get(&url).timeout(Duration::from_secs(10)).send().await.map_err(|e| e.without_url().to_string())?;
        if !reply.status().is_success() {
            return Err(format!("answered {}", reply.status()));
        }
        reply.json::<Value>().await.map_err(|e| e.to_string())
    }
    .await;
    match fetched {
        Ok(reply) => {
            let stun = stun_from_ice(&reply);
            if let Some(turn) = turn_from_ice(&reply) {
                return Ok((Some(turn), stun));
            }
            tracing::warn!("the signaling server gave no UDP TURN address; using turn.yaml if there is one");
            return crate::share::read_turn(&state.share.turn_file).map(|turn| (turn, stun));
        }
        Err(e) => tracing::warn!("couldn't get TURN settings from the signaling server ({e}); using turn.yaml if there is one"),
    }
    crate::share::read_turn(&state.share.turn_file).map(|turn| (turn, Vec::new()))
}

/// The STUN addresses of `{"iceServers":[...]}`.
fn stun_from_ice(reply: &Value) -> Vec<String> {
    let mut found = Vec::new();
    for server in reply["iceServers"].as_array().into_iter().flatten() {
        let urls = match &server["urls"] {
            Value::String(u) => vec![u.clone()],
            Value::Array(list) => list.iter().filter_map(|u| u.as_str().map(str::to_string)).collect(),
            _ => continue,
        };
        found.extend(urls.into_iter().filter(|u| u.starts_with("stun:")));
    }
    found
}

/// The UDP TURN entry of `{"iceServers":[...]}`: the Relay's WebRTC library skips TCP and TLS ones.
fn turn_from_ice(reply: &Value) -> Option<Turn> {
    let mut found: Option<Turn> = None;
    for server in reply["iceServers"].as_array()? {
        let urls: Vec<String> = match &server["urls"] {
            Value::String(u) => vec![u.clone()],
            Value::Array(list) => list.iter().filter_map(|u| u.as_str().map(str::to_string)).collect(),
            _ => continue,
        };
        let urls: Vec<String> = urls
            .into_iter()
            .filter(|u| u.starts_with("turn:") && !u.contains("transport=tcp"))
            .map(|u| if u.contains('?') { u } else { format!("{u}?transport=udp") })
            .collect();
        let (Some(username), Some(credential)) = (server["username"].as_str(), server["credential"].as_str()) else { continue };
        if urls.is_empty() {
            continue;
        }
        match &mut found {
            Some(turn) => turn.urls.extend(urls),
            None => found = Some(Turn { urls, username: username.to_string(), credential: credential.to_string() }),
        }
    }
    found
}

async fn run_send(state: AppState, id: String, body: SendBody, room: String) {
    let outcome = async {
        let file = export(&state, &body.share_type, &body.name).await?;
        state.rooms.update(&id, |i| i.file = Some(file.clone()));
        if state.rooms.get(&id).is_some_and(|i| i.cancelled) {
            return Err("cancelled".to_string());
        }
        state.rooms.update(&id, |i| i.stage = "waiting".into());
        let (turn, stun) = turn_for(&state, &body.server).await?;
        if body.relay_only && turn.is_none() {
            return Err("relay_only needs TURN settings".to_string());
        }
        let request = ShareRequest {
            session: id.clone(),
            work_dir: state.share.work_dir.clone(),
            file: Some(file),
            turn,
            relay_only: body.relay_only,
            cloud: None,
            room: Some(RoomSignal { server: body.server.clone(), room }),
            stun,
            meta: Some(ShareMeta { kind: body.share_type.clone(), name: body.name.clone() }),
            max_bytes: None,
        };
        run_job(&state, &id, "share_send", request).await
    }
    .await;
    finish(&state, &id, outcome).await;
}

async fn run_receive(state: AppState, id: String, room: String, relay_only: bool) {
    let folder = state.share.work_dir.join("import").join(&id);
    let server = state.rooms.get(&id).map(|i| i.server).unwrap_or_default();
    let outcome = async {
        let (turn, stun) = turn_for(&state, &server).await?;
        if relay_only && turn.is_none() {
            return Err("relay_only needs TURN settings".to_string());
        }
        let request = ShareRequest {
            session: id.clone(),
            work_dir: state.share.work_dir.clone(),
            file: None,
            turn,
            relay_only,
            cloud: None,
            room: Some(RoomSignal { server, room }),
            stun,
            meta: None,
            max_bytes: Some(state.share.max_share_mb * 1024 * 1024),
        };
        let received = run_job(&state, &id, "share_receive", request).await?;
        let file = received["file"].as_str().ok_or("the transfer named no file")?.to_string();
        // what the sender says it is decides where EDMS puts it, so it is checked
        let kind = received["meta"]["type"].as_str().unwrap_or("").to_string();
        if !TYPES.contains(&kind.as_str()) {
            return Err("the sender did not say what this is (collection, repo or webview)".to_string());
        }
        let name = received["meta"]["name"].as_str().unwrap_or("").chars().take(200).collect::<String>();
        state.rooms.update(&id, |i| {
            i.share_type = Some(kind.clone());
            i.name = Some(name.clone());
            i.size_bytes = received["bytes"].as_u64();
            i.stage = "delivering".into();
        });
        deliver(&state, &kind, &folder.join(&file), &file).await?;
        state.rooms.update(&id, |i| i.file = Some(file.clone()));
        Ok(received)
    }
    .await;
    // EDMS has it, or the sender can send it again: the Relay keeps no data
    let _ = tokio::fs::remove_dir_all(&folder).await;
    finish(&state, &id, outcome).await;
}

/// Runs one WebRTC task and follows it, showing the check code when it appears.
async fn run_job(state: &AppState, id: &str, task: &str, request: ShareRequest) -> Result<Value, String> {
    let payload = serde_json::to_value(request).map_err(|e| e.to_string())?;
    let job_id = loop {
        if let Some(job_id) = state.jobs.submit(task, payload.clone()) {
            break job_id;
        }
        tokio::time::sleep(Duration::from_secs(2)).await;
    };
    let dir = control_dir(&state.share.work_dir, id);
    let sending = task == "share_send";
    loop {
        // a cancel made before the task opened its folder would be wiped: keep asking
        if state.rooms.get(id).is_some_and(|i| i.cancelled) {
            let _ = std::fs::create_dir_all(&dir);
            let _ = std::fs::write(dir.join("stop"), "");
        }
        match state.jobs.get(&job_id) {
            Some(job) if job.status == Status::Done => return Ok(job.result),
            Some(job) if job.status == Status::Failed => {
                return Err(job.error.unwrap_or_else(|| "the transfer failed".to_string()))
            }
            Some(_) => {}
            None => return Err("the transfer task was lost".to_string()),
        }
        if let Ok(code) = std::fs::read_to_string(dir.join("code")) {
            let confirmed = dir.join("go").exists();
            state.rooms.update(id, |i| {
                i.code = Some(code);
                i.stage = match (sending, confirmed) {
                    (true, false) => "comparing",
                    (true, true) => "sending",
                    (false, _) => "receiving",
                }
                .into();
            });
        }
        tokio::time::sleep(Duration::from_millis(300)).await;
    }
}

/// Notes how it went, here and in EDMS's share log.
async fn finish(state: &AppState, id: &str, outcome: Result<Value, String>) {
    let Some(item) = state.rooms.get(id) else { return };
    let (ok, error, details) = match outcome {
        Ok(details) => (true, None, details),
        Err(e) => (false, Some(e), Value::Null),
    };
    let stopped = !ok && (item.cancelled || error.as_deref().is_some_and(|e| e == "cancelled" || e.contains("check code was not accepted")));
    let stage = if ok { "done" } else if stopped { "stopped" } else { "failed" };
    state.rooms.update(id, |i| {
        i.stage = stage.into();
        i.error = error.clone();
    });
    if let Some(e) = &error {
        tracing::warn!("share {id} ({}) {stage}: {e}", item.role);
    }
    let event = json!({
        "share_id": id,
        "direction": item.role,
        "peer": "",
        "type": item.share_type,
        "name": item.name,
        "ok": ok,
        "error": error,
        "details": details,
    });
    audit(state, event).await;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_udp_turn_entries_are_taken() {
        let reply = json!({ "iceServers": [
            { "urls": "stun:203.0.113.5:3478" },
            { "urls": ["turn:203.0.113.5:3478?transport=udp", "turn:203.0.113.5:3478?transport=tcp", "turns:x:5349"],
              "username": "u", "credential": "c" },
            { "urls": "turn:203.0.113.5:3478", "username": "u", "credential": "c" },
        ]});
        let turn = turn_from_ice(&reply).unwrap();
        assert_eq!(turn.urls, ["turn:203.0.113.5:3478?transport=udp", "turn:203.0.113.5:3478?transport=udp"]);
        assert_eq!((turn.username.as_str(), turn.credential.as_str()), ("u", "c"));
        assert!(turn_from_ice(&json!({ "iceServers": [{ "urls": "stun:x:1" }] })).is_none());
        assert!(turn_from_ice(&json!({})).is_none());
        assert_eq!(stun_from_ice(&reply), ["stun:203.0.113.5:3478"]);
    }

    #[test]
    fn room_names_are_made_to_be_guessed_by_nobody() {
        let (a, b) = (random_hex(16), random_hex(16));
        assert!(valid_room(&a) && a.len() == 32);
        assert_ne!(a, b);
    }
}
