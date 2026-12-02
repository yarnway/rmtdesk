use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use rand::RngCore;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpStream, UdpSocket};
use tokio::sync::{mpsc, oneshot, watch, Mutex};
use tracing::{debug, info, warn};

use rmtdesk_proto::identity::DeviceId;
use rmtdesk_proto::signaling::{
    decode_udp_probe, encode_udp_probe, ClientToServer, OsKind, ServerToClient,
    TransportPreference, UdpProbePacket,
};

use crate::NetError;

const MAX_SIGNALING_MSG: usize = 256 * 1024;

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SignalingStatus {
    Connecting,
    Online {
        server_tcp: SocketAddr,
        server_udp: SocketAddr,
        observed_ip: IpAddr,
        public_udp_addr: Option<SocketAddr>,
    },
    Reconnecting(String),
    Disconnected,
}

#[derive(Debug, Clone)]
pub struct IncomingPairInfo {
    pub session_id: u64,
    pub from_device_id: DeviceId,
    pub peer_os: OsKind,
    pub peer_endpoints: Vec<SocketAddr>,
    pub transport_pref: TransportPreference,
    pub server_tcp: SocketAddr,
    pub server_udp: SocketAddr,
}

#[derive(Debug, Clone)]
pub struct PairGrant {
    pub session_id: u64,
    pub target_device_id: DeviceId,
    pub peer_os: OsKind,
    pub peer_endpoints: Vec<SocketAddr>,
    pub transport_pref: TransportPreference,
    pub server_tcp: SocketAddr,
    pub server_udp: SocketAddr,
}

enum SignalCmd {
    Pair {
        session_id: u64,
        target: DeviceId,
        viewer_endpoints: Vec<SocketAddr>,
        pref: TransportPreference,
        reply: oneshot::Sender<Result<PairGrant, NetError>>,
    },
    Shutdown,
}

pub struct SignalingClient {
    cmd_tx: mpsc::Sender<SignalCmd>,
    status_rx: watch::Receiver<SignalingStatus>,
}

impl SignalingClient {
    pub fn connect(
        server_addr: String,
        auth_token: Option<String>,
        device_id: DeviceId,
    ) -> (Self, mpsc::Receiver<IncomingPairInfo>) {
        let (cmd_tx, cmd_rx) = mpsc::channel::<SignalCmd>(32);
        let (incoming_tx, incoming_rx) = mpsc::channel::<IncomingPairInfo>(16);
        let (status_tx, status_rx) = watch::channel(SignalingStatus::Connecting);

        tokio::spawn(run_signaling_loop(
            server_addr,
            auth_token,
            device_id,
            cmd_rx,
            incoming_tx,
            status_tx,
        ));

        (Self { cmd_tx, status_rx }, incoming_rx)
    }

    pub fn status(&self) -> SignalingStatus {
        self.status_rx.borrow().clone()
    }

    pub fn subscribe_status(&self) -> watch::Receiver<SignalingStatus> {
        self.status_rx.clone()
    }

    pub async fn request_pair(
        &self,
        target: DeviceId,
        viewer_endpoints: Vec<SocketAddr>,
        pref: TransportPreference,
    ) -> Result<PairGrant, NetError> {
        let session_id = rand::rngs::OsRng.next_u64().max(1);
        let (tx, rx) = oneshot::channel();
        self.cmd_tx
            .send(SignalCmd::Pair {
                session_id,
                target,
                viewer_endpoints,
                pref,
                reply: tx,
            })
            .await
            .map_err(|_| NetError::Signaling("信令服务未运行".into()))?;
        tokio::time::timeout(Duration::from_secs(12), rx)
            .await
            .map_err(|_| NetError::Timeout)?
            .map_err(|_| NetError::Signaling("信令连接中断".into()))?
    }

    pub fn shutdown(&self) {
        let _ = self.cmd_tx.try_send(SignalCmd::Shutdown);
    }
}

