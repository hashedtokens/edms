//! What a child can be asked to do. The WebRTC connect and transfer tasks go
//! here next; for now there is only `ping`, which proves the round trip.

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
        other => Err(format!("unknown task: '{other}'")),
    }
}
