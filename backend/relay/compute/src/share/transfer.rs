//! What goes over the data channel: a hello, then one file in chunks with its
//! checksum. The receiver keeps it in `tmp/<session>/` until the checksum
//! matches, then moves it to `import/<session>/`; anything else deletes it.

use anyhow::{Context, Result, anyhow, bail};
use bytes::BytesMut;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::io::{Read, Write};
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;
use webrtc::data_channel::{DataChannel, DataChannelEvent};

use super::ShareMeta;

/// Small enough for every WebRTC implementation.
const CHUNK: usize = 16 * 1024;

/// How long to wait for the other side before giving up.
pub(super) const IDLE: Duration = Duration::from_secs(60);

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
enum Message {
    Hello { text: String },
    File {
        name: String,
        size: u64,
        sha256: String,
        #[serde(default)]
        meta: Option<ShareMeta>,
    },
    End,
    Result { ok: bool, detail: String },
}

enum Incoming {
    Message(Message),
    Chunk(BytesMut),
}

async fn say(channel: &Arc<dyn DataChannel>, message: &Message) -> Result<()> {
    channel.send_text(&serde_json::to_string(message)?).await?;
    Ok(())
}

async fn next(channel: &Arc<dyn DataChannel>) -> Result<Incoming> {
    next_within(channel, IDLE).await
}

async fn next_within(channel: &Arc<dyn DataChannel>, limit: Duration) -> Result<Incoming> {
    loop {
        let event = tokio::time::timeout(limit, channel.poll())
            .await
            .map_err(|_| anyhow!("nothing from the other side for {}s", limit.as_secs()))?;
        match event {
            Some(DataChannelEvent::OnMessage(msg)) if msg.is_string => {
                return Ok(Incoming::Message(serde_json::from_slice(&msg.data)?));
            }
            Some(DataChannelEvent::OnMessage(msg)) => return Ok(Incoming::Chunk(msg.data)),
            Some(DataChannelEvent::OnClose) | None => bail!("the connection closed"),
            _ => {}
        }
    }
}

