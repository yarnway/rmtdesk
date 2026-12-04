use std::io;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;

use rand::{rngs::OsRng, RngCore};
use rmtdesk_proto::identity::{verify_device_signature, DeviceId};
use rmtdesk_proto::signaling::{
    cloud_registration_transcript, ClientToServer, OsKind, ServerToClient, SignalingErrorCode,
    CLOUD_ALPN, MAX_CLOUD_SIGNALING_MSG,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{mpsc, oneshot, watch, Mutex};
use tokio::task::{JoinHandle, JoinSet};
use tokio::time::Instant;
use tokio_rustls::server::TlsStream;
use tokio_rustls::TlsAcceptor;
use tracing::{info, warn};

pub use super::cloud_config::CloudConfig;
use super::cloud_config::DevicePolicy;

mod admission;
mod registry;
mod relay;

use super::{read_signal_msg_limited, relay_streams, wait_shutdown, write_signal_msg};
use admission::{Admission, ConnectionLimit};
use registry::Registry;
use relay::{serve_relay, RelaySocket};

const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);
const CLOSE_TIMEOUT: Duration = Duration::from_millis(500);
const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(2);
const SIGNAL_IDLE: Duration = Duration::from_secs(35);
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
    registry: Mutex<Registry<RelaySocket>>,
    shutdown: watch::Sender<bool>,
}

pub async fn start_cloud_server(config: CloudConfig) -> io::Result<RunningCloudServer> {
    let startup_config = config.clone();
    let (policy, tls) = tokio::task::spawn_blocking(move || startup_config.load())
        .await
        .map_err(io::Error::other)??;
    let listener = TcpListener::bind(config.bind).await?;
    let tcp_addr = listener.local_addr()?;
    let (shutdown, mut stop) = watch::channel(false);
    let state = Arc::new(CloudState {
        registry: Mutex::new(Registry::new(policy)),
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
                    state.registry.lock().await.reap(Instant::now());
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
    read_signal_msg_limited(stream, MAX_CLOUD_SIGNALING_MSG).await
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

    if !state.registry.lock().await.allows_key(id, &public_key) {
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
    let registration =
        state
            .registry
            .lock()
            .await
            .register(id, &public_key, os, outgoing.clone(), kick);
    let Some(registration) = registration else {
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
                            state.registry.lock().await.request_pair(
                                registration,
                                target_device_id,
                                session_id,
                            )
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

    state.registry.lock().await.unregister(registration);
    close_tls(&mut stream).await;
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
