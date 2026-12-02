use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream, UdpSocket};
use tokio::sync::{mpsc, Mutex};
use tracing::{debug, info, warn};

use rmtdesk_proto::identity::DeviceId;
use rmtdesk_proto::signaling::{
    decode_udp_probe, encode_udp_probe, unwrap_udp_relay, wrap_udp_relay, ClientToServer, OsKind,
    ServerToClient, SignalingErrorCode, UdpProbePacket,
};

const MAX_SIGNALING_MSG: usize = 256 * 1024;
const RELAY_WAIT_TIMEOUT: Duration = Duration::from_secs(25);
const UDP_RELAY_IDLE_TIMEOUT: Duration = Duration::from_secs(90);

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

#[derive(Clone, Debug)]
pub struct ServerConfig {
    pub tcp_bind: SocketAddr,
    pub udp_bind: SocketAddr,
    pub auth_token: Option<String>,
}

pub struct RunningServer {
    pub tcp_addr: SocketAddr,
    pub udp_addr: SocketAddr,
    shutdown_tx: Option<tokio::sync::watch::Sender<bool>>,
}

impl RunningServer {
    pub fn shutdown(&mut self) {
        if let Some(tx) = self.shutdown_tx.take() {
            let _ = tx.send(true);
        }
    }
}

impl Drop for RunningServer {
    fn drop(&mut self) {
        self.shutdown();
    }
}

struct RegisteredDevice {
    conn_id: u64,
    os: OsKind,
    tx: mpsc::Sender<ServerToClient>,
    local_addrs: Vec<SocketAddr>,
    public_udp_addr: Option<SocketAddr>,
    #[allow(dead_code)]
    observed_tcp_ip: IpAddr,
}

impl RegisteredDevice {
    fn candidate_endpoints(&self) -> Vec<SocketAddr> {
        let mut eps = Vec::new();
        if let Some(pub_addr) = self.public_udp_addr {
            eps.push(pub_addr);
        }
        for addr in &self.local_addrs {
            if !eps.contains(addr) {
                eps.push(*addr);
            }
        }
        eps
    }
}

struct PendingTcpRelay {
    stream: TcpStream,
    created_at: tokio::time::Instant,
}

struct UdpRelaySession {
    host_addr: Option<SocketAddr>,
    viewer_addr: Option<SocketAddr>,
    last_active: tokio::time::Instant,
}

struct ServerState {
    auth_token: Option<String>,
    udp_relay_port: u16,
    next_conn_id: AtomicU64,
    devices: Mutex<HashMap<DeviceId, RegisteredDevice>>,
    tcp_relays: Mutex<HashMap<(u64, bool), PendingTcpRelay>>,
    udp_relays: Mutex<HashMap<u64, UdpRelaySession>>,
}

pub async fn write_signal_msg<W: AsyncWriteExt + Unpin, T: serde::Serialize>(
    writer: &mut W,
    msg: &T,
) -> std::io::Result<()> {
    let payload = bincode::serialize(msg)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    if payload.len() > MAX_SIGNALING_MSG {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "signaling message too large",
        ));
    }
    writer.write_all(&(payload.len() as u32).to_be_bytes()).await?;
    writer.write_all(&payload).await?;
    writer.flush().await
}

pub async fn read_signal_msg<R: AsyncReadExt + Unpin, T: serde::de::DeserializeOwned>(
    reader: &mut R,
) -> std::io::Result<T> {
    let mut len_buf = [0u8; 4];
    reader.read_exact(&mut len_buf).await?;
    let len = u32::from_be_bytes(len_buf) as usize;
    if len == 0 || len > MAX_SIGNALING_MSG {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!("invalid signaling frame length: {len}"),
        ));
    }
    let mut buf = vec![0u8; len];
    reader.read_exact(&mut buf).await?;
    bincode::deserialize(&buf)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))
}

