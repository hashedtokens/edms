//! Sending one file from one EDMS to another over WebRTC: one process per
//! transfer, one sender and one receiver.
//!
//! Everything lives under the work folder:
//!
//! ```text
//! outbox/            files ready to be sent
//! signal/<session>/  the offer and answer when there is no cloud; with a room,
//!                    `code`, `go` and `stop` (see below)
//! tmp/<session>/     a file while it arrives
//! import/<session>/  a file that arrived whole
//! ```
//!
//! With a room, both sides write the same check code to `signal/<session>/code`
//! once they know each other's connection. The sender then waits for the user to
//! compare it with the receiver's and put a `go` file there (or `stop`).

mod peer;
mod signaling;
mod transfer;

use anyhow::{anyhow, bail, Result};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use signaling::Signal;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

pub use signaling::{valid_room, valid_server, CloudSignal, RoomSignal};
pub use transfer::Transferred;

/// How long to wait for the other side's offer or answer.
const SIGNAL_TIMEOUT: Duration = Duration::from_secs(300);
/// How long a sender waits in a room for someone to come in.
const PEER_TIMEOUT: Duration = Duration::from_secs(15 * 60);
/// How long the user has to compare the check codes.
pub const CONFIRM_TIMEOUT: Duration = Duration::from_secs(10 * 60);

/// A TURN server, used when the two sides can't reach each other directly.
/// The cloud will hand these out per session; for now they come from a file.
/// UDP only: the `webrtc` crate skips TCP and TLS TURN addresses.
#[derive(Clone, Serialize, Deserialize)]
pub struct Turn {
    pub urls: Vec<String>,
    pub username: String,
    pub credential: String,
}

/// What the receiver is told about the file besides its bytes, so EDMS knows
/// where to put it. Sent by the sender: the receiver checks it before use.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ShareMeta {
    #[serde(rename = "type")]
    pub kind: String,
    pub name: String,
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
    /// Swap them through a room on the signaling server.
    #[serde(default)]
    pub room: Option<RoomSignal>,
    /// STUN servers, which let a direct connection work through home routers.
    #[serde(default)]
    pub stun: Vec<String>,
    /// Send only: tell the receiver what this is.
    #[serde(default)]
    pub meta: Option<ShareMeta>,
    /// Receive only: refuse a file bigger than this.
    #[serde(default)]
    pub max_bytes: Option<u64>,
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

/// Where a transfer with a room keeps its `code`, `go` and `stop` files.
pub fn control_dir(work_dir: &Path, session: &str) -> PathBuf {
    work_dir.join("signal").join(session)
}

async fn open(req: &ShareRequest) -> Result<Arc<Signal>> {
    Ok(Arc::new(match &req.room {
        Some(room) => {
            let dir = control_dir(&req.work_dir, &req.session);
            // a start with nothing left from before
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir)?;
            Signal::room(room, dir.join("stop")).await?
        }
        None => Signal::new(&req.work_dir, &req.session, req.cloud.as_ref())?,
    }))
}

/// The DTLS fingerprint a description carries.
fn fingerprint(sdp: &str) -> &str {
    sdp.lines().find_map(|l| l.trim().strip_prefix("a=fingerprint:")).unwrap_or("")
}

/// Eight digits both sides can work out from the two connections' fingerprints.
/// If someone sits between them each side sees a different one.
pub fn check_code(offer_sdp: &str, answer_sdp: &str) -> String {
    let mut both = [fingerprint(offer_sdp), fingerprint(answer_sdp)];
    both.sort();
    let digest = Sha256::digest(both.join("|").as_bytes());
    let number = u64::from_be_bytes(digest[..8].try_into().unwrap()) % 100_000_000;
    format!("{:04} {:04}", number / 10_000, number % 10_000)
}

/// Tells the user the code, and (sender) waits for them to say it matched.
async fn compare(req: &ShareRequest, code: &str, wait_for_yes: bool) -> Result<()> {
    let dir = control_dir(&req.work_dir, &req.session);
    eprintln!("[share] check code: {code}");
    std::fs::write(dir.join("code"), code)?;
    if !wait_for_yes {
        return Ok(());
    }
    let started = std::time::Instant::now();
    loop {
        if dir.join("stop").exists() {
            bail!("stopped: the check code was not accepted");
        }
        if dir.join("go").exists() {
            return Ok(());
        }
        if started.elapsed() > CONFIRM_TIMEOUT {
            bail!("nobody confirmed the check code in {} minutes", CONFIRM_TIMEOUT.as_secs() / 60);
        }
        tokio::time::sleep(Duration::from_millis(300)).await;
    }
}

/// Gives the connection the addresses the other side sends one by one (their
/// CLI and browsers do; ours puts them all in the description).
fn forward_candidates(signal: &Arc<Signal>, peer: &peer::Peer) -> tokio::task::JoinHandle<()> {
    let (signal, connection) = (signal.clone(), peer.connection.clone());
    tokio::spawn(async move {
        signal
            .forward_candidates(|candidate| {
                let connection = connection.clone();
                async move {
                    if let Err(e) = connection.add_ice_candidate(candidate).await {
                        eprintln!("[share] an address from the other side was refused: {e}");
                    }
                }
            })
            .await;
    })
}

