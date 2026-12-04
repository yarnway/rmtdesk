use std::net::{IpAddr, SocketAddr};

use serde::{Deserialize, Serialize};

use crate::identity::DeviceId;

pub const DEFAULT_SERVER_PORT: u16 = 21116;
pub const CLOUD_SERVER_PORT: u16 = 443;
pub const CLOUD_ALPN: &[u8] = b"rmtdesk-cloud/1";
pub const MAX_CLOUD_SIGNALING_MSG: usize = 1024;

/// Domain separation prevents a cloud registration challenge from being reused as a session signature.
pub fn cloud_registration_transcript(
    public_key: &[u8; 32],
    challenge: &[u8; 32],
    probe_only: bool,
) -> Vec<u8> {
    let mut transcript = b"RMTDesk cloud registration v1\0".to_vec();
    transcript.extend_from_slice(public_key);
    transcript.extend_from_slice(challenge);
    transcript.push(u8::from(probe_only));
    transcript
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum OsKind {
    Windows,
    MacOS,
    Linux,
}

impl OsKind {
    pub fn current() -> Self {
        #[cfg(target_os = "windows")]
        {
            Self::Windows
        }
        #[cfg(target_os = "macos")]
        {
            Self::MacOS
        }
        #[cfg(all(not(target_os = "windows"), not(target_os = "macos")))]
        {
            Self::Linux
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            OsKind::Windows => "Windows",
            OsKind::MacOS => "macOS",
            OsKind::Linux => "Linux",
        }
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum TransportPreference {
    /// Tier-1 Direct UDP P2P -> Tier-2 UDP Relay -> Tier-3 TCP Relay
    #[default]
    AutoDirectFirst,
    /// Skip P2P punch, use zero-HoL UDP Relay -> TCP Relay
    UdpRelayFirst,
    /// Force TCP Relay directly (for strict corporate firewalls)
    TcpRelayOnly,
}

impl TransportPreference {
    pub fn label_zh(self) -> &'static str {
        match self {
            Self::AutoDirectFirst => "智能优选（P2P 直连优先，自动降级中继）",
            Self::UdpRelayFirst => "低延迟中继（UDP 中继优先）",
            Self::TcpRelayOnly => "兼容模式（强制 TCP 中继穿透）",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ActiveTransportKind {
    DirectUdpP2p,
    UdpRelay,
    TcpRelay,
}

impl ActiveTransportKind {
    pub fn label_zh(self) -> &'static str {
        match self {
            Self::DirectUdpP2p => "直连 P2P (UDP)",
            Self::UdpRelay => "中继 (UDP 无队头阻塞)",
            Self::TcpRelay => "中继 (TCP 保底)",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SignalingErrorCode {
    PeerOffline,
    InvalidTarget,
    Unauthorized,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum ClientToServer {
    Register {
        device_id: DeviceId,
        os: OsKind,
        local_addrs: Vec<SocketAddr>,
        public_udp_addr: Option<SocketAddr>,
        client_version: String,
        auth_token: Option<String>,
    },
    UpdateEndpoints {
        local_addrs: Vec<SocketAddr>,
        public_udp_addr: Option<SocketAddr>,
    },
    PairRequest {
        session_id: u64,
        target_device_id: DeviceId,
        viewer_endpoints: Vec<SocketAddr>,
        transport_pref: TransportPreference,
    },
    RelayBind {
        session_id: u64,
        is_host: bool,
    },
    Ping {
        ts_ms: u64,
    },
    CloudRegister {
        public_key: [u8; 32],
        os: OsKind,
        probe_only: bool,
    },
    CloudProof {
        signature: Vec<u8>,
    },
    CloudRelayBind {
        session_id: u64,
        ticket: [u8; 32],
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum ServerToClient {
    Registered {
        server_time_ms: u64,
        observed_tcp_ip: IpAddr,
        udp_relay_port: u16,
    },
    IncomingPair {
        session_id: u64,
        from_device_id: DeviceId,
        peer_os: OsKind,
        peer_endpoints: Vec<SocketAddr>,
        transport_pref: TransportPreference,
    },
    PairReady {
        session_id: u64,
        target_device_id: DeviceId,
        peer_os: OsKind,
        peer_endpoints: Vec<SocketAddr>,
        transport_pref: TransportPreference,
    },
    PairError {
        session_id: u64,
        code: SignalingErrorCode,
        message: String,
    },
    RelayReady {
        session_id: u64,
    },
    Pong {
        ts_ms: u64,
    },
    CloudChallenge {
        nonce: [u8; 32],
    },
    CloudRegistered,
    CloudIncomingPair {
        session_id: u64,
        from_device_id: DeviceId,
        peer_os: OsKind,
        ticket: [u8; 32],
    },
    CloudPairReady {
        session_id: u64,
        target_device_id: DeviceId,
        peer_os: OsKind,
        ticket: [u8; 32],
    },
}

/// Lightweight UDP NAT reflection packets exchanged with the server's UDP socket.
pub const UDP_PROBE_MAGIC: &[u8; 4] = b"RDUP";

/// Zero-HoL UDP Relay envelope: `[RDUR: 4][session_id: u64 LE][role: u8 (1=host, 0=viewer)][opaque payload]`.
/// Server never decrypts the payload; it only routes datagrams between `(session_id, 0)` and `(session_id, 1)`.
pub const UDP_RELAY_MAGIC: &[u8; 4] = b"RDUR";
pub const UDP_RELAY_HEADER_LEN: usize = 4 + 8 + 1;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum UdpProbePacket {
    Probe { nonce: u64 },
    Observed { nonce: u64, observed_addr: SocketAddr },
}

pub fn encode_udp_probe(pkt: &UdpProbePacket) -> Vec<u8> {
    let body = bincode::serialize(pkt).expect("serialize udp probe");
    let mut out = Vec::with_capacity(4 + body.len());
    out.extend_from_slice(UDP_PROBE_MAGIC);
    out.extend_from_slice(&body);
    out
}

pub fn decode_udp_probe(buf: &[u8]) -> Option<UdpProbePacket> {
    if buf.len() <= 4 || &buf[..4] != UDP_PROBE_MAGIC {
        return None;
    }
    crate::deserialize_bounded(&buf[4..], 256).ok()
}

pub fn wrap_udp_relay(session_id: u64, is_host: bool, payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(UDP_RELAY_HEADER_LEN + payload.len());
    out.extend_from_slice(UDP_RELAY_MAGIC);
    out.extend_from_slice(&session_id.to_le_bytes());
    out.push(if is_host { 1 } else { 0 });
    out.extend_from_slice(payload);
    out
}

pub fn unwrap_udp_relay(buf: &[u8]) -> Option<(u64, bool, &[u8])> {
    if buf.len() < UDP_RELAY_HEADER_LEN || &buf[..4] != UDP_RELAY_MAGIC {
        return None;
    }
    let mut sid = [0u8; 8];
    sid.copy_from_slice(&buf[4..12]);
    let is_host = buf[12] != 0;
    Some((u64::from_le_bytes(sid), is_host, &buf[UDP_RELAY_HEADER_LEN..]))
}
