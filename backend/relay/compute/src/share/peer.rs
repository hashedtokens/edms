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
        // every real network interface (the library skips loopback and link-local ones):
        // one address picked by guessing the route left some PCs with no usable address at all
        // (RELAY_UDP_PORT fixes the port so Docker can publish it; 0 picks any)
        .with_udp_addrs(vec![format!("0.0.0.0:{}", udp_port())])
        .with_data_channel_send_buffer_limit(SEND_BUFFER_LIMIT)
        .build()
        .await?;

    Ok(Peer { connection: Arc::new(connection), gathered, channels, lost })
}

/// What a description offers, by kind. A local address shows only its first two
/// numbers (enough to see whether two PCs share a network); public ones are not shown.
pub fn summarise(who: &str, sdp: &str) {
    let mut parts = Vec::new();
    for line in sdp.lines().filter(|l| l.starts_with("a=candidate")) {
        let fields: Vec<&str> = line.split_whitespace().collect();
        let (Some(address), Some(kind), Some(proto)) = (fields.get(4), fields.iter().position(|f| *f == "typ").and_then(|i| fields.get(i + 1)), fields.get(2)) else { continue };
        let shown = match *kind {
            "host" => {
                let octets: Vec<&str> = address.split('.').collect();
                if octets.len() == 4 && (octets[0] == "192" || octets[0] == "10" || octets[0] == "172" || octets[0] == "169") {
                    format!("{}.{}.x.x", octets[0], octets[1])
                } else if address.ends_with(".local") {
                    "hidden-name".to_string()
                } else {
                    "other".to_string()
                }
            }
            _ => String::new(),
        };
        parts.push(format!("{kind}/{proto}{}{}", if shown.is_empty() { "" } else { " " }, shown));
    }
    eprintln!("[share] {who} offer: {}", parts.join(", "));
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
        let mut description = description;
        if let Some(ip) = advertise_ip() {
            description.sdp = advertise(&description.sdp, &ip);
            let octets: Vec<&str> = ip.split('.').collect();
            eprintln!("[share] offering {}.{}.x.x (port {}) as our local address", octets[0], octets[1], udp_port());
        }
        let relays = description.sdp.matches(" typ relay").count();
        // what we offer, by kind and never by address (".local" is a hidden name the other side must look up)
        let (hosts, reflexive) = (description.sdp.matches(" typ host").count(), description.sdp.matches(" typ srflx").count());
        let hidden = description.sdp.lines().filter(|l| l.starts_with("a=candidate") && l.contains(".local")).count();
        eprintln!("[share] addresses gathered ({relays} through TURN; {hosts} local, {reflexive} public, {hidden} hidden)");
        if relay_only && relays == 0 {
            bail!("TURN gave no relay address: check the UDP url and the credentials in turn.yaml");
        }
        Ok(description)
    }
}

/// In Docker the Relay only sees the container's own address, which the other PC
/// cannot reach. RELAY_ADVERTISE_IP is the PC's real address on the network; it
/// replaces the container's address in what we offer. The container's UDP port
/// RELAY_UDP_PORT must be published to the same port number on the PC.
fn advertise_ip() -> Option<String> {
    let ip = std::env::var("RELAY_ADVERTISE_IP").ok()?;
    ip.trim().parse::<std::net::Ipv4Addr>().ok().map(|ip| ip.to_string())
}

fn udp_port() -> u16 {
    std::env::var("RELAY_UDP_PORT").ok().and_then(|p| p.trim().parse().ok()).unwrap_or(0)
}

/// The offer with every local (host) address replaced by `ip`, and the copies
/// that makes (one per network card in the container) left out.
pub fn advertise(sdp: &str, ip: &str) -> String {
    let mut seen = std::collections::HashSet::new();
    let mut out = String::new();
    for line in sdp.split_inclusive('\n') {
        let text = line.trim_end();
        if text.starts_with("a=candidate:") && text.contains(" typ host") {
            let mut fields: Vec<&str> = text.split(' ').collect();
            if fields.len() > 5 {
                fields[4] = ip;
                if !seen.insert(format!("{} {} {}", fields[2], fields[4], fields[5])) {
                    continue;
                }
                out.push_str(&fields.join(" "));
                out.push_str(&line[text.len()..]);
                continue;
            }
        }
        out.push_str(line);
    }
    out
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

#[cfg(test)]
mod advertise_tests {
    use super::advertise;

    #[test]
    fn local_addresses_become_the_pcs_and_copies_go() {
        let sdp = "v=0\r\na=candidate:1 1 udp 2130706431 172.18.0.2 50000 typ host\r\na=candidate:2 1 udp 2130706431 192.168.65.3 50000 typ host\r\na=candidate:3 1 udp 1694498815 203.0.113.9 61000 typ srflx raddr 0.0.0.0 rport 0\r\na=end-of-candidates\r\n";
        let out = advertise(sdp, "192.168.1.20");
        assert_eq!(out.matches("typ host").count(), 1);
        assert!(out.contains("192.168.1.20 50000 typ host\r\n"));
        assert!(!out.contains("172.18.0.2") && !out.contains("192.168.65.3"));
        assert!(out.contains("203.0.113.9 61000 typ srflx"));
        assert!(out.ends_with("a=end-of-candidates\r\n"));
    }
}