/// Discovers the local LAN IPv4 address used to reach `target` and binds an ephemeral UDP socket
/// tuned with 2 MiB send/receive buffers so high-bitrate 1080p60/4K60 keyframes never drop bursts.
pub async fn prepare_udp_endpoints(
    server_udp: SocketAddr,
) -> Result<(Arc<UdpSocket>, Vec<SocketAddr>, Option<SocketAddr>), NetError> {
    let raw_sock = socket2::Socket::new(
        socket2::Domain::IPV4,
        socket2::Type::DGRAM,
        Some(socket2::Protocol::UDP),
    )?;
    let _ = raw_sock.set_recv_buffer_size(2 * 1024 * 1024);
    let _ = raw_sock.set_send_buffer_size(2 * 1024 * 1024);
    raw_sock.set_nonblocking(true)?;
    let bind_addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), 0);
    raw_sock.bind(&bind_addr.into())?;
    let std_sock: std::net::UdpSocket = raw_sock.into();
    let sock = Arc::new(UdpSocket::from_std(std_sock)?);
    let local_port = sock.local_addr()?.port();

    let mut candidates = Vec::new();

    // Probe server UDP reflector (STUN-like) to obtain NAT public IP:port
    let public_addr = probe_public_udp(&sock, server_udp).await;
    if let Some(pub_ep) = public_addr {
        candidates.push(pub_ep);
    }

    // Discover outbound LAN IP via non-blocking UDP connect trick
    if let Ok(probe_sock) = std::net::UdpSocket::bind("0.0.0.0:0") {
        let target = if server_udp.ip().is_loopback() {
            server_udp
        } else {
            SocketAddr::new(IpAddr::V4(Ipv4Addr::new(8, 8, 8, 8)), 53)
        };
        if probe_sock.connect(target).is_ok() {
            if let Ok(local) = probe_sock.local_addr() {
                let ep = SocketAddr::new(local.ip(), local_port);
                if !candidates.contains(&ep) {
                    candidates.push(ep);
                }
            }
        }
    }

    if server_udp.ip().is_loopback() {
        let lo = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), local_port);
        if !candidates.contains(&lo) {
            candidates.push(lo);
        }
    }

    Ok((sock, candidates, public_addr))
}

async fn probe_public_udp(sock: &UdpSocket, server_udp: SocketAddr) -> Option<SocketAddr> {
    let nonce = rand::rngs::OsRng.next_u64();
    let probe = encode_udp_probe(&UdpProbePacket::Probe { nonce });
    let mut buf = [0u8; 256];

    for _ in 0..3 {
        let _ = sock.send_to(&probe, server_udp).await;
        if let Ok(Ok((n, _))) =
            tokio::time::timeout(Duration::from_millis(250), sock.recv_from(&mut buf)).await
        {
            if let Some(UdpProbePacket::Observed {
                nonce: rnonce,
                observed_addr,
            }) = decode_udp_probe(&buf[..n])
            {
                if rnonce == nonce {
                    return Some(observed_addr);
                }
            }
        }
    }
    None
}

async fn write_msg<W: AsyncWriteExt + Unpin>(
    w: &mut W,
    msg: &ClientToServer,
) -> std::io::Result<()> {
    let data = bincode::serialize(msg)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    w.write_all(&(data.len() as u32).to_be_bytes()).await?;
    w.write_all(&data).await?;
    w.flush().await
}

async fn read_msg<R: AsyncReadExt + Unpin>(r: &mut R) -> std::io::Result<ServerToClient> {
    let mut len_buf = [0u8; 4];
    r.read_exact(&mut len_buf).await?;
    let len = u32::from_be_bytes(len_buf) as usize;
    if len == 0 || len > MAX_SIGNALING_MSG {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "invalid signaling size",
        ));
    }
    let mut buf = vec![0u8; len];
    r.read_exact(&mut buf).await?;
    bincode::deserialize(&buf)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))
}

