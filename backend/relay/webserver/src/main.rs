//! The EDMS Relay Server: the part of EDMS that talks to the cloud. It runs
//! next to the EDMS webserver, on its own port, and keeps no data of its own.
//! (EDMS Backend: storage and processing. Relay Server: cloud <> local.)

mod config;
mod jobs;
mod outbox;
mod share;

use axum::{
    extract::{ConnectInfo, Path, State},
    http::StatusCode,
    routing::{get, post},
    Json, Router,
};
use relay_compute::ipc::IpcCallback;
use serde_json::{json, Value};
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::{Arc, RwLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

#[derive(Clone)]
struct AppState {
    jobs: jobs::Jobs,
    edms: Arc<RwLock<EdmsLink>>,
    share: config::Share,
}

/// The result of the last check on the EDMS webserver.
#[derive(Clone, Default, serde::Serialize)]
struct EdmsLink {
    reachable: bool,
    /// Seconds since 1970; `None` before the first check.
    checked_at: Option<u64>,
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    tracing_subscriber::fmt::init();
    let config = config::load()?;

    let jobs = jobs::Jobs::new(&config.tasks, child_path(), config.server.port);
    let state = AppState { jobs, edms: Arc::default(), share: config.share.clone() };

    // so there is somewhere to put files before the first transfer
    // (and nothing half-uploaded left from before a restart)
    outbox::prepare(&state.share.work_dir)?;

    tokio::spawn(watch_edms(config.edms.clone(), state.edms.clone()));

    let app = Router::new()
        .route("/health", get(health))
        .route("/status", get(status))
        .route("/tasks/ping", post(ping))
        .route("/share/outbox/:file", post(outbox::upload))
        .route("/share/send", post(share::send))
        .route("/share/receive", post(share::receive))
        .route("/tasks/:job_id", get(get_task))
        .route("/internal/callback", post(callback))
        .with_state(state);

    let address = format!("{}:{}", config.server.host, config.server.port);
    let listener = tokio::net::TcpListener::bind(&address).await?;
    tracing::info!("Relay Server listening on {address}");
    axum::serve(listener, app.into_make_service_with_connect_info::<SocketAddr>()).await?;
    Ok(())
}

/// `RELAY_CHILD_PATH`, else next to this program (Docker), else where
/// `cargo build` in `../compute` puts it.
fn child_path() -> PathBuf {
    if let Some(path) = std::env::var_os("RELAY_CHILD_PATH") {
        return path.into();
    }
    let name = format!("relay-child{}", std::env::consts::EXE_SUFFIX);
    let beside = std::env::current_exe().ok().and_then(|exe| Some(exe.parent()?.join(&name)));
    match beside {
        Some(path) if path.exists() => path,
        _ => PathBuf::from("../compute/target/debug").join(name),
    }
}

async fn watch_edms(edms: config::Edms, link: Arc<RwLock<EdmsLink>>) {
    let client = reqwest::Client::new();
    let url = format!("{}/home", edms.url.trim_end_matches('/'));
    let mut was = None;
    loop {
        let reachable = client
            .get(&url)
            .timeout(Duration::from_secs(5))
            .send()
            .await
            .is_ok_and(|r| r.status().is_success());
        if was != Some(reachable) {
            tracing::info!("EDMS at {url}: {}", if reachable { "reachable" } else { "not reachable" });
            was = Some(reachable);
        }
        let checked_at = SystemTime::now().duration_since(UNIX_EPOCH).ok().map(|d| d.as_secs());
        *link.write().unwrap() = EdmsLink { reachable, checked_at };
        // While EDMS is down (or still starting), look again soon.
        let wait = if reachable { edms.ping_seconds } else { edms.ping_seconds.min(3) };
        tokio::time::sleep(Duration::from_secs(wait)).await;
    }
}

/// Is the Relay itself up. Says nothing about EDMS: see `/status`.
async fn health() -> &'static str {
    "ok"
}

async fn status(State(state): State<AppState>) -> Json<Value> {
    let (running, queued) = state.jobs.load();
    let edms = state.edms.read().unwrap().clone();
    Json(json!({ "edms": edms, "tasks": { "running": running, "queued": queued } }))
}

/// Runs a do-nothing task in a child process: a check of the whole path.
/// Body: `{}` or `{"wait_ms": 2000}`.
async fn ping(State(state): State<AppState>, Json(payload): Json<Value>) -> (StatusCode, Json<Value>) {
    submit(&state, "ping", payload)
}

fn submit(state: &AppState, task: &str, payload: Value) -> (StatusCode, Json<Value>) {
    match state.jobs.submit(task, payload) {
        Some(job_id) => (StatusCode::ACCEPTED, Json(json!({ "ok": true, "job_id": job_id }))),
        None => (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({ "ok": false, "error": "the Relay Server is busy, try again shortly" })),
        ),
    }
}

async fn get_task(State(state): State<AppState>, Path(job_id): Path<String>) -> (StatusCode, Json<Value>) {
    match state.jobs.get(&job_id) {
        Some(job) => (StatusCode::OK, Json(json!(job))),
        None => (StatusCode::NOT_FOUND, Json(json!({ "ok": false, "error": "no such job" }))),
    }
}

/// Where a `relay-child` reports. Children run on this machine, so nothing
/// else may report a result.
async fn callback(
    ConnectInfo(from): ConnectInfo<SocketAddr>,
    State(state): State<AppState>,
    Json(report): Json<IpcCallback>,
) -> StatusCode {
    if !from.ip().is_loopback() {
        StatusCode::FORBIDDEN
    } else if state.jobs.report(report) {
        StatusCode::OK
    } else {
        StatusCode::NOT_FOUND
    }
}
