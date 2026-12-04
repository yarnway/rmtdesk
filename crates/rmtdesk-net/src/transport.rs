use std::net::SocketAddr;
use std::sync::Arc;
use std::time::{Duration, Instant};

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::{TcpStream, UdpSocket};
use tokio::sync::Mutex;
use tracing::{debug, info};

use rmtdesk_proto::crypto::{RxCipher, SessionCipher, TxCipher};
use rmtdesk_proto::session::{HandshakeMsg, SessionMsg};
use rmtdesk_proto::signaling::{
    unwrap_udp_relay, wrap_udp_relay, ActiveTransportKind, ClientToServer, ServerToClient,
    TransportPreference,
};
use rmtdesk_proto::{deserialize_bounded, MAX_FRAME_LEN};

pub use crate::tcp_framing::TcpFrameReader;
use crate::cloud::{connect_cloud, split_tcp, split_tls, CloudRelay, StreamRead, StreamWrite};
use crate::tcp_framing::TcpFrameWriter;
use crate::udp_channel::{
    make_punch_packet, parse_punch_packet, UdpChannel, UdpRoute, UdpSender, UdpStatsSnapshot,
};
use crate::NetError;

const DIRECT_PUNCH_TIMEOUT: Duration = Duration::from_millis(1200);
const UDP_RELAY_PUNCH_TIMEOUT: Duration = Duration::from_millis(1500);
const TCP_RELAY_TIMEOUT: Duration = Duration::from_secs(10);
const TCP_WRITE_TIMEOUT: Duration = Duration::from_secs(5);

/// Splits transport into concurrent encrypted sender and receiver handles.
pub struct EncryptedTransport {
    pub kind: ActiveTransportKind,
    pub sender: TransportSender,
    pub receiver: TransportReceiver,
}

enum RawSender {
    Udp(UdpSender),
    Tcp(TcpFrameWriter<StreamWrite>),
}

enum RawReceiver {
    Udp(UdpChannel),
    Tcp(TcpFrameReader<StreamRead>),
}

#[derive(Clone)]
enum TransportTxInner {
    Udp {
        raw: UdpSender,
        cipher: Arc<Mutex<TxCipher>>,
    },
    Tcp(Arc<Mutex<(TcpFrameWriter<StreamWrite>, TxCipher)>>),
}

#[derive(Clone)]
pub struct TransportSender {
    inner: TransportTxInner,
}

pub struct TransportReceiver {
    raw: RawReceiver,
    cipher: RxCipher,
    pending_packet: Option<Vec<u8>>,
}

impl TransportSender {
    pub async fn send_control(&self, msg: &SessionMsg) -> Result<(), NetError> {
        let plain = bincode::serialize(msg).map_err(rmtdesk_proto::ProtoError::from)?;
        match &self.inner {
            TransportTxInner::Udp { raw, cipher } => {
                let sealed = cipher.lock().await.seal(&plain)?;
                raw.send_reliable(&sealed).await
            }
            TransportTxInner::Tcp(state) => seal_and_write_tcp_frame(state, &plain).await,
        }
    }

    pub async fn send_video(&self, msg: &SessionMsg, fec_group_size: u8) -> Result<(), NetError> {
        let plain = bincode::serialize(msg).map_err(rmtdesk_proto::ProtoError::from)?;
        match &self.inner {
            TransportTxInner::Udp { raw, cipher } => {
                let sealed = cipher.lock().await.seal(&plain)?;
                raw.send_video(&sealed, fec_group_size).await
            }
            TransportTxInner::Tcp(state) => seal_and_write_tcp_frame(state, &plain).await,
        }
    }
}

impl TransportReceiver {
    pub async fn recv(&mut self) -> Result<SessionMsg, NetError> {
        loop {
            if self.pending_packet.is_none() {
                self.pending_packet = Some(match &mut self.raw {
                    RawReceiver::Udp(ch) => ch.recv().await?.payload,
                    RawReceiver::Tcp(r) => r.recv().await?,
                });
            }
            let sealed = self
                .pending_packet
                .take()
                .expect("packet ready for decryption");
            let plain = match self.cipher.open(&sealed) {
                Ok(p) => p,
                Err(e) => {
                    debug!("dropping invalid/replayed packet: {e}");
                    continue;
                }
            };
            let msg: SessionMsg = deserialize_bounded(&plain, MAX_FRAME_LEN)?;
            return Ok(msg);
        }
    }