pub async fn start_server(config: ServerConfig) -> std::io::Result<RunningServer> {
    let tcp_listener = TcpListener::bind(config.tcp_bind).await?;
    let tcp_addr = tcp_listener.local_addr()?;

    let udp_socket = Arc::new(UdpSocket::bind(config.udp_bind).await?);
    let udp_addr = udp_socket.local_addr()?;

    let (shutdown_tx, mut shutdown_rx_tcp) = tokio::sync::watch::channel(false);
    let mut shutdown_rx_udp = shutdown_tx.subscribe();
    let mut shutdown_rx_gc = shutdown_tx.subscribe();

    let state = Arc::new(ServerState {
        auth_token: config.auth_token,
        udp_relay_port: udp_addr.port(),
        next_conn_id: AtomicU64::new(1),
        devices: Mutex::new(HashMap::new()),
        tcp_relays: Mutex::new(HashMap::new()),
        udp_relays: Mutex::new(HashMap::new()),
    });

    info!(%tcp_addr, %udp_addr, "RMTDesk signaling, NAT reflector & UDP/TCP relay server started");

    // Combined UDP task: handles both STUN-like NAT reflection (RDUP) and Zero-HoL UDP Relay (RDUR)
    let udp_state = Arc::clone(&state);
    let udp_sock = Arc::clone(&udp_socket);
    tokio::spawn(async move {
        let mut buf = vec![0u8; 4096];
        loop {
            tokio::select! {
                _ = shutdown_rx_udp.changed() => break,
                res = udp_sock.recv_from(&mut buf) => {
                    match res {
                        Ok((n, src)) => {
                            let pkt = &buf[..n];
                            if let Some(UdpProbePacket::Probe { nonce }) = decode_udp_probe(pkt) {
                                let reply = encode_udp_probe(&UdpProbePacket::Observed {
                                    nonce,
                                    observed_addr: src,
                                });
                                let _ = udp_sock.send_to(&reply, src).await;
                            } else if let Some((session_id, is_host, payload)) = unwrap_udp_relay(pkt) {
                                let peer_dst = {
                                    let mut map = udp_state.udp_relays.lock().await;
                                    let entry = map.entry(session_id).or_insert_with(|| UdpRelaySession {
                                        host_addr: None,
                                        viewer_addr: None,
                                        last_active: tokio::time::Instant::now(),
                                    });
                                    entry.last_active = tokio::time::Instant::now();
                                    if is_host {
                                        entry.host_addr = Some(src);
                                        entry.viewer_addr
                                    } else {
                                        entry.viewer_addr = Some(src);
                                        entry.host_addr
                                    }
                                };
                                if let Some(dst) = peer_dst {
                                    let fwd = wrap_udp_relay(session_id, is_host, payload);
                                    let _ = udp_sock.send_to(&fwd, dst).await;
                                }
                            }
                        }
                        Err(e) => {
                            debug!("UDP socket recv error: {e}");
                        }
                    }
                }
            }
        }
    });

    // Periodic stale relay session cleanup
    let gc_state = Arc::clone(&state);
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(Duration::from_secs(15));
        loop {
            tokio::select! {
                _ = shutdown_rx_gc.changed() => break,
                _ = interval.tick() => {
                    let now = tokio::time::Instant::now();
                    {
                        let mut relays = gc_state.tcp_relays.lock().await;
                        relays.retain(|_, v| now.duration_since(v.created_at) < RELAY_WAIT_TIMEOUT);
                    }
                    {
                        let mut urelays = gc_state.udp_relays.lock().await;
                        urelays.retain(|_, v| now.duration_since(v.last_active) < UDP_RELAY_IDLE_TIMEOUT);
                    }
                }
            }
        }
    });

    // TCP accept loop (signaling + zero-knowledge TCP relay fallback)
    tokio::spawn(async move {
        loop {
            tokio::select! {
                _ = shutdown_rx_tcp.changed() => break,
                res = tcp_listener.accept() => {
                    match res {
                        Ok((stream, peer_addr)) => {
                            let _ = stream.set_nodelay(true);
                            let st = Arc::clone(&state);
                            tokio::spawn(async move {
                                handle_tcp_connection(st, stream, peer_addr).await;
                            });
                        }
                        Err(e) => {
                            warn!("TCP accept error: {e}");
                        }
                    }
                }
            }
        }
    });

    Ok(RunningServer {
        tcp_addr,
        udp_addr,
        shutdown_tx: Some(shutdown_tx),
    })
}

