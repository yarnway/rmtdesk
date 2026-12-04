use std::collections::HashMap;
use std::io;
use std::net::{IpAddr, SocketAddr};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;

use rand::{rngs::OsRng, RngCore};
use rmtdesk_proto::identity::{verify_device_signature, DeviceId};
use rmtdesk_proto::signaling::{
    cloud_registration_transcript, ClientToServer, OsKind, ServerToClient, SignalingErrorCode,
    CLOUD_ALPN,
};
use subtle::ConstantTimeEq;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{mpsc, oneshot, watch, Mutex};
use tokio::task::{JoinHandle, JoinSet};
use tokio::time::Instant;
use tokio_rustls::server::TlsStream;
use tokio_rustls::TlsAcceptor;
use tracing::{debug, info, warn};

pub use super::cloud_config::CloudConfig;
use super::cloud_config::DevicePolicy;
use super::{
    read_signal_msg_limited, relay_streams, wait_shutdown, write_signal_msg, MAX_CONNS_PER_IP,
    MAX_TCP_CONNS,
};

const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);
const CLOSE_TIMEOUT: Duration = Duration::from_millis(500);
const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(2);
const MAX_UNVERIFIED: usize = 128;
const MAX_UNVERIFIED_PER_IP: usize = 16;
const MAX_CLOUD_SIGNAL: usize = 1024;
const SIGNAL_IDLE: Duration = Duration::from_secs(35);
const PAIR_TTL: Duration = Duration::from_secs(25);
const MAX_PENDING: usize = 512;
const MAX_PENDING_PER_DEVICE: usize = 8;
const MIN_PAIR_INTERVAL: Duration = Duration::from_millis(200);
type CloudStream = TlsStream<TcpStream>;

pub struct RunningCloudServer {
    pub tcp_addr: SocketAddr,
    shutdown: watch::Sender<bool>,
    task: JoinHandle<io::Result<()>>,
    state: Arc<CloudState>,
    config: CloudConfig,
}

impl RunningCloudServer {
    pub fn shutdown(&self) {
        self.shutdown.send_replace(true);
    }

    pub async fn wait(&mut self) -> io::Result<()> {
        (&mut self.task).await.map_err(io::Error::other)?
    }

    pub async fn reload_allowlist(&mut self) -> io::Result<usize> {
        let config = self.config.clone();
        let policy = tokio::task::spawn_blocking(move || config.load_policy())
            .await
            .map_err(io::Error::other)??;
        let count = policy.len();
        self.state.registry.lock().await.apply_policy(policy);
        Ok(count)
    }
}

impl Drop for RunningCloudServer {
    fn drop(&mut self) {
        self.shutdown();
    }
}

struct CloudState {
    registry: Mutex<Registry>,
    shutdown: watch::Sender<bool>,
}

#[derive(Default)]
struct Registry {
    policy: HashMap<DeviceId, DevicePolicy>,
    devices: HashMap<DeviceId, OnlineDevice>,
    pairs: HashMap<u64, PendingPair>,
    active_relays: HashMap<u64, ActiveRelay>,
    pending_by_device: HashMap<DeviceId, usize>,
    next_conn: u64,
}

impl Registry {
    fn apply_policy(&mut self, policy: HashMap<DeviceId, DevicePolicy>) {
        let previous = std::mem::take(&mut self.policy);
        let same_key = |id: DeviceId| {
            previous
                .get(&id)
                .zip(policy.get(&id))
                .is_some_and(|(old, new)| old.key == new.key)
        };
        let still_allowed =
            |viewer, host| same_key(viewer) && same_key(host) && can_pair(&policy, viewer, host);
        // Removal drops the kick sender and closes the device's signaling connection.
        self.devices.retain(|&id, _| same_key(id));
        for relay in self.active_relays.values() {
            if !still_allowed(relay.viewer, relay.host) {
                relay.revoked.send_replace(true);
            }
        }
        self.retain_pairs(|pair| still_allowed(pair.viewer.id, pair.host.id));
        self.policy = policy;
    }
    fn insert_pair(&mut self, session_id: u64, pair: PendingPair) {
        for id in [pair.viewer.id, pair.host.id] {
            *self.pending_by_device.entry(id).or_default() += 1;
        }
        self.pairs.insert(session_id, pair);
    }