    pub fn udp_stats(&self) -> Option<UdpStatsSnapshot> {
        match &self.raw {
            RawReceiver::Udp(ch) => Some(ch.stats()),
            RawReceiver::Tcp(_) => None,
        }
    }
}

/// Unencrypted initial link before X25519/Ed25519 handshake completes.
pub struct RawPeerLink {
    pub kind: ActiveTransportKind,
    raw_tx: RawSender,
    raw_rx: RawReceiver,
}

impl RawPeerLink {
    pub async fn send_handshake(&mut self, msg: &HandshakeMsg) -> Result<(), NetError> {
        let bytes = bincode::serialize(msg).map_err(rmtdesk_proto::ProtoError::from)?;
        match &mut self.raw_tx {
            RawSender::Udp(u) => u.send_reliable(&bytes).await,
            RawSender::Tcp(w) => w.send(bytes).await,
        }
    }

    pub async fn recv_handshake(&mut self) -> Result<HandshakeMsg, NetError> {
        let bytes = tokio::time::timeout(Duration::from_secs(12), async {
            match &mut self.raw_rx {
                RawReceiver::Udp(ch) => loop {
                    let pkt = ch.recv().await?;
                    if !pkt.is_video {
                        return Ok(pkt.payload);
                    }
                },
                RawReceiver::Tcp(r) => r.recv().await,
            }
        })
        .await
        .map_err(|_| NetError::Timeout)??;
        let msg: HandshakeMsg = deserialize_bounded(&bytes, 64 * 1024)?;
        Ok(msg)
    }

    pub fn upgrade_encrypted(self, cipher: SessionCipher) -> EncryptedTransport {
        let (tx_cipher, rx_cipher) = cipher.into_split();
        let inner = match self.raw_tx {
            RawSender::Udp(raw) => TransportTxInner::Udp {
                raw,
                cipher: Arc::new(Mutex::new(tx_cipher)),
            },
            RawSender::Tcp(writer) => TransportTxInner::Tcp(Arc::new(Mutex::new((writer, tx_cipher)))),
        };
        EncryptedTransport {
            kind: self.kind,
            sender: TransportSender { inner },
            receiver: TransportReceiver {
                raw: self.raw_rx,
                cipher: rx_cipher,
                pending_packet: None,
            },
        }
    }
}

pub struct PeerLinkParams<'a> {
    pub session_id: u64,
    pub is_host: bool,
    pub pref: TransportPreference,
    pub local_udp_socket: Arc<UdpSocket>,
    pub peer_endpoints: &'a [SocketAddr],
    pub server_tcp: SocketAddr,
    pub tunnel: Option<&'a crate::proxy::HttpTunnel>,
    pub server_udp: SocketAddr,
}

/// Three-tier link establishment:
/// Tier 1: Direct UDP P2P hole-punching (LAN + NAT public endpoints)
/// Tier 2: Zero-HoL UDP Relay via signaling server
/// Tier 3: TCP Relay fallback via signaling server
pub async fn establish_peer_link(params: PeerLinkParams<'_>) -> Result<RawPeerLink, NetError> {
    let PeerLinkParams {
        session_id,
        is_host,
        pref,
        local_udp_socket,
        peer_endpoints,
        server_tcp,
        tunnel,
        server_udp,
    } = params;
    // Tier 1: Direct UDP P2P Hole-Punching
    if pref == TransportPreference::AutoDirectFirst && !peer_endpoints.is_empty() {
        if let Some(peer_addr) =
            try_direct_udp_punch(&local_udp_socket, session_id, is_host, peer_endpoints).await
        {
            info!(session_id, %peer_addr, "Tier-1 Direct UDP P2P link established");
            let ch = UdpChannel::spawn(
                local_udp_socket,
                UdpRoute::Direct(peer_addr),
                session_id,
                is_host,
            );
            let tx = ch.sender.clone();
            return Ok(RawPeerLink {
                kind: ActiveTransportKind::DirectUdpP2p,
                raw_tx: RawSender::Udp(tx),
                raw_rx: RawReceiver::Udp(ch),
            });
        }
        debug!(
            session_id,
            "Tier-1 Direct UDP punch timed out, falling back to Tier-2 UDP Relay"
        );
    }

    // Tier 2: Zero-HoL UDP Relay (avoids TCP Head-of-Line blocking on lossy WAN links)
    if matches!(
        pref,
        TransportPreference::AutoDirectFirst | TransportPreference::UdpRelayFirst
    ) {
        if try_udp_relay_punch(&local_udp_socket, server_udp, session_id, is_host).await {
            info!(session_id, %server_udp, "Tier-2 UDP Relay link established");
            let route = UdpRoute::Relay {
                server_udp,
                session_id,
                is_host,
            };
            let ch = UdpChannel::spawn(local_udp_socket, route, session_id, is_host);
            let tx = ch.sender.clone();
            return Ok(RawPeerLink {
                kind: ActiveTransportKind::UdpRelay,
                raw_tx: RawSender::Udp(tx),
                raw_rx: RawReceiver::Udp(ch),
            });
        }
        debug!(
            session_id,
            "Tier-2 UDP Relay timed out, falling back to Tier-3 TCP Relay"
        );
    }

    // Tier 3: TCP Relay Fallback (penetrates strict UDP-blocking firewalls)
    let stream = connect_tcp_relay(server_tcp, tunnel, session_id, is_host).await?;
    info!(session_id, %server_tcp, "Tier-3 TCP Relay link established");
    let (reader, writer) = split_tcp(stream);
    Ok(tcp_peer_link(reader, writer))
}

