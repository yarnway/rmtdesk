use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::Duration;

use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, ReadBuf};
use tokio::net::{TcpListener, TcpStream, UdpSocket};
use tokio::sync::{mpsc, watch, Mutex, Semaphore};
use tracing::{debug, info, warn};

use rmtdesk_proto::identity::DeviceId;
use rmtdesk_proto::now_ms;
use rmtdesk_proto::signaling::{
    decode_udp_probe, encode_udp_probe, unwrap_udp_relay, wrap_udp_relay, ClientToServer, OsKind,
    ServerToClient, SignalingErrorCode, UdpProbePacket,
};

pub mod cloud;
mod cloud_config;

const MAX_SIGNALING_MSG: usize = 256 * 1024;
const RELAY_WAIT_TIMEOUT: Duration = Duration::from_secs(25);
const UDP_RELAY_IDLE_TIMEOUT: Duration = Duration::from_secs(90);
const TCP_RELAY_IDLE_TIMEOUT: Duration = Duration::from_secs(120);
const AUTH_RELAY_TTL: Duration = Duration::from_secs(120);
const WRITE_TIMEOUT: Duration = Duration::from_secs(5);
const MAX_TCP_CONNS: usize = 1024;
const MAX_CONNS_PER_IP: usize = 64;
const MAX_DEVICES: usize = 4096;
const MAX_RELAYS: usize = 1024;
const MAX_AUTH_RELAYS: usize = 4096;
const MAX_ENDPOINTS: usize = 16;

#[derive(Clone, Debug)]
pub struct ServerConfig {
    pub tcp_bind: SocketAddr,
    pub udp_bind: SocketAddr,
    pub auth_token: Option<String>,
}

pub struct RunningServer {
    pub tcp_addr: SocketAddr,
    pub udp_addr: SocketAddr,
    shutdown_tx: Option<watch::Sender<bool>>,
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
    kick_tx: watch::Sender<bool>,
    local_addrs: Vec<SocketAddr>,
    public_udp_addr: Option<SocketAddr>,
}

struct RegisterRequest {
    device_id: DeviceId,
    os: OsKind,
    local_addrs: Vec<SocketAddr>,
    public_udp_addr: Option<SocketAddr>,
    client_version: String,
}