    fn remove_pair(&mut self, session_id: u64) {
        if let Some(pair) = self.pairs.remove(&session_id) {
            Self::release_pair_slots(&mut self.pending_by_device, &pair);
        }
    }

    fn retain_pairs(&mut self, mut keep: impl FnMut(&PendingPair) -> bool) {
        self.pairs.retain(|_, pair| {
            let keep = keep(pair);
            if !keep {
                Self::release_pair_slots(&mut self.pending_by_device, pair);
            }
            keep
        });
    }

    fn release_pair_slots(counts: &mut HashMap<DeviceId, usize>, pair: &PendingPair) {
        for id in [pair.viewer.id, pair.host.id] {
            if let std::collections::hash_map::Entry::Occupied(mut entry) = counts.entry(id) {
                *entry.get_mut() -= 1;
                if *entry.get() == 0 {
                    entry.remove();
                }
            }
        }
    }
}

struct OnlineDevice {
    conn: u64,
    os: OsKind,
    outgoing: mpsc::Sender<ServerToClient>,
    kick: oneshot::Sender<()>,
}

struct Participant {
    id: DeviceId,
    conn: u64,
    ticket: Option<[u8; 32]>,
}

struct PendingPair {
    viewer: Participant,
    host: Participant,
    expires: Instant,
    waiting: Option<oneshot::Sender<RelayPeer>>,
}

enum RelayRendezvous {
    Wait(oneshot::Receiver<RelayPeer>, Instant),
    Join(oneshot::Sender<RelayPeer>, watch::Receiver<bool>),
}

struct ActiveRelay {
    viewer: DeviceId,
    host: DeviceId,
    revoked: watch::Sender<bool>,
}

struct RelayPeer {
    socket: RelaySocket,
    revoked: watch::Receiver<bool>,
}

struct RelaySocket {
    stream: CloudStream,
    limit: ConnectionLimit,
}

#[derive(Default)]
struct Counts {
    total: usize,
    unverified: usize,
}

#[derive(Default)]
struct Admission {
    all: Counts,
    addresses: HashMap<IpAddr, Counts>,
}

struct ConnectionLimit {
    admission: Arc<StdMutex<Admission>>,
    ip: IpAddr,
    unverified: bool,
}

impl ConnectionLimit {
    fn take(admission: &Arc<StdMutex<Admission>>, ip: IpAddr) -> Option<Self> {
        let mut limits = admission.lock().ok()?;
        if limits.all.total >= MAX_TCP_CONNS || limits.all.unverified >= MAX_UNVERIFIED {
            return None;
        }
        let counts = limits.addresses.entry(ip).or_default();
        if counts.total >= MAX_CONNS_PER_IP || counts.unverified >= MAX_UNVERIFIED_PER_IP {
            return None;
        }
        counts.total += 1;
        counts.unverified += 1;
        limits.all.total += 1;
        limits.all.unverified += 1;
        Some(Self {
            admission: Arc::clone(admission),
            ip,
            unverified: true,
        })
    }

    fn verified(&mut self) {
        let Ok(mut limits) = self.admission.lock() else {
            return;
        };
        self.unverified = false;
        limits.all.unverified -= 1;
        limits.addresses.get_mut(&self.ip).unwrap().unverified -= 1;
    }
}

impl Drop for ConnectionLimit {
    fn drop(&mut self) {
        if let Ok(mut limits) = self.admission.lock() {
            let counts = limits.addresses.get_mut(&self.ip).unwrap();
            counts.total -= 1;
            counts.unverified -= usize::from(self.unverified);
            if counts.total == 0 {
                limits.addresses.remove(&self.ip);
            }
            limits.all.total -= 1;
            limits.all.unverified -= usize::from(self.unverified);
        }
    }
}

