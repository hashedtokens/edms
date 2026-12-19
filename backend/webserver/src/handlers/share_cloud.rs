//! What the Relay Server needs from EDMS during a share: the size and type to
//! report before sending, somewhere to put a received zip, and the share log.

use axum::{
    body::Body,
    extract::{Path, Query, State},
    http::{header, HeaderMap, StatusCode},
    Json,
};
use compute::share_meta_data::{describe_share, ShareMetaRequest, ShareType};
use futures_util::StreamExt;
use serde::Deserialize;
use serde_json::{json, Value};
use std::io::Write;
use std::path::{Path as FsPath, PathBuf};
use tokio::io::AsyncWriteExt;

use crate::state::AppState;

/// The largest zip accepted from the Relay (the same as its outbox limit).
const MAX_INBOX_BYTES: u64 = 2 * 1024 * 1024 * 1024;
const AUDIT_FILE: &str = "share-audit.log";
/// How many entries `GET /share/audit` returns, newest first.
const AUDIT_SHOWN: usize = 200;

type Answer = (StatusCode, Json<Value>);

fn refuse(status: StatusCode, error: impl Into<String>) -> Answer {
    (status, Json(json!({ "ok": false, "error": error.into() })))
}

#[derive(Deserialize)]
pub struct MetaQuery {
    #[serde(rename = "type")]
    share_type: ShareType,
    name: String,
}

