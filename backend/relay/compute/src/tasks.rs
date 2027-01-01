//! What a child can be asked to do. `ping` proves the round trip; the share
//! tasks move one file over WebRTC.

use crate::share::{self, ShareRequest};
use serde_json::{json, Value};
use std::time::Duration;

pub async fn dispatch(task: &str, payload: Value) -> Result<Value, String> {
    match task {
        "ping" => {
            // `wait_ms` makes a slow task on demand, to try the queue.
            let wait = payload.get("wait_ms").and_then(Value::as_u64).unwrap_or(0);
            tokio::time::sleep(Duration::from_millis(wait)).await;
            Ok(json!({ "pong": true, "pid": std::process::id() }))
        }
        "share_send" | "share_receive" => {
            let req: ShareRequest = serde_json::from_value(payload).map_err(|e| format!("bad request: {e}"))?;
            let done = if task == "share_send" { share::send(&req).await } else { share::receive(&req).await };
            serde_json::to_value(done.map_err(|e| format!("{e:#}"))?).map_err(|e| e.to_string())
        }
        other => Err(format!("unknown task: '{other}'")),
    }
}
