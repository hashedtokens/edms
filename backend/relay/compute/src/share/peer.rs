//! Building a peer connection and waiting for the things it reports.

use super::Turn;
use anyhow::{Result, anyhow, bail};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::mpsc;
use webrtc::data_channel::DataChannel;
use webrtc::peer_connection::{
    PeerConnection, PeerConnectionBuilder, PeerConnectionEventHandler, RTCConfigurationBuilder,
    RTCIceGatheringState, RTCIceServer, RTCIceTransportPolicy, RTCPeerConnectionState,
};
use webrtc::runtime::default_runtime;

/// How much may be queued on the data channel before `send` waits.
const SEND_BUFFER_LIMIT: usize = 1024 * 1024;

struct Handler {
    gathered: mpsc::Sender<()>,
    channels: mpsc::Sender<Arc<dyn DataChannel>>,
}

#[async_trait::async_trait]
impl PeerConnectionEventHandler for Handler {
    async fn on_ice_gathering_state_change(&self, state: RTCIceGatheringState) {
        if state == RTCIceGatheringState::Complete {
            let _ = self.gathered.try_send(());
        }
    }

    async fn on_connection_state_change(&self, state: RTCPeerConnectionState) {
        eprintln!("[share] connection: {state}");
    }

    async fn on_data_channel(&self, channel: Arc<dyn DataChannel>) {
        let _ = self.channels.try_send(channel);
    }
}

pub struct Peer {
    pub connection: Box<dyn PeerConnection>,
    gathered: mpsc::Receiver<()>,
    pub channels: mpsc::Receiver<Arc<dyn DataChannel>>,
}

/// The address of the network card that reaches the internet (nothing is sent).
fn local_ip() -> String {
    std::net::UdpSocket::bind("0.0.0.0:0")
        .and_then(|s| s.connect("8.8.8.8:80").and_then(|_| s.local_addr()))
        .map(|a| a.ip().to_string())
        .unwrap_or_else(|_| "127.0.0.1".to_string())
}

pub async fn connect(turn: Option<&Turn>, relay_only: bool) -> Result<Peer> {
    let mut ice_servers = Vec::new();
    if let Some(turn) = turn {
        ice_servers.push(RTCIceServer {
            urls: turn.urls.clone(),
            username: turn.username.clone(),
            credential: turn.credential.clone(),
        });
    }
    if relay_only && ice_servers.is_empty() {
        bail!("relay_only needs the TURN settings (turn.yaml)");
    }
    let policy = if relay_only { RTCIceTransportPolicy::Relay } else { RTCIceTransportPolicy::All };
    let configuration = RTCConfigurationBuilder::new()
        .with_ice_servers(ice_servers)
        .with_ice_transport_policy(policy)
        .build();

    let (gathered_tx, gathered) = mpsc::channel(1);
    let (channels_tx, channels) = mpsc::channel(1);
    let connection = PeerConnectionBuilder::new()
        .with_configuration(configuration)
        .with_handler(Arc::new(Handler { gathered: gathered_tx, channels: channels_tx }))
        .with_runtime(default_runtime().ok_or_else(|| anyhow!("no async runtime"))?)
        .with_udp_addrs(vec![format!("{}:0", local_ip())])
        .with_data_channel_send_buffer_limit(SEND_BUFFER_LIMIT)
        .build()
        .await?;

    Ok(Peer { connection: Box::new(connection), gathered, channels })
}

impl Peer {
    /// Waits until all of our addresses are known, so one message carries them all.
    pub async fn gather_complete(&mut self) {
        if tokio::time::timeout(Duration::from_secs(20), self.gathered.recv()).await.is_err() {
            eprintln!("[share] still gathering addresses after 20s, going on with what there is");
        }
    }

    /// The offer or answer to hand to the other side.
    pub async fn local_description(&mut self, relay_only: bool) -> Result<webrtc::peer_connection::RTCSessionDescription> {
        self.gather_complete().await;
        let description = self
            .connection
            .local_description()
            .await
            .ok_or_else(|| anyhow!("no local description"))?;
        let relays = description.sdp.matches(" typ relay").count();
        eprintln!("[share] addresses gathered ({relays} through TURN)");
        if relay_only && relays == 0 {
            bail!("TURN gave no relay address: check the UDP url and the credentials in turn.yaml");
        }
        Ok(description)
    }
}