/// GET /share/meta?type=&name= - what the cloud is told before a share.
pub async fn meta(State(state): State<AppState>, Query(query): Query<MetaQuery>) -> Answer {
    let request = ShareMetaRequest {
        db_path: state.db_path.to_string_lossy().into_owned(),
        storage_root: state.storage_root.clone(),
        share_type: query.share_type,
        name: query.name,
    };
    match tokio::task::spawn_blocking(move || describe_share(&request)).await {
        Ok(Ok(share)) => (StatusCode::OK, Json(json!({ "ok": true, "share": share }))),
        Ok(Err(e)) => refuse(StatusCode::BAD_REQUEST, e),
        Err(e) => refuse(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

/// Where Import looks for a zip of each type.
fn import_folder(share_type: &str) -> Option<&'static str> {
    match share_type {
        "collection" => Some("collections"),
        "repo" => Some("repo"),
        "webview" => Some("webview"),
        _ => None,
    }
}

/// The name comes from the other side of a share, so only a plain one will do.
fn valid_zip_name(name: &str) -> bool {
    name.len() <= 128
        && name.ends_with(".zip")
        && !name.starts_with('.')
        && name.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
}

/// POST /share/inbox/:type/:file, body: the zip (`Content-Type:
/// application/zip`). It lands in `storage/imports/compressed/`, where
/// `POST /{collections,repoview,webview}/import` with `zip` picks it up.
/// Nothing is imported until the user asks for it.
pub async fn inbox(
    State(state): State<AppState>,
    Path((share_type, file)): Path<(String, String)>,
    headers: HeaderMap,
    body: Body,
) -> Answer {
    let Some(folder) = import_folder(&share_type) else {
        return refuse(StatusCode::BAD_REQUEST, "the type is collection, repo or webview");
    };
    let dir = state.storage_root.join("storage").join("imports").join("compressed").join(folder);
    store(&dir, &file, &headers, body, MAX_INBOX_BYTES).await
}

/// Removes the half-written file unless it was moved into place.
struct Part(PathBuf);

impl Drop for Part {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

async fn store(dir: &FsPath, name: &str, headers: &HeaderMap, body: Body, limit: u64) -> Answer {
    // A web page can't send this type to another origin without asking first.
    if headers.get(header::CONTENT_TYPE).and_then(|v| v.to_str().ok()) != Some("application/zip") {
        return refuse(StatusCode::UNSUPPORTED_MEDIA_TYPE, "send the file as application/zip");
    }
    if !valid_zip_name(name) {
        return refuse(StatusCode::BAD_REQUEST, "the name must be letters, digits, - _ . and end in .zip");
    }
    if let Err(e) = tokio::fs::create_dir_all(dir).await {
        return refuse(StatusCode::INTERNAL_SERVER_ERROR, e.to_string());
    }
    let done = dir.join(name);
    let part_path = dir.join(format!("{name}.part"));
    let mut file = match tokio::fs::OpenOptions::new().write(true).create_new(true).open(&part_path).await {
        Ok(file) => file,
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
            return refuse(StatusCode::CONFLICT, "that file is being delivered already")
        }
        Err(e) => return refuse(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    };
    let part = Part(part_path);

    let mut received = 0u64;
    let mut chunks = body.into_data_stream();
    while let Some(chunk) = chunks.next().await {
        let chunk = match chunk {
            Ok(chunk) => chunk,
            Err(e) => return refuse(StatusCode::BAD_REQUEST, format!("the upload broke off: {e}")),
        };
        received += chunk.len() as u64;
        if received > limit {
            return refuse(StatusCode::PAYLOAD_TOO_LARGE, format!("larger than the {limit} byte limit"));
        }
        if let Err(e) = file.write_all(&chunk).await {
            return refuse(StatusCode::INTERNAL_SERVER_ERROR, e.to_string());
        }
    }
    if received == 0 {
        return refuse(StatusCode::BAD_REQUEST, "the file is empty");
    }
    if let Err(e) = file.flush().await {
        return refuse(StatusCode::INTERNAL_SERVER_ERROR, e.to_string());
    }
    drop(file);

    // The same bytes again (a delivery whose answer got lost) is fine; a
    // different file under a name already there is never overwritten.
    if done.exists() {
        return match (tokio::fs::read(&done).await, tokio::fs::read(&part.0).await) {
            (Ok(old), Ok(new)) if old == new => {
                (StatusCode::OK, Json(json!({ "ok": true, "file": name, "bytes": received })))
            }
            _ => refuse(StatusCode::CONFLICT, "another file of that name is already waiting to be imported"),
        };
    }
    if let Err(e) = tokio::fs::rename(&part.0, &done).await {
        return refuse(StatusCode::INTERNAL_SERVER_ERROR, e.to_string());
    }
    (StatusCode::CREATED, Json(json!({ "ok": true, "file": name, "bytes": received })))
}

fn append_event(root: &FsPath, mut event: Value) -> Result<(), String> {
    let Some(fields) = event.as_object_mut() else { return Err("an event is a JSON object".to_string()) };
    fields.insert("at".to_string(), json!(chrono::Utc::now().to_rfc3339()));
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(root.join(AUDIT_FILE))
        .map_err(|e| e.to_string())?;
    // one write per line, so two entries can't end up mixed together
    file.write_all(format!("{event}\n").as_bytes()).map_err(|e| e.to_string())
}

fn read_events(root: &FsPath) -> Result<Vec<Value>, String> {
    let text = match std::fs::read_to_string(root.join(AUDIT_FILE)) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e.to_string()),
    };
    Ok(text.lines().rev().filter_map(|line| serde_json::from_str(line).ok()).take(AUDIT_SHOWN).collect())
}

/// POST /share/events - the Relay records how a share went.
pub async fn add_event(State(state): State<AppState>, Json(event): Json<Value>) -> Answer {
    let root = state.storage_root.clone();
    match tokio::task::spawn_blocking(move || append_event(&root, event)).await {
        Ok(Ok(())) => (StatusCode::CREATED, Json(json!({ "ok": true }))),
        Ok(Err(e)) => refuse(StatusCode::BAD_REQUEST, e),
        Err(e) => refuse(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

/// GET /share/audit - the share log, newest first.
pub async fn audit(State(state): State<AppState>) -> Answer {
    let root = state.storage_root.clone();
    match tokio::task::spawn_blocking(move || read_events(&root)).await {
        Ok(Ok(events)) => (StatusCode::OK, Json(json!({ "ok": true, "events": events }))),
        Ok(Err(e)) => refuse(StatusCode::INTERNAL_SERVER_ERROR, e),
        Err(e) => refuse(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(label: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("edms-share-{label}-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn zip_headers() -> HeaderMap {
        let mut headers = HeaderMap::new();
        headers.insert(header::CONTENT_TYPE, "application/zip".parse().unwrap());
        headers
    }

    #[tokio::test]
    async fn a_received_zip_is_never_overwritten() {
        let dir = folder("inbox");
        let h = zip_headers();
        assert_eq!(store(&dir, "a.zip", &h, Body::from("data"), 100).await.0, StatusCode::CREATED);
        assert_eq!(store(&dir, "a.zip", &h, Body::from("data"), 100).await.0, StatusCode::OK);
        assert_eq!(store(&dir, "a.zip", &h, Body::from("evil"), 100).await.0, StatusCode::CONFLICT);
        assert_eq!(std::fs::read(dir.join("a.zip")).unwrap(), b"data");
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1, "no .part left");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn what_the_inbox_refuses_leaves_nothing_behind() {
        let dir = folder("refused");
        let h = zip_headers();
        for name in ["../a.zip", "a.txt", ".zip", "a b.zip", "c:a.zip"] {
            assert_eq!(store(&dir, name, &h, Body::from("x"), 4).await.0, StatusCode::BAD_REQUEST, "{name}");
        }
        assert_eq!(store(&dir, "big.zip", &h, Body::from("12345"), 4).await.0, StatusCode::PAYLOAD_TOO_LARGE);
        assert_eq!(store(&dir, "a.zip", &HeaderMap::new(), Body::from("x"), 4).await.0, StatusCode::UNSUPPORTED_MEDIA_TYPE);
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_share_log_reads_back_newest_first() {
        let dir = folder("log");
        assert!(read_events(&dir).unwrap().is_empty());
        append_event(&dir, json!({ "name": "one" })).unwrap();
        append_event(&dir, json!({ "name": "two\nlines" })).unwrap();
        assert!(append_event(&dir, json!("not an object")).is_err());
        let events = read_events(&dir).unwrap();
        assert_eq!(events.len(), 2);
        assert_eq!(events[0]["name"], "two\nlines");
        assert!(events[1]["at"].is_string());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
