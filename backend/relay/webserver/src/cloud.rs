//! "Cloud Connect" and sharing through the cloud.
//!
//! The Relay signs in to the cloud and then asks it every few seconds what has
//! changed, because the cloud can't reach the Relay. When a share is accepted,
//! each side does its part on its own:
//!
//! - sender: EDMS exports it to the outbox, then it is sent over WebRTC
//! - receiver: it is received, then handed to EDMS's import folder
//!
//! The cloud pairs the two sides and passes the offer and answer along. The
//! file never goes through it. The messages are described in
//! `../../cloud-standin/README.md`.

use axum::{
    extract::{Path, State},
    http::StatusCode,
    Json,
};
use relay_compute::share::{CloudSignal, ShareRequest, Turn};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;

use crate::{jobs::Status, AppState};

/// How often the cloud is asked for news.
const POLL: Duration = Duration::from_secs(2);
/// Longest EDMS may take to export something and hand it over.
const PREPARE_LIMIT: Duration = Duration::from_secs(35 * 60);
/// Tries at handing a received file to EDMS, which may be restarting.
const DELIVERY_TRIES: u32 = 5;
/// Share log entries kept while EDMS is down.
const MAX_UNLOGGED: usize = 500;

/// A signed-in connection. Kept in memory only: after a restart, connect again.
#[derive(Clone)]
struct Link {
    url: String,
    token: String,
    session_id: String,
    tag: String,
}

/// What this Relay is doing about a share.
#[derive(Clone, Default, Serialize)]
struct Local {
    /// The cloud's try number this was done for.
    attempt: u32,
    stage: String,
    error: Option<String>,
    /// The zip: in the outbox when sending, in EDMS's import folder when received.
    file: Option<String>,
}

#[derive(Clone, Default)]
pub struct Cloud {
    link: Arc<RwLock<Option<Link>>>,
    local: Arc<Mutex<HashMap<String, Local>>>,
    problem: Arc<RwLock<Option<String>>>,
    /// Share log entries EDMS couldn't take yet.
    unlogged: Arc<Mutex<Vec<Value>>>,
}

impl Cloud {
    fn link(&self) -> Option<Link> {
        self.link.read().unwrap().clone()
    }

    fn local(&self, id: &str) -> Local {
        self.local.lock().unwrap().get(id).cloned().unwrap_or_default()
    }

    fn update(&self, id: &str, change: impl FnOnce(&mut Local)) {
        change(self.local.lock().unwrap().entry(id.to_string()).or_default())
    }
}

/// One share, as the cloud reports it to one of its two sides.
#[derive(Debug, Clone, Deserialize, Serialize)]
struct Share {
    share_id: String,
    /// "send" or "receive".
    role: String,
    state: String,
    attempt: u32,
    #[serde(rename = "type")]
    share_type: String,
    name: String,
    size_bytes: u64,
    peer_session: String,
    peer_tag: String,
    #[serde(default)]
    has_offer: bool,
    #[serde(default)]
    relay_only: bool,
    #[serde(default)]
    error: Option<String>,
    /// TURN settings for this session; never repeated to our own callers.
    #[serde(default, skip_serializing)]
    turn: Option<Value>,
}

type Answer = (StatusCode, Json<Value>);
type Failure = (StatusCode, String);

fn ok(value: Value) -> Answer {
    (StatusCode::OK, Json(value))
}

fn refuse(status: StatusCode, error: impl Into<String>) -> Answer {
    (status, Json(json!({ "ok": false, "error": error.into() })))
}

pub(crate) fn client() -> reqwest::Client {
    reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(10))
        // the sign-in must not follow a redirect somewhere else
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap_or_default()
}

