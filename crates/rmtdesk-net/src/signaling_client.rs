use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

use rand::RngCore;
use tokio::io::AsyncWriteExt;
use tokio::net::UdpSocket;
use tokio::sync::{mpsc, oneshot, watch};
use tracing::{debug, info, warn};

use rmtdesk_proto::identity::{DeviceId, DeviceIdentity};
use rmtdesk_proto::now_ms;
use rmtdesk_proto::signaling::{
    cloud_registration_transcript, decode_udp_probe, encode_udp_probe, ClientToServer, OsKind, ServerToClient,
    SignalingErrorCode, TransportPreference, UdpProbePacket, MAX_CLOUD_SIGNALING_MSG,
};

use crate::{proxy::{connect_signaling, HttpTunnel, ProxyMode}, tcp_framing::TcpFrameReader, NetError};

use crate::cloud::{connect_cloud, is_cloud_address, split_tcp, split_tls, CloudRelay, StreamRead, StreamWrite};

const MAX_SIGNALING_MSG: usize = 256 * 1024;
const SIGNALING_HEARTBEAT: Duration = Duration::from_secs(5);
const SIGNALING_IDLE_TIMEOUT: Duration = Duration::from_secs(16);
const SIGNALING_WRITE_TIMEOUT: Duration = Duration::from_secs(4);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ServerProbeError {
    Unreachable,
    Unauthorized,
    InvalidResponse,
    Tls,
}

/// Checks device registration without replacing the application's current registration.
pub async fn probe_server(
    server_addr: &str,
    auth_token: Option<String>,
    proxy_mode: ProxyMode,
) -> Result<(), ServerProbeError> {
    let (mut stream, _) = tokio::time::timeout(
        Duration::from_secs(8),
        connect_signaling(server_addr, proxy_mode),
    )
    .await
    .map_err(|_| ServerProbeError::Unreachable)?
    .map_err(|_| ServerProbeError::Unreachable)?;
    let _ = stream.set_nodelay(true);
    let probe_id = rmtdesk_proto::identity::DeviceIdentity::generate().device_id();
    write_msg(&mut stream, &register_message(probe_id, auth_token))
        .await
        .map_err(|_| ServerProbeError::Unreachable)?;
    let mut reader = TcpFrameReader::new(stream, MAX_SIGNALING_MSG);
    match tokio::time::timeout(Duration::from_secs(5), read_msg(&mut reader)).await {
        Ok(Ok(ServerToClient::Registered { .. })) => Ok(()),
        Ok(Ok(ServerToClient::PairError { code: SignalingErrorCode::Unauthorized, .. })) => {
            Err(ServerProbeError::Unauthorized)
        }
        Ok(_) => Err(ServerProbeError::InvalidResponse),
        Err(_) => Err(ServerProbeError::Unreachable),
    }
}

/// Uses a non-registering proof to validate cloud credentials without interrupting a live session.
pub async fn probe_server_with_identity(
    server_addr: &str,
    auth_token: Option<String>,
    identity: &DeviceIdentity,
    proxy: ProxyMode,
) -> Result<(), ServerProbeError> {
    if !is_cloud_address(server_addr) {
        return probe_server(server_addr, auth_token, proxy).await;
    }
    match register_cloud(server_addr, proxy, identity, true).await {
        Ok(_) => Ok(()),
        Err(NetError::CloudUnauthorized) => Err(ServerProbeError::Unauthorized),
        Err(NetError::CloudTls(_)) => Err(ServerProbeError::Tls),
        Err(NetError::Signaling(_) | NetError::Proto(_)) => Err(ServerProbeError::InvalidResponse),
        Err(_) => Err(ServerProbeError::Unreachable),
    }
}

