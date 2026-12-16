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
use webrtc::runtime::{default_runtime, Runtime};

/// How much may be queued on the data channel before `send` waits.
const SEND_BUFFER_LIMIT: usize = 1024 * 1024;

struct Handler {
    gathered: mpsc::Sender<()>,
    channels: mpsc::Sender<Arc<dyn DataChannel>>,
    lost: tokio::sync::watch::Sender<bool>,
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
        if matches!(state, RTCPeerConnectionState::Failed | RTCPeerConnectionState::Closed) {
            let _ = self.lost.send(true);
        }
    }

    async fn on_data_channel(&self, channel: Arc<dyn DataChannel>) {
        let _ = self.channels.try_send(channel);
    }
}

pub struct Peer {
    pub connection: Arc<dyn PeerConnection>,
    gathered: mpsc::Receiver<()>,
    pub channels: mpsc::Receiver<Arc<dyn DataChannel>>,
    lost: tokio::sync::watch::Receiver<bool>,
}

/// Runs `work`, but gives up when the connection to the other side is gone
/// (the other side dying doesn't always reach the data channel for a long time).
pub async fn unless_lost<T>(
    mut lost: tokio::sync::watch::Receiver<bool>,
    work: impl std::future::Future<Output = Result<T>>,
) -> Result<T> {
    tokio::select! {
        result = work => result,
        _ = async { while !*lost.borrow() && lost.changed().await.is_ok() {} } => {
            bail!("the connection to the other side was lost")
        }
    }
}

/// The address of the network card that reaches the internet (nothing is sent).
fn local_ip() -> String {
    std::net::UdpSocket::bind("0.0.0.0:0")
        .and_then(|s| s.connect("8.8.8.8:80").and_then(|_| s.local_addr()))
        .map(|a| a.ip().to_string())
        .unwrap_or_else(|_| "127.0.0.1".to_string())
}

pub async fn connect(turn: Option<&Turn>, stun: &[String], relay_only: bool) -> Result<Peer> {
    let mut ice_servers = Vec::new();
    if let Some(turn) = turn {
        ice_servers.push(RTCIceServer {
            urls: turn.urls.clone(),
            username: turn.username.clone(),
            credential: turn.credential.clone(),
        });
    }
    // STUN lets each side learn its public address, so a direct connection can
    // work through home routers. Not wanted when the point is to test TURN.
    if !relay_only && !stun.is_empty() {
        ice_servers.push(RTCIceServer { urls: stun.to_vec(), username: String::new(), credential: String::new() });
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
    let (lost_tx, lost) = tokio::sync::watch::channel(false);
    let connection = PeerConnectionBuilder::new()
        .with_configuration(configuration)
        .with_handler(Arc::new(Handler { gathered: gathered_tx, channels: channels_tx, lost: lost_tx }))
        .with_runtime(Arc::new(BigBuffers {
            inner: default_runtime().ok_or_else(|| anyhow!("no async runtime"))?,
        }))
        .with_udp_addrs(vec![format!("{}:0", local_ip())])
        .with_data_channel_send_buffer_limit(SEND_BUFFER_LIMIT)
        .build()
        .await?;

    Ok(Peer { connection: Arc::new(connection), gathered, channels, lost })
}

impl Peer {
    /// Runs `work`, but gives up when the connection to the other side is gone
    /// (the other side dying doesn't always reach the data channel for a long time).
    /// Says what kind of path the connection ended up with: "host" and
    /// "srflx" are direct, "relay" goes through TURN. No addresses are printed.
    pub async fn log_path(&self) {
        let pair = async {
            let sctp = self.connection.sctp().await?;
            sctp.transport().ice_transport().get_selected_candidate_pair().await.ok().flatten()
        }
        .await;
        match pair {
            Some(pair) => eprintln!("[share] path: our {:?} <-> their {:?}", pair.local().typ, pair.remote().typ),
            None => eprintln!("[share] path: not chosen yet"),
        }
    }

    pub fn lost_signal(&self) -> tokio::sync::watch::Receiver<bool> {
        self.lost.clone()
    }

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

/// How much send and receive buffer each UDP socket asks for. The OS default
/// (64 KB on Windows, about 200 KB on Linux) drops packets when a TURN server
/// sends a burst; asking for more made transfers through TURN about 30 to 55%
/// faster in our tests. An OS that gives less is not a problem.
const UDP_BUFFER_BYTES: usize = 8 * 1024 * 1024;

/// The default runtime, except that its UDP sockets get bigger buffers.
#[derive(Debug)]
struct BigBuffers {
    inner: Arc<dyn Runtime>,
}

type Boxed<'a, T> = std::pin::Pin<Box<dyn std::future::Future<Output = T> + Send + 'a>>;

impl Runtime for BigBuffers {
    fn spawn(&self, future: Boxed<'static, ()>) -> Box<dyn webrtc::runtime::JoinHandle> {
        self.inner.spawn(future)
    }

    fn spawn_reactor(&self, size: usize, future: Boxed<'static, ()>) -> Box<dyn webrtc::runtime::JoinHandle> {
        self.inner.spawn_reactor(size, future)
    }

    fn wrap_udp_socket(&self, socket: std::net::UdpSocket) -> std::io::Result<Arc<dyn webrtc::runtime::AsyncUdpSocket>> {
        let sock = socket2::SockRef::from(&socket);
        let _ = sock.set_recv_buffer_size(UDP_BUFFER_BYTES);
        let _ = sock.set_send_buffer_size(UDP_BUFFER_BYTES);
        let got = sock.recv_buffer_size().unwrap_or(0);
        if got < UDP_BUFFER_BYTES {
            eprintln!("[share] the OS gave a UDP receive buffer of {} KiB, not {} KiB", got / 1024, UDP_BUFFER_BYTES / 1024);
        }
        self.inner.wrap_udp_socket(socket)
    }

    fn wrap_tcp_listener(
        &self,
        listener: std::net::TcpListener,
    ) -> std::io::Result<Arc<dyn webrtc::runtime::AsyncTcpListener>> {
        self.inner.wrap_tcp_listener(listener)
    }

    fn connect_tcp<'a>(
        &'a self,
        remote_addr: std::net::SocketAddr,
    ) -> Boxed<'a, std::io::Result<Arc<dyn webrtc::runtime::AsyncTcpStream>>> {
        self.inner.connect_tcp(remote_addr)
    }

    fn resolve_host<'a>(&'a self, host: &'a str) -> Boxed<'a, std::io::Result<Vec<std::net::SocketAddr>>> {
        self.inner.resolve_host(host)
    }

    fn now(&self) -> std::time::Instant {
        self.inner.now()
    }

    fn sleep(&self, duration: Duration) -> Boxed<'static, ()> {
        self.inner.sleep(duration)
    }

    fn interval(&self, period: Duration) -> Box<dyn webrtc::runtime::AsyncInterval> {
        self.inner.interval(period)
    }

    fn block_on(&self, future: std::pin::Pin<Box<dyn std::future::Future<Output = ()> + '_>>) {
        self.inner.block_on(future)
    }

    fn yield_now(&self) -> Boxed<'static, ()> {
        self.inner.yield_now()
    }

    fn name(&self) -> &'static str {
        self.inner.name()
    }
}