pub(crate) async fn establish_cloud_peer_link(
    session_id: u64,
    relay: &CloudRelay,
) -> Result<RawPeerLink, NetError> {
    // A paired ticket lasts 25 seconds, including CONNECT, TLS, and partner rendezvous.
    let stream = tokio::time::timeout(Duration::from_secs(22), async {
        let (mut stream, _) = connect_cloud(&relay.address, relay.proxy).await?;
        bind_tcp_relay(
            &mut stream,
            ClientToServer::CloudRelayBind { session_id, ticket: relay.ticket },
            session_id,
        ).await?;
        Ok::<_, NetError>(stream)
    }).await.map_err(|_| NetError::Timeout)??;
    let (reader, writer) = split_tls(stream);
    Ok(tcp_peer_link(reader, writer))
}

fn tcp_peer_link(reader: StreamRead, writer: StreamWrite) -> RawPeerLink {
    RawPeerLink {
        kind: ActiveTransportKind::TcpRelay,
        raw_tx: RawSender::Tcp(TcpFrameWriter::new(writer, MAX_FRAME_LEN, TCP_WRITE_TIMEOUT)),
        raw_rx: RawReceiver::Tcp(TcpFrameReader::new(reader, MAX_FRAME_LEN)),
    }
}

async fn try_direct_udp_punch(
    socket: &UdpSocket,
    session_id: u64,
    is_host: bool,
    candidates: &[SocketAddr],
) -> Option<SocketAddr> {
    let deadline = Instant::now() + DIRECT_PUNCH_TIMEOUT;
    let hello = make_punch_packet(session_id, is_host, false);
    let ack = make_punch_packet(session_id, is_host, true);

    let mut confirmed_peer: Option<SocketAddr> = None;
    let mut got_ack = false;
    let mut buf = [0u8; 256];
    let mut next_send = Instant::now();

    while Instant::now() < deadline {
        if Instant::now() >= next_send {
            if let Some(peer) = confirmed_peer {
                let _ = socket.send_to(&ack, peer).await;
            } else {
                for &ep in candidates {
                    let _ = socket.send_to(&hello, ep).await;
                }
            }
            next_send = Instant::now() + Duration::from_millis(40);
        }

        let wait = next_send
            .saturating_duration_since(Instant::now())
            .min(deadline.saturating_duration_since(Instant::now()));
        match tokio::time::timeout(
            wait.max(Duration::from_millis(5)),
            socket.recv_from(&mut buf),
        )
        .await
        {
            Ok(Ok((n, src))) => {
                if let Some((sid, from_host, is_ack)) = parse_punch_packet(&buf[..n]) {
                    if sid == session_id && from_host != is_host {
                        confirmed_peer = Some(src);
                        // Send burst of ACKs immediately so peer completes simultaneously
                        for _ in 0..3 {
                            let _ = socket.send_to(&ack, src).await;
                        }
                        if is_ack {
                            got_ack = true;
                            break;
                        }
                    }
                }
            }
            Ok(Err(_)) => tokio::time::sleep(Duration::from_millis(10)).await,
            Err(_) => {}
        }
    }

    if got_ack {
        confirmed_peer
    } else {
        None
    }
}