pub async fn start_cloud_server(config: CloudConfig) -> io::Result<RunningCloudServer> {
    let (policy, tls) = config.load()?;
    let listener = TcpListener::bind(config.bind).await?;
    let tcp_addr = listener.local_addr()?;
    let (shutdown, mut stop) = watch::channel(false);
    let state = Arc::new(CloudState {
        registry: Mutex::new(Registry {
            policy,
            ..Registry::default()
        }),
        shutdown: shutdown.clone(),
    });
    let handle_state = Arc::clone(&state);
    let admission = Arc::new(StdMutex::new(Admission::default()));

    let task = tokio::spawn(async move {
        let mut connections = JoinSet::new();
        let mut cleanup = tokio::time::interval(Duration::from_secs(2));
        cleanup.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        let mut retry = Duration::from_millis(50);
        loop {
            tokio::select! {
                biased;
                _ = wait_shutdown(&mut stop) => break,
                Some(result) = connections.join_next() => {
                    if let Err(error) = result {
                        warn!(%error, "cloud connection task failed");
                    }
                }
                _ = cleanup.tick() => {
                    let now = Instant::now();
                    let mut registry = state.registry.lock().await;
                    registry.retain_pairs(|pair| pair.expires > now);
                    registry.active_relays.retain(|_, relay| !relay.revoked.is_closed());
                }
                accepted = listener.accept() => {
                    match accepted {
                        Ok((stream, peer)) => {
                            retry = Duration::from_millis(50);
                            let Some(limits) = ConnectionLimit::take(&admission, peer.ip()) else { continue; };
                            let tls = tls.clone();
                            let state = Arc::clone(&state);
                            connections.spawn(serve_cloud_socket(state, tls, stream, limits));
                        }
                        Err(error) => {
                            warn!(%error, "error accepting a cloud connection");
                            tokio::select! {
                                _ = wait_shutdown(&mut stop) => break,
                                _ = tokio::time::sleep(retry) => {}
                            }
                            retry = (retry * 2).min(Duration::from_secs(2));
                        }
                    }
                }
            }
        }
        drop(listener);
        let drained = tokio::time::timeout(SHUTDOWN_TIMEOUT, async {
            while let Some(result) = connections.join_next().await {
                if let Err(error) = result {
                    warn!(%error, "cloud connection task failed during shutdown");
                }
            }
        })
        .await;
        if drained.is_err() {
            warn!(
                remaining = connections.len(),
                "closing cloud connections after shutdown deadline"
            );
            connections.shutdown().await;
        }
        Ok(())
    });
    Ok(RunningCloudServer {
        tcp_addr,
        shutdown,
        task,
        state: handle_state,
        config,
    })
}

enum CloudRequest {
    Register(DeviceId, [u8; 32], OsKind),
    Relay(u64, [u8; 32]),
}

async fn read_cloud_msg(stream: &mut (impl AsyncReadExt + Unpin)) -> io::Result<ClientToServer> {
    read_signal_msg_limited(stream, MAX_CLOUD_SIGNAL).await
}

async fn negotiate(
    state: &CloudState,
    tls: TlsAcceptor,
    stream: TcpStream,
) -> io::Result<Option<(CloudStream, CloudRequest)>> {
    let _ = stream.set_nodelay(true);
    let mut stream = tls.accept(stream).await?;
    if stream.get_ref().1.alpn_protocol() != Some(CLOUD_ALPN) {
        return Ok(None);
    }
    let request = match read_cloud_msg(&mut stream).await? {
        ClientToServer::CloudRegister {
            public_key,
            os,
            probe_only,
        } => match authenticate(state, &mut stream, public_key, probe_only).await {
            Some(id) if !probe_only => CloudRequest::Register(id, public_key, os),
            authorization => {
                let reply = match authorization {
                    Some(_) => ServerToClient::CloudRegistered,
                    None => pair_error(
                        0,
                        SignalingErrorCode::Unauthorized,
                        "此设备尚未获得云服务授权",
                    ),
                };
                write_signal_msg(&mut stream, &reply).await?;
                close_tls(&mut stream).await;
                return Ok(None);
            }
        },
        ClientToServer::CloudRelayBind { session_id, ticket } => {
            CloudRequest::Relay(session_id, ticket)
        }
        _ => return Ok(None),
    };
    Ok(Some((stream, request)))
}

