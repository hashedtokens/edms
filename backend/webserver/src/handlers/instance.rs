//! The EDMS instance ID: what tells the cloud which installation it is talking
//! to (Ravi, 2026-12-08). A random UUID, made once and kept in
//! `instance.json` at the top of the storage folder, so it survives restarts
//! and rebuilds and stays with the data. It is not a secret and not a login:
//! the cloud still asks for the API key and email.

use axum::{extract::State, http::StatusCode, Json};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::io::Write;
use std::path::Path;

use crate::state::AppState;

const FILE: &str = "instance.json";

#[derive(Debug, Serialize, Deserialize)]
pub struct Instance {
    pub instance_id: String,
    pub created_at: String,
}

/// Reads this installation's ID, making it the first time. A file that can't
/// be understood is an error and is left alone: quietly replacing it would
/// make this installation a stranger to the cloud.
pub(crate) fn load_or_create(storage_root: &Path) -> Result<Instance, String> {
    let path = storage_root.join(FILE);
    let read = || -> Result<Instance, String> {
        let text = std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        let instance: Instance = serde_json::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))?;
        uuid::Uuid::parse_str(&instance.instance_id)
            .map_err(|_| format!("{}: instance_id is not a UUID", path.display()))?;
        Ok(instance)
    };
    if path.exists() {
        return read();
    }

    let instance = Instance {
        instance_id: uuid::Uuid::new_v4().to_string(),
        created_at: chrono::Utc::now().to_rfc3339(),
    };
    std::fs::create_dir_all(storage_root).map_err(|e| e.to_string())?;
    let text = serde_json::to_string_pretty(&instance).map_err(|e| e.to_string())?;
    // Written in full under another name, then linked into place, which fails
    // if the file is already there: two first calls can't end up with two IDs,
    // and nobody can read half a file.
    let draft = storage_root.join(format!("{FILE}.{}.tmp", instance.instance_id));
    std::fs::File::create(&draft)
        .and_then(|mut f| f.write_all(text.as_bytes()).and_then(|_| f.sync_all()))
        .map_err(|e| format!("{}: {e}", draft.display()))?;
    let linked = std::fs::hard_link(&draft, &path);
    // Some mounted folders have no hard links; renaming does the job there.
    if linked.is_err() && !path.exists() {
        std::fs::rename(&draft, &path).map_err(|e| format!("{}: {e}", path.display()))?;
    }
    let _ = std::fs::remove_file(&draft);
    read()
}

/// GET /instance
pub async fn get_instance(State(state): State<AppState>) -> (StatusCode, Json<Value>) {
    let root = state.storage_root.clone();
    match tokio::task::spawn_blocking(move || load_or_create(&root)).await {
        Ok(Ok(instance)) => (
            StatusCode::OK,
            Json(json!({ "ok": true, "instance_id": instance.instance_id, "created_at": instance.created_at })),
        ),
        Ok(Err(e)) => (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({ "ok": false, "error": e }))),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({ "ok": false, "error": e.to_string() }))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("edms-instance-{name}-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn the_id_is_made_once_and_then_stays() {
        let dir = folder("stays");
        let first = load_or_create(&dir).unwrap();
        let again = load_or_create(&dir).unwrap();
        assert_eq!(first.instance_id, again.instance_id);
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1, "no leftovers");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn calls_at_the_same_time_agree() {
        let dir = folder("race");
        let ids: std::collections::HashSet<String> = std::thread::scope(|s| {
            let calls: Vec<_> = (0..8).map(|_| s.spawn(|| load_or_create(&dir).unwrap().instance_id)).collect();
            calls.into_iter().map(|c| c.join().unwrap()).collect()
        });
        assert_eq!(ids.len(), 1);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_damaged_file_is_reported_and_not_replaced() {
        let dir = folder("damaged");
        std::fs::write(dir.join(FILE), "{ nonsense").unwrap();
        assert!(load_or_create(&dir).is_err());
        assert_eq!(std::fs::read_to_string(dir.join(FILE)).unwrap(), "{ nonsense");
        std::fs::remove_dir_all(dir).unwrap();
    }
}
