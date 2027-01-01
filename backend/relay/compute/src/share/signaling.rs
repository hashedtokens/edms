//! How the two sides swap their connection details (one offer, one answer).
//!
//! Through the cloud when the transfer has one (the messages are described in
//! `../../cloud-standin/README.md`), else through two small files in
//! `signal/<session>/`, for testing on one machine.

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::time::Duration;
use webrtc::peer_connection::RTCSessionDescription;

/// The cloud's side of a transfer. The session name is the share's id there.
#[derive(Clone, Serialize, Deserialize)]
pub struct CloudSignal {
    pub url: String,
    pub token: String,
    /// Which try this is: a message left from an earlier one is refused.
    pub attempt: u32,
}

pub enum Signal {
    Files(PathBuf),
    Cloud { client: reqwest::Client, base: String, token: String, attempt: u32 },
}

impl Signal {
    pub fn new(work_dir: &Path, session: &str, cloud: Option<&CloudSignal>) -> Result<Self> {
        Ok(match cloud {
            None => Self::Files(work_dir.join("signal").join(session)),
            Some(cloud) => Self::Cloud {
                client: reqwest::Client::builder()
                    .timeout(Duration::from_secs(15))
                    .redirect(reqwest::redirect::Policy::none())
                    .build()?,
                base: format!("{}/api/v1/shares/{session}/signal", cloud.url.trim_end_matches('/')),
                token: cloud.token.clone(),
                attempt: cloud.attempt,
            },
        })
    }

    /// Removes the session's files, so a later transfer under the same name
    /// can't pick them up. The cloud looks after its own.
    pub fn clear(&self) {
        if let Self::Files(dir) = self {
            let _ = std::fs::remove_dir_all(dir);
        }
    }

    /// The sender starts a session clean, so nothing old is picked up.
    pub fn reset(&self) -> Result<()> {
        if let Self::Files(dir) = self {
            if dir.exists() {
                std::fs::remove_dir_all(dir)?;
            }
            std::fs::create_dir_all(dir)?;
        }
        Ok(())
    }

    /// `kind` is "offer" or "answer".
    pub async fn put(&self, kind: &str, description: &RTCSessionDescription) -> Result<()> {
        match self {
            Self::Files(dir) => {
                std::fs::create_dir_all(dir)?;
                let tmp = dir.join(format!("{kind}.tmp"));
                std::fs::write(&tmp, serde_json::to_string(description)?)?;
                std::fs::rename(tmp, dir.join(format!("{kind}.json")))?;
            }
            Self::Cloud { client, base, token, attempt } => {
                let reply = client
                    .put(format!("{base}/{kind}?attempt={attempt}"))
                    .bearer_auth(token)
                    .json(description)
                    .send()
                    .await
                    .with_context(|| format!("couldn't give the cloud the {kind}"))?;
                if !reply.status().is_success() {
                    bail!("the cloud refused the {kind} ({})", reply.status());
                }
            }
        }
        Ok(())
    }

    pub async fn wait_for(&self, kind: &str, timeout: Duration) -> Result<RTCSessionDescription> {
        let started = std::time::Instant::now();
        loop {
            if let Some(found) = self.look(kind).await? {
                return Ok(found);
            }
            if started.elapsed() > timeout {
                bail!("no {kind} arrived in {}s", timeout.as_secs());
            }
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
    }

    /// `None` while it isn't there yet.
    async fn look(&self, kind: &str) -> Result<Option<RTCSessionDescription>> {
        let unreadable = || format!("that {kind} is not a session description");
        match self {
            Self::Files(dir) => {
                let path = dir.join(format!("{kind}.json"));
                if !path.is_file() {
                    return Ok(None);
                }
                let text = std::fs::read_to_string(&path)?;
                serde_json::from_str(&text).map(Some).with_context(unreadable)
            }
            Self::Cloud { client, base, token, attempt } => {
                let reply = client.get(format!("{base}/{kind}?attempt={attempt}")).bearer_auth(token).send().await;
                // a hiccup on the way to the cloud is not the end of the transfer
                let Ok(reply) = reply else { return Ok(None) };
                match reply.status().as_u16() {
                    200 => reply.json().await.map(Some).with_context(unreadable),
                    404 => Ok(None),
                    s if s >= 500 => Ok(None),
                    s => bail!("the cloud refused to give the {kind} ({s})"),
                }
            }
        }
    }
}