async fn serve_cloud_socket(
    state: Arc<CloudState>,
    tls: TlsAcceptor,
    stream: TcpStream,
    mut limits: ConnectionLimit,
) {
    let mut stop = state.shutdown.subscribe();
    let negotiated = tokio::select! {
        _ = wait_shutdown(&mut stop) => return,
        result = tokio::time::timeout(HANDSHAKE_TIMEOUT, negotiate(&state, tls, stream)) => result,
    };
    let Ok(Ok(Some((stream, request)))) = negotiated else {
        return;
    };
    match request {
        CloudRequest::Register(id, public_key, os) => {
            limits.verified();
            serve_registered(state, stream, id, public_key, os, stop).await;
        }
        CloudRequest::Relay(session_id, ticket) => {
            let socket = RelaySocket {
                stream,
                limit: limits,
            };
            serve_relay(state, socket, session_id, ticket, stop).await;
        }
    }
}

async fn authenticate(
    state: &CloudState,
    stream: &mut CloudStream,
    public_key: [u8; 32],
    probe_only: bool,
) -> Option<DeviceId> {
    let id = DeviceId::from_public_key(&public_key);
    let mut nonce = [0; 32];
    OsRng.fill_bytes(&mut nonce);
    write_signal_msg(stream, &ServerToClient::CloudChallenge { nonce })
        .await
        .ok()?;
    let ClientToServer::CloudProof { signature } = read_cloud_msg(stream).await.ok()? else {
        return None;
    };

    if !state
        .registry
        .lock()
        .await
        .policy
        .get(&id)
        .is_some_and(|entry| entry.key == public_key)
    {
        return None;
    }
    let signature: [u8; 64] = signature.try_into().ok()?;
    verify_device_signature(
        &id,
        &public_key,
        &cloud_registration_transcript(&public_key, &nonce, probe_only),
        &signature,
    )
    .ok()?;
    Some(id)
}

async fn serve_registered(
    state: Arc<CloudState>,
    mut stream: CloudStream,
    id: DeviceId,
    public_key: [u8; 32],
    os: OsKind,
    mut stop: watch::Receiver<bool>,
) {
    let (outgoing, mut queued) = mpsc::channel(32);
    let (kick, kicked) = oneshot::channel();
    let conn = {
        let mut registry = state.registry.lock().await;
        if !registry
            .policy
            .get(&id)
            .is_some_and(|entry| entry.key == public_key)
        {
            drop(registry);
            let _ = write_signal_msg(
                &mut stream,
                &pair_error(
                    0,
                    SignalingErrorCode::Unauthorized,
                    "此设备尚未获得云服务授权",
                ),
            )
            .await;
            close_tls(&mut stream).await;
            return;
        }
        registry.next_conn = registry.next_conn.wrapping_add(1);
        let conn = registry.next_conn;
        if let Some(previous) = registry.devices.insert(
            id,
            OnlineDevice {
                conn,
                os,
                outgoing: outgoing.clone(),
                kick,
            },
        ) {
            let _ = previous.kick.send(());
        }
        conn
    };
    let mut stream = if write_signal_msg(&mut stream, &ServerToClient::CloudRegistered)
        .await
        .is_ok()
    {
        info!(%id, "cloud device registered");
        let (mut reader, mut writer) = tokio::io::split(stream);
        let read_loop = async {
            let mut last_pair: Option<Instant> = None;
            while let Ok(Ok(msg)) =
                tokio::time::timeout(SIGNAL_IDLE, read_cloud_msg(&mut reader)).await
            {
                let reply = match msg {
                    ClientToServer::Ping { ts_ms } => ServerToClient::Pong { ts_ms },
                    ClientToServer::PairRequest {
                        session_id,
                        target_device_id,
                        ..
                    } => {
                        if last_pair.is_some_and(|last| last.elapsed() < MIN_PAIR_INTERVAL) {
                            pair_error(
                                session_id,
                                SignalingErrorCode::InvalidTarget,
                                "连接请求过于频繁，请稍后重试",
                            )
                        } else {
                            last_pair = Some(Instant::now());
                            admit_pair(&state, id, conn, target_device_id, session_id).await
                        }
                    }
                    _ => break,
                };
                if outgoing.try_send(reply).is_err() {
                    break;
                }
            }
        };
        let write_loop = async {
            while let Some(msg) = queued.recv().await {
                if write_signal_msg(&mut writer, &msg).await.is_err() {
                    break;
                }
            }
        };
        tokio::select! {
            _ = wait_shutdown(&mut stop) => {}
            _ = read_loop => {}
            _ = write_loop => {}
            _ = kicked => {}
        }
        reader.unsplit(writer)
    } else {
        stream
    };

    let mut registry = state.registry.lock().await;
    if registry
        .devices
        .get(&id)
        .is_some_and(|device| device.conn == conn)
    {
        registry.devices.remove(&id);
    }
    registry.retain_pairs(|pair| {
        (pair.viewer.id != id || pair.viewer.conn != conn)
            && (pair.host.id != id || pair.host.conn != conn)
    });
    drop(registry);
    close_tls(&mut stream).await;
}