async fn run_signaling_loop(
    server_addr: String,
    auth_token: Option<String>,
    device_id: DeviceId,
    mut cmd_rx: mpsc::Receiver<SignalCmd>,
    incoming_tx: mpsc::Sender<IncomingPairInfo>,
    status_tx: watch::Sender<SignalingStatus>,
) {
    let mut backoff_ms = 600u64;

    loop {
        let _ = status_tx.send(SignalingStatus::Connecting);
        let resolved: SocketAddr = match tokio::net::lookup_host(&server_addr).await {
            Ok(mut iter) => match iter.find(|a| a.is_ipv4()).or_else(|| iter.next()) {
                Some(addr) => addr,
                None => {
                    let _ = status_tx.send(SignalingStatus::Reconnecting(format!(
                        "无法解析服务器地址: {server_addr}"
                    )));
                    if wait_or_shutdown(&mut cmd_rx, backoff_ms).await {
                        break;
                    }
                    backoff_ms = (backoff_ms * 2).min(10_000);
                    continue;
                }
            },
            Err(e) => {
                let _ = status_tx.send(SignalingStatus::Reconnecting(format!(
                    "域名解析失败: {e}"
                )));
                if wait_or_shutdown(&mut cmd_rx, backoff_ms).await {
                    break;
                }
                backoff_ms = (backoff_ms * 2).min(10_000);
                continue;
            }
        };

        let stream = match tokio::time::timeout(Duration::from_secs(6), TcpStream::connect(resolved)).await {
            Ok(Ok(s)) => s,
            Ok(Err(e)) => {
                let _ = status_tx.send(SignalingStatus::Reconnecting(format!(
                    "连接信令服务器失败: {e}"
                )));
                if wait_or_shutdown(&mut cmd_rx, backoff_ms).await {
                    break;
                }
                backoff_ms = (backoff_ms * 2).min(10_000);
                continue;
            }
            Err(_) => {
                let _ = status_tx.send(SignalingStatus::Reconnecting(
                    "连接信令服务器超时".to_string(),
                ));
                if wait_or_shutdown(&mut cmd_rx, backoff_ms).await {
                    break;
                }
                backoff_ms = (backoff_ms * 2).min(10_000);
                continue;
            }
        };
        let _ = stream.set_nodelay(true);
        let (mut reader, mut writer) = stream.into_split();

        let reg = ClientToServer::Register {
            device_id,
            os: OsKind::current(),
            local_addrs: Vec::new(),
            public_udp_addr: None,
            client_version: env!("CARGO_PKG_VERSION").to_string(),
            auth_token: auth_token.clone(),
        };
        if write_msg(&mut writer, &reg).await.is_err() {
            if wait_or_shutdown(&mut cmd_rx, backoff_ms).await {
                break;
            }
            backoff_ms = (backoff_ms * 2).min(10_000);
            continue;
        }

        let (observed_ip, server_udp) = match tokio::time::timeout(Duration::from_secs(6), read_msg(&mut reader)).await {
            Ok(Ok(ServerToClient::Registered {
                observed_tcp_ip,
                udp_relay_port,
                ..
            })) => {
                let udp_addr = SocketAddr::new(resolved.ip(), udp_relay_port);
                (observed_tcp_ip, udp_addr)
            }
            Ok(Ok(ServerToClient::PairError { message, .. })) => {
                let _ = status_tx.send(SignalingStatus::Reconnecting(message));
                if wait_or_shutdown(&mut cmd_rx, 5000).await {
                    break;
                }
                continue;
            }
            _ => {
                if wait_or_shutdown(&mut cmd_rx, backoff_ms).await {
                    break;
                }
                backoff_ms = (backoff_ms * 2).min(10_000);
                continue;
            }
        };

        // Discover our NAT public UDP endpoint once registered
        let public_udp = match prepare_udp_endpoints(server_udp).await {
            Ok((_sock, local_eps, pub_ep)) => {
                let _ = write_msg(
                    &mut writer,
                    &ClientToServer::UpdateEndpoints {
                        local_addrs: local_eps,
                        public_udp_addr: pub_ep,
                    },
                )
                .await;
                pub_ep
            }
            Err(_) => None,
        };

        backoff_ms = 600;
        info!(%device_id, %resolved, %server_udp, ?public_udp, "registered with signaling server");
        let _ = status_tx.send(SignalingStatus::Online {
            server_tcp: resolved,
            server_udp,
            observed_ip,
            public_udp_addr: public_udp,
        });

        let pending_pairs: Arc<Mutex<HashMap<u64, oneshot::Sender<Result<PairGrant, NetError>>>>> =
            Arc::new(Mutex::new(HashMap::new()));
        let mut ping_interval = tokio::time::interval(Duration::from_secs(20));
        let mut shutdown_requested = false;

        loop {
            tokio::select! {
                _ = ping_interval.tick() => {
                    if write_msg(&mut writer, &ClientToServer::Ping { ts_ms: now_ms() }).await.is_err() {
                        break;
                    }
                }
                cmd = cmd_rx.recv() => {
                    match cmd {
                        Some(SignalCmd::Shutdown) | None => {
                            shutdown_requested = true;
                            break;
                        }
                        Some(SignalCmd::Pair { session_id, target, viewer_endpoints, pref, reply }) => {
                            pending_pairs.lock().await.insert(session_id, reply);
                            let req = ClientToServer::PairRequest {
                                session_id,
                                target_device_id: target,
                                viewer_endpoints,
                                transport_pref: pref,
                            };
                            if write_msg(&mut writer, &req).await.is_err() {
                                if let Some(tx) = pending_pairs.lock().await.remove(&session_id) {
                                    let _ = tx.send(Err(NetError::Signaling("信令发送失败".into())));
                                }
                                break;
                            }
                        }
                    }
                }
                msg = read_msg(&mut reader) => {
                    match msg {
                        Ok(ServerToClient::Pong { .. }) => {}
                        Ok(ServerToClient::IncomingPair { session_id, from_device_id, peer_os, peer_endpoints, transport_pref }) => {
                            let _ = incoming_tx.try_send(IncomingPairInfo {
                                session_id,
                                from_device_id,
                                peer_os,
                                peer_endpoints,
                                transport_pref,
                                server_tcp: resolved,
                                server_udp,
                            });
                        }
                        Ok(ServerToClient::PairReady { session_id, target_device_id, peer_os, peer_endpoints, transport_pref }) => {
                            if let Some(tx) = pending_pairs.lock().await.remove(&session_id) {
                                let _ = tx.send(Ok(PairGrant {
                                    session_id,
                                    target_device_id,
                                    peer_os,
                                    peer_endpoints,
                                    transport_pref,
                                    server_tcp: resolved,
                                    server_udp,
                                }));
                            }
                        }
                        Ok(ServerToClient::PairError { session_id, message, .. }) => {
                            if let Some(tx) = pending_pairs.lock().await.remove(&session_id) {
                                let _ = tx.send(Err(NetError::Signaling(message)));
                            }
                        }
                        Ok(_) => {}
                        Err(e) => {
                            warn!("signaling connection lost: {e}");
                            break;
                        }
                    }
                }
            }
        }

        // Fail any in-flight pair requests
        let mut pairs = pending_pairs.lock().await;
        for (_, tx) in pairs.drain() {
            let _ = tx.send(Err(NetError::Signaling("信令连接中断".into())));
        }

        if shutdown_requested {
            let _ = status_tx.send(SignalingStatus::Disconnected);
            break;
        }
        debug!("reconnecting signaling client...");
    }
}

async fn wait_or_shutdown(cmd_rx: &mut mpsc::Receiver<SignalCmd>, delay_ms: u64) -> bool {
    let sleep = tokio::time::sleep(Duration::from_millis(delay_ms));
    tokio::pin!(sleep);
    loop {
        tokio::select! {
            _ = &mut sleep => return false,
            cmd = cmd_rx.recv() => {
                match cmd {
                    Some(SignalCmd::Shutdown) | None => return true,
                    Some(SignalCmd::Pair { reply, .. }) => {
                        let _ = reply.send(Err(NetError::Signaling("当前未连接信令服务器".into())));
                    }
                }
            }
        }
    }
}