/// Offers `outbox/<file>` and sends it once the receiver answers.
pub async fn send(req: &ShareRequest) -> Result<Transferred> {
    check_session(&req.session)?;
    let name = transfer::safe_name(req.file.as_deref().ok_or_else(|| anyhow!("no file named"))?)?;
    let path = req.work_dir.join("outbox").join(&name);
    if !path.is_file() {
        bail!("there is no file {name:?} in the outbox");
    }

    let signal = open(req).await?;
    signal.reset()?;
    let outcome = async {
        // nobody to offer to yet: don't open a connection that would go stale
        signal.wait_peer(PEER_TIMEOUT).await?;
        let mut peer = peer::connect(req.turn.as_ref(), &req.stun, req.relay_only).await?;
        let pump = std::sync::Mutex::new(None);
        let lost = peer.lost_signal();
        let result = peer::unless_lost(lost, async {
            let channel = peer.connection.create_data_channel("share", None).await?;
            let offer = peer.connection.create_offer(None).await?;
            peer.connection.set_local_description(offer).await?;
            let offer = peer.local_description(req.relay_only).await?;
            signal.put("offer", &offer).await?;

            let answer = signal.wait_for("answer", SIGNAL_TIMEOUT).await?;
            let code = check_code(&offer.sdp, &answer.sdp);
            peer::summarise("our", &offer.sdp);
            peer::summarise("their", &answer.sdp);
            peer.connection.set_remote_description(answer).await?;
            *pump.lock().unwrap() = Some(forward_candidates(&signal, &peer));
            if req.room.is_some() {
                if let Err(e) = compare(req, &code, true).await {
                    transfer::decline(&channel, &e.to_string()).await;
                    return Err(e);
                }
            }
            peer.log_path().await;
            transfer::send(channel, &path, req.meta.clone()).await
        })
        .await;
        // closed on every road out, so the other side doesn't wait for a dead connection
        if let Some(pump) = pump.lock().unwrap().take() {
            pump.abort();
        }
        let _ = peer.connection.close().await;
        result
    }
    .await;
    signal.clear();
    if req.room.is_some() {
        let _ = std::fs::remove_dir_all(control_dir(&req.work_dir, &req.session));
    }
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
    let signal = open(req).await?;

    let outcome = async {
        // in a room the sender may still be exporting, and the user may have to type the room in
        let offer_wait = if req.room.is_some() { PEER_TIMEOUT } else { SIGNAL_TIMEOUT };
        let offer = signal.wait_for("offer", offer_wait).await?;
        let mut peer = peer::connect(req.turn.as_ref(), &req.stun, req.relay_only).await?;
        let pump = std::sync::Mutex::new(None);
        let lost = peer.lost_signal();
        let result = peer::unless_lost(lost, async {
            peer::summarise("their", &offer.sdp);
        peer.connection.set_remote_description(offer.clone()).await?;
            *pump.lock().unwrap() = Some(forward_candidates(&signal, &peer));
            let answer = peer.connection.create_answer(None).await?;
            peer.connection.set_local_description(answer).await?;
            let answer = peer.local_description(req.relay_only).await?;
            peer::summarise("our", &answer.sdp);
            signal.put("answer", &answer).await?;
            if req.room.is_some() {
                compare(req, &check_code(&offer.sdp, &answer.sdp), false).await?;
            }

            // the sender may wait for the user to confirm the code first
            let wait = if req.room.is_some() { CONFIRM_TIMEOUT + SIGNAL_TIMEOUT } else { SIGNAL_TIMEOUT };
            let channel = tokio::time::timeout(wait, peer.channels.recv())
                .await
                .ok()
                .flatten()
                .ok_or_else(|| anyhow!("the two sides never connected"))?;
            peer.log_path().await;
            let first_wait = if req.room.is_some() { CONFIRM_TIMEOUT } else { transfer::IDLE };
            transfer::receive(channel, &req.work_dir, &req.session, req.max_bytes, first_wait).await
        })
        .await;
        if let Some(pump) = pump.lock().unwrap().take() {
            pump.abort();
        }
        let _ = peer.connection.close().await;
        result
    }
    .await;
    if req.room.is_some() {
        let _ = std::fs::remove_dir_all(control_dir(&req.work_dir, &req.session));
    }
    outcome
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_sides_work_out_the_same_code() {
        let a = "v=0\r\na=fingerprint:sha-256 AA:BB:CC\r\n";
        let b = "v=0\r\na=fingerprint:sha-256 11:22:33\r\n";
        let code = check_code(a, b);
        assert_eq!(code, check_code(b, a), "the order must not matter");
        assert_eq!(code.len(), 9);
        // someone in the middle shows each side another fingerprint
        let c = "v=0\r\na=fingerprint:sha-256 DE:AD:BE\r\n";
        assert_ne!(code, check_code(a, c));
    }
}