async fn admit_pair(
    state: &CloudState,
    viewer: DeviceId,
    conn: u64,
    host: DeviceId,
    session_id: u64,
) -> ServerToClient {
    let offline = || {
        pair_error(
            session_id,
            SignalingErrorCode::PeerOffline,
            "未找到在线设备",
        )
    };
    let mut viewer_ticket = [0; 32];
    let mut host_ticket = [0; 32];
    OsRng.fill_bytes(&mut viewer_ticket);
    OsRng.fill_bytes(&mut host_ticket);
    let mut registry = state.registry.lock().await;
    if !registry
        .devices
        .get(&viewer)
        .is_some_and(|device| device.conn == conn)
    {
        return offline();
    }
    if registry
        .policy
        .get(&viewer)
        .is_some_and(|device| !device.can_connect)
    {
        return pair_error(
            session_id,
            SignalingErrorCode::Unauthorized,
            "本机未获云端发起连接权限",
        );
    }
    if !can_pair(&registry.policy, viewer, host) {
        return offline();
    }
    let Some(host_online) = registry.devices.get(&host) else {
        return offline();
    };
    let viewer_os = registry.devices[&viewer].os;
    let host_os = host_online.os;
    let host_conn = host_online.conn;
    let incoming = host_online.outgoing.clone();
    if session_id == 0
        || registry.pairs.contains_key(&session_id)
        || registry
            .active_relays
            .get(&session_id)
            .is_some_and(|relay| !relay.revoked.is_closed())
        || registry.pairs.len() >= MAX_PENDING
        || [viewer, host].into_iter().any(|id| {
            registry.pending_by_device.get(&id).copied().unwrap_or(0) >= MAX_PENDING_PER_DEVICE
        })
    {
        return pair_error(
            session_id,
            SignalingErrorCode::InvalidTarget,
            "共用服务繁忙，请稍后重试",
        );
    }

    if incoming
        .try_send(ServerToClient::CloudIncomingPair {
            session_id,
            from_device_id: viewer,
            peer_os: viewer_os,
            ticket: host_ticket,
        })
        .is_err()
    {
        return offline();
    }
    registry.insert_pair(
        session_id,
        PendingPair {
            viewer: Participant {
                id: viewer,
                conn,
                ticket: Some(viewer_ticket),
            },
            host: Participant {
                id: host,
                conn: host_conn,
                ticket: Some(host_ticket),
            },
            expires: Instant::now() + PAIR_TTL,
            waiting: None,
        },
    );
    ServerToClient::CloudPairReady {
        session_id,
        target_device_id: host,
        peer_os: host_os,
        ticket: viewer_ticket,
    }
}

fn can_pair(policy: &HashMap<DeviceId, DevicePolicy>, viewer: DeviceId, host: DeviceId) -> bool {
    viewer != host
        && policy
            .get(&viewer)
            .zip(policy.get(&host))
            .is_some_and(|(viewer, host)| {
                viewer.can_connect && host.can_share && viewer.group == host.group
            })
}