/// A request that answers with JSON; anything but success comes back as the
/// other side's own status and message.
async fn read(request: reqwest::RequestBuilder, who: &str) -> Result<Value, Failure> {
    let reply = request
        .send()
        .await
        .map_err(|e| (StatusCode::BAD_GATEWAY, format!("{who} is not answering: {}", e.without_url())))?;
    let status = StatusCode::from_u16(reply.status().as_u16()).unwrap_or(StatusCode::BAD_GATEWAY);
    let body: Value = reply.json().await.unwrap_or_default();
    if status.is_success() {
        Ok(body)
    } else {
        let said = body["error"].as_str().map(str::to_string);
        Err((status, said.unwrap_or_else(|| format!("{who} answered {status}"))))
    }
}

/// A call to the cloud as the signed-in user.
async fn ask(link: &Link, method: reqwest::Method, path: &str, body: Option<Value>) -> Result<Value, Failure> {
    let mut request = client()
        .request(method, format!("{}/api/v1{path}", link.url))
        .bearer_auth(&link.token)
        .timeout(Duration::from_secs(15));
    if let Some(body) = body {
        request = request.json(&body);
    }
    read(request, "the cloud").await
}

pub(crate) async fn edms_get(state: &AppState, path: &str, query: &[(&str, &str)]) -> Result<Value, Failure> {
    let request = client().get(format!("{}{path}", state.edms_url)).query(query).timeout(Duration::from_secs(60));
    read(request, "EDMS").await
}

async fn edms_post(state: &AppState, path: &str, body: &Value) -> Result<Value, Failure> {
    let request = client().post(format!("{}{path}", state.edms_url)).json(body).timeout(Duration::from_secs(60));
    read(request, "EDMS").await
}

/// Writes how a share went into EDMS's share log. While EDMS is down the entry
/// waits here and is tried again.
pub(crate) async fn audit(state: &AppState, event: Value) {
    if let Err((status, e)) = edms_post(state, "/share/events", &event).await {
        tracing::warn!("couldn't write EDMS's share log: {e}");
        if status.is_server_error() {
            let mut waiting = state.cloud.unlogged.lock().unwrap();
            if waiting.len() < MAX_UNLOGGED {
                waiting.push(event);
            }
        }
    }
}

fn event(share: &Share, ok: bool, error: Option<&str>, details: Value) -> Value {
    json!({
        "share_id": share.share_id,
        "direction": share.role,
        "peer": share.peer_tag,
        "type": share.share_type,
        "name": share.name,
        "ok": ok,
        "error": error,
        "details": details,
    })
}

#[derive(Deserialize)]
pub struct ConnectBody {
    url: String,
    api_key: String,
    email: String,
    /// The name others see.
    tag: Option<String>,
}

/// POST /cloud/connect
pub async fn connect(State(state): State<AppState>, Json(body): Json<ConnectBody>) -> Answer {
    let url = body.url.trim().trim_end_matches('/').to_string();
    if !url.starts_with("http://") && !url.starts_with("https://") {
        return refuse(StatusCode::BAD_REQUEST, "url must start with http:// or https://");
    }
    let instance = match edms_get(&state, "/instance", &[]).await {
        Ok(instance) => instance,
        Err((_, e)) => return refuse(StatusCode::SERVICE_UNAVAILABLE, e),
    };
    let tag = body.tag.filter(|t| !t.trim().is_empty()).unwrap_or_else(|| "EDMS".to_string());
    let hello = json!({
        "instance_id": instance["instance_id"],
        "api_key": body.api_key,
        "email": body.email,
        "tag": tag,
    });
    let request = client().post(format!("{url}/api/v1/connect")).json(&hello).timeout(Duration::from_secs(15));
    let reply = match read(request, "the cloud").await {
        Ok(reply) => reply,
        Err((status, e)) => return refuse(status, e),
    };
    let (Some(token), Some(session_id)) = (reply["token"].as_str(), reply["session_id"].as_str()) else {
        return refuse(StatusCode::BAD_GATEWAY, "the cloud gave no token and session id");
    };
    let link = Link { url, token: token.to_string(), session_id: session_id.to_string(), tag };
    let answer = json!({ "ok": true, "session_id": link.session_id, "tag": link.tag });
    *state.cloud.link.write().unwrap() = Some(link);
    *state.cloud.problem.write().unwrap() = None;
    ok(answer)
}

