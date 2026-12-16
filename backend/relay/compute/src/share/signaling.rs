//! How the two sides swap their connection details (one offer, one answer).
//!
//! Three ways, from most to least real:
//!
//! - a room on the signaling server (`Room`): both sides join the same room and
//!   the server forwards what one says to the other. Messages are Umesh's:
//!   `{"type":"join","room":..}` and
//!   `{"type":"signal","data":{"description":{"type":"offer","sdp":..}}}`
//! - through our own cloud stand-in (`Cloud`, see `../../cloud-standin/README.md`)
//! - two small files in `signal/<session>/`, for testing on one machine

use anyhow::{anyhow, bail, Context, Result};
use futures_util::{SinkExt, StreamExt};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::time::Duration;
use tokio::sync::{mpsc, Mutex as AsyncMutex};
use tokio_tungstenite::tungstenite::Message as Ws;
use webrtc::peer_connection::{RTCIceCandidateInit, RTCSessionDescription};

/// The cloud's side of a transfer. The session name is the share's id there.
#[derive(Clone, Serialize, Deserialize)]
pub struct CloudSignal {
    pub url: String,
    pub token: String,
    /// Which try this is: a message left from an earlier one is refused.
    pub attempt: u32,
}

/// A room on the signaling server.
#[derive(Clone, Serialize, Deserialize)]
pub struct RoomSignal {
    /// `ws://host:port`
    pub server: String,
    /// 6 to 32 lowercase letters and digits. It is the only secret of the two sides.
    pub room: String,
}

/// The server drops a message over 64 KB (and the connection with it).
const MAX_MESSAGE: usize = 60_000;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);

pub fn valid_room(room: &str) -> bool {
    (6..=32).contains(&room.len()) && room.chars().all(|c| c.is_ascii_digit() || c.is_ascii_lowercase())
}

/// `ws://host:port` and nothing else: no TLS yet, no path, no login in it.
pub fn valid_server(server: &str) -> bool {
    let Some(rest) = server.strip_prefix("ws://") else { return false };
    let rest = rest.trim_end_matches('/');
    !rest.is_empty() && rest.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | ':' | '[' | ']'))
}

#[derive(Debug)]
enum Event {
    PeerJoined,
    PeerLeft,
    Description(RTCSessionDescription),
    Candidate(RTCIceCandidateInit),
    Error(String),
    Closed,
}

fn parse(text: &str) -> Option<(Option<u32>, Event)> {
    let message: Value = serde_json::from_str(text).ok()?;
    let event = match message["type"].as_str()? {
        "joined" => return Some((Some(message["peers"].as_u64()? as u32), Event::PeerJoined)),
        "peer-joined" => Event::PeerJoined,
        "peer-left" => Event::PeerLeft,
        "error" => Event::Error(message["message"].as_str().unwrap_or("the signaling server refused").to_string()),
        "signal" => {
            let data = &message["data"];
            if let Some(description) = data.get("description") {
                Event::Description(serde_json::from_value(description.clone()).ok()?)
            } else if let Some(candidate) = data.get("candidate") {
                Event::Candidate(serde_json::from_value(candidate.clone()).ok()?)
            } else {
                return None;
            }
        }
        _ => return None,
    };
    Some((None, event))
}

pub struct Room {
    out: mpsc::UnboundedSender<String>,
    inbox: AsyncMutex<mpsc::UnboundedReceiver<Event>>,
    /// How many were in the room when we came in, ourselves included.
    peers_at_join: u32,
    /// Addresses the other side sent on their own, before the description they belong to.
    candidates: std::sync::Mutex<Vec<RTCIceCandidateInit>>,
    task: tokio::task::JoinHandle<()>,
    /// A file that appears when the user cancels: waiting stops.
    stop: Option<PathBuf>,
}