async fn wait_open(channel: &Arc<dyn DataChannel>) -> Result<()> {
    let opened = tokio::time::timeout(IDLE, async {
        while let Some(event) = channel.poll().await {
            match event {
                DataChannelEvent::OnOpen => return true,
                DataChannelEvent::OnClose => return false,
                _ => {}
            }
        }
        false
    })
    .await;
    match opened {
        Ok(true) => Ok(()),
        _ => bail!("the two sides never connected"),
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn file_sha256(path: &Path) -> Result<(u64, String)> {
    let mut file = std::fs::File::open(path).with_context(|| format!("couldn't open {}", path.display()))?;
    let (mut hasher, mut buffer, mut size) = (Sha256::new(), vec![0u8; CHUNK], 0u64);
    loop {
        let n = file.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        hasher.update(&buffer[..n]);
        size += n as u64;
    }
    Ok((size, hex(&hasher.finalize())))
}

/// What a finished transfer reports, on either side.
#[derive(Debug, Serialize)]
pub struct Transferred {
    pub file: String,
    pub bytes: u64,
    pub sha256: String,
    pub seconds: f64,
    /// What the sender said this is (receiving side).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub meta: Option<ShareMeta>,
}

pub async fn send(channel: Arc<dyn DataChannel>, path: &Path, meta: Option<ShareMeta>) -> Result<Transferred> {
    let name = path.file_name().and_then(|n| n.to_str()).ok_or_else(|| anyhow!("not a file name"))?.to_string();
    let (size, sha256) = file_sha256(path)?;
    wait_open(&channel).await?;

    say(&channel, &Message::Hello { text: "hello from the sender".into() }).await?;
    match next(&channel).await? {
        Incoming::Message(Message::Hello { text }) => eprintln!("[share] received: {text}"),
        _ => bail!("expected a hello back"),
    }

    eprintln!("[share] sending {name} ({size} bytes)");
    let started = std::time::Instant::now();
    say(&channel, &Message::File { name: name.clone(), size, sha256: sha256.clone(), meta }).await?;
    let mut file = std::fs::File::open(path)?;
    let mut buffer = vec![0u8; CHUNK];
    loop {
        let n = file.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        channel.send(BytesMut::from(&buffer[..n])).await?;
    }
    say(&channel, &Message::End).await?;

    match next(&channel).await? {
        Incoming::Message(Message::Result { ok: true, .. }) => {
            Ok(Transferred { file: name, bytes: size, sha256, seconds: started.elapsed().as_secs_f64(), meta: None })
        }
        Incoming::Message(Message::Result { ok: false, detail }) => bail!("the receiver rejected it: {detail}"),
        _ => bail!("expected a result"),
    }
}

/// Tells the receiver the sender stopped, so it needn't wait to find out.
pub async fn decline(channel: &Arc<dyn DataChannel>, reason: &str) {
    let _ = tokio::time::timeout(Duration::from_secs(10), async {
        wait_open(channel).await?;
        say(channel, &Message::Result { ok: false, detail: reason.to_string() }).await
    })
    .await;
}

/// Only a plain file name: whatever the sender says, nothing is written outside the session folder.
pub(super) fn safe_name(name: &str) -> Result<String> {
    match Path::new(name).file_name().and_then(|n| n.to_str()) {
        Some(plain) if plain == name && !name.contains([':', '\\', '/']) => Ok(plain.to_string()),
        _ => bail!("refusing the file name {name:?}"),
    }
}

async fn receive_file(channel: &Arc<dyn DataChannel>, tmp: &Path, import: &Path, max_bytes: Option<u64>) -> Result<Transferred> {
    let (name, size, sha256, meta) = match next(channel).await? {
        Incoming::Message(Message::File { name, size, sha256, meta }) => (safe_name(&name)?, size, sha256, meta),
        _ => bail!("expected the file's details"),
    };
    if let Some(max) = max_bytes {
        if size > max {
            bail!("the file is {size} bytes, more than the {max} this side accepts");
        }
    }
    eprintln!("[share] receiving {name} ({size} bytes)");
    let started = std::time::Instant::now();
    std::fs::create_dir_all(tmp)?;
    let part = tmp.join(&name);
    let mut file = std::fs::File::create(&part)?;
    let (mut hasher, mut received) = (Sha256::new(), 0u64);
    loop {
        match next(channel).await? {
            Incoming::Chunk(data) => {
                received += data.len() as u64;
                if received > size {
                    bail!("more data than announced");
                }
                hasher.update(&data);
                file.write_all(&data)?;
            }
            Incoming::Message(Message::End) => break,
            Incoming::Message(_) => bail!("unexpected message during the file"),
        }
    }
    file.flush()?;
    drop(file);
    if received != size || hex(&hasher.finalize()) != sha256 {
        bail!("checksum mismatch ({received} of {size} bytes)");
    }
    std::fs::create_dir_all(import)?;
    let done = import.join(&name);
    std::fs::rename(&part, &done)?;
    Ok(Transferred { file: name, bytes: size, sha256, seconds: started.elapsed().as_secs_f64(), meta })
}

pub async fn receive(
    channel: Arc<dyn DataChannel>,
    work_dir: &Path,
    session: &str,
    max_bytes: Option<u64>,
    first_wait: Duration,
) -> Result<Transferred> {
    let tmp = work_dir.join("tmp").join(session);
    let import = work_dir.join("import").join(session);
    // left over if an earlier attempt was stopped part way
    let _ = std::fs::remove_dir_all(&tmp);

    // the channel announced by the other side is already open or about to be
    // the sender may be waiting for its user to compare the check codes
    match next_within(&channel, first_wait).await? {
        Incoming::Message(Message::Hello { text }) => eprintln!("[share] received: {text}"),
        Incoming::Message(Message::Result { ok: false, detail }) => bail!("the sender stopped it: {detail}"),
        _ => bail!("expected a hello"),
    }
    say(&channel, &Message::Hello { text: "hello from the receiver".into() }).await?;

    let outcome = receive_file(&channel, &tmp, &import, max_bytes).await;
    // success or not, nothing stays in tmp
    let _ = std::fs::remove_dir_all(&tmp);
    let result = match &outcome {
        Ok(done) => Message::Result { ok: true, detail: format!("saved {}", done.file) },
        Err(e) => Message::Result { ok: false, detail: e.to_string() },
    };
    say(&channel, &result).await?;
    // let the result reach the sender before closing
    let _ = tokio::time::timeout(Duration::from_secs(10), async {
        while let Some(event) = channel.poll().await {
            if matches!(event, DataChannelEvent::OnClose) {
                break;
            }
        }
    })
    .await;
    outcome
}
