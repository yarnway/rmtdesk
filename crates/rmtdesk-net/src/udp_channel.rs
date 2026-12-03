use std::collections::{BTreeMap, HashMap};
use std::net::SocketAddr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use tokio::net::UdpSocket;
use tokio::sync::{mpsc, watch, Mutex};

use rmtdesk_proto::signaling::{unwrap_udp_relay, wrap_udp_relay};
use rmtdesk_proto::MAX_FRAME_LEN;

use crate::fec::{encode_frame_with_fec, FecReassembler, VideoDataShard, VideoParityShard};
use crate::NetError;

pub const PKT_RELIABLE: u8 = 0x01;
pub const PKT_ACK: u8 = 0x02;
pub const PKT_VIDEO_DATA: u8 = 0x03;
pub const PKT_VIDEO_PARITY: u8 = 0x04;
pub const PKT_PUNCH: u8 = 0x05;

const RELIABLE_CHUNK_SIZE: usize = 1100;
const RETRANSMIT_INTERVAL: Duration = Duration::from_millis(30);
const RELIABLE_SEND_TIMEOUT: Duration = Duration::from_secs(5);
const RELIABLE_PACKET_LIMIT: usize = 8192;
const MAX_RELIABLE_FRAGS: u16 = (MAX_FRAME_LEN / RELIABLE_CHUNK_SIZE + 2) as u16;
const MAX_RELIABLE_WINDOW: u32 = 64;
const KEEPALIVE_INTERVAL: Duration = Duration::from_secs(2);
const PEER_IDLE_TIMEOUT: Duration = Duration::from_secs(18);

#[derive(Clone, Copy, Debug)]
pub enum UdpRoute {
    Direct(SocketAddr),
    Relay {
        server_udp: SocketAddr,
        session_id: u64,
        is_host: bool,
    },
}

impl UdpRoute {
    fn target_addr(&self) -> SocketAddr {
        match *self {
            UdpRoute::Direct(addr) => addr,
            UdpRoute::Relay { server_udp, .. } => server_udp,
        }
    }

    pub fn wrap(&self, raw: &[u8]) -> Vec<u8> {
        match *self {
            UdpRoute::Direct(_) => raw.to_vec(),
            UdpRoute::Relay {
                session_id,
                is_host,
                ..
            } => wrap_udp_relay(session_id, is_host, raw),
        }
    }

    pub fn unwrap<'a>(&self, datagram: &'a [u8], src: SocketAddr) -> Option<&'a [u8]> {
        match *self {
            UdpRoute::Direct(peer) => {
                if src == peer {
                    Some(datagram)
                } else {
                    None
                }
            }
            UdpRoute::Relay {
                server_udp,
                session_id,
                is_host,
            } => {
                if src != server_udp {
                    return None;
                }
                let (sid, from_host, payload) = unwrap_udp_relay(datagram)?;
                if sid == session_id && from_host != is_host {
                    Some(payload)
                } else {
                    None
                }
            }
        }
    }
}

pub fn make_punch_packet(session_id: u64, is_host: bool, is_ack: bool) -> Vec<u8> {
    let mut b = Vec::with_capacity(11);
    b.push(PKT_PUNCH);
    b.extend_from_slice(&session_id.to_le_bytes());
    b.push(if is_host { 1 } else { 0 });
    b.push(if is_ack { 1 } else { 0 });
    b
}

pub fn parse_punch_packet(data: &[u8]) -> Option<(u64, bool, bool)> {
    if data.len() != 11 || data[0] != PKT_PUNCH {
        return None;
    }
    let mut sid = [0u8; 8];
    sid.copy_from_slice(&data[1..9]);
    Some((u64::from_le_bytes(sid), data[9] != 0, data[10] != 0))
}

#[derive(Clone, Copy, Debug, Default)]
pub struct UdpStatsSnapshot {
    pub rx_packets: u64,
    pub fec_recovered: u64,
    pub dropped_video_frames: u64,
}

#[derive(Debug)]
pub struct UdpIncoming {
    pub payload: Vec<u8>,
    pub is_video: bool,
}

struct PendingReliable {
    packet: Arc<[u8]>,
    first_sent: Instant,
    last_sent: Instant,
    retries: u32,
}

struct ReliableAssembler {
    total: u16,
    parts: Vec<Option<Vec<u8>>>,
    filled: usize,
    total_bytes: usize,
}

#[derive(Clone)]
pub struct UdpSender {
    socket: Arc<UdpSocket>,
    route: UdpRoute,
    reliable_tx_state: Arc<Mutex<ReliableTxState>>,
    next_video_frame_id: Arc<AtomicU64>,
    shutdown: watch::Sender<bool>,
}