impl Drop for Room {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl Room {
    async fn join(link: &RoomSignal, stop: Option<PathBuf>) -> Result<Self> {
        if !valid_room(&link.room) {
            bail!("a room is 6 to 32 lowercase letters and digits");
        }
        if !valid_server(&link.server) {
            bail!("the signaling server must be written ws://host:port");
        }
        let url = format!("{}/ws", link.server.trim_end_matches('/'));
        let (mut socket, _) = tokio::time::timeout(CONNECT_TIMEOUT, tokio_tungstenite::connect_async(&url))
            .await
            .map_err(|_| anyhow!("the signaling server did not answer in {}s", CONNECT_TIMEOUT.as_secs()))?
            .map_err(|e| anyhow!("couldn't reach the signaling server: {e}"))?;
        socket.send(Ws::Text(json!({ "type": "join", "room": link.room }).to_string())).await?;

        let (out, mut outgoing) = mpsc::unbounded_channel::<String>();
        let (events, inbox) = mpsc::unbounded_channel();
        let (joined_tx, mut joined_rx) = mpsc::unbounded_channel::<u32>();
        // One task owns the socket. Reading all the time is what answers the
        // server's pings: it drops a socket that doesn't, after 30 to 60 s.
        let task = tokio::spawn(async move {
            loop {
                tokio::select! {
                    incoming = socket.next() => match incoming {
                        Some(Ok(Ws::Text(text))) => match parse(&text) {
                            Some((Some(peers), _)) => { let _ = joined_tx.send(peers); }
                            Some((None, event)) => { if events.send(event).is_err() { break } }
                            None => {}
                        },
                        Some(Ok(Ws::Close(_))) | Some(Err(_)) | None => {
                            let _ = events.send(Event::Closed);
                            break;
                        }
                        Some(Ok(_)) => {}
                    },
                    message = outgoing.recv() => match message {
                        Some(text) => {
                            if socket.send(Ws::Text(text)).await.is_err() {
                                let _ = events.send(Event::Closed);
                                break;
                            }
                        }
                        None => break,
                    },
                }
            }
            let _ = socket.close(None).await;
        });

        let mut room = Self { out, inbox: AsyncMutex::new(inbox), peers_at_join: 0, candidates: Default::default(), task, stop };
        // the server answers a join with "joined" or an error
        let peers = tokio::time::timeout(CONNECT_TIMEOUT, async {
            let mut inbox = room.inbox.lock().await;
            loop {
                tokio::select! {
                    peers = joined_rx.recv() => return peers.ok_or_else(|| anyhow!("the signaling server closed the connection")),
                    event = inbox.recv() => match event {
                        Some(Event::Error(e)) => return Err(anyhow!("the signaling server said: {e}")),
                        Some(Event::Closed) | None => return Err(anyhow!("the signaling server closed the connection")),
                        Some(_) => {}
                    },
                }
            }
        })
        .await
        .map_err(|_| anyhow!("the signaling server did not let us in"))??;
        room.peers_at_join = peers;
        Ok(room)
    }

    fn cancelled(&self) -> bool {
        self.stop.as_ref().is_some_and(|p| p.exists())
    }

    /// Waits for what the loop in `step` finds, looking for a cancel twice a second.
    async fn next_event(&self, deadline: std::time::Instant, what: &str) -> Result<Event> {
        let mut inbox = self.inbox.lock().await;
        loop {
            if self.cancelled() {
                bail!("cancelled");
            }
            if std::time::Instant::now() > deadline {
                bail!("{what} did not come in time");
            }
            match tokio::time::timeout(Duration::from_millis(500), inbox.recv()).await {
                Ok(Some(event)) => return Ok(event),
                Ok(None) => bail!("the signaling server closed the connection"),
                Err(_) => {}
            }
        }
    }

    /// Returns once the other side is in the room.
    async fn wait_peer(&self, timeout: Duration) -> Result<()> {
        if self.peers_at_join >= 2 {
            return Ok(());
        }
        let deadline = std::time::Instant::now() + timeout;
        loop {
            match self.next_event(deadline, "the other side").await? {
                Event::PeerJoined => return Ok(()),
                Event::Error(e) => bail!("the signaling server said: {e}"),
                Event::Closed => bail!("the signaling server closed the connection"),
                Event::Candidate(c) => self.candidates.lock().unwrap().push(c),
                _ => {}
            }
        }
    }

    async fn wait_description(&self, kind: &str, timeout: Duration) -> Result<RTCSessionDescription> {
        let deadline = std::time::Instant::now() + timeout;
        loop {
            match self.next_event(deadline, &format!("the {kind}")).await? {
                Event::Description(d) if d.sdp_type.to_string() == kind => return Ok(d),
                Event::Description(_) => {}
                Event::Candidate(c) => self.candidates.lock().unwrap().push(c),
                Event::PeerLeft => bail!("the other side left the room"),
                Event::Error(e) => bail!("the signaling server said: {e}"),
                Event::Closed => bail!("the signaling server closed the connection"),
                Event::PeerJoined => {}
            }
        }
    }

