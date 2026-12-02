use std::time::{Duration, Instant};

use rmtdesk_proto::session::{NetworkFeedback, QualityPreset};

/// GCC-inspired Adaptive Bitrate (ABR) and FEC Redundancy controller.
/// Rapidly backs off on packet loss or RTT inflation to keep latency low,
/// then smoothly ramps bitrate back toward the selected preset target.
pub struct AbrController {
    preset: QualityPreset,
    current_bitrate: u32,
    baseline_rtt_ms: f32,
    ema_rtt_ms: f32,
    fec_group_size: u8,
    last_adjust: Instant,
}

impl AbrController {
    pub fn new(preset: QualityPreset) -> Self {
        Self {
            preset,
            current_bitrate: preset.bitrate_bps(),
            baseline_rtt_ms: 0.0,
            ema_rtt_ms: 0.0,
            fec_group_size: 6,
            last_adjust: Instant::now() - Duration::from_secs(5),
        }
    }

    pub fn set_preset(&mut self, preset: QualityPreset) -> u32 {
        self.preset = preset;
        self.current_bitrate = preset.bitrate_bps();
        self.last_adjust = Instant::now();
        self.current_bitrate
    }

    pub fn current_bitrate(&self) -> u32 {
        self.current_bitrate
    }

    pub fn fec_group_size(&self) -> u8 {
        self.fec_group_size
    }

    /// Consumes receiver telemetry and returns `Some(new_bitrate)` when encoder bitrate should change.
    pub fn on_feedback(&mut self, fb: NetworkFeedback) -> Option<u32> {
        let rtt = fb.rtt_ms.max(1) as f32;
        if self.baseline_rtt_ms <= 0.0 {
            self.baseline_rtt_ms = rtt;
            self.ema_rtt_ms = rtt;
        } else {
            self.ema_rtt_ms = self.ema_rtt_ms * 0.75 + rtt * 0.25;
            if rtt < self.baseline_rtt_ms {
                self.baseline_rtt_ms = self.baseline_rtt_ms * 0.9 + rtt * 0.1;
            } else {
                // Gently track real route shifts over time
                self.baseline_rtt_ms = self.baseline_rtt_ms * 0.995 + rtt * 0.005;
            }
        }

        // Tighten XOR FEC protection under lossy networks
        self.fec_group_size = if fb.loss_permille >= 25 {
            3
        } else if fb.loss_permille >= 10 {
            4
        } else {
            6
        };

        if self.last_adjust.elapsed() < Duration::from_millis(1200) {
            return None;
        }

        let max_br = self.preset.bitrate_bps();
        let min_br = self.preset.min_abr_bitrate_bps();
        let high_loss = fb.loss_permille >= 20; // >= 2.0%
        let rtt_inflated = self.ema_rtt_ms > (self.baseline_rtt_ms * 1.8).max(self.baseline_rtt_ms + 35.0);

        let next = if high_loss || rtt_inflated {
            let factor = if fb.loss_permille >= 60 { 0.65 } else { 0.78 };
            ((self.current_bitrate as f64 * factor) as u32).max(min_br)
        } else if fb.loss_permille <= 5 && self.current_bitrate < max_br {
            let bumped = ((self.current_bitrate as f64 * 1.12) as u32).max(self.current_bitrate + 300_000);
            bumped.min(max_br)
        } else {
            self.current_bitrate
        };

        if next != self.current_bitrate {
            self.current_bitrate = next;
            self.last_adjust = Instant::now();
            Some(next)
        } else {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn abr_decreases_on_loss_and_tightens_fec() {
        let mut abr = AbrController::new(QualityPreset::Balanced);
        let initial = abr.current_bitrate();
        let lowered = abr
            .on_feedback(NetworkFeedback {
                rtt_ms: 25,
                loss_permille: 40, // 4% loss
                recv_fps: 45.0,
                decode_ms: 3.0,
            })
            .expect("should back off bitrate");
        assert!(lowered < initial);
        assert_eq!(abr.fec_group_size(), 3);
    }
}
