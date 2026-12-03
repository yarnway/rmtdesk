use std::collections::HashMap;

/// Maximum payload bytes per UDP video shard (fits comfortably inside 1280-1500 byte MTU with headers).
pub const VIDEO_SHARD_SIZE: usize = 1140;
pub const MAX_FEC_DATA_SHARDS: u16 = 8192;

#[derive(Debug, Clone)]
pub struct VideoDataShard {
    pub frame_id: u32,
    pub group_id: u16,
    pub shard_in_group: u8,
    pub group_data_count: u8,
    pub global_shard_idx: u16,
    pub total_data_shards: u16,
    pub payload: Vec<u8>,
}

#[derive(Debug, Clone)]
pub struct VideoParityShard {
    pub frame_id: u32,
    pub group_id: u16,
    pub group_base_idx: u16,
    pub group_data_count: u8,
    pub total_data_shards: u16,
    /// XOR of all data shard lengths (2 bytes LE) followed by XOR of zero-padded payloads.
    pub parity_len_xor: u16,
    pub parity_bytes: Vec<u8>,
}

/// Splits an encrypted video frame into MTU-safe data shards + 1 XOR FEC parity shard per `group_size` shards.
/// Any single lost packet within a group is recovered in 0 RTT on the receiver!
pub fn encode_frame_with_fec(
    frame_id: u32,
    frame_bytes: &[u8],
    group_size: u8,
) -> (Vec<VideoDataShard>, Vec<VideoParityShard>) {
    let k = (group_size as usize).clamp(2, 16);
    let total_shards = frame_bytes.len().div_ceil(VIDEO_SHARD_SIZE).max(1);
    if total_shards > MAX_FEC_DATA_SHARDS as usize {
        return (Vec::new(), Vec::new());
    }
    let mut data_shards = Vec::with_capacity(total_shards);
    let mut parity_shards = Vec::with_capacity(total_shards.div_ceil(k));

    let mut group_id = 0u16;
    let mut global_idx = 0usize;

    while global_idx < total_shards {
        let group_count = (total_shards - global_idx).min(k);
        let mut parity_len_xor = 0u16;
        let mut parity = Vec::new();

        for local_idx in 0..group_count {
            let start = (global_idx + local_idx) * VIDEO_SHARD_SIZE;
            let end = (start + VIDEO_SHARD_SIZE).min(frame_bytes.len());
            let slice = if start < frame_bytes.len() {
                &frame_bytes[start..end]
            } else {
                &[]
            };
            let len_u16 = slice.len() as u16;
            parity_len_xor ^= len_u16;
            if parity.len() < slice.len() {
                parity.resize(slice.len(), 0);
            }
            for (p, b) in parity.iter_mut().zip(slice.iter()) {
                *p ^= *b;
            }

            data_shards.push(VideoDataShard {
                frame_id,
                group_id,
                shard_in_group: local_idx as u8,
                group_data_count: group_count as u8,
                global_shard_idx: (global_idx + local_idx) as u16,
                total_data_shards: total_shards as u16,
                payload: slice.to_vec(),
            });
        }

        // Emit XOR parity shard when group has >= 2 shards (or even 1 shard = instant duplication for tiny P-frames)
        parity_shards.push(VideoParityShard {
            frame_id,
            group_id,
            group_base_idx: global_idx as u16,
            group_data_count: group_count as u8,
            total_data_shards: total_shards as u16,
            parity_len_xor,
            parity_bytes: parity,
        });

        global_idx += group_count;
        group_id = group_id.saturating_add(1);
    }

    (data_shards, parity_shards)
}

struct GroupState {
    expected_count: u8,
    received: Vec<Option<Vec<u8>>>,
    received_count: usize,
    parity: Option<(u16, Vec<u8>)>,
    recovered: bool,
}

impl GroupState {
    fn new(expected_count: u8) -> Self {
        Self {
            expected_count,
            received: vec![None; expected_count as usize],
            received_count: 0,
            parity: None,
            recovered: false,
        }
    }

    fn try_recover(&mut self) -> bool {
        if self.received_count + 1 != self.expected_count as usize {
            return false;
        }
        let Some((parity_len_xor, ref parity_bytes)) = self.parity else {
            return false;
        };
        let Some(missing_idx) = self.received.iter().position(|s| s.is_none()) else {
            return false;
        };

        let mut missing_len = parity_len_xor;
        let mut recovered = parity_bytes.clone();
        for shard in self.received.iter().flatten() {
            missing_len ^= shard.len() as u16;
            if recovered.len() < shard.len() {
                recovered.resize(shard.len(), 0);
            }
            for (r, b) in recovered.iter_mut().zip(shard.iter()) {
                *r ^= *b;
            }
        }
        let len = missing_len as usize;
        if len > VIDEO_SHARD_SIZE || len > recovered.len() {
            return false;
        }
        recovered.truncate(len);
        self.received[missing_idx] = Some(recovered);
        self.received_count += 1;
        self.recovered = true;
        true
    }
}