/// POST /cloud/disconnect `{}`
pub async fn disconnect(State(state): State<AppState>, Json(_): Json<Value>) -> Answer {
    let link = state.cloud.link.write().unwrap().take();
    if let Some(link) = link {
        let _ = ask(&link, reqwest::Method::POST, "/disconnect", Some(json!({}))).await;
    }
    ok(json!({ "ok": true }))
}

/// GET /cloud/status
pub async fn status(State(state): State<AppState>) -> Answer {
    let problem = state.cloud.problem.read().unwrap().clone();
    ok(match state.cloud.link() {
        Some(link) => json!({
            "ok": true, "connected": true, "url": link.url,
            "session_id": link.session_id, "tag": link.tag, "problem": problem,
        }),
        None => json!({ "ok": true, "connected": false, "problem": problem }),
    })
}

fn not_connected() -> Answer {
    refuse(StatusCode::CONFLICT, "not connected to the cloud (POST /cloud/connect)")
}

/// GET /cloud/peers: who can be shared with.
pub async fn peers(State(state): State<AppState>) -> Answer {
    let Some(link) = state.cloud.link() else { return not_connected() };
    match ask(&link, reqwest::Method::GET, "/peers", None).await {
        Ok(reply) => ok(reply),
        Err((status, e)) => refuse(status, e),
    }
}

async fn shares(link: &Link) -> Result<Vec<Share>, Failure> {
    let reply = ask(link, reqwest::Method::GET, "/shares", None).await?;
    serde_json::from_value(reply["shares"].clone())
        .map_err(|e| (StatusCode::BAD_GATEWAY, format!("the cloud's share list: {e}")))
}

/// GET /cloud/shares: both directions, with what this Relay is doing.
pub async fn list(State(state): State<AppState>) -> Answer {
    let Some(link) = state.cloud.link() else { return not_connected() };
    match shares(&link).await {
        Ok(shares) => {
            let shares: Vec<Value> = shares
                .iter()
                .map(|share| {
                    let mut value = json!(share);
                    value["local"] = json!(state.cloud.local(&share.share_id));
                    value
                })
                .collect();
            ok(json!({ "ok": true, "shares": shares }))
        }
        Err((status, e)) => refuse(status, e),
    }
}

#[derive(Deserialize)]
pub struct CreateBody {
    /// The other side's session id, from `/cloud/peers`.
    to: String,
    #[serde(rename = "type")]
    share_type: String,
    name: String,
    #[serde(default)]
    relay_only: bool,
}

/// POST /cloud/shares: offers something to another EDMS. EDMS reports its size
/// and type first, and the cloud allows or refuses it.
pub async fn create(State(state): State<AppState>, Json(body): Json<CreateBody>) -> Answer {
    let Some(link) = state.cloud.link() else { return not_connected() };
    let query = [("type", body.share_type.as_str()), ("name", body.name.as_str())];
    let meta = match edms_get(&state, "/share/meta", &query).await {
        Ok(reply) => reply["share"].clone(),
        Err((status, e)) => return refuse(status, e),
    };
    let offer = json!({
        "to": body.to,
        "type": body.share_type,
        "name": body.name,
        "size_bytes": meta["size_bytes"],
        "meta": meta,
        "relay_only": body.relay_only,
    });
    match ask(&link, reqwest::Method::POST, "/shares", Some(offer)).await {
        Ok(reply) => (StatusCode::CREATED, Json(reply)),
        Err((status, e)) => {
            let refused = json!({
                "direction": "send", "peer": body.to, "type": body.share_type,
                "name": body.name, "ok": false, "error": e,
            });
            audit(&state, refused).await;
            refuse(status, e)
        }
    }
}

