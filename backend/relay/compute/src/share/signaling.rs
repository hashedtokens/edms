//! How the two sides swap their connection details (one offer, one answer).
//!
//! For now: two small files in `signal/<session>/`. When the cloud WebSocket's
//! message format is known, only this file has to change.

use anyhow::{Context, Result, bail};
use std::path::{Path, PathBuf};
use std::time::Duration;
use webrtc::peer_connection::RTCSessionDescription;

pub struct Signal {
    dir: PathBuf,
}

impl Signal {
    pub fn new(work_dir: &Path, session: &str) -> Self {
        Self { dir: work_dir.join("signal").join(session) }
    }

    /// Removes the session's messages, so a later transfer under the same name
    /// can't pick them up.
    pub fn clear(&self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }

    /// The sender starts a session clean, so nothing old is picked up.
    pub fn reset(&self) -> Result<()> {
        if self.dir.exists() {
            std::fs::remove_dir_all(&self.dir)?;
        }
        std::fs::create_dir_all(&self.dir)?;
        Ok(())
    }

    /// `kind` is "offer" or "answer".
    pub fn put(&self, kind: &str, description: &RTCSessionDescription) -> Result<()> {
        std::fs::create_dir_all(&self.dir)?;
        let tmp = self.dir.join(format!("{kind}.tmp"));
        std::fs::write(&tmp, serde_json::to_string(description)?)?;
        std::fs::rename(tmp, self.dir.join(format!("{kind}.json")))?;
        Ok(())
    }

    pub async fn wait_for(&self, kind: &str, timeout: Duration) -> Result<RTCSessionDescription> {
        let path = self.dir.join(format!("{kind}.json"));
        let started = std::time::Instant::now();
        while !path.is_file() {
            if started.elapsed() > timeout {
                bail!("no {kind} arrived at {} in {}s", path.display(), timeout.as_secs());
            }
            tokio::time::sleep(Duration::from_millis(300)).await;
        }
        let text = std::fs::read_to_string(&path)?;
        serde_json::from_str(&text).with_context(|| format!("{} is not a session description", path.display()))
    }
}