struct FrameAssembly {
    total_data_shards: u16,
    groups: HashMap<u16, GroupState>,
    shards: Vec<Option<Vec<u8>>>,
    filled: usize,
}

impl FrameAssembly {
    fn new(total_data_shards: u16) -> Self {
        Self {
            total_data_shards,
            groups: HashMap::new(),
            shards: vec![None; total_data_shards as usize],
            filled: 0,
        }
    }

    fn insert_data(&mut self, shard: VideoDataShard) -> (bool, bool) {
        let gidx = shard.global_shard_idx as usize;
        if gidx >= self.shards.len()
            || shard.group_data_count == 0
            || shard.shard_in_group >= shard.group_data_count
            || shard.payload.len() > VIDEO_SHARD_SIZE
        {
            return (false, false);
        }
        let group_base = gidx.saturating_sub(shard.shard_in_group as usize);
        let group = self
            .groups
            .entry(shard.group_id)
            .or_insert_with(|| GroupState::new(shard.group_data_count));

        let local = shard.shard_in_group as usize;
        if local < group.received.len() && group.received[local].is_none() {
            group.received[local] = Some(shard.payload.clone());
            group.received_count += 1;
        }
        if self.shards[gidx].is_none() {
            self.shards[gidx] = Some(shard.payload);
            self.filled += 1;
        }

        let mut recovered_any = false;
        if group.try_recover() {
            recovered_any = true;
            for (i, slot) in group.received.iter().enumerate() {
                let target = group_base + i;
                if target < self.shards.len() && self.shards[target].is_none() {
                    if let Some(data) = slot {
                        self.shards[target] = Some(data.clone());
                        self.filled += 1;
                    }
                }
            }
        }

        (self.filled == self.total_data_shards as usize, recovered_any)
    }

    fn insert_parity(&mut self, parity: VideoParityShard) -> (bool, bool) {
        if parity.group_data_count == 0
            || parity.parity_bytes.len() > VIDEO_SHARD_SIZE
            || (parity.group_base_idx as usize) >= self.shards.len()
        {
            return (false, false);
        }
        let group_id = parity.group_id;
        let expected_cnt = parity.group_data_count;
        let group_base = parity.group_base_idx as usize;
        let group = self
            .groups
            .entry(group_id)
            .or_insert_with(|| GroupState::new(expected_cnt));
        group.parity = Some((parity.parity_len_xor, parity.parity_bytes));

        let mut recovered_any = false;
        if group.try_recover() {
            recovered_any = true;
            for (i, slot) in group.received.iter().enumerate() {
                let target = group_base + i;
                if target < self.shards.len() && self.shards[target].is_none() {
                    if let Some(data) = slot {
                        self.shards[target] = Some(data.clone());
                        self.filled += 1;
                    }
                }
            }
        }
        (self.filled == self.total_data_shards as usize, recovered_any)
    }

    fn assemble(self) -> Option<Vec<u8>> {
        if self.filled != self.total_data_shards as usize {
            return None;
        }
        let mut out = Vec::with_capacity(self.shards.len() * VIDEO_SHARD_SIZE);
        for s in self.shards {
            out.extend_from_slice(&s?);
        }
        Some(out)
    }
}

#[derive(Default)]
pub struct FecReassembler {
    frames: HashMap<u32, FrameAssembly>,
    highest_completed_id: Option<u32>,
    highest_seen_id: Option<u32>,
    pub fec_recovered_packets: u64,
    pub dropped_incomplete_frames: u64,
}

impl FecReassembler {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn push_data(&mut self, shard: VideoDataShard) -> Option<(u32, Vec<u8>)> {
        let fid = shard.frame_id;
        if self.is_stale(fid)
            || shard.total_data_shards == 0
            || shard.total_data_shards > MAX_FEC_DATA_SHARDS
            || shard.payload.len() > VIDEO_SHARD_SIZE
        {
            return None;
        }
        self.record_seen(fid);
        let total = shard.total_data_shards;
        let entry = self
            .frames
            .entry(fid)
            .or_insert_with(|| FrameAssembly::new(total));
        if entry.total_data_shards != total {
            return None;
        }
        let (done, recovered) = entry.insert_data(shard);
        if recovered {
            self.fec_recovered_packets += 1;
        }
        if done {
            return self.complete_frame(fid);
        }
        self.prune_old();
        None
    }