/// POST /cloud/shares/:id/{accept,reject,retry} `{}`
pub async fn act(
    State(state): State<AppState>,
    Path((id, action)): Path<(String, String)>,
    Json(_): Json<Value>,
) -> Answer {
    let Some(link) = state.cloud.link() else { return not_connected() };
    if !matches!(action.as_str(), "accept" | "reject" | "retry") {
        return refuse(StatusCode::NOT_FOUND, "the action is accept, reject or retry");
    }
    if relay_compute::share::check_session(&id).is_err() {
        return refuse(StatusCode::BAD_REQUEST, "not a share id");
    }
    match ask(&link, reqwest::Method::POST, &format!("/shares/{id}/{action}"), Some(json!({}))).await {
        Ok(reply) => ok(reply),
        Err((status, e)) => refuse(status, e),
    }
}

/// Asks the cloud for news and starts whatever this side has to do next.
pub async fn watch(state: AppState) {
    loop {
        tokio::time::sleep(POLL).await;
        let waiting = std::mem::take(&mut *state.cloud.unlogged.lock().unwrap());
        for event in waiting {
            audit(&state, event).await;
        }
        let Some(link) = state.cloud.link() else { continue };
        match shares(&link).await {
            Ok(list) => {
                *state.cloud.problem.write().unwrap() = None;
                for share in list {
                    handle(&state, &link, share);
                }
            }
            Err((status, e)) => {
                *state.cloud.problem.write().unwrap() = Some(e);
                // the cloud no longer knows us: it takes a new sign-in
                if status == StatusCode::UNAUTHORIZED {
                    let mut current = state.cloud.link.write().unwrap();
                    if current.as_ref().is_some_and(|c| c.token == link.token) {
                        *current = None;
                    }
                }
            }
        }
    }
}

/// What a share calls for right now.
#[derive(Debug, PartialEq)]
enum Next {
    Nothing,
    Send,
    Receive,
    /// The other side said no: note it down once.
    Declined,
    /// It failed before this side had anything to do: note it down once.
    TheyFailed,
}

fn next_step(role: &str, state: &str, has_offer: bool, attempt: u32, done_for: u32) -> Next {
    if attempt <= done_for {
        return Next::Nothing;
    }
    match (role, state) {
        ("send", "accepted") => Next::Send,
        // not before the offer is there, so no task sits waiting for it
        ("receive", "accepted") if has_offer => Next::Receive,
        ("send", "rejected") => Next::Declined,
        (_, "failed") => Next::TheyFailed,
        _ => Next::Nothing,
    }
}

fn handle(state: &AppState, link: &Link, share: Share) {
    // the id becomes a folder name
    if relay_compute::share::check_session(&share.share_id).is_err() {
        return;
    }
    let local = state.cloud.local(&share.share_id);
    let next = next_step(&share.role, &share.state, share.has_offer, share.attempt, local.attempt);
    if next == Next::Nothing {
        return;
    }
    // claimed before the work starts, so the next poll leaves it alone
    state.cloud.update(&share.share_id, |l| {
        l.attempt = share.attempt;
        l.error = None;
        l.stage = "starting".to_string();
    });
    let (state, link) = (state.clone(), link.clone());
    tokio::spawn(async move {
        match next {
            Next::Send => send(state, link, share).await,
            Next::Receive => receive(state, link, share).await,
            Next::Declined => {
                stage(&state, &share, "rejected");
                audit(&state, event(&share, false, Some("the other side rejected it"), Value::Null)).await;
            }
            Next::TheyFailed => {
                stage(&state, &share, "failed");
                let error = share.error.clone().unwrap_or_else(|| "the other side failed".to_string());
                state.cloud.update(&share.share_id, |l| l.error = Some(error.clone()));
                audit(&state, event(&share, false, Some(&error), Value::Null)).await;
            }
            Next::Nothing => {}
        }
    });
}

fn stage(state: &AppState, share: &Share, stage: &str) {
    tracing::info!("share {} ({}): {stage}", share.share_id, share.role);
    state.cloud.update(&share.share_id, |l| l.stage = stage.to_string());
}