struct ReliableTxState {
    next_seq: u32,
    next_msg_id: u32,
    in_flight: BTreeMap<u32, PendingReliable>,
}

impl UdpSender {
    pub async fn send_reliable(&self, payload: &[u8]) -> Result<(), NetError> {
        if *self.shutdown.borrow() {
            return Err(udp_closed());
        }
        let chunks: Vec<&[u8]> = if payload.is_empty() {
            vec![&[]]
        } else {
            payload.chunks(RELIABLE_CHUNK_SIZE).collect()
        };
        let total = chunks.len() as u16;

        let mut packets = Vec::with_capacity(chunks.len());
        let now = Instant::now();
        {
            let mut st = self.reliable_tx_state.lock().await;
            if st.in_flight.len() + chunks.len() > RELIABLE_PACKET_LIMIT {
                self.shutdown.send_replace(true);
                return Err(udp_closed());
            }
            let msg_id = st.next_msg_id;
            st.next_msg_id = st.next_msg_id.wrapping_add(1);
            for (idx, chunk) in chunks.iter().enumerate() {
                let seq = st.next_seq;
                st.next_seq = st.next_seq.wrapping_add(1);

                // [0x01][seq:u32][msg_id:u32][frag_idx:u16][frag_cnt:u16][data]
                let mut pkt = Vec::with_capacity(13 + chunk.len());
                pkt.push(PKT_RELIABLE);
                pkt.extend_from_slice(&seq.to_le_bytes());
                pkt.extend_from_slice(&msg_id.to_le_bytes());
                pkt.extend_from_slice(&(idx as u16).to_le_bytes());
                pkt.extend_from_slice(&total.to_le_bytes());
                pkt.extend_from_slice(chunk);

                let wire: Arc<[u8]> = self.route.wrap(&pkt).into();
                st.in_flight.insert(
                    seq,
                    PendingReliable {
                        packet: Arc::clone(&wire),
                        first_sent: now,
                        last_sent: now,
                        retries: 0,
                    },
                );
                packets.push(wire);
            }
        }

        let dst = self.route.target_addr();
        for wire in packets {
            if let Err(error) = self.socket.send_to(&wire, dst).await {
                self.shutdown.send_replace(true);
                return Err(error.into());
            }
        }
        Ok(())
    }

    pub async fn send_video(&self, encrypted_frame: &[u8], fec_group_size: u8) -> Result<(), NetError> {
        if *self.shutdown.borrow() {
            return Err(udp_closed());
        }
        let frame_id = self.next_video_frame_id.fetch_add(1, Ordering::Relaxed) as u32;
        let (data_shards, parity_shards) =
            encode_frame_with_fec(frame_id, encrypted_frame, fec_group_size);
        let dst = self.route.target_addr();

        for (idx, shard) in data_shards.into_iter().enumerate() {
            // [0x03][frame_id:4][group_id:2][shard_in_group:1][group_data_cnt:1][global_idx:2][total_shards:2][data]
            let mut pkt = Vec::with_capacity(13 + shard.payload.len());
            pkt.push(PKT_VIDEO_DATA);
            pkt.extend_from_slice(&shard.frame_id.to_le_bytes());
            pkt.extend_from_slice(&shard.group_id.to_le_bytes());
            pkt.push(shard.shard_in_group);
            pkt.push(shard.group_data_count);
            pkt.extend_from_slice(&shard.global_shard_idx.to_le_bytes());
            pkt.extend_from_slice(&shard.total_data_shards.to_le_bytes());
            pkt.extend_from_slice(&shard.payload);
            let wire = self.route.wrap(&pkt);
            let _ = self.socket.send_to(&wire, dst).await;
            if idx % 16 == 15 {
                tokio::task::yield_now().await;
            }
        }

        for parity in parity_shards {
            // [0x04][frame_id:4][group_id:2][group_base_idx:2][group_data_cnt:1][total_shards:2][parity_len_xor:2][parity_bytes]
            let mut pkt = Vec::with_capacity(14 + parity.parity_bytes.len());
            pkt.push(PKT_VIDEO_PARITY);
            pkt.extend_from_slice(&parity.frame_id.to_le_bytes());
            pkt.extend_from_slice(&parity.group_id.to_le_bytes());
            pkt.extend_from_slice(&parity.group_base_idx.to_le_bytes());
            pkt.push(parity.group_data_count);
            pkt.extend_from_slice(&parity.total_data_shards.to_le_bytes());
            pkt.extend_from_slice(&parity.parity_len_xor.to_le_bytes());
            pkt.extend_from_slice(&parity.parity_bytes);
            let wire = self.route.wrap(&pkt);
            let _ = self.socket.send_to(&wire, dst).await;
        }
        Ok(())
    }
}