    fn send(&self, data: Value) -> Result<()> {
        let text = json!({ "type": "signal", "data": data }).to_string();
        if text.len() > MAX_MESSAGE {
            bail!("the connection details are too big for the signaling server ({} bytes)", text.len());
        }
        self.out.send(text).map_err(|_| anyhow!("the signaling server closed the connection"))
    }

    /// Hands every address the other side sends to `add`, until it leaves.
    async fn forward_candidates<F, Fut>(&self, add: F)
    where
        F: Fn(RTCIceCandidateInit) -> Fut,
        Fut: std::future::Future<Output = ()>,
    {
        let waiting: Vec<_> = std::mem::take(&mut *self.candidates.lock().unwrap());
        for candidate in waiting {
            add(candidate).await;
        }
        let mut inbox = self.inbox.lock().await;
        while let Some(event) = inbox.recv().await {
            match event {
                Event::Candidate(candidate) => add(candidate).await,
                Event::Closed | Event::PeerLeft => break,
                _ => {}
            }
        }
    }
}

pub enum Signal {
    Files(PathBuf),
    Cloud { client: reqwest::Client, base: String, token: String, attempt: u32 },
    Room(Box<Room>),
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

    /// Joins a room. `stop` is a file that makes every wait give up when it appears.
    pub async fn room(link: &RoomSignal, stop: PathBuf) -> Result<Self> {
        Ok(Self::Room(Box::new(Room::join(link, Some(stop)).await?)))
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

    /// Sender: returns once someone else is there to receive. Nothing to wait
    /// for with the cloud or files: the receiver's answer is what is waited for.
    pub async fn wait_peer(&self, timeout: Duration) -> Result<()> {
        match self {
            Self::Room(room) => room.wait_peer(timeout).await,
            _ => Ok(()),
        }
    }

    /// Keeps handing the other side's later addresses to the connection.
    /// Only a room has any: the others send everything in the description.
    pub async fn forward_candidates<F, Fut>(&self, add: F)
    where
        F: Fn(RTCIceCandidateInit) -> Fut,
        Fut: std::future::Future<Output = ()>,
    {
        if let Self::Room(room) = self {
            room.forward_candidates(add).await;
        }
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
            Self::Room(room) => room.send(json!({ "description": serde_json::to_value(description)? }))?,
        }
        Ok(())
    }

    pub async fn wait_for(&self, kind: &str, timeout: Duration) -> Result<RTCSessionDescription> {
        if let Self::Room(room) = self {
            return room.wait_description(kind, timeout).await;
        }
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
            Self::Room(_) => Ok(None),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rooms_and_servers_are_checked() {
        assert!(valid_room("0123456789abcdef0123456789abcdef"));
        assert!(valid_room("abc123"));
        for bad in ["", "abc12", "ABCDEF", "has-dash", "0123456789abcdef0123456789abcdef0"] {
            assert!(!valid_room(bad), "{bad:?}");
        }
        assert!(valid_server("ws://203.0.113.5:8090"));
        assert!(valid_server("ws://relay-test:8090/"));
        for bad in ["http://x:1", "wss://x:1", "ws://", "ws://u:p@x", "ws://x/path", "ws://x y"] {
            assert!(!valid_server(bad), "{bad:?}");
        }
    }

    #[test]
    fn the_servers_messages_are_understood() {
        assert!(matches!(parse(r#"{"type":"joined","peers":2}"#), Some((Some(2), _))));
        assert!(matches!(parse(r#"{"type":"peer-joined"}"#), Some((None, Event::PeerJoined))));
        assert!(matches!(parse(r#"{"type":"peer-left"}"#), Some((None, Event::PeerLeft))));
        assert!(matches!(parse(r#"{"type":"error","message":"room is full"}"#), Some((None, Event::Error(e))) if e == "room is full"));
        let offer = parse(r#"{"type":"signal","data":{"description":{"type":"offer","sdp":"v=0"}}}"#);
        assert!(matches!(offer, Some((None, Event::Description(d))) if d.sdp == "v=0"));
        // their CLI and browsers send addresses one by one
        let candidate = parse(r#"{"type":"signal","data":{"candidate":{"candidate":"candidate:1 1 udp 1 1.2.3.4 5 typ host","sdpMid":"0"}}}"#);
        assert!(matches!(candidate, Some((None, Event::Candidate(_)))));
        assert!(parse(r#"{"type":"signal","data":{"other":1}}"#).is_none());
        assert!(parse("not json").is_none());
    }
}