/// Tells the cloud and EDMS's log how it went.
async fn finish(state: &AppState, link: &Link, share: &Share, outcome: Result<Value, String>) {
    let (ok, error, details) = match outcome {
        Ok(details) => (true, None, details),
        Err(e) => (false, Some(e), Value::Null),
    };
    stage(state, share, if ok { "done" } else { "failed" });
    state.cloud.update(&share.share_id, |l| l.error = error.clone());
    if let Some(e) = &error {
        tracing::warn!("share {} ({}) failed: {e}", share.share_id, share.role);
    }
    let report = json!({ "attempt": share.attempt, "ok": ok, "error": error, "details": details });
    let path = format!("/shares/{}/result", share.share_id);
    for _ in 0..5 {
        match ask(link, reqwest::Method::POST, &path, Some(report.clone())).await {
            // only worth trying again when the cloud couldn't be reached
            Err((status, e)) if status.is_server_error() => {
                tracing::warn!("share {}: couldn't report the result: {e}", share.share_id);
                tokio::time::sleep(Duration::from_secs(3)).await;
            }
            _ => break,
        }
    }
    audit(state, event(share, ok, error.as_deref(), details)).await;
}

/// Runs one WebRTC task and waits for it.
async fn transfer(state: &AppState, link: &Link, share: &Share, file: Option<String>) -> Result<Value, String> {
    // the cloud's TURN settings if it gives some, else our own turn.yaml
    let turn = match &share.turn {
        Some(turn) if !turn.is_null() => Some(
            serde_json::from_value::<Turn>(turn.clone()).map_err(|_| "the cloud's TURN settings are not usable")?,
        ),
        _ => crate::share::read_turn(&state.share.turn_file)?,
    };
    if share.relay_only && turn.is_none() {
        return Err("relay_only needs the TURN settings (turn.yaml)".to_string());
    }
    let task = if file.is_some() { "share_send" } else { "share_receive" };
    let request = ShareRequest {
        session: share.share_id.clone(),
        work_dir: state.share.work_dir.clone(),
        file,
        turn,
        relay_only: share.relay_only,
        cloud: Some(CloudSignal { url: link.url.clone(), token: link.token.clone(), attempt: share.attempt }),
        room: None,
        stun: Vec::new(),
        meta: None,
        max_bytes: None,
    };
    let payload = serde_json::to_value(request).map_err(|e| e.to_string())?;
    // a full queue frees up: keep asking
    let job_id = loop {
        if let Some(job_id) = state.jobs.submit(task, payload.clone()) {
            break job_id;
        }
        tokio::time::sleep(POLL).await;
    };
    loop {
        match state.jobs.get(&job_id) {
            Some(job) if job.status == Status::Done => return Ok(job.result),
            Some(job) if job.status == Status::Failed => {
                return Err(job.error.unwrap_or_else(|| "the transfer failed".to_string()))
            }
            Some(_) => tokio::time::sleep(Duration::from_millis(500)).await,
            None => return Err("the transfer task was lost".to_string()),
        }
    }
}

/// Has EDMS export it into the outbox. A zip left there by a failed try is
/// sent again as it is.
async fn prepare(state: &AppState, share: &Share) -> Result<String, String> {
    if let Some(file) = state.cloud.local(&share.share_id).file {
        if state.share.work_dir.join("outbox").join(&file).is_file() {
            return Ok(file);
        }
    }
    export(state, &share.share_type, &share.name).await
}

/// Asks EDMS to export `name` into the outbox and waits for it.
pub(crate) async fn export(state: &AppState, share_type: &str, name: &str) -> Result<String, String> {
    let request = json!({ "type": share_type, "name": name });
    let started = edms_post(state, "/share/prepare", &request).await.map_err(|(_, e)| e)?;
    let (Some(job_id), Some(file)) = (started["job_id"].as_str(), started["file"].as_str()) else {
        return Err("EDMS started no export".to_string());
    };
    let began = std::time::Instant::now();
    loop {
        let job = edms_get(state, &format!("/jobs/{job_id}"), &[]).await.map_err(|(_, e)| e)?;
        match job["status"].as_str() {
            Some("done") => return Ok(file.to_string()),
            Some("running") if began.elapsed() < PREPARE_LIMIT => tokio::time::sleep(Duration::from_secs(1)).await,
            _ => return Err(job["error"].as_str().unwrap_or("the export did not finish").to_string()),
        }
    }
}

