use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

use rand::RngCore;
use tokio::io::AsyncWriteExt;
use tokio::net::UdpSocket;
use tokio::sync::{mpsc, oneshot, watch};
use tracing::{debug, info, warn};

use rmtdesk_proto::identity::DeviceId;
use rmtdesk_proto::now_ms;
use rmtdesk_proto::signaling::{
    decode_udp_probe, encode_udp_probe, ClientToServer, OsKind, ServerToClient,
    TransportPreference, UdpProbePacket,
};

use crate::{proxy::{connect_signaling, HttpTunnel, ProxyMode}, tcp_framing::TcpFrameReader, NetError};

const MAX_SIGNALING_MSG: usize = 256 * 1024;
const SIGNALING_HEARTBEAT: Duration = Duration::from_secs(5);
const SIGNALING_IDLE_TIMEOUT: Duration = Duration::from_secs(16);
const SIGNALING_WRITE_TIMEOUT: Duration = Duration::from_secs(4);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SignalingStatus {
    Connecting,
    Online {
        server_tcp: SocketAddr,
        tunnel: Option<HttpTunnel>,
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
    pub tunnel: Option<HttpTunnel>,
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
    pub tunnel: Option<HttpTunnel>,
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
}

pub struct SignalingClient {
    cmd_tx: mpsc::Sender<SignalCmd>,
    status_rx: watch::Receiver<SignalingStatus>,
    shutdown_tx: watch::Sender<bool>,
}

impl SignalingClient {
    pub fn connect(
        server_addr: String,
        auth_token: Option<String>,
        device_id: DeviceId,
    ) -> (Self, mpsc::Receiver<IncomingPairInfo>) {
        Self::connect_with_proxy(server_addr, auth_token, device_id, ProxyMode::Direct)
    }

    pub fn connect_with_proxy(
        server_addr: String,
        auth_token: Option<String>,
        device_id: DeviceId,
        proxy_mode: ProxyMode,
    ) -> (Self, mpsc::Receiver<IncomingPairInfo>) {
        let (cmd_tx, cmd_rx) = mpsc::channel::<SignalCmd>(32);
        let (incoming_tx, incoming_rx) = mpsc::channel::<IncomingPairInfo>(16);
        let (status_tx, status_rx) = watch::channel(SignalingStatus::Connecting);
        let (shutdown_tx, mut shutdown_rx) = watch::channel(false);

        tokio::spawn(async move {
            tokio::select! {
                biased;
                _ = shutdown_rx.wait_for(|&stop| stop) => {}
                _ = run_signaling_loop(
                    server_addr, proxy_mode, auth_token, device_id, cmd_rx, incoming_tx, status_tx.clone(),
                ) => {}
            }
            let _ = status_tx.send(SignalingStatus::Disconnected);
        });

        (Self { cmd_tx, status_rx, shutdown_tx }, incoming_rx)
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
        self.shutdown_tx.send_replace(true);
    }
}

/// Discovers the local LAN IPv4 address used to reach `target` and binds an ephemeral UDP socket
/// tuned with 2 MiB send/receive buffers so high-bitrate 1080p60/4K60 keyframes never drop bursts.
pub async fn prepare_udp_endpoints(
    server_udp: SocketAddr,
) -> Result<(Arc<UdpSocket>, Vec<SocketAddr>, Option<SocketAddr>), NetError> {
    let sock = bind_peer_udp(server_udp)?;
    let local_port = sock.local_addr()?.port();
    let mut candidates = Vec::new();
    let public_addr = probe_public_udp(&sock, server_udp).await;
    if let Some(public) = public_addr {
        candidates.push(public);
    }
    if let Ok(probe_socket) = std::net::UdpSocket::bind(unspecified_udp_addr(server_udp)) {
        if probe_socket.connect(server_udp).is_ok() {
            if let Ok(local) = probe_socket.local_addr() {
                let endpoint = SocketAddr::new(local.ip(), local_port);
                if !candidates.contains(&endpoint) {
                    candidates.push(endpoint);
                }
            }
        }
    }
    Ok((sock, candidates, public_addr))
}

fn unspecified_udp_addr(server_udp: SocketAddr) -> SocketAddr {
    SocketAddr::new(
        if server_udp.is_ipv4() {
            Ipv4Addr::UNSPECIFIED.into()
        } else {
            std::net::Ipv6Addr::UNSPECIFIED.into()
        },
        0,
    )
}

pub(crate) async fn prepare_session_udp(
    server_udp: SocketAddr,
    preference: TransportPreference,
) -> Result<(Arc<UdpSocket>, Vec<SocketAddr>, Option<SocketAddr>), NetError> {
    if preference == TransportPreference::AutoDirectFirst {
        prepare_udp_endpoints(server_udp).await
    } else {
        // Relay-only sessions can start immediately without waiting for the public UDP probe.
        Ok((bind_peer_udp(server_udp)?, Vec::new(), None))
    }
}

pub(crate) fn bind_peer_udp(server_udp: SocketAddr) -> Result<Arc<UdpSocket>, NetError> {
    let raw_sock = socket2::Socket::new(
        socket2::Domain::for_address(server_udp),
        socket2::Type::DGRAM,
        Some(socket2::Protocol::UDP),
    )?;
    let _ = raw_sock.set_recv_buffer_size(2 * 1024 * 1024);
    let _ = raw_sock.set_send_buffer_size(2 * 1024 * 1024);
    raw_sock.set_nonblocking(true)?;
    let bind_addr = unspecified_udp_addr(server_udp);
    raw_sock.bind(&bind_addr.into())?;
    let std_sock: std::net::UdpSocket = raw_sock.into();
    Ok(Arc::new(UdpSocket::from_std(std_sock)?))
}

async fn probe_public_udp(sock: &UdpSocket, server_udp: SocketAddr) -> Option<SocketAddr> {
    let nonce = rand::rngs::OsRng.next_u64();
    let probe = encode_udp_probe(&UdpProbePacket::Probe { nonce });
    let mut buf = [0u8; 256];

    for _ in 0..3 {
        let _ = sock.send_to(&probe, server_udp).await;
        if let Ok(Ok((n, src))) =
            tokio::time::timeout(Duration::from_millis(250), sock.recv_from(&mut buf)).await
        {
            if src != server_udp {
                continue;
            }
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
    let mut frame = vec![0u8; 4];
    bincode::serialize_into(&mut frame, msg)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    let payload_len = (frame.len() - 4) as u32;
    frame[..4].copy_from_slice(&payload_len.to_be_bytes());
    tokio::time::timeout(SIGNALING_WRITE_TIMEOUT, w.write_all(&frame))
        .await
        .map_err(|_| std::io::Error::from(std::io::ErrorKind::TimedOut))?
}

async fn read_msg<R: tokio::io::AsyncRead + Unpin>(
    reader: &mut TcpFrameReader<R>,
) -> Result<ServerToClient, NetError> {
    let payload = reader.recv().await?;
    Ok(rmtdesk_proto::deserialize_bounded(
        &payload,
        MAX_SIGNALING_MSG,
    )?)
}

async fn run_signaling_loop(
    server_addr: String,
    proxy_mode: ProxyMode,
    auth_token: Option<String>,
    device_id: DeviceId,
    mut cmd_rx: mpsc::Receiver<SignalCmd>,
    incoming_tx: mpsc::Sender<IncomingPairInfo>,
    status_tx: watch::Sender<SignalingStatus>,
) {
    let mut backoff_ms = 600u64;

    loop {
        let _ = status_tx.send(SignalingStatus::Connecting);
        let (stream, tunnel) =
            match tokio::time::timeout(Duration::from_secs(6), connect_signaling(&server_addr, proxy_mode))
                .await
            {
                Ok(Ok(stream)) => stream,
                result => {
                    let reason = match result {
                        Ok(Err(error)) => format!("连接信令服务器失败: {error}"),
                        _ => "连接信令服务器超时".into(),
                    };
                    let _ = status_tx.send(SignalingStatus::Reconnecting(reason));
                    if wait_or_shutdown(&mut cmd_rx, backoff_ms).await {
                        break;
                    }
                    backoff_ms = (backoff_ms * 2).min(10_000);
                    continue;
                }
            };
        let Ok(resolved) = stream.peer_addr() else {
            if wait_or_shutdown(&mut cmd_rx, backoff_ms).await {
                break;
            }
            backoff_ms = (backoff_ms * 2).min(10_000);
            continue;
        };
        let _ = stream.set_nodelay(true);
        let (read_half, mut writer) = stream.into_split();
        let mut reader = TcpFrameReader::new(read_half, MAX_SIGNALING_MSG);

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

        let (observed_ip, server_udp) =
            match tokio::time::timeout(Duration::from_secs(6), read_msg(&mut reader)).await {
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

        let udp_endpoints = if tunnel.is_none() {
            prepare_udp_endpoints(server_udp).await.ok()
        } else {
            None
        };
        let public_udp = match udp_endpoints {
            Some((_socket, local_addrs, public_udp_addr)) => {
                if write_msg(
                    &mut writer,
                    &ClientToServer::UpdateEndpoints {
                        local_addrs,
                        public_udp_addr,
                    },
                )
                .await
                .is_err()
                {
                    if wait_or_shutdown(&mut cmd_rx, backoff_ms).await {
                        break;
                    }
                    backoff_ms = (backoff_ms * 2).min(10_000);
                    continue;
                }
                public_udp_addr
            }
            None => None,
        };

        let online_started = std::time::Instant::now();
        info!(%device_id, %resolved, %server_udp, ?public_udp, "registered with signaling server");
        let _ = status_tx.send(SignalingStatus::Online {
            server_tcp: resolved,
            tunnel: tunnel.clone(),
            server_udp,
            observed_ip,
            public_udp_addr: public_udp,
        });

        let mut pending_pairs: HashMap<u64, oneshot::Sender<Result<PairGrant, NetError>>> =
            HashMap::new();
        let mut ping_interval = tokio::time::interval(SIGNALING_HEARTBEAT);
        ping_interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let idle = tokio::time::sleep(SIGNALING_IDLE_TIMEOUT);
        tokio::pin!(idle);
        let mut shutdown_requested = false;

        loop {
            tokio::select! {
                _ = &mut idle => break,
                _ = ping_interval.tick() => {
                    pending_pairs.retain(|_, reply| !reply.is_closed());
                    if write_msg(&mut writer, &ClientToServer::Ping { ts_ms: now_ms() }).await.is_err() {
                        break;
                    }
                }
                cmd = cmd_rx.recv() => {
                    match cmd {
                        None => {
                            shutdown_requested = true;
                            break;
                        }
                        Some(SignalCmd::Pair { session_id, target, viewer_endpoints, pref, reply }) => {
                            if reply.is_closed() { continue; }
                            pending_pairs.insert(session_id, reply);
                            let req = ClientToServer::PairRequest {
                                session_id,
                                target_device_id: target,
                                viewer_endpoints,
                                transport_pref: if tunnel.is_some() { TransportPreference::TcpRelayOnly } else { pref },
                            };
                            if write_msg(&mut writer, &req).await.is_err() {
                                if let Some(tx) = pending_pairs.remove(&session_id) {
                                    let _ = tx.send(Err(NetError::Signaling("信令发送失败".into())));
                                }
                                break;
                            }
                        }
                    }
                }
                msg = read_msg(&mut reader) => {
                    if msg.is_ok() {
                        idle.as_mut().reset(tokio::time::Instant::now() + SIGNALING_IDLE_TIMEOUT);
                    }
                    match msg {
                        Ok(ServerToClient::Pong { .. }) => {}
                        Ok(ServerToClient::IncomingPair { session_id, from_device_id, peer_os, peer_endpoints, transport_pref }) => {
                            let _ = incoming_tx.try_send(IncomingPairInfo {
                                session_id,
                                from_device_id,
                                peer_os,
                                peer_endpoints,
                                transport_pref: if tunnel.is_some() { TransportPreference::TcpRelayOnly } else { transport_pref },
                                server_tcp: resolved,
                                tunnel: tunnel.clone(),
                                server_udp,
                            });
                        }
                        Ok(ServerToClient::PairReady { session_id, target_device_id, peer_os, peer_endpoints, transport_pref }) => {
                            if let Some(tx) = pending_pairs.remove(&session_id) {
                                let _ = tx.send(Ok(PairGrant {
                                    session_id,
                                    target_device_id,
                                    peer_os,
                                    peer_endpoints,
                                    transport_pref,
                                    server_tcp: resolved,
                                    tunnel: tunnel.clone(),
                                    server_udp,
                                }));
                            }
                        }
                        Ok(ServerToClient::PairError { session_id, message, .. }) => {
                            if let Some(tx) = pending_pairs.remove(&session_id) {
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
        for (_, tx) in pending_pairs {
            let _ = tx.send(Err(NetError::Signaling("信令连接中断".into())));
        }

        if shutdown_requested {
            break;
        }
        if online_started.elapsed() >= Duration::from_secs(10) {
            backoff_ms = 600;
        } else {
            backoff_ms = (backoff_ms * 2).min(10_000);
        }
        debug!("reconnecting signaling client...");
        drop(reader);
        drop(writer);
        let _ = status_tx.send(SignalingStatus::Reconnecting("信令连接中断".into()));
        if wait_or_shutdown(&mut cmd_rx, backoff_ms).await {
            break;
        }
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
                    None => return true,
                    Some(SignalCmd::Pair { reply, .. }) => {
                        let _ = reply.send(Err(NetError::Signaling("当前未连接信令服务器".into())));
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn explicit_relay_routes_skip_udp_reflector_discovery() {
        let reflector = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        for preference in [
            TransportPreference::TcpRelayOnly,
            TransportPreference::UdpRelayFirst,
        ] {
            let (_, candidates, public) = tokio::time::timeout(
                Duration::from_millis(300),
                prepare_session_udp(reflector.local_addr().unwrap(), preference),
            )
            .await
            .expect("no need to wait for an unresponsive UDP reflector")
            .unwrap();
            assert!(candidates.is_empty());
            assert!(public.is_none());
        }
        let mut buffer = [0; 32];
        assert_eq!(
            reflector.try_recv_from(&mut buffer).unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock
        );
    }
}