async fn redeem_ticket(
    state: &CloudState,
    session_id: u64,
    ticket: &[u8; 32],
) -> Option<RelayRendezvous> {
    let mut registry = state.registry.lock().await;
    let pair = registry.pairs.get(&session_id)?;
    if pair.expires <= Instant::now()
        || [&pair.viewer, &pair.host].into_iter().any(|party| {
            !registry
                .devices
                .get(&party.id)
                .is_some_and(|device| device.conn == party.conn)
        })
    {
        registry.remove_pair(session_id);
        return None;
    }
    let pair = registry.pairs.get_mut(&session_id)?;
    let party = [&mut pair.viewer, &mut pair.host]
        .into_iter()
        .find(|party| {
            party
                .ticket
                .as_ref()
                .is_some_and(|expected| bool::from(expected.ct_eq(ticket)))
        })?;
    party.ticket.take();
    if let Some(waiting) = pair.waiting.take() {
        let (revoked, monitor) = watch::channel(false);
        let relay = ActiveRelay {
            viewer: pair.viewer.id,
            host: pair.host.id,
            revoked,
        };
        registry.remove_pair(session_id);
        registry.active_relays.insert(session_id, relay);
        Some(RelayRendezvous::Join(waiting, monitor))
    } else {
        let (sender, receiver) = oneshot::channel();
        pair.waiting = Some(sender);
        Some(RelayRendezvous::Wait(receiver, pair.expires))
    }
}

async fn serve_relay(
    state: Arc<CloudState>,
    mut socket: RelaySocket,
    session_id: u64,
    ticket: [u8; 32],
    mut stop: watch::Receiver<bool>,
) {
    match redeem_ticket(&state, session_id, &ticket).await {
        Some(RelayRendezvous::Join(waiting, revoked)) => {
            socket.limit.verified();
            if let Err(mut abandoned) = waiting.send(RelayPeer { socket, revoked }) {
                close_tls(&mut abandoned.socket.stream).await;
            }
        }
        Some(RelayRendezvous::Wait(peer, expires)) => {
            socket.limit.verified();
            let mut early_data = [0u8; 1];
            let other = tokio::select! {
                biased;
                _ = wait_shutdown(&mut stop) => None,
                result = peer => result.ok(),
                _ = tokio::time::sleep_until(expires) => None,
                _ = socket.stream.read(&mut early_data) => None,
            };
            if let Some(RelayPeer {
                socket: mut other,
                mut revoked,
            }) = other
            {
                tokio::select! {
                    biased;
                    _ = wait_shutdown(&mut revoked) => {
                        debug!(session_id, "cloud relay authorization revoked");
                    }
                    _ = async {
                        let ready = ServerToClient::RelayReady { session_id };
                        let acknowledgements = tokio::try_join!(
                            write_signal_msg(&mut socket.stream, &ready),
                            write_signal_msg(&mut other.stream, &ready)
                        );
                        if acknowledgements.is_ok() {
                            debug!(session_id, "starting authorized cloud TCP relay");
                            relay_streams(&mut socket.stream, &mut other.stream, stop).await;
                        }
                    } => {}
                }
                tokio::join!(close_tls(&mut socket.stream), close_tls(&mut other.stream));
            } else {
                let mut registry = state.registry.lock().await;
                // The dropped receiver identifies an abandoned wait even if this session ID was reused.
                if registry
                    .pairs
                    .get(&session_id)
                    .and_then(|pair| pair.waiting.as_ref())
                    .is_some_and(|waiter| waiter.is_closed())
                {
                    registry.remove_pair(session_id);
                }
                drop(registry);
                close_tls(&mut socket.stream).await;
            }
        }
        None => {
            let _ = write_signal_msg(
                &mut socket.stream,
                &pair_error(
                    session_id,
                    SignalingErrorCode::Unauthorized,
                    "云端中继授权无效或已过期",
                ),
            )
            .await;
            close_tls(&mut socket.stream).await;
        }
    }
}

async fn close_tls(stream: &mut CloudStream) {
    let _ = tokio::time::timeout(CLOSE_TIMEOUT, stream.shutdown()).await;
}

fn pair_error(session_id: u64, code: SignalingErrorCode, message: &str) -> ServerToClient {
    ServerToClient::PairError {
        session_id,
        code,
        message: message.into(),
    }
}