async fn send(state: AppState, link: Link, share: Share) {
    stage(&state, &share, "preparing");
    let outcome = async {
        let file = prepare(&state, &share).await?;
        state.cloud.update(&share.share_id, |l| l.file = Some(file.clone()));
        stage(&state, &share, "sending");
        transfer(&state, &link, &share, Some(file)).await
    }
    .await;
    finish(&state, &link, &share, outcome).await;
}

async fn receive(state: AppState, link: Link, share: Share) {
    stage(&state, &share, "receiving");
    let folder = state.share.work_dir.join("import").join(&share.share_id);
    let outcome = async {
        let received = transfer(&state, &link, &share, None).await?;
        let file = received["file"].as_str().ok_or("the transfer named no file")?.to_string();
        stage(&state, &share, "delivering to EDMS");
        deliver(&state, &share.share_type, &folder.join(&file), &file).await?;
        state.cloud.update(&share.share_id, |l| l.file = Some(file.clone()));
        Ok(received)
    }
    .await;
    // EDMS has it, or the sender can send it again: the Relay keeps no data
    let _ = tokio::fs::remove_dir_all(&folder).await;
    finish(&state, &link, &share, outcome).await;
}

/// Puts a received zip into EDMS's import folder.
pub(crate) async fn deliver(state: &AppState, share_type: &str, path: &std::path::Path, file: &str) -> Result<(), String> {
    if !matches!(share_type, "collection" | "repo" | "webview") {
        return Err(format!("unknown share type {share_type:?}"));
    }
    if !crate::outbox::valid_name(file) {
        return Err(format!("refusing the file name {file:?}"));
    }
    let url = format!("{}/share/inbox/{share_type}/{file}", state.edms_url);
    let mut tries = 0;
    loop {
        tries += 1;
        let zip = tokio::fs::File::open(path).await.map_err(|e| e.to_string())?;
        let request = client()
            .post(&url)
            .header(reqwest::header::CONTENT_TYPE, "application/zip")
            .body(reqwest::Body::from(zip))
            .timeout(Duration::from_secs(30 * 60));
        match read(request, "EDMS").await {
            Ok(_) => return Ok(()),
            Err((status, e)) if status.is_server_error() && tries < DELIVERY_TRIES => {
                tracing::warn!("couldn't hand {file} to EDMS, trying again: {e}");
                tokio::time::sleep(Duration::from_secs(3)).await;
            }
            Err((_, e)) => return Err(e),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_side_acts_once_per_try() {
        assert_eq!(next_step("send", "accepted", false, 1, 0), Next::Send);
        assert_eq!(next_step("send", "accepted", false, 1, 1), Next::Nothing);
        // a retry is a new try
        assert_eq!(next_step("send", "accepted", false, 2, 1), Next::Send);
        assert_eq!(next_step("receive", "accepted", false, 1, 0), Next::Nothing);
        assert_eq!(next_step("receive", "accepted", true, 1, 0), Next::Receive);
    }

    #[test]
    fn nothing_moves_without_the_receivers_yes() {
        for state in ["offered", "rejected", "done"] {
            assert_eq!(next_step("receive", state, true, 1, 0), Next::Nothing, "{state}");
        }
        assert_eq!(next_step("send", "offered", false, 1, 0), Next::Nothing);
        assert_eq!(next_step("send", "rejected", false, 1, 0), Next::Declined);
        assert_eq!(next_step("receive", "failed", false, 1, 0), Next::TheyFailed);
        assert_eq!(next_step("receive", "failed", false, 1, 1), Next::Nothing, "our own failure");
    }
}