async fn try_udp_relay_punch(
    socket: &UdpSocket,
    server_udp: SocketAddr,
    session_id: u64,
    is_host: bool,
) -> bool {
    let deadline = Instant::now() + UDP_RELAY_PUNCH_TIMEOUT;
    let hello = wrap_udp_relay(
        session_id,
        is_host,
        &make_punch_packet(session_id, is_host, false),
    );
    let ack = wrap_udp_relay(
        session_id,
        is_host,
        &make_punch_packet(session_id, is_host, true),
    );

    let mut heard_peer = false;
    let mut got_ack = false;
    let mut buf = [0u8; 256];
    let mut next_send = Instant::now();

    while Instant::now() < deadline {
        if Instant::now() >= next_send {
            let pkt = if heard_peer { &ack } else { &hello };
            let _ = socket.send_to(pkt, server_udp).await;
            next_send = Instant::now() + Duration::from_millis(45);
        }

        let wait = next_send
            .saturating_duration_since(Instant::now())
            .min(deadline.saturating_duration_since(Instant::now()));
        match tokio::time::timeout(
            wait.max(Duration::from_millis(5)),
            socket.recv_from(&mut buf),
        )
        .await
        {
            Ok(Ok((n, src))) => {
                if src != server_udp {
                    continue;
                }
                if let Some((sid, from_host, inner)) = unwrap_udp_relay(&buf[..n]) {
                    if sid == session_id && from_host != is_host {
                        if let Some((psid, p_host, is_ack)) = parse_punch_packet(inner) {
                            if psid == session_id && p_host != is_host {
                                heard_peer = true;
                                for _ in 0..3 {
                                    let _ = socket.send_to(&ack, server_udp).await;
                                }
                                if is_ack {
                                    got_ack = true;
                                    break;
                                }
                            }
                        }
                    }
                }
            }
            Ok(Err(_)) => tokio::time::sleep(Duration::from_millis(10)).await,
            Err(_) => {}
        }
    }
    got_ack
}

async fn connect_tcp_relay(
    server_tcp: SocketAddr,
    tunnel: Option<&crate::proxy::HttpTunnel>,
    session_id: u64,
    is_host: bool,
) -> Result<TcpStream, NetError> {
    let connect = async {
        match tunnel {
            Some(proxy) => proxy.connect().await,
            None => TcpStream::connect(server_tcp).await,
        }
    };
    let mut stream = tokio::time::timeout(TCP_RELAY_TIMEOUT, connect)
        .await
        .map_err(|_| NetError::Timeout)??;
    let _ = stream.set_nodelay(true);

    let bind_msg = ClientToServer::RelayBind {
        session_id,
        is_host,
    };
    bind_tcp_relay(&mut stream, bind_msg, session_id).await?;
    Ok(stream)
}

async fn bind_tcp_relay(
    stream: &mut (impl AsyncRead + AsyncWrite + Unpin),
    bind_msg: ClientToServer,
    session_id: u64,
) -> Result<(), NetError> {
    let payload = bincode::serialize(&bind_msg).map_err(rmtdesk_proto::ProtoError::from)?;
    let mut frame = Vec::with_capacity(4 + payload.len());
    frame.extend_from_slice(&(payload.len() as u32).to_be_bytes());
    frame.extend_from_slice(&payload);
    tokio::time::timeout(TCP_RELAY_TIMEOUT, async {
        stream.write_all(&frame).await?;
        stream.flush().await
    })
        .await
        .map_err(|_| NetError::Timeout)??;

    // Wait for ServerToClient::RelayReady
    let mut len_buf = [0u8; 4];
    tokio::time::timeout(TCP_RELAY_TIMEOUT, stream.read_exact(&mut len_buf))
        .await
        .map_err(|_| NetError::Timeout)??;
    let len = u32::from_be_bytes(len_buf) as usize;
    if len == 0 || len > 65536 {
        return Err(NetError::Signaling("invalid relay handshake frame".into()));
    }
    let mut buf = vec![0u8; len];
    tokio::time::timeout(TCP_RELAY_TIMEOUT, stream.read_exact(&mut buf))
        .await
        .map_err(|_| NetError::Timeout)??;
    let resp: ServerToClient = deserialize_bounded(&buf, 65536)?;
    match resp {
        ServerToClient::RelayReady { session_id: sid } if sid == session_id => Ok(()),
        ServerToClient::PairError { message, .. } => Err(NetError::Rejected(message)),
        _ => Err(NetError::Signaling("unexpected TCP relay response".into())),
    }
}

async fn seal_and_write_tcp_frame(
    state: &Mutex<(TcpFrameWriter<StreamWrite>, TxCipher)>,
    plaintext: &[u8],
) -> Result<(), NetError> {
    let mut guard = state.lock().await;
    let (w, cipher) = &mut *guard;
    w.send(cipher.seal(plaintext)?).await
}