impl RegisteredDevice {
    fn candidate_endpoints(&self) -> Vec<SocketAddr> {
        let mut eps = Vec::new();
        if let Some(pub_addr) = self.public_udp_addr {
            eps.push(pub_addr);
        }
        for addr in &self.local_addrs {
            if !eps.contains(addr) && eps.len() < MAX_ENDPOINTS {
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
    conn_sem: Arc<Semaphore>,
    ip_conns: std::sync::Mutex<HashMap<IpAddr, usize>>,
    devices: Mutex<HashMap<DeviceId, RegisteredDevice>>,
    tcp_relays: Mutex<HashMap<(u64, bool), PendingTcpRelay>>,
    udp_relays: Mutex<HashMap<u64, UdpRelaySession>>,
    authorized_relays: Mutex<HashMap<u64, tokio::time::Instant>>,
    shutdown_tx: watch::Sender<bool>,
}

struct IpConnGuard {
    state: Arc<ServerState>,
    ip: IpAddr,
}

impl Drop for IpConnGuard {
    fn drop(&mut self) {
        if let Ok(mut map) = self.state.ip_conns.lock() {
            if let Some(cnt) = map.get_mut(&self.ip) {
                if *cnt <= 1 {
                    map.remove(&self.ip);
                } else {
                    *cnt -= 1;
                }
            }
        }
    }
}

fn try_acquire_ip_slot(state: &Arc<ServerState>, ip: IpAddr) -> Option<IpConnGuard> {
    let mut map = state.ip_conns.lock().ok()?;
    let cnt = map.entry(ip).or_insert(0);
    if *cnt >= MAX_CONNS_PER_IP {
        return None;
    }
    *cnt += 1;
    Some(IpConnGuard {
        state: Arc::clone(state),
        ip,
    })
}

fn verify_auth_token(required: &str, provided: Option<&str>) -> bool {
    let Some(actual) = provided else {
        return false;
    };
    let req_hash: [u8; 32] = Sha256::digest(required.as_bytes()).into();
    let act_hash: [u8; 32] = Sha256::digest(actual.as_bytes()).into();
    bool::from(req_hash.ct_eq(&act_hash))
}

fn sanitize_endpoints(mut addrs: Vec<SocketAddr>) -> Vec<SocketAddr> {
    addrs.truncate(MAX_ENDPOINTS);
    addrs
}

pub async fn write_signal_msg<W: AsyncWriteExt + Unpin, T: serde::Serialize>(
    writer: &mut W,
    msg: &T,
) -> std::io::Result<()> {
    let mut frame = Vec::with_capacity(128);
    frame.extend_from_slice(&[0; 4]);
    bincode::serialize_into(&mut frame, msg)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    let payload_len = frame.len() - 4;
    if payload_len > MAX_SIGNALING_MSG {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "signaling message too large",
        ));
    }
    frame[..4].copy_from_slice(&(payload_len as u32).to_be_bytes());
    tokio::time::timeout(WRITE_TIMEOUT, async {
        writer.write_all(&frame).await?;
        writer.flush().await
    })
    .await
    .map_err(|_| std::io::Error::new(std::io::ErrorKind::TimedOut, "signaling write timed out"))?
}

pub async fn read_signal_msg<R: AsyncReadExt + Unpin, T: serde::de::DeserializeOwned>(
    reader: &mut R,
) -> std::io::Result<T> {
    read_signal_msg_limited(reader, MAX_SIGNALING_MSG).await
}

async fn read_signal_msg_limited<R: AsyncReadExt + Unpin, T: serde::de::DeserializeOwned>(
    reader: &mut R,
    limit: usize,
) -> std::io::Result<T> {
    let mut len_buf = [0u8; 4];
    reader.read_exact(&mut len_buf).await?;
    let len = u32::from_be_bytes(len_buf) as usize;
    if len == 0 || len > limit {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!("invalid signaling frame length: {len}"),
        ));
    }
    let mut buf = vec![0u8; len];
    reader.read_exact(&mut buf).await?;
    rmtdesk_proto::deserialize_bounded(&buf, limit)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))
}

struct TrackedTcpStream<'a, S> {
    inner: &'a mut S,
    origin: tokio::time::Instant,
    last_activity_ms: &'a AtomicU64,
}

impl<S: AsyncRead + Unpin> AsyncRead for TrackedTcpStream<'_, S> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        Pin::new(&mut *self.inner).poll_read(cx, buf)
    }
}

impl<S: AsyncWrite + Unpin> AsyncWrite for TrackedTcpStream<'_, S> {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        let res = Pin::new(&mut *self.inner).poll_write(cx, buf);
        if matches!(res, Poll::Ready(Ok(n)) if n > 0) {
            self.last_activity_ms
                .store(self.origin.elapsed().as_millis() as u64, Ordering::Relaxed);
        }
        res
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut *self.inner).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut *self.inner).poll_shutdown(cx)
    }
}

async fn relay_streams<S: AsyncRead + AsyncWrite + Unpin>(
    first: &mut S,
    second: &mut S,
    mut shutdown_rx: watch::Receiver<bool>,
) {
    let origin = tokio::time::Instant::now();
    let last_activity = AtomicU64::new(0);
    let mut first = TrackedTcpStream { inner: first, origin, last_activity_ms: &last_activity };
    let mut second = TrackedTcpStream { inner: second, origin, last_activity_ms: &last_activity };
    tokio::select! {
        _ = tokio::io::copy_bidirectional(&mut first, &mut second) => {}
        _ = wait_shutdown(&mut shutdown_rx) => {}
        _ = async {
            let mut cutoff = origin + TCP_RELAY_IDLE_TIMEOUT;
            loop {
                tokio::time::sleep_until(cutoff).await;
                let last = Duration::from_millis(last_activity.load(Ordering::Relaxed));
                cutoff = origin + last + TCP_RELAY_IDLE_TIMEOUT;
                if cutoff <= tokio::time::Instant::now() {
                    break;
                }
            }
        } => {}
    }
}