async fn handle_tcp_connection(
    state: Arc<ServerState>,
    mut stream: TcpStream,
    peer_addr: SocketAddr,
) {
    let first_msg: ClientToServer = match tokio::time::timeout(
        Duration::from_secs(15),
        read_signal_msg(&mut stream),
    )
    .await
    {
        Ok(Ok(m)) => m,
        _ => return,
    };

    match first_msg {
        ClientToServer::RelayBind {
            session_id,
            is_host,
        } => {
            handle_tcp_relay_bind(state, stream, session_id, is_host).await;
        }
        ClientToServer::Register {
            device_id,
            os,
            local_addrs,
            public_udp_addr,
            client_version,
            auth_token,
        } => {
            if let Some(ref required) = state.auth_token {
                if auth_token.as_deref() != Some(required.as_str()) {
                    let _ = write_signal_msg(
                        &mut stream,
                        &ServerToClient::PairError {
                            session_id: 0,
                            code: SignalingErrorCode::Unauthorized,
                            message: "服务器访问令牌校验失败".to_string(),
                        },
                    )
                    .await;
                    return;
                }
            }
            handle_signaling_session(
                state,
                stream,
                peer_addr,
                device_id,
                os,
                local_addrs,
                public_udp_addr,
                client_version,
            )
            .await;
        }
        _ => {
            debug!(%peer_addr, "unexpected first signaling message");
        }
    }
}

async fn handle_tcp_relay_bind(
    state: Arc<ServerState>,
    mut stream: TcpStream,
    session_id: u64,
    is_host: bool,
) {
    let partner = {
        let mut relays = state.tcp_relays.lock().await;
        if let Some(p) = relays.remove(&(session_id, !is_host)) {
            Some(p.stream)
        } else {
            relays.insert(
                (session_id, is_host),
                PendingTcpRelay {
                    stream,
                    created_at: tokio::time::Instant::now(),
                },
            );
            return;
        }
    };

    if let Some(mut partner_stream) = partner {
        let ready = ServerToClient::RelayReady { session_id };
        if write_signal_msg(&mut stream, &ready).await.is_err()
            || write_signal_msg(&mut partner_stream, &ready).await.is_err()
        {
            return;
        }
        debug!(session_id, "splicing encrypted TCP relay bridge");
        let _ = tokio::io::copy_bidirectional(&mut stream, &mut partner_stream).await;
        debug!(session_id, "TCP relay bridge closed");
    }
}

