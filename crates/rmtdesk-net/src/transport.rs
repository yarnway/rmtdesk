use std::net::SocketAddr;
use std::sync::Arc;
use std::time::{Duration, Instant};

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};
use tokio::net::tcp::{OwnedReadHalf, OwnedWriteHalf};
use tokio::net::{TcpStream, UdpSocket};
use tokio::sync::Mutex;
use tracing::{debug, info};

use rmtdesk_proto::crypto::SessionCipher;
use rmtdesk_proto::session::{HandshakeMsg, SessionMsg};
use rmtdesk_proto::signaling::{
    unwrap_udp_relay, wrap_udp_relay, ActiveTransportKind, ClientToServer, ServerToClient,
    TransportPreference,
};
use rmtdesk_proto::MAX_FRAME_LEN;

use crate::udp_channel::{
    make_punch_packet, parse_punch_packet, UdpChannel, UdpRoute, UdpSender, UdpStatsSnapshot,
};
use crate::NetError;

const DIRECT_PUNCH_TIMEOUT: Duration = Duration::from_millis(1200);
const UDP_RELAY_PUNCH_TIMEOUT: Duration = Duration::from_millis(1500);
const TCP_RELAY_TIMEOUT: Duration = Duration::from_secs(10);

/// Splits transport into concurrent encrypted sender and receiver handles.
pub struct EncryptedTransport {
    pub kind: ActiveTransportKind,
    pub sender: TransportSender,
    pub receiver: TransportReceiver,
}

#[derive(Clone)]
pub enum RawSender {
    Udp(UdpSender),
    Tcp(Arc<Mutex<OwnedWriteHalf>>),
}

pub enum RawReceiver {
    Udp(UdpChannel),
    Tcp(TcpFrameReader<OwnedReadHalf>),
}

pub struct TransportSender {
    raw: RawSender,
    cipher: Arc<Mutex<SessionCipher>>,
}

impl Clone for TransportSender {
    fn clone(&self) -> Self {
        Self {
            raw: self.raw.clone(),
            cipher: Arc::clone(&self.cipher),
        }
    }
}

pub struct TransportReceiver {
    raw: RawReceiver,
    cipher: Arc<Mutex<SessionCipher>>,
    pending_packet: Option<Vec<u8>>,
}

impl TransportSender {
    pub async fn send_control(&self, msg: &SessionMsg) -> Result<(), NetError> {
        let plain = bincode::serialize(msg).map_err(rmtdesk_proto::ProtoError::from)?;
        let sealed = {
            let mut c = self.cipher.lock().await;
            c.seal(&plain)?
        };
        match &self.raw {
            RawSender::Udp(u) => u.send_reliable(&sealed).await,
            RawSender::Tcp(w) => write_tcp_frame(w, &sealed).await,
        }
    }

