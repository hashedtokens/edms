//! Sending one file from one EDMS to another over WebRTC: one process per
//! transfer, one sender and one receiver.
//!
//! Everything lives under the work folder:
//!
//! ```text
//! outbox/            files ready to be sent
//! signal/<session>/  the offer and answer, when there is no cloud
//! tmp/<session>/     a file while it arrives
//! import/<session>/  a file that arrived whole
//! ```

mod peer;
mod signaling;
mod transfer;

use anyhow::{anyhow, bail, Result};
use serde::{Deserialize, Serialize};
use signaling::Signal;
use std::path::PathBuf;
use std::time::Duration;

pub use signaling::CloudSignal;
pub use transfer::Transferred;

/// How long to wait for the other side's offer or answer.
const SIGNAL_TIMEOUT: Duration = Duration::from_secs(300);

/// A TURN server, used when the two sides can't reach each other directly.
/// The cloud will hand these out per session; for now they come from a file.
/// UDP only: the `webrtc` crate skips TCP and TLS TURN addresses.
#[derive(Clone, Serialize, Deserialize)]
pub struct Turn {
    pub urls: Vec<String>,
    pub username: String,
    pub credential: String,
}

#[derive(Serialize, Deserialize)]
pub struct ShareRequest {
    pub session: String,
    pub work_dir: PathBuf,
    /// Send only: the name of a file in `outbox/`.
    #[serde(default)]
    pub file: Option<String>,
    #[serde(default)]
    pub turn: Option<Turn>,
    /// Force the traffic through TURN, to test it.
    #[serde(default)]
    pub relay_only: bool,
    /// Swap the connection details through the cloud rather than files.
    #[serde(default)]
    pub cloud: Option<CloudSignal>,
}

/// A session becomes a folder name.
pub fn check_session(session: &str) -> Result<()> {
    let ok = !session.is_empty()
        && session.len() <= 64
        && session.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
    if !ok {
        bail!("a session name is up to 64 letters, digits, - and _");
    }
    Ok(())
}

/// Offers `outbox/<file>` and sends it once the receiver answers.
pub async fn send(req: &ShareRequest) -> Result<Transferred> {
    check_session(&req.session)?;
    let name = transfer::safe_name(req.file.as_deref().ok_or_else(|| anyhow!("no file named"))?)?;
    let path = req.work_dir.join("outbox").join(&name);
    if !path.is_file() {
        bail!("there is no file {name:?} in the outbox");
    }

    let signal = Signal::new(&req.work_dir, &req.session, req.cloud.as_ref())?;
    signal.reset()?;
    let outcome = async {
        let mut peer = peer::connect(req.turn.as_ref(), req.relay_only).await?;
        let channel = peer.connection.create_data_channel("share", None).await?;
        let offer = peer.connection.create_offer(None).await?;
        peer.connection.set_local_description(offer).await?;
        signal.put("offer", &peer.local_description(req.relay_only).await?).await?;

        let answer = signal.wait_for("answer", SIGNAL_TIMEOUT).await?;
        peer.connection.set_remote_description(answer).await?;

        let sent = transfer::send(channel, &path).await;
        peer.connection.close().await?;
        sent
    }
    .await;
    signal.clear();
    // Delivered, so the copy in the outbox has done its job. A failed send
    // keeps it, to be tried again.
    if outcome.is_ok() {
        let _ = std::fs::remove_file(&path);
    }
    outcome
}

/// Waits for the sender's offer, answers it and takes the file.
pub async fn receive(req: &ShareRequest) -> Result<Transferred> {
    check_session(&req.session)?;
    let signal = Signal::new(&req.work_dir, &req.session, req.cloud.as_ref())?;

    let offer = signal.wait_for("offer", SIGNAL_TIMEOUT).await?;
    let mut peer = peer::connect(req.turn.as_ref(), req.relay_only).await?;
    peer.connection.set_remote_description(offer).await?;
    let answer = peer.connection.create_answer(None).await?;
    peer.connection.set_local_description(answer).await?;
    signal.put("answer", &peer.local_description(req.relay_only).await?).await?;

    let channel = tokio::time::timeout(SIGNAL_TIMEOUT, peer.channels.recv())
        .await
        .ok()
        .flatten()
        .ok_or_else(|| anyhow!("the two sides never connected"))?;
    let received = transfer::receive(channel, &req.work_dir, &req.session).await;
    peer.connection.close().await?;
    received
}
