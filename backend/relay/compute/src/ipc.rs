use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Webserver to child, on stdin.
#[derive(Debug, Serialize, Deserialize)]
pub struct IpcRequest {
    pub job_id: String,
    pub task: String,
    pub payload: Value,
    /// Where the child POSTs its result: `127.0.0.1:{port}/internal/callback`.
    pub callback_port: u16,
}

/// Child to webserver.
#[derive(Debug, Serialize, Deserialize)]
pub struct IpcCallback {
    pub job_id: String,
    pub success: bool,
    pub result: Value,
    #[serde(default)]
    pub error: Option<String>,
}
