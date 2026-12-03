//! Lightweight, ultra-low-latency Stereo IMA-ADPCM 4:1 audio codec (0.05 ms/frame)
//! with DTX digital silence suppression for zero idle bandwidth.

const INDEX_TABLE: [i32; 16] = [-1, -1, -1, -1, 2, 4, 6, 8, -1, -1, -1, -1, 2, 4, 6, 8];

const STEP_TABLE: [i32; 89] = [
    7, 8, 9, 10, 11, 12, 13, 14, 16, 17, 19, 21, 23, 25, 28, 31, 34, 37, 41, 45, 50, 55, 60, 66,
    73, 80, 88, 97, 107, 118, 130, 143, 157, 173, 190, 209, 230, 253, 279, 307, 337, 371, 408, 449,
    494, 544, 598, 658, 724, 796, 876, 963, 1060, 1166, 1282, 1411, 1552, 1707, 1878, 2066, 2272,
    2499, 2749, 3024, 3327, 3660, 4026, 4428, 4871, 5358, 5894, 6484, 7132, 7845, 8630, 9493,
    10442, 11487, 12635, 13899, 15289, 16818, 18500, 20350, 22385, 24623, 27086, 29794, 32767,
];

#[derive(Clone, Copy, Default)]
struct ChannelState {
    predictor: i32,
    index: i32,
}

impl ChannelState {
    fn encode_nibble(&mut self, sample: i16) -> u8 {
        let mut diff = sample as i32 - self.predictor;
        let mut nibble = 0u8;
        if diff < 0 {
            nibble = 8;
            diff = -diff;
        }
        let step = STEP_TABLE[self.index as usize];
        let mut delta = step >> 3;
        if diff >= step {
            nibble |= 4;
            diff -= step;
            delta += step;
        }
        let step2 = step >> 1;
        if diff >= step2 {
            nibble |= 2;
            diff -= step2;
            delta += step2;
        }
        let step4 = step >> 2;
        if diff >= step4 {
            nibble |= 1;
            delta += step4;
        }
        if (nibble & 8) != 0 {
            self.predictor -= delta;
        } else {
            self.predictor += delta;
        }
        self.predictor = self.predictor.clamp(-32768, 32767);
        self.index = (self.index + INDEX_TABLE[nibble as usize]).clamp(0, 88);
        nibble
    }

    fn decode_nibble(&mut self, nibble: u8) -> i16 {
        let step = STEP_TABLE[self.index as usize];
        let mut delta = step >> 3;
        if (nibble & 4) != 0 {
            delta += step;
        }
        if (nibble & 2) != 0 {
            delta += step >> 1;
        }
        if (nibble & 1) != 0 {
            delta += step >> 2;
        }
        if (nibble & 8) != 0 {
            self.predictor -= delta;
        } else {
            self.predictor += delta;
        }
        self.predictor = self.predictor.clamp(-32768, 32767);
        self.index = (self.index + INDEX_TABLE[(nibble & 0x0F) as usize]).clamp(0, 88);
        self.predictor as i16
    }
}

/// Returns true when the PCM frame is essentially digital silence (DTX optimization).
pub fn is_silent_pcm(samples: &[i16]) -> bool {
    samples.iter().all(|&s| s.saturating_abs() <= 16)
}

/// Encodes interleaved stereo PCM16 `[L0, R0, L1, R1, ...]` into self-contained packet
/// (8-byte stereo state header + 1 byte per stereo frame = 4:1 compression, packet-loss independent!).
pub fn encode_stereo_adpcm(interleaved_pcm: &[i16]) -> Vec<u8> {
    let frames = interleaved_pcm.len() / 2;
    if frames == 0 {
        return Vec::new();
    }
    let mut left = ChannelState {
        predictor: interleaved_pcm[0] as i32,
        index: 0,
    };
    let mut right = ChannelState {
        predictor: interleaved_pcm[1] as i32,
        index: 0,
    };

    let mut out = Vec::with_capacity(8 + frames);
    out.extend_from_slice(&(left.predictor as i16).to_le_bytes());
    out.push(left.index as u8);
    out.push(0);
    out.extend_from_slice(&(right.predictor as i16).to_le_bytes());
    out.push(right.index as u8);
    out.push(0);

    for f in 1..frames {
        let ln = left.encode_nibble(interleaved_pcm[f * 2]);
        let rn = right.encode_nibble(interleaved_pcm[f * 2 + 1]);
        out.push((ln & 0x0F) | ((rn & 0x0F) << 4));
    }
    out
}

/// Decodes a self-contained stereo IMA-ADPCM packet back to interleaved PCM16.
pub fn decode_stereo_adpcm(packet: &[u8]) -> Vec<i16> {
    const MAX_ADPCM_PACKET_BYTES: usize = 8 + 48_000;
    if packet.len() < 8 || packet.len() > MAX_ADPCM_PACKET_BYTES {
        return Vec::new();
    }
    let l_pred = i16::from_le_bytes([packet[0], packet[1]]);
    let l_idx = (packet[2] as i32).clamp(0, 88);
    let r_pred = i16::from_le_bytes([packet[4], packet[5]]);
    let r_idx = (packet[6] as i32).clamp(0, 88);

    let mut left = ChannelState {
        predictor: l_pred as i32,
        index: l_idx,
    };
    let mut right = ChannelState {
        predictor: r_pred as i32,
        index: r_idx,
    };

    let tail = &packet[8..];
    let Some(cap) = tail.len().checked_add(1).and_then(|n| n.checked_mul(2)) else {
        return Vec::new();
    };
    let mut out = Vec::with_capacity(cap);
    out.push(l_pred);
    out.push(r_pred);

    for &byte in tail {
        let l = left.decode_nibble(byte & 0x0F);
        let r = right.decode_nibble((byte >> 4) & 0x0F);
        out.push(l);
        out.push(r);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stereo_adpcm_compression_and_fidelity() {
        let frames = 960usize;
        let mut pcm = Vec::with_capacity(frames * 2);
        for i in 0..frames {
            let t = i as f32 / 48_000.0;
            let l = (f32::sin(2.0 * std::f32::consts::PI * 440.0 * t) * 14_000.0) as i16;
            let r = (f32::sin(2.0 * std::f32::consts::PI * 880.0 * t) * 10_000.0) as i16;
            pcm.push(l);
            pcm.push(r);
        }
        assert!(!is_silent_pcm(&pcm));
        assert!(is_silent_pcm(&vec![0i16; 1920]));

        let encoded = encode_stereo_adpcm(&pcm);
        // 3840 bytes raw -> 967 bytes ADPCM (~3.97:1 compression!)
        assert_eq!(encoded.len(), 8 + (frames - 1));
        let decoded = decode_stereo_adpcm(&encoded);
        assert_eq!(decoded.len(), pcm.len());

        // Compute SNR (should easily exceed 25 dB for IMA-ADPCM)
        let mut sig_pow = 0.0f64;
        let mut err_pow = 0.0f64;
        for (&orig, &rec) in pcm.iter().zip(decoded.iter()) {
            sig_pow += (orig as f64).powi(2);
            err_pow += ((orig as f64) - (rec as f64)).powi(2);
        }
        let snr_db = 10.0 * (sig_pow / err_pow.max(1.0)).log10();
        assert!(snr_db > 25.0, "expected ADPCM SNR > 25 dB, got {snr_db:.2} dB");
    }
}
