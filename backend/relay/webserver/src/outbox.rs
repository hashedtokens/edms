//! Taking in the zip EDMS wants sent. It is written under another name and
//! only gets its real one once it has all arrived, so `/share/send` can never
//! pick up part of a file.

use axum::{
    body::Body,
    extract::{Path, State},
    http::{header, HeaderMap, StatusCode},
    Json,
};
use futures_util::StreamExt;
use serde_json::{json, Value};
use std::path::PathBuf;
use tokio::io::AsyncWriteExt;

use crate::AppState;

const PART: &str = ".part";

/// Makes the outbox and clears away uploads a restart cut off.
pub fn prepare(work_dir: &std::path::Path) -> std::io::Result<()> {
    let outbox = work_dir.join("outbox");
    std::fs::create_dir_all(&outbox)?;
    for entry in std::fs::read_dir(outbox)?.flatten() {
        if entry.file_name().to_string_lossy().ends_with(PART) {
            std::fs::remove_file(entry.path())?;
        }
    }
    Ok(())
}

pub(crate) fn valid_name(name: &str) -> bool {
    name.len() <= 128
        && name.ends_with(".zip")
        && !name.starts_with('.')
        && name.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
}

/// Removes the half-written file unless the upload finished - including when
/// the sender goes away and this request is dropped.
struct Part(Option<PathBuf>);

impl Drop for Part {
    fn drop(&mut self) {
        if let Some(path) = &self.0 {
            let _ = std::fs::remove_file(path);
        }
    }
}

type Answer = (StatusCode, Json<Value>);

fn refuse(status: StatusCode, error: impl Into<String>) -> Answer {
    (status, Json(json!({ "ok": false, "error": error.into() })))
}

/// POST /share/outbox/:file, body: the zip (`Content-Type: application/zip`).
pub async fn upload(
    State(state): State<AppState>,
    Path(name): Path<String>,
    headers: HeaderMap,
    body: Body,
) -> Answer {
    store(&state.share.work_dir, &name, &headers, body, state.share.max_upload_mb * 1024 * 1024).await
}

async fn store(work_dir: &std::path::Path, name: &str, headers: &HeaderMap, body: Body, limit: u64) -> Answer {
    // Also keeps web pages out: a browser may not send this type across origins
    // without asking first, and the Relay never says yes.
    if headers.get(header::CONTENT_TYPE).and_then(|v| v.to_str().ok()) != Some("application/zip") {
        return refuse(StatusCode::UNSUPPORTED_MEDIA_TYPE, "send the file as application/zip");
    }
    if !valid_name(name) {
        return refuse(StatusCode::BAD_REQUEST, "the name must be letters, digits, - _ . and end in .zip");
    }
    let outbox = work_dir.join("outbox");
    let done = outbox.join(name);
    if done.exists() {
        return refuse(StatusCode::CONFLICT, "that file is already in the outbox");
    }
    let part_path = outbox.join(format!("{name}{PART}"));
    let mut file = match tokio::fs::OpenOptions::new().write(true).create_new(true).open(&part_path).await {
        Ok(file) => file,
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
            return refuse(StatusCode::CONFLICT, "that file is being uploaded already")
        }
        Err(e) => return refuse(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    };
    let mut part = Part(Some(part_path.clone()));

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
    if let Err(e) = tokio::fs::rename(&part_path, &done).await {
        return refuse(StatusCode::INTERNAL_SERVER_ERROR, e.to_string());
    }
    part.0 = None;
    (StatusCode::CREATED, Json(json!({ "ok": true, "file": name, "bytes": received })))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn zip_headers() -> HeaderMap {
        let mut headers = HeaderMap::new();
        headers.insert(header::CONTENT_TYPE, "application/zip".parse().unwrap());
        headers
    }

    fn work() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        prepare(dir.path()).unwrap();
        dir
    }

    fn in_outbox(dir: &tempfile::TempDir) -> Vec<String> {
        std::fs::read_dir(dir.path().join("outbox"))
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect()
    }

    #[tokio::test]
    async fn a_zip_is_stored_once() {
        let dir = work();
        let first = store(dir.path(), "a.zip", &zip_headers(), Body::from("data"), 100).await;
        assert_eq!(first.0, StatusCode::CREATED);
        let second = store(dir.path(), "a.zip", &zip_headers(), Body::from("other"), 100).await;
        assert_eq!(second.0, StatusCode::CONFLICT);
        assert_eq!(std::fs::read(dir.path().join("outbox/a.zip")).unwrap(), b"data");
    }

    #[tokio::test]
    async fn what_is_refused_leaves_nothing_behind() {
        let dir = work();
        let h = zip_headers();
        assert_eq!(store(dir.path(), "big.zip", &h, Body::from("12345"), 4).await.0, StatusCode::PAYLOAD_TOO_LARGE);
        assert_eq!(store(dir.path(), "empty.zip", &h, Body::empty(), 4).await.0, StatusCode::BAD_REQUEST);
        for name in ["../a.zip", "a.txt", ".zip", "a b.zip", "c:a.zip"] {
            assert_eq!(store(dir.path(), name, &h, Body::from("x"), 4).await.0, StatusCode::BAD_REQUEST, "{name}");
        }
        let plain = store(dir.path(), "a.zip", &HeaderMap::new(), Body::from("x"), 4).await;
        assert_eq!(plain.0, StatusCode::UNSUPPORTED_MEDIA_TYPE);
        assert!(in_outbox(&dir).is_empty(), "{:?}", in_outbox(&dir));
    }

    #[tokio::test]
    async fn an_upload_that_breaks_off_leaves_nothing_behind() {
        let dir = work();
        let chunks: Vec<Result<&str, std::io::Error>> = vec![Ok("half"), Err(std::io::Error::other("gone"))];
        let body = Body::from_stream(futures_util::stream::iter(chunks));
        assert_eq!(store(dir.path(), "a.zip", &zip_headers(), body, 100).await.0, StatusCode::BAD_REQUEST);
        assert!(in_outbox(&dir).is_empty());
    }

    #[test]
    fn leftovers_are_cleared_at_start() {
        let dir = work();
        std::fs::write(dir.path().join("outbox/a.zip.part"), "x").unwrap();
        std::fs::write(dir.path().join("outbox/b.zip"), "x").unwrap();
        prepare(dir.path()).unwrap();
        assert_eq!(in_outbox(&dir), ["b.zip"]);
    }
}