    pub fn push_parity(&mut self, parity: VideoParityShard) -> Option<(u32, Vec<u8>)> {
        let fid = parity.frame_id;
        if self.is_stale(fid)
            || parity.total_data_shards == 0
            || parity.total_data_shards > MAX_FEC_DATA_SHARDS
            || parity.parity_bytes.len() > VIDEO_SHARD_SIZE
        {
            return None;
        }
        self.record_seen(fid);
        let total = parity.total_data_shards;
        let entry = self
            .frames
            .entry(fid)
            .or_insert_with(|| FrameAssembly::new(total));
        if entry.total_data_shards != total {
            return None;
        }
        let (done, recovered) = entry.insert_parity(parity);
        if recovered {
            self.fec_recovered_packets += 1;
        }
        if done {
            return self.complete_frame(fid);
        }
        self.prune_old();
        None
    }

    fn record_seen(&mut self, fid: u32) {
        self.highest_seen_id = Some(match self.highest_seen_id {
            Some(prev) => prev.max(fid),
            None => fid,
        });
    }

    fn is_stale(&self, fid: u32) -> bool {
        if let Some(high) = self.highest_completed_id {
            fid <= high && high.wrapping_sub(fid) < 10_000
        } else {
            false
        }
    }

    fn complete_frame(&mut self, fid: u32) -> Option<(u32, Vec<u8>)> {
        let asm = self.frames.remove(&fid)?;
        let bytes = asm.assemble()?;
        // Drop any older incomplete frames to guarantee zero latency accumulation!
        let before = self.frames.len();
        self.frames.retain(|&id, _| id > fid);
        self.dropped_incomplete_frames += (before - self.frames.len()) as u64;
        self.highest_completed_id = Some(fid);
        Some((fid, bytes))
    }

    fn prune_old(&mut self) {
        if self.frames.len() > 4 {
            if let Some(high) = self.highest_seen_id {
                let cutoff = high.saturating_sub(2);
                let before = self.frames.len();
                self.frames.retain(|&id, _| id >= cutoff);
                self.dropped_incomplete_frames += (before - self.frames.len()) as u64;
            }
            while self.frames.len() > 4 {
                if let Some(&oldest_id) = self.frames.keys().min() {
                    self.frames.remove(&oldest_id);
                    self.dropped_incomplete_frames += 1;
                } else {
                    break;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fec_recovers_single_lost_packet_per_group_at_zero_rtt() {
        let payload: Vec<u8> = (0..15_000).map(|i| (i * 31 % 251) as u8).collect();
        let (data, parity) = encode_frame_with_fec(42, &payload, 6);
        assert_eq!(data.len(), 14);
        assert_eq!(parity.len(), 3); // groups of 6, 6, 2

        let mut rx = FecReassembler::new();
        let mut completed = None;

        // Drop 1 packet from EACH group (shard 2 in group 0, shard 9 in group 1, shard 13 in group 2)!
        for shard in data {
            if matches!(shard.global_shard_idx, 2 | 9 | 13) {
                continue;
            }
            if let Some(done) = rx.push_data(shard) {
                completed = Some(done);
            }
        }
        assert!(completed.is_none());

        for p in parity {
            if let Some(done) = rx.push_parity(p) {
                completed = Some(done);
            }
        }

        let (fid, recovered) = completed.expect("FEC must reconstruct complete frame");
        assert_eq!(fid, 42);
        assert_eq!(recovered, payload);
        assert_eq!(rx.fec_recovered_packets, 3);
    }

    #[test]
    fn fec_handles_large_frame_groups_and_bounded_descending_ids() {
        // Large frame exceeding 256 groups at k=3 (> 875 KiB)
        let large: Vec<u8> = (0..920_000).map(|i| (i % 251) as u8).collect();
        let (data, parity) = encode_frame_with_fec(10, &large, 3);
        assert!(parity.len() > 256);

        let mut rx = FecReassembler::new();
        // Drop 1 packet from last partial group and deliver parity first!
        let last_shard = data.last().unwrap().global_shard_idx;
        let last_parity = parity.last().unwrap().clone();
        assert!(rx.push_parity(last_parity).is_none());
        let mut completed = None;
        for shard in data {
            if shard.global_shard_idx == last_shard {
                continue;
            }
            if let Some(done) = rx.push_data(shard) {
                completed = Some(done);
            }
        }
        let (fid, rec) = completed.expect("trailing partial group must recover even when parity arrives first");
        assert_eq!(fid, 10);
        assert_eq!(rec, large);

        // Descending incomplete frame IDs must stay bounded to <= 4 entries
        for fid in (1..=100).rev() {
            rx.push_data(VideoDataShard {
                frame_id: fid,
                group_id: 0,
                shard_in_group: 0,
                group_data_count: 2,
                global_shard_idx: 0,
                total_data_shards: 2,
                payload: vec![1, 2, 3],
            });
            assert!(rx.frames.len() <= 4);
        }
    }
}
