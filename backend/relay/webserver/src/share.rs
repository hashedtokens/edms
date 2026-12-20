//! Starting a file transfer. Each one is its own `relay-child` task, followed
//! with `GET /tasks/:job_id`.

use axum::{extract::State, http::StatusCode, Json};
use relay_compute::share::{check_session, ShareRequest, Turn};
use serde::Deserialize;
use serde_json::{json, Value};
use std::path::Path;

use crate::{submit, AppState};

#[derive(Deserialize)]
pub struct SendBody {
    session: String,
    /// The name of a file in the work folder's `outbox/`.
    file: String,
    #[serde(default)]
    relay_only: bool,
}

#[derive(Deserialize)]
pub struct ReceiveBody {
    session: String,
    #[serde(default)]
    relay_only: bool,
}

/// POST /share/send
pub async fn send(State(state): State<AppState>, Json(body): Json<SendBody>) -> (StatusCode, Json<Value>) {
    start(&state, "share_send", body.session, Some(body.file), body.relay_only)
}

/// POST /share/receive
pub async fn receive(State(state): State<AppState>, Json(body): Json<ReceiveBody>) -> (StatusCode, Json<Value>) {
    start(&state, "share_receive", body.session, None, body.relay_only)
}

fn start(
    state: &AppState,
    task: &str,
    session: String,
    file: Option<String>,
    relay_only: bool,
) -> (StatusCode, Json<Value>) {
    let refuse = |e: String| (StatusCode::BAD_REQUEST, Json(json!({ "ok": false, "error": e })));
    if let Err(e) = check_session(&session) {
        return refuse(e.to_string());
    }
    let turn = match read_turn(&state.share.turn_file) {
        Ok(turn) => turn,
        Err(e) => return refuse(e),
    };
    if relay_only && turn.is_none() {
        return refuse("relay_only needs the TURN settings (turn.yaml)".into());
    }
    let request = ShareRequest { session, work_dir: state.share.work_dir.clone(), file, turn, relay_only, cloud: None, room: None, stun: Vec::new(), meta: None, max_bytes: None };
    match serde_json::to_value(request) {
        Ok(payload) => submit(state, task, payload),
        Err(e) => refuse(e.to_string()),
    }
}

/// No file means no TURN: only a direct connection is tried. Read on every
/// transfer, so new credentials need no restart.
pub(crate) fn read_turn(path: &Path) -> Result<Option<Turn>, String> {
    #[derive(Deserialize)]
    struct File {
        turn: Turn,
    }
    match std::fs::read_to_string(path) {
        // the parser's own message could quote the password, so it isn't passed on
        Ok(text) => serde_yaml::from_str::<File>(&text)
            .map(|f| Some(f.turn))
            .map_err(|_| format!("{} is not valid (see turn.example.yaml)", path.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("{}: {e}", path.display())),
    }
}