pub struct UdpChannel {
    pub sender: UdpSender,
    ctrl_rx: mpsc::Receiver<Vec<u8>>,
    video_rx: mpsc::Receiver<Vec<u8>>,
    rx_packets: Arc<AtomicU64>,
    fec_recovered: Arc<AtomicU64>,
    dropped_frames: Arc<AtomicU64>,
    shutdown_tx: tokio::sync::watch::Sender<bool>,
}

impl UdpChannel {
    pub fn spawn(socket: Arc<UdpSocket>, route: UdpRoute, session_id: u64, is_host: bool) -> Self {
        let reliable_tx_state = Arc::new(Mutex::new(ReliableTxState {
            next_seq: 1,
            next_msg_id: 1,
            in_flight: BTreeMap::new(),
        }));
        let (shutdown_tx, mut shutdown_rx_r) = watch::channel(false);
        let mut shutdown_rx_t = shutdown_tx.subscribe();
        let shutdown_timer = shutdown_tx.clone();
        let sender = UdpSender {
            socket: Arc::clone(&socket),
            route,
            reliable_tx_state: Arc::clone(&reliable_tx_state),
            next_video_frame_id: Arc::new(AtomicU64::new(1)),
            shutdown: shutdown_tx.clone(),
        };

        let (ctrl_tx, ctrl_rx) = mpsc::channel::<Vec<u8>>(64);
        let (video_tx, video_rx) = mpsc::channel::<Vec<u8>>(8);

        let rx_packets = Arc::new(AtomicU64::new(0));
        let fec_recovered = Arc::new(AtomicU64::new(0));
        let dropped_frames = Arc::new(AtomicU64::new(0));

        // Retransmit + Keepalive background timer
        let sock_timer = Arc::clone(&socket);
        let tx_state_timer = Arc::clone(&reliable_tx_state);
        tokio::spawn(async move {
            let mut retx_tick = tokio::time::interval(RETRANSMIT_INTERVAL);
            let mut ka_tick = tokio::time::interval(KEEPALIVE_INTERVAL);
            retx_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            ka_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            let dst = route.target_addr();

            // Short startup punch-ACK burst prevents asymmetric punch drop stalling the handshake.
            let startup_ack = route.wrap(&make_punch_packet(session_id, is_host, true));
            for _ in 0..4 {
                let _ = sock_timer.send_to(&startup_ack, dst).await;
                tokio::select! {
                    _ = shutdown_rx_t.changed() => return,
                    _ = tokio::time::sleep(Duration::from_millis(40)) => {}
                }
            }

            loop {
                tokio::select! {
                    _ = shutdown_rx_t.changed() => break,
                    _ = retx_tick.tick() => {
                        let now = Instant::now();
                        let mut to_resend = Vec::new();
                        {
                            let mut st = tx_state_timer.lock().await;
                            if st.in_flight.values().any(|entry| now.duration_since(entry.first_sent) >= RELIABLE_SEND_TIMEOUT) {
                                // The encrypted control stream is ordered. Continuing after losing one
                                // reliable message would stall later input and heartbeat messages.
                                shutdown_timer.send_replace(true);
                                break;
                            }
                            for entry in st.in_flight.values_mut() {
                                let delay = RETRANSMIT_INTERVAL * (1 << entry.retries.min(3));
                                if now.duration_since(entry.last_sent) >= delay {
                                    entry.last_sent = now;
                                    entry.retries += 1;
                                    to_resend.push(Arc::clone(&entry.packet));
                                }
                            }
                        }
                        for pkt in to_resend {
                            let _ = sock_timer.send_to(&pkt, dst).await;
                        }
                    }
                    _ = ka_tick.tick() => {
                        let ka = route.wrap(&make_punch_packet(session_id, is_host, true));
                        let _ = sock_timer.send_to(&ka, dst).await;
                    }
                }
            }
        });

        // Receiver & FEC/ARQ demux loop
        let rx_packets_c = Arc::clone(&rx_packets);
        let fec_recovered_c = Arc::clone(&fec_recovered);
        let dropped_frames_c = Arc::clone(&dropped_frames);
        tokio::spawn(async move {
            let mut buf = vec![0u8; 4096];
            let mut fec_rx = FecReassembler::new();
            let mut reliable_in: HashMap<u32, ReliableAssembler> = HashMap::new();
            let mut next_deliver_msg_id = 1u32;
            let mut completed_reliable: BTreeMap<u32, Vec<u8>> = BTreeMap::new();
            let mut last_peer_activity = Instant::now();
            let dst = route.target_addr();

            loop {
                let recv_fut = tokio::time::timeout(Duration::from_secs(3), socket.recv_from(&mut buf));
                tokio::select! {
                    _ = shutdown_rx_r.changed() => break,
                    res = recv_fut => {
                        let (n, src) = match res {
                            Ok(Ok(v)) => v,
                            Ok(Err(_)) => {
                                if last_peer_activity.elapsed() > PEER_IDLE_TIMEOUT {
                                    break;
                                }
                                tokio::time::sleep(Duration::from_millis(10)).await;
                                continue;
                            }
                            Err(_) => {
                                if last_peer_activity.elapsed() > PEER_IDLE_TIMEOUT {
                                    break;
                                }
                                continue;
                            }
                        };
                        let Some(raw) = route.unwrap(&buf[..n], src) else {
                            continue;
                        };
                        if raw.is_empty() {
                            continue;
                        }
                        last_peer_activity = Instant::now();
                        rx_packets_c.fetch_add(1, Ordering::Relaxed);

                        match raw[0] {
                            PKT_PUNCH => {
                                // Keepalive or late punch ack; reply once if non-ack
                                if let Some((sid, from_host, is_ack)) = parse_punch_packet(raw) {
                                    if sid == session_id && from_host != is_host && !is_ack {
                                        let ack = route.wrap(&make_punch_packet(session_id, is_host, true));
                                        let _ = socket.send_to(&ack, dst).await;
                                    }
                                }
                            }
                            PKT_ACK if raw.len() >= 5 => {
                                let seq = u32::from_le_bytes(raw[1..5].try_into().unwrap());
                                let mut st = reliable_tx_state.lock().await;
                                st.in_flight.remove(&seq);
                            }
                            PKT_RELIABLE if raw.len() >= 13 => {
                                let seq = u32::from_le_bytes(raw[1..5].try_into().unwrap());
                                let msg_id = u32::from_le_bytes(raw[5..9].try_into().unwrap());
                                let frag_idx = u16::from_le_bytes(raw[9..11].try_into().unwrap()) as usize;
                                let frag_cnt = u16::from_le_bytes(raw[11..13].try_into().unwrap());
                                let body = &raw[13..];

                                // Immediately send ACK
                                let mut ack = [0u8; 5];
                                ack[0] = PKT_ACK;
                                ack[1..5].copy_from_slice(&seq.to_le_bytes());
                                let wire_ack = route.wrap(&ack);
                                let _ = socket.send_to(&wire_ack, dst).await;

                                let window_dist = msg_id.wrapping_sub(next_deliver_msg_id);
                                if window_dist >= MAX_RELIABLE_WINDOW
                                    || frag_cnt == 0
                                    || frag_cnt > MAX_RELIABLE_FRAGS
                                    || frag_idx >= frag_cnt as usize
                                {
                                    continue;
                                }
                                if !reliable_in.contains_key(&msg_id)
                                    && (reliable_in.len() >= MAX_RELIABLE_WINDOW as usize
                                        || completed_reliable.len() >= MAX_RELIABLE_WINDOW as usize)
                                {
                                    continue;
                                }

                                let asm = reliable_in.entry(msg_id).or_insert_with(|| ReliableAssembler {
                                    total: frag_cnt,
                                    parts: vec![None; frag_cnt as usize],
                                    filled: 0,
                                    total_bytes: 0,
                                });
                                if asm.total != frag_cnt {
                                    continue;
                                }
                                if asm.parts[frag_idx].is_none() {
                                    let next_bytes = asm.total_bytes.saturating_add(body.len());
                                    if next_bytes > MAX_FRAME_LEN {
                                        reliable_in.remove(&msg_id);
                                        continue;
                                    }
                                    asm.total_bytes = next_bytes;
                                    asm.parts[frag_idx] = Some(body.to_vec());
                                    asm.filled += 1;
                                }
                                if asm.filled == asm.total as usize {
                                    if let Some(done) = reliable_in.remove(&msg_id) {
                                        let mut full = Vec::with_capacity(done.total_bytes);
                                        for p in done.parts.into_iter().flatten() {
                                            full.extend_from_slice(&p);
                                        }
                                        completed_reliable.insert(msg_id, full);
                                        while let Some(msg) = completed_reliable.remove(&next_deliver_msg_id) {
                                            next_deliver_msg_id = next_deliver_msg_id.wrapping_add(1);
                                            tokio::select! {
                                                _ = shutdown_rx_r.changed() => return,
                                                result = ctrl_tx.send(msg) => {
                                                    if result.is_err() { return; }
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                            PKT_VIDEO_DATA if raw.len() >= 13 => {
                                let shard = VideoDataShard {
                                    frame_id: u32::from_le_bytes(raw[1..5].try_into().unwrap()),
                                    group_id: u16::from_le_bytes(raw[5..7].try_into().unwrap()),
                                    shard_in_group: raw[7],
                                    group_data_count: raw[8],
                                    global_shard_idx: u16::from_le_bytes(raw[9..11].try_into().unwrap()),
                                    total_data_shards: u16::from_le_bytes(raw[11..13].try_into().unwrap()),
                                    payload: raw[13..].to_vec(),
                                };
                                if let Some((_fid, frame)) = fec_rx.push_data(shard) {
                                    fec_recovered_c.store(fec_rx.fec_recovered_packets, Ordering::Relaxed);
                                    dropped_frames_c.store(fec_rx.dropped_incomplete_frames, Ordering::Relaxed);
                                    let _ = video_tx.try_send(frame);
                                }
                            }
                            PKT_VIDEO_PARITY if raw.len() >= 14 => {
                                let parity = VideoParityShard {
                                    frame_id: u32::from_le_bytes(raw[1..5].try_into().unwrap()),
                                    group_id: u16::from_le_bytes(raw[5..7].try_into().unwrap()),
                                    group_base_idx: u16::from_le_bytes(raw[7..9].try_into().unwrap()),
                                    group_data_count: raw[9],
                                    total_data_shards: u16::from_le_bytes(raw[10..12].try_into().unwrap()),
                                    parity_len_xor: u16::from_le_bytes(raw[12..14].try_into().unwrap()),
                                    parity_bytes: raw[14..].to_vec(),
                                };
                                if let Some((_fid, frame)) = fec_rx.push_parity(parity) {
                                    fec_recovered_c.store(fec_rx.fec_recovered_packets, Ordering::Relaxed);
                                    dropped_frames_c.store(fec_rx.dropped_incomplete_frames, Ordering::Relaxed);
                                    let _ = video_tx.try_send(frame);
                                }
                            }
                            _ => {}
                        }
                    }
                }
            }
        });

        Self {
            sender,
            ctrl_rx,
            video_rx,
            rx_packets,
            fec_recovered,
            dropped_frames,
            shutdown_tx,
        }
    }

    pub async fn recv(&mut self) -> Result<UdpIncoming, NetError> {
        tokio::select! {
            biased;
            res = self.ctrl_rx.recv() => res
                .map(|payload| UdpIncoming { payload, is_video: false })
                .ok_or_else(udp_closed),
            res = self.video_rx.recv() => res
                .map(|payload| UdpIncoming { payload, is_video: true })
                .ok_or_else(udp_closed),
        }
    }

    pub fn stats(&self) -> UdpStatsSnapshot {
        UdpStatsSnapshot {
            rx_packets: self.rx_packets.load(Ordering::Relaxed),
            fec_recovered: self.fec_recovered.load(Ordering::Relaxed),
            dropped_video_frames: self.dropped_frames.load(Ordering::Relaxed),
        }
    }
}

impl Drop for UdpChannel {
    fn drop(&mut self) {
        self.shutdown_tx.send_replace(true);
    }
}

fn udp_closed() -> NetError {
    NetError::Closed("UDP 传输通道已关闭或超时".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn lost_reliable_packet_closes_the_channel_for_reconnection() {
        let socket = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
        let peer = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let mut channel = UdpChannel::spawn(socket, UdpRoute::Direct(peer.local_addr().unwrap()), 1, false);
        channel.sender.send_reliable(b"test message").await.unwrap();
        {
            let mut state = channel.sender.reliable_tx_state.lock().await;
            assert_eq!(state.in_flight.len(), 1);
            for entry in state.in_flight.values_mut() {
                entry.first_sent = Instant::now() - RELIABLE_SEND_TIMEOUT;
            }
        }
        assert!(matches!(
            tokio::time::timeout(Duration::from_secs(2), channel.recv()).await,
            Ok(Err(NetError::Closed(_)))
        ));
        assert!(matches!(channel.sender.send_reliable(b"next").await, Err(NetError::Closed(_))));
    }
}
