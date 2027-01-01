//! relay-child: reads one request from stdin, does it, reports back, exits.

use relay_compute::ipc::{IpcCallback, IpcRequest};
use serde_json::Value;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let request: IpcRequest = serde_json::from_reader(std::io::stdin())?;

    let (success, result, error) = match relay_compute::tasks::dispatch(&request.task, request.payload).await {
        Ok(result) => (true, result, None),
        Err(e) => (false, Value::Null, Some(e)),
    };

    let url = format!("http://127.0.0.1:{}/internal/callback", request.callback_port);
    reqwest::Client::new()
        .post(url)
        .json(&IpcCallback { job_id: request.job_id, success, result, error })
        .send()
        .await?
        .error_for_status()?;
    Ok(())
}
