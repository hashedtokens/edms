//! Preparing something for sharing: export it, zip it and hand the zip to the
//! Relay Server (EDMS stores and processes data; the Relay does everything
//! with the cloud). The Relay then sends it with `POST /share/send`.
//!
//! The export is the two-way format, so the other side can import it.

use axum::{extract::State, http::StatusCode, Json};
use serde::Deserialize;
use serde_json::{json, Value};
use std::path::PathBuf;
use std::time::Duration;

use crate::{
    handlers::{
        collection_ie::export_blocking,
        jobs::emit_done,
        repoview_ie::{respond, takeout_blocking, takeout_root, IeError},
        view_flavor::Flavor,
    },
    jobs::JobStatus,
    state::AppState,
};

/// Longest an export may take before the share is given up.
const EXPORT_LIMIT: Duration = Duration::from_secs(30 * 60);

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ShareType {
    Collection,
    Repo,
    WebView,
}

impl ShareType {
    fn word(self) -> &'static str {
        match self {
            Self::Collection => "collection",
            Self::Repo => "repo",
            Self::WebView => "webview",
        }
    }
}

#[derive(Debug, Deserialize)]
pub struct PrepareRequest {
    #[serde(rename = "type")]
    share_type: ShareType,
    name: String,
}

fn relay_url() -> String {
    std::env::var("EDMS_RELAY_URL").unwrap_or_else(|_| "http://localhost:3001".to_string())
}

/// The zip's name: readable, unique, and only characters the Relay accepts.
fn zip_name(share_type: ShareType, name: &str, unique: &str) -> String {
    let readable: String = name
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '_' { c } else { '-' })
        .take(40)
        .collect();
    format!("{}-{readable}-{unique}.zip", share_type.word())
}

/// POST /share/prepare `{"type":"collection"|"repo"|"webview","name"}`
///
/// **202** `{job_id, file, ...}`. The job (`GET /jobs/:id`, op
/// `share_prepare`) is done once the zip `file` is in the Relay's outbox.
pub async fn prepare(State(state): State<AppState>, Json(body): Json<PrepareRequest>) -> (StatusCode, Json<Value>) {
    let relay = relay_url();
    let health = format!("{}/health", relay.trim_end_matches('/'));
    let up = reqwest::Client::new()
        .get(&health)
        .timeout(Duration::from_secs(5))
        .send()
        .await
        .is_ok_and(|r| r.status().is_success());
    if !up {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({ "ok": false, "error": format!("the Relay Server at {relay} is not answering") })),
        );
    }

    // a share job id doubles as the unique part of the names
    let job_id = state.jobs.create("share_prepare", Some(body.share_type.word()), Some(&body.name));
    let unique = job_id.trim_start_matches("job-").to_string();
    let export_name = format!("share-tmp-{unique}");

    let started = tokio::task::spawn_blocking({
        let (state, name, export_name) = (state.clone(), body.name.clone(), export_name.clone());
        let share_type = body.share_type;
        move || match share_type {
            ShareType::Collection => export_blocking(&state, &name, Some(&export_name), false),
            ShareType::Repo => takeout_blocking(Flavor::Repo, &state, &name, Some(&export_name), false, true, false),
            ShareType::WebView => takeout_blocking(Flavor::Web, &state, &name, Some(&export_name), false, true, false),
        }
    })
    .await;

    let export = match started {
        Ok(Ok(export)) => export,
        other => {
            let message = match &other {
                Ok(Err(IeError::Bad(e))) => e.clone(),
                Ok(Err(IeError::Conflict { message, .. })) => message.clone(),
                Err(e) => e.to_string(),
                Ok(Ok(_)) => unreachable!("handled above"),
            };
            state.jobs.fail(&job_id, message);
            return respond(&state, StatusCode::ACCEPTED, other);
        }
    };

    let file = zip_name(body.share_type, &body.name, &unique);
    let export_job = export["job_id"].as_str().unwrap_or_default().to_string();
    let export_dir = takeout_root(&state).join("takeout").join(&export_name);
    tokio::spawn(upload_when_exported(state, job_id.clone(), export_job, export_dir, relay, file.clone()));

    (
        StatusCode::ACCEPTED,
        Json(json!({
            "ok": true,
            "status": "running",
            "job_id": job_id,
            "file": file,
            "endpoints": export["endpoints"],
            "members_without_endpoint": export["members_without_endpoint"],
        })),
    )
}

/// Waits for the export job, then has `edms-child` zip it and send it.
async fn upload_when_exported(
    state: AppState,
    job_id: String,
    export_job: String,
    export_dir: PathBuf,
    relay: String,
    file: String,
) {
    let exported = tokio::time::timeout(EXPORT_LIMIT, async {
        loop {
            match state.jobs.get(&export_job) {
                Some(job) if job.status == JobStatus::Running => {
                    tokio::time::sleep(Duration::from_millis(200)).await
                }
                Some(job) if job.status == JobStatus::Done => return Ok(job.result.unwrap_or_default()),
                Some(job) => return Err(job.error.unwrap_or_else(|| "the export failed".to_string())),
                None => return Err("the export job was lost".to_string()),
            }
        }
    })
    .await
    .unwrap_or_else(|_| Err("the export took too long".to_string()));

    let error = match exported {
        Ok(result) => {
            let started = crate::ipc::spawn_child(
                "share_upload",
                json!({
                    "job_id": job_id,
                    "export_dir": export_dir,
                    "relay_url": relay,
                    "file": file,
                    "details": {
                        "endpoints": result["endpoints"],
                        "missing_eqp_data": result["missing_eqp_data"],
                    },
                }),
                3000,
            );
            if started {
                return;
            }
            "couldn't start the compute process (is edms-child built?)".to_string()
        }
        Err(e) => e,
    };
    let _ = std::fs::remove_dir_all(&export_dir);
    if let Some(job) = state.jobs.fail(&job_id, error) {
        emit_done(&state, &job);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_zip_name_keeps_only_safe_characters() {
        assert_eq!(zip_name(ShareType::Repo, "My repo/../é", "1-2"), "repo-My-repo------1-2.zip");
        assert_eq!(zip_name(ShareType::Collection, "auth_v2", "9"), "collection-auth_v2-9.zip");
        assert!(zip_name(ShareType::WebView, &"x".repeat(200), "9").len() < 70);
    }
}