fn register_message(device_id: DeviceId, auth_token: Option<String>) -> ClientToServer {
    ClientToServer::Register {
        device_id,
        os: OsKind::current(),
        local_addrs: Vec::new(),
        public_udp_addr: None,
        client_version: env!("CARGO_PKG_VERSION").to_string(),
        auth_token,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SignalingStatus {
    Connecting,
    Online {
        server_tcp: SocketAddr,
        tunnel: Option<HttpTunnel>,
        server_udp: SocketAddr,
        observed_ip: Option<IpAddr>,
        cloud: bool,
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
    pub cloud_relay: Option<CloudRelay>,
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
    pub cloud_relay: Option<CloudRelay>,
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

struct ConnectionOptions {
    address: String,
    auth_token: Option<String>,
    device_id: DeviceId,
    identity: Option<Arc<DeviceIdentity>>,
    proxy: ProxyMode,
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
        Self::spawn(ConnectionOptions {
            address: server_addr, auth_token, device_id, identity: None, proxy: proxy_mode,
        })
    }

    pub fn connect_with_identity(
        server_addr: String,
        auth_token: Option<String>,
        identity: Arc<DeviceIdentity>,
        proxy_mode: ProxyMode,
    ) -> (Self, mpsc::Receiver<IncomingPairInfo>) {
        Self::spawn(ConnectionOptions {
            address: server_addr, auth_token,
            device_id: identity.device_id(), identity: Some(identity), proxy: proxy_mode,
        })
    }

    fn spawn(options: ConnectionOptions) -> (Self, mpsc::Receiver<IncomingPairInfo>) {
        let (cmd_tx, cmd_rx) = mpsc::channel::<SignalCmd>(32);
        let (incoming_tx, incoming_rx) = mpsc::channel::<IncomingPairInfo>(16);
        let (status_tx, status_rx) = watch::channel(SignalingStatus::Connecting);
        let (shutdown_tx, mut shutdown_rx) = watch::channel(false);

        tokio::spawn(async move {
            tokio::select! {
                biased;
                _ = shutdown_rx.wait_for(|&stop| stop) => {}
                _ = run_signaling_loop(
                    options, cmd_rx, incoming_tx, status_tx.clone(),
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
        let grant = tokio::time::timeout(Duration::from_secs(12), async {
            self.cmd_tx.send(SignalCmd::Pair {
                session_id,
                target,
                viewer_endpoints,
                pref,
                reply: tx,
            })
            .await
            .map_err(|_| NetError::Signaling("信令服务未运行".into()))?;
            rx.await.map_err(|_| NetError::Signaling("信令连接中断".into()))?
        }).await.map_err(|_| NetError::Timeout)??;
        if grant.target_device_id != target {
            return Err(NetError::Rejected("配对响应与目标设备不一致".into()));
        }
        Ok(grant)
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
    let mut frame = Vec::with_capacity(128);
    frame.extend_from_slice(&[0; 4]);
    bincode::serialize_into(&mut frame, msg)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    let payload_len = (frame.len() - 4) as u32;
    frame[..4].copy_from_slice(&payload_len.to_be_bytes());
    tokio::time::timeout(SIGNALING_WRITE_TIMEOUT, async {
        w.write_all(&frame).await?;
        w.flush().await
    })
        .await
        .map_err(|_| std::io::Error::from(std::io::ErrorKind::TimedOut))?
}

async fn read_msg<R: tokio::io::AsyncRead + Unpin>(
    reader: &mut TcpFrameReader<R>,
) -> Result<ServerToClient, NetError> {
    let payload = reader.recv().await?;
    Ok(rmtdesk_proto::deserialize_bounded(&payload, payload.len())?)
}

struct Registration {
    reader: TcpFrameReader<StreamRead>,
    writer: StreamWrite,
    resolved: SocketAddr,
    server_udp: SocketAddr,
    observed_ip: Option<IpAddr>,
    tunnel: Option<HttpTunnel>,
}

async fn register_cloud(
    address: &str,
    proxy: ProxyMode,
    identity: &DeviceIdentity,
    probe_only: bool,
) -> Result<Registration, NetError> {
    let (stream, resolved) = tokio::time::timeout(
        Duration::from_secs(14), connect_cloud(address, proxy),
    ).await.map_err(|_| NetError::Timeout)??;
    let (reader, mut writer) = split_tls(stream);
    let mut reader = TcpFrameReader::new(reader, MAX_CLOUD_SIGNALING_MSG);
    let public_key = identity.public_key_bytes();
    write_msg(&mut writer, &ClientToServer::CloudRegister {
        public_key,
        os: OsKind::current(),
        probe_only,
    }).await?;
    let response = tokio::time::timeout(Duration::from_secs(6), read_msg(&mut reader))
        .await.map_err(|_| NetError::Timeout)??;
    let ServerToClient::CloudChallenge { nonce } = response else {
        return Err(NetError::Signaling("云服务协议响应无效".into()));
    };
    let signature = identity.sign(&cloud_registration_transcript(&public_key, &nonce, probe_only));
    write_msg(&mut writer, &ClientToServer::CloudProof { signature: signature.to_vec() }).await?;
    match tokio::time::timeout(Duration::from_secs(6), read_msg(&mut reader))
        .await.map_err(|_| NetError::Timeout)??
    {
        ServerToClient::CloudRegistered => Ok(Registration {
            reader, writer, resolved,
            server_udp: SocketAddr::new(resolved.ip(), 0),
            observed_ip: None,
            tunnel: None,
        }),
        ServerToClient::PairError { code: SignalingErrorCode::Unauthorized, .. } => Err(NetError::CloudUnauthorized),
        _ => Err(NetError::Signaling("云服务协议响应无效".into())),
    }
}

async fn register_legacy(options: &ConnectionOptions) -> Result<Registration, NetError> {
    let (stream, tunnel) = tokio::time::timeout(
        Duration::from_secs(6), connect_signaling(&options.address, options.proxy),
    ).await.map_err(|_| NetError::Signaling("连接信令服务器超时".into()))??;
    let resolved = stream.peer_addr()?;
    let _ = stream.set_nodelay(true);
    let (reader, mut writer) = split_tcp(stream);
    let mut reader = TcpFrameReader::new(reader, MAX_SIGNALING_MSG);
    write_msg(&mut writer, &register_message(options.device_id, options.auth_token.clone())).await?;
    match tokio::time::timeout(Duration::from_secs(6), read_msg(&mut reader))
        .await.map_err(|_| NetError::Timeout)??
    {
        ServerToClient::Registered { observed_tcp_ip, udp_relay_port, .. } => Ok(Registration {
            reader, writer, resolved, tunnel,
            server_udp: SocketAddr::new(resolved.ip(), udp_relay_port),
            observed_ip: Some(observed_tcp_ip),
        }),
        ServerToClient::PairError { message, .. } => Err(NetError::Signaling(message)),
        _ => Err(NetError::Signaling("服务返回了意外的注册响应".into())),
    }
}

async fn run_signaling_loop(
    options: ConnectionOptions,
    mut cmd_rx: mpsc::Receiver<SignalCmd>,
    incoming_tx: mpsc::Sender<IncomingPairInfo>,
    status_tx: watch::Sender<SignalingStatus>,
) {
    let mut backoff_ms = 600u64;
    let cloud = is_cloud_address(&options.address);
    let device_id = options.device_id;

    loop {
        let _ = status_tx.send(SignalingStatus::Connecting);
        let registration = if cloud {
            match &options.identity {
                Some(identity) => register_cloud(&options.address, options.proxy, identity, false).await,
                None => Err(NetError::CloudUnauthorized),
            }
        } else {
            register_legacy(&options).await
        };
        let Registration { mut reader, mut writer, resolved, observed_ip, tunnel, server_udp } =
            match registration {
                Ok(registered) => registered,
                Err(error) => {
                    let reason = match &error {
                        NetError::Signaling(message) => message.clone(),
                        NetError::Io(error) => format!("连接信令服务器失败: {error}"),
                        _ => error.to_string(),
                    };
                    let _ = status_tx.send(SignalingStatus::Reconnecting(reason));
                    if wait_or_shutdown(&mut cmd_rx, backoff_ms).await {
                        break;
                    }
                    backoff_ms = (backoff_ms * 2).min(10_000);
                    continue;
                }
            };
        let udp_endpoints = if !cloud && tunnel.is_none() {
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
            cloud,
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
                                viewer_endpoints: if cloud { Vec::new() } else { viewer_endpoints },
                                transport_pref: if cloud || tunnel.is_some() { TransportPreference::TcpRelayOnly } else { pref },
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
                        Ok(ServerToClient::IncomingPair { session_id, from_device_id, peer_os, peer_endpoints, transport_pref }) if !cloud => {
                            let _ = incoming_tx.try_send(IncomingPairInfo {
                                session_id,
                                from_device_id,
                                peer_os,
                                peer_endpoints,
                                transport_pref: if tunnel.is_some() { TransportPreference::TcpRelayOnly } else { transport_pref },
                                server_tcp: resolved,
                                tunnel: tunnel.clone(),
                                server_udp,
                                cloud_relay: None,
                            });
                        }
                        Ok(ServerToClient::PairReady { session_id, target_device_id, peer_os, peer_endpoints, transport_pref }) if !cloud => {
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
                                    cloud_relay: None,
                                }));
                            }
                        }
                        Ok(ServerToClient::CloudIncomingPair { session_id, from_device_id, peer_os, ticket }) if cloud => {
                            let _ = incoming_tx.try_send(IncomingPairInfo {
                                session_id, from_device_id, peer_os,
                                peer_endpoints: Vec::new(),
                                transport_pref: TransportPreference::TcpRelayOnly,
                                server_tcp: resolved, server_udp, tunnel: None,
                                cloud_relay: Some(CloudRelay { address: options.address.clone(), proxy: options.proxy, ticket }),
                            });
                        }
                        Ok(ServerToClient::CloudPairReady { session_id, target_device_id, peer_os, ticket }) if cloud => {
                            if let Some(tx) = pending_pairs.remove(&session_id) {
                                let _ = tx.send(Ok(PairGrant {
                                    session_id, target_device_id, peer_os,
                                    peer_endpoints: Vec::new(),
                                    transport_pref: TransportPreference::TcpRelayOnly,
                                    server_tcp: resolved, server_udp, tunnel: None,
                                    cloud_relay: Some(CloudRelay { address: options.address.clone(), proxy: options.proxy, ticket }),
                                }));
                            }
                        }
                        Ok(ServerToClient::PairError { session_id, code, message }) => {
                            if let Some(tx) = pending_pairs.remove(&session_id) {
                                let error = match code {
                                    SignalingErrorCode::PeerOffline => NetError::PeerOffline,
                                    SignalingErrorCode::Unauthorized if cloud => NetError::CloudPairForbidden(message),
                                    _ => NetError::Signaling(message),
                                };
                                let _ = tx.send(Err(error));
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
    let jitter_range = delay_ms / 4;
    let jitter = rand::random::<u64>() % (jitter_range + 1);
    let sleep = tokio::time::sleep(Duration::from_millis(delay_ms - jitter));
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
    use rmtdesk_proto::identity::DeviceIdentity;
    use rmtdesk_server::{start_server, ServerConfig};

    #[tokio::test]
    async fn checks_shared_service_token_without_replacing_a_live_device() {
        let bind = "127.0.0.1:0".parse().unwrap();
        let mut server = start_server(ServerConfig {
            tcp_bind: bind,
            udp_bind: bind,
            auth_token: Some("shared-service-test".into()),
        })
        .await
        .unwrap();
        let address = server.tcp_addr.to_string();
        let host_id = DeviceIdentity::generate().device_id();
        let viewer_id = DeviceIdentity::generate().device_id();
        let token = Some("shared-service-test".to_string());
        let (host, mut incoming) = SignalingClient::connect(address.clone(), token.clone(), host_id);
        let (viewer, _incoming) = SignalingClient::connect(address.clone(), token.clone(), viewer_id);
        for client in [&host, &viewer] {
            let mut status = client.subscribe_status();
            tokio::time::timeout(
                Duration::from_secs(5),
                status.wait_for(|status| matches!(status, SignalingStatus::Online { .. })),
            )
            .await
            .unwrap()
            .unwrap();
        }

        assert_eq!(
            probe_server(&address, Some("wrong-token".into()), ProxyMode::Direct).await,
            Err(ServerProbeError::Unauthorized)
        );
        assert_eq!(probe_server(&address, token, ProxyMode::Direct).await, Ok(()));
        let grant = viewer
            .request_pair(host_id, Vec::new(), TransportPreference::TcpRelayOnly)
            .await
            .unwrap();
        assert_eq!(incoming.recv().await.unwrap().session_id, grant.session_id);

        let missing = DeviceIdentity::generate().device_id();
        assert!(matches!(
            viewer.request_pair(missing, Vec::new(), TransportPreference::TcpRelayOnly).await,
            Err(NetError::PeerOffline)
        ));
        server.shutdown();
    }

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