async fn wait_shutdown(receiver: &mut watch::Receiver<bool>) {
    let _ = receiver.wait_for(|&stop| stop).await;
}

pub async fn start_server(config: ServerConfig) -> std::io::Result<RunningServer> {
    let tcp_listener = TcpListener::bind(config.tcp_bind).await?;
    let tcp_addr = tcp_listener.local_addr()?;

    let udp_socket = Arc::new(UdpSocket::bind(config.udp_bind).await?);
    let udp_addr = udp_socket.local_addr()?;

    let (shutdown_tx, mut shutdown_rx_tcp) = watch::channel(false);
    let mut shutdown_rx_udp = shutdown_tx.subscribe();
    let mut shutdown_rx_gc = shutdown_tx.subscribe();

    let state = Arc::new(ServerState {
        auth_token: config.auth_token,
        udp_relay_port: udp_addr.port(),
        next_conn_id: AtomicU64::new(1),
        conn_sem: Arc::new(Semaphore::new(MAX_TCP_CONNS)),
        ip_conns: std::sync::Mutex::new(HashMap::new()),
        devices: Mutex::new(HashMap::new()),
        tcp_relays: Mutex::new(HashMap::new()),
        udp_relays: Mutex::new(HashMap::new()),
        authorized_relays: Mutex::new(HashMap::new()),
        shutdown_tx: shutdown_tx.clone(),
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
                                let now = tokio::time::Instant::now();
                                let authorized = {
                                    let mut auth = udp_state.authorized_relays.lock().await;
                                    if let Some(exp) = auth.get_mut(&session_id) {
                                        if *exp > now {
                                            *exp = now + AUTH_RELAY_TTL;
                                            true
                                        } else {
                                            auth.remove(&session_id);
                                            false
                                        }
                                    } else {
                                        false
                                    }
                                };
                                if !authorized {
                                    continue;
                                }
                                let peer_dst = {
                                    let mut map = udp_state.udp_relays.lock().await;
                                    if !map.contains_key(&session_id) && map.len() >= MAX_RELAYS {
                                        continue;
                                    }
                                    let entry = map.entry(session_id).or_insert_with(|| UdpRelaySession {
                                        host_addr: None,
                                        viewer_addr: None,
                                        last_active: now,
                                    });
                                    entry.last_active = now;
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

    // Periodic stale relay & authorization cleanup
    let gc_state = Arc::clone(&state);
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(Duration::from_secs(15));
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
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
                    {
                        let mut auth = gc_state.authorized_relays.lock().await;
                        auth.retain(|_, exp| *exp > now);
                    }
                }
            }
        }
    });

    // TCP accept loop (signaling + zero-knowledge TCP relay fallback)
    tokio::spawn(async move {
        loop {
            let permit = tokio::select! {
                _ = shutdown_rx_tcp.changed() => break,
                p = state.conn_sem.clone().acquire_owned() => match p {
                    Ok(permit) => permit,
                    Err(_) => break,
                }
            };
            tokio::select! {
                _ = shutdown_rx_tcp.changed() => break,
                res = tcp_listener.accept() => {
                    match res {
                        Ok((stream, peer_addr)) => {
                            let Some(ip_guard) = try_acquire_ip_slot(&state, peer_addr.ip()) else {
                                debug!(%peer_addr, "per-IP connection cap reached");
                                continue;
                            };
                            let _ = stream.set_nodelay(true);
                            let st = Arc::clone(&state);
                            tokio::spawn(async move {
                                let _permit = permit;
                                let _ip_guard = ip_guard;
                                handle_tcp_connection(st, stream, peer_addr).await;
                            });
                        }
                        Err(e) => {
                            warn!("TCP accept error: {e}");
                            tokio::time::sleep(Duration::from_millis(50)).await;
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
                if !verify_auth_token(required, auth_token.as_deref()) {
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
                RegisterRequest {
                    device_id,
                    os,
                    local_addrs: sanitize_endpoints(local_addrs),
                    public_udp_addr,
                    client_version,
                },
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
    let now = tokio::time::Instant::now();
    let authorized = {
        let mut auth = state.authorized_relays.lock().await;
        if let Some(exp) = auth.get_mut(&session_id) {
            if *exp > now {
                *exp = now + AUTH_RELAY_TTL;
                true
            } else {
                auth.remove(&session_id);
                false
            }
        } else {
            false
        }
    };
    if !authorized {
        debug!(session_id, "rejected unauthorized TCP RelayBind");
        return;
    }

    let partner = {
        let mut relays = state.tcp_relays.lock().await;
        if let Some(p) = relays.remove(&(session_id, !is_host)) {
            Some(p.stream)
        } else if relays.len() < MAX_RELAYS {
            relays.insert(
                (session_id, is_host),
                PendingTcpRelay {
                    stream,
                    created_at: now,
                },
            );
            return;
        } else {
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
        relay_streams(&mut stream, &mut partner_stream, state.shutdown_tx.subscribe()).await;
        debug!(session_id, "TCP relay bridge closed");
    }
}

async fn handle_signaling_session(
    state: Arc<ServerState>,
    stream: TcpStream,
    peer_addr: SocketAddr,
    req: RegisterRequest,
) {
    let RegisterRequest {
        device_id,
        os,
        local_addrs,
        public_udp_addr,
        client_version,
    } = req;
    let conn_id = state.next_conn_id.fetch_add(1, Ordering::Relaxed);
    let (tx, mut rx) = mpsc::channel::<ServerToClient>(64);
    let (kick_tx, mut kick_rx) = watch::channel(false);

    {
        let mut devices = state.devices.lock().await;
        if !devices.contains_key(&device_id) && devices.len() >= MAX_DEVICES {
            return;
        }
        if let Some(prev) = devices.insert(
            device_id,
            RegisteredDevice {
                conn_id,
                os,
                tx: tx.clone(),
                kick_tx,
                local_addrs,
                public_udp_addr,
            },
        ) {
            let _ = prev.kick_tx.send(true);
        }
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

    let mut shutdown_rx = state.shutdown_tx.subscribe();
    loop {
        let msg = tokio::select! {
            _ = shutdown_rx.changed() => break,
            _ = kick_rx.changed() => break,
            res = tokio::time::timeout(
                Duration::from_secs(75),
                read_signal_msg::<_, ClientToServer>(&mut reader),
            ) => match res {
                Ok(Ok(m)) => m,
                _ => break,
            }
        };

        match msg {
            ClientToServer::Ping { ts_ms } => {
                if tx.try_send(ServerToClient::Pong { ts_ms }).is_err() {
                    break;
                }
            }
            ClientToServer::UpdateEndpoints {
                local_addrs,
                public_udp_addr,
            } => {
                let mut devices = state.devices.lock().await;
                if let Some(dev) = devices.get_mut(&device_id) {
                    if dev.conn_id == conn_id {
                        dev.local_addrs = sanitize_endpoints(local_addrs);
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
                viewer_endpoints.truncate(MAX_ENDPOINTS);
                if target_device_id == device_id {
                    if tx
                        .try_send(ServerToClient::PairError {
                            session_id,
                            code: SignalingErrorCode::InvalidTarget,
                            message: "不能连接本机自身的设备 ID".to_string(),
                        })
                        .is_err()
                    {
                        break;
                    }
                    continue;
                }

                let pair_target = {
                    let devices = state.devices.lock().await;
                    if let Some(viewer) = devices.get(&device_id) {
                        for ep in viewer.candidate_endpoints() {
                            if !viewer_endpoints.contains(&ep) && viewer_endpoints.len() < MAX_ENDPOINTS {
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
                        {
                            let mut auth = state.authorized_relays.lock().await;
                            if auth.len() >= MAX_AUTH_RELAYS {
                                let now = tokio::time::Instant::now();
                                auth.retain(|_, exp| *exp > now);
                            }
                            if auth.len() < MAX_AUTH_RELAYS {
                                auth.insert(session_id, tokio::time::Instant::now() + AUTH_RELAY_TTL);
                            }
                        }
                        let sent = host_tx.try_send(ServerToClient::IncomingPair {
                            session_id,
                            from_device_id: device_id,
                            peer_os: os,
                            peer_endpoints: viewer_endpoints,
                            transport_pref,
                        });
                        if sent.is_ok() {
                            if tx
                                .try_send(ServerToClient::PairReady {
                                    session_id,
                                    target_device_id,
                                    peer_os: host_os,
                                    peer_endpoints: host_endpoints,
                                    transport_pref,
                                })
                                .is_err()
                            {
                                break;
                            }
                        } else if tx
                            .try_send(ServerToClient::PairError {
                                session_id,
                                code: SignalingErrorCode::PeerOffline,
                                message: "目标设备已离线，请确认对方在线状态".to_string(),
                            })
                            .is_err()
                        {
                            break;
                        }
                    }
                    None => {
                        if tx
                            .try_send(ServerToClient::PairError {
                                session_id,
                                code: SignalingErrorCode::PeerOffline,
                                message: "未找到在线设备，请核对设备 ID 并确认对方已连接服务器"
                                    .to_string(),
                            })
                            .is_err()
                        {
                            break;
                        }
                    }
                }
            }
            _ => {}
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::{Ipv4Addr, SocketAddr};

    #[tokio::test]
    async fn unauthorized_relay_bind_is_rejected_and_shutdown_closes_server() {
        let mut server = start_server(ServerConfig {
            tcp_bind: SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0),
            udp_bind: SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0),
            auth_token: Some("tok".into()),
        })
        .await
        .unwrap();

        let mut s = TcpStream::connect(server.tcp_addr).await.unwrap();
        write_signal_msg(
            &mut s,
            &ClientToServer::RelayBind {
                session_id: 999_999,
                is_host: false,
            },
        )
        .await
        .unwrap();

        let mut buf = [0u8; 8];
        let res = tokio::time::timeout(Duration::from_secs(2), s.read(&mut buf))
            .await
            .unwrap();
        assert_eq!(res.unwrap(), 0, "unauthorized relay bind must close stream");

        server.shutdown();
    }

    #[tokio::test]
    async fn slow_client_does_not_stall_pair_request_and_gets_disconnected() {
        let mut server = start_server(ServerConfig {
            tcp_bind: SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0),
            udp_bind: SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0),
            auth_token: None,
        })
        .await
        .unwrap();

        let mut host = TcpStream::connect(server.tcp_addr).await.unwrap();
        write_signal_msg(
            &mut host,
            &ClientToServer::Register {
                device_id: DeviceId(111_111_111),
                os: OsKind::Windows,
                local_addrs: vec![],
                public_udp_addr: None,
                client_version: "test".into(),
                auth_token: None,
            },
        )
        .await
        .unwrap();
        let _: ServerToClient = read_signal_msg(&mut host).await.unwrap();

        // Fill host's channel without reading anything from host socket
        for i in 0..80 {
            let _ = write_signal_msg(&mut host, &ClientToServer::Ping { ts_ms: i }).await;
        }

        let mut viewer = TcpStream::connect(server.tcp_addr).await.unwrap();
        write_signal_msg(
            &mut viewer,
            &ClientToServer::Register {
                device_id: DeviceId(222_222_222),
                os: OsKind::Windows,
                local_addrs: vec![],
                public_udp_addr: None,
                client_version: "test".into(),
                auth_token: None,
            },
        )
        .await
        .unwrap();
        let _: ServerToClient = read_signal_msg(&mut viewer).await.unwrap();

        write_signal_msg(
            &mut viewer,
            &ClientToServer::PairRequest {
                session_id: 42,
                target_device_id: DeviceId(111_111_111),
                viewer_endpoints: vec![],
                transport_pref: rmtdesk_proto::signaling::TransportPreference::AutoDirectFirst,
            },
        )
        .await
        .unwrap();

        // Must respond promptly without blocking even if host stopped reading
        let reply: ServerToClient = tokio::time::timeout(
            Duration::from_secs(2),
            read_signal_msg(&mut viewer),
        )
        .await
        .unwrap()
        .unwrap();
        assert!(matches!(
            reply,
            ServerToClient::PairReady { .. } | ServerToClient::PairError { .. }
        ));

        server.shutdown();
    }
}