    pub async fn send_video(&self, msg: &SessionMsg, fec_group_size: u8) -> Result<(), NetError> {
        let plain = bincode::serialize(msg).map_err(rmtdesk_proto::ProtoError::from)?;
        let sealed = {
            let mut c = self.cipher.lock().await;
            c.seal(&plain)?
        };
        match &self.raw {
            RawSender::Udp(u) => u.send_video(&sealed, fec_group_size).await,
            RawSender::Tcp(w) => write_tcp_frame(w, &sealed).await,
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
            let plain = {
                let mut c = self.cipher.lock().await;
                let sealed = self
                    .pending_packet
                    .take()
                    .expect("packet ready for decryption");
                match c.open(&sealed) {
                    Ok(p) => p,
                    Err(e) => {
                        debug!("dropping invalid/replayed packet: {e}");
                        continue;
                    }
                }
            };
            let msg: SessionMsg =
                bincode::deserialize(&plain).map_err(rmtdesk_proto::ProtoError::from)?;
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
        match &self.raw_tx {
            RawSender::Udp(u) => u.send_reliable(&bytes).await,
            RawSender::Tcp(w) => write_tcp_frame(w, &bytes).await,
        }
    }

    pub async fn recv_handshake(&mut self) -> Result<HandshakeMsg, NetError> {
        let bytes = tokio::time::timeout(Duration::from_secs(12), async {
            match &mut self.raw_rx {
                RawReceiver::Udp(ch) => Ok(ch.recv().await?.payload),
                RawReceiver::Tcp(r) => r.recv().await,
            }
        })
        .await
        .map_err(|_| NetError::Timeout)??;
        let msg: HandshakeMsg =
            bincode::deserialize(&bytes).map_err(rmtdesk_proto::ProtoError::from)?;
        Ok(msg)
    }

    pub fn upgrade_encrypted(self, cipher: SessionCipher) -> EncryptedTransport {
        let shared = Arc::new(Mutex::new(cipher));
        EncryptedTransport {
            kind: self.kind,
            sender: TransportSender {
                raw: self.raw_tx,
                cipher: Arc::clone(&shared),
            },
            receiver: TransportReceiver {
                raw: self.raw_rx,
                cipher: shared,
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
    let stream = connect_tcp_relay(server_tcp, session_id, is_host).await?;
    info!(session_id, %server_tcp, "Tier-3 TCP Relay link established");
    let (r, w) = stream.into_split();
    Ok(RawPeerLink {
        kind: ActiveTransportKind::TcpRelay,
        raw_tx: RawSender::Tcp(Arc::new(Mutex::new(w))),
        raw_rx: RawReceiver::Tcp(TcpFrameReader::new(r)),
    })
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
        if let Ok(Ok((n, src))) = tokio::time::timeout(
            wait.max(Duration::from_millis(5)),
            socket.recv_from(&mut buf),
        )
        .await
        {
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
        if let Ok(Ok((n, src))) = tokio::time::timeout(
            wait.max(Duration::from_millis(5)),
            socket.recv_from(&mut buf),
        )
        .await
        {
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
    }
    got_ack
}

async fn connect_tcp_relay(
    server_tcp: SocketAddr,
    session_id: u64,
    is_host: bool,
) -> Result<TcpStream, NetError> {
    let mut stream = tokio::time::timeout(TCP_RELAY_TIMEOUT, TcpStream::connect(server_tcp))
        .await
        .map_err(|_| NetError::Timeout)??;
    let _ = stream.set_nodelay(true);

    let bind_msg = ClientToServer::RelayBind {
        session_id,
        is_host,
    };
    let payload = bincode::serialize(&bind_msg).map_err(rmtdesk_proto::ProtoError::from)?;
    stream
        .write_all(&(payload.len() as u32).to_be_bytes())
        .await?;
    stream.write_all(&payload).await?;
    stream.flush().await?;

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
    let resp: ServerToClient =
        bincode::deserialize(&buf).map_err(rmtdesk_proto::ProtoError::from)?;
    match resp {
        ServerToClient::RelayReady { session_id: sid } if sid == session_id => Ok(stream),
        _ => Err(NetError::Signaling("unexpected TCP relay response".into())),
    }
}

async fn write_tcp_frame(
    writer: &Arc<Mutex<OwnedWriteHalf>>,
    payload: &[u8],
) -> Result<(), NetError> {
    if payload.len() > MAX_FRAME_LEN {
        return Err(NetError::Proto(rmtdesk_proto::ProtoError::FrameTooLarge(
            payload.len(),
        )));
    }
    let mut w = writer.lock().await;
    w.write_all(&(payload.len() as u32).to_be_bytes()).await?;
    w.write_all(payload).await?;
    w.flush().await?;
    Ok(())
}

pub struct TcpFrameReader<R> {
    reader: R,
    header: [u8; 4],
    header_read: usize,
    payload: Vec<u8>,
    payload_read: usize,
}

impl<R: AsyncRead + Unpin> TcpFrameReader<R> {
    fn new(reader: R) -> Self {
        Self {
            reader,
            header: [0; 4],
            header_read: 0,
            payload: Vec::new(),
            payload_read: 0,
        }
    }

    // The session selects between incoming frames, local commands and timers. Keep
    // progress in the reader so cancelling a pending recv does not lose bytes.
    async fn recv(&mut self) -> Result<Vec<u8>, NetError> {
        while self.header_read < self.header.len() {
            self.header_read +=
                read_some(&mut self.reader, &mut self.header[self.header_read..]).await?;
        }
        if self.payload.is_empty() {
            let len = u32::from_be_bytes(self.header) as usize;
            if len == 0 || len > MAX_FRAME_LEN {
                return Err(NetError::Proto(rmtdesk_proto::ProtoError::FrameTooLarge(
                    len,
                )));
            }
            self.payload.resize(len, 0);
        }
        while self.payload_read < self.payload.len() {
            self.payload_read +=
                read_some(&mut self.reader, &mut self.payload[self.payload_read..]).await?;
        }
        self.header_read = 0;
        self.payload_read = 0;
        Ok(std::mem::take(&mut self.payload))
    }
}

async fn read_some(
    reader: &mut (impl AsyncRead + Unpin),
    buffer: &mut [u8],
) -> std::io::Result<usize> {
    let read = reader.read(buffer).await?;
    if read == 0 {
        return Err(std::io::ErrorKind::UnexpectedEof.into());
    }
    Ok(read)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn tcp_relay_keeps_partial_header_and_payload_after_cancellation() {
        let (mut writer, stream) = tokio::io::duplex(32);
        let mut reader = TcpFrameReader::new(stream);
        let deadline = Duration::from_millis(5);
        writer.write_all(&[0, 0]).await.unwrap();
        assert!(tokio::time::timeout(deadline, reader.recv()).await.is_err());
        writer.write_all(&[0, 3, b'a']).await.unwrap();
        assert!(tokio::time::timeout(deadline, reader.recv()).await.is_err());
        writer.write_all(b"bc\x00\x00\x00\x01d").await.unwrap();
        assert_eq!(reader.recv().await.unwrap(), b"abc");
        assert_eq!(reader.recv().await.unwrap(), b"d");
    }
}