#[allow(clippy::too_many_arguments)]
async fn handle_signaling_session(
    state: Arc<ServerState>,
    stream: TcpStream,
    peer_addr: SocketAddr,
    device_id: DeviceId,
    os: OsKind,
    local_addrs: Vec<SocketAddr>,
    public_udp_addr: Option<SocketAddr>,
    client_version: String,
) {
    let conn_id = state.next_conn_id.fetch_add(1, Ordering::Relaxed);
    let (tx, mut rx) = mpsc::channel::<ServerToClient>(64);

    {
        let mut devices = state.devices.lock().await;
        devices.insert(
            device_id,
            RegisteredDevice {
                conn_id,
                os,
                tx: tx.clone(),
                local_addrs,
                public_udp_addr,
                observed_tcp_ip: peer_addr.ip(),
            },
        );
    }

    info!(%device_id, ?os, %peer_addr, %client_version, "device registered");

    let (mut reader, mut writer) = stream.into_split();

    if write_signal_msg(
        &mut writer,
        &ServerToClient::Registered {
            server_time_ms: now_ms(),
            observed_tcp_ip: peer_addr.ip(),
            udp_relay_port: state.udp_relay_port,
        },
    )
    .await
    .is_err()
    {
        cleanup_device(&state, device_id, conn_id).await;
        return;
    }

    let write_task = tokio::spawn(async move {
        while let Some(msg) = rx.recv().await {
            if write_signal_msg(&mut writer, &msg).await.is_err() {
                break;
            }
        }
    });

    loop {
        match tokio::time::timeout(
            Duration::from_secs(75),
            read_signal_msg::<_, ClientToServer>(&mut reader),
        )
        .await
        {
            Ok(Ok(msg)) => match msg {
                ClientToServer::Ping { ts_ms } => {
                    let _ = tx.send(ServerToClient::Pong { ts_ms }).await;
                }
                ClientToServer::UpdateEndpoints {
                    local_addrs,
                    public_udp_addr,
                } => {
                    let mut devices = state.devices.lock().await;
                    if let Some(dev) = devices.get_mut(&device_id) {
                        if dev.conn_id == conn_id {
                            dev.local_addrs = local_addrs;
                            dev.public_udp_addr = public_udp_addr;
                        }
                    }
                }
                ClientToServer::PairRequest {
                    session_id,
                    target_device_id,
                    mut viewer_endpoints,
                    transport_pref,
                } => {
                    if target_device_id == device_id {
                        let _ = tx
                            .send(ServerToClient::PairError {
                                session_id,
                                code: SignalingErrorCode::InvalidTarget,
                                message: "不能连接本机自身的设备 ID".to_string(),
                            })
                            .await;
                        continue;
                    }

                    let pair_target = {
                        let devices = state.devices.lock().await;
                        if let Some(viewer) = devices.get(&device_id) {
                            for ep in viewer.candidate_endpoints() {
                                if !viewer_endpoints.contains(&ep) {
                                    viewer_endpoints.push(ep);
                                }
                            }
                        }
                        devices
                            .get(&target_device_id)
                            .map(|host| (host.tx.clone(), host.os, host.candidate_endpoints()))
                    };

                    match pair_target {
                        Some((host_tx, host_os, host_endpoints)) => {
                            let sent = host_tx
                                .send(ServerToClient::IncomingPair {
                                    session_id,
                                    from_device_id: device_id,
                                    peer_os: os,
                                    peer_endpoints: viewer_endpoints,
                                    transport_pref,
                                })
                                .await;
                            if sent.is_ok() {
                                let _ = tx
                                    .send(ServerToClient::PairReady {
                                        session_id,
                                        target_device_id,
                                        peer_os: host_os,
                                        peer_endpoints: host_endpoints,
                                        transport_pref,
                                    })
                                    .await;
                            } else {
                                let _ = tx
                                    .send(ServerToClient::PairError {
                                        session_id,
                                        code: SignalingErrorCode::PeerOffline,
                                        message: "目标设备已离线，请确认对方在线状态".to_string(),
                                    })
                                    .await;
                            }
                        }
                        None => {
                            let _ = tx
                                .send(ServerToClient::PairError {
                                    session_id,
                                    code: SignalingErrorCode::PeerOffline,
                                    message: "未找到在线设备，请核对设备 ID 并确认对方已连接服务器"
                                        .to_string(),
                                })
                                .await;
                        }
                    }
                }
                _ => {}
            },
            _ => break,
        }
    }

    write_task.abort();
    cleanup_device(&state, device_id, conn_id).await;
    info!(%device_id, "device disconnected");
}

async fn cleanup_device(state: &ServerState, device_id: DeviceId, conn_id: u64) {
    let mut devices = state.devices.lock().await;
    if let Some(dev) = devices.get(&device_id) {
        if dev.conn_id == conn_id {
            devices.remove(&device_id);
        }
    }
}
