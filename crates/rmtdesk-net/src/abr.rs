use std::time::{Duration, Instant};

use rmtdesk_proto::session::{NetworkFeedback, QualityPreset};

/// Output action produced by `AbrController::on_feedback`.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct AbrAction {
    /// Updated target encoder bitrate in bps (in-place smooth change without restarting encoder).
    pub new_bitrate: Option<u32>,
    /// Updated effective quality tier when `QualityPreset::Auto` steps resolution/FPS up or down.
    pub new_tier: Option<QualityPreset>,
}

/// GCC-inspired Adaptive Bitrate (ABR), Auto Quality Tiering and FEC Redundancy controller.
/// Rapidly backs off bitrate (and in `Auto` mode steps down resolution/FPS) on packet loss or RTT inflation,
/// then smoothly ramps bitrate and tier back up once the link stabilizes.
pub struct AbrController {
    requested_preset: QualityPreset,
    effective_tier: QualityPreset,
    current_bitrate: u32,
    baseline_rtt_ms: f32,
    ema_rtt_ms: f32,
    fec_group_size: u8,
    bad_streak: u8,
    good_streak: u8,
    last_adjust: Instant,
}

impl AbrController {
    pub fn new(preset: QualityPreset) -> Self {
        let tier = preset.initial_tier();
        Self {
            requested_preset: preset,
            effective_tier: tier,
            current_bitrate: tier.bitrate_bps(),
            baseline_rtt_ms: 0.0,
            ema_rtt_ms: 0.0,
            fec_group_size: 6,
            bad_streak: 0,
            good_streak: 0,
            last_adjust: Instant::now() - Duration::from_secs(5),
        }
    }

    pub fn set_preset(&mut self, preset: QualityPreset) -> (QualityPreset, u32) {
        self.requested_preset = preset;
        self.effective_tier = preset.initial_tier();
        self.current_bitrate = self.effective_tier.bitrate_bps();
        self.bad_streak = 0;
        self.good_streak = 0;
        self.last_adjust = Instant::now();
        (self.effective_tier, self.current_bitrate)
    }

    pub fn current_bitrate(&self) -> u32 {
        self.current_bitrate
    }

    pub fn fec_group_size(&self) -> u8 {
        self.fec_group_size
    }

    /// Consumes receiver telemetry and returns any bitrate or Auto-tier adjustment needed.
    pub fn on_feedback(&mut self, fb: NetworkFeedback) -> AbrAction {
        let rtt = fb.rtt_ms.max(1) as f32;
        if self.baseline_rtt_ms <= 0.0 {
            self.baseline_rtt_ms = rtt;
            self.ema_rtt_ms = rtt;
        } else {
            self.ema_rtt_ms = self.ema_rtt_ms * 0.75 + rtt * 0.25;
            if rtt < self.baseline_rtt_ms {
                self.baseline_rtt_ms = self.baseline_rtt_ms * 0.9 + rtt * 0.1;
            } else {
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
            return AbrAction::default();
        }

        let max_br = self.effective_tier.bitrate_bps();
        let min_br = self.effective_tier.min_abr_bitrate_bps();
        let high_loss = fb.loss_permille >= 20; // >= 2.0%
        let severe_congestion = fb.loss_permille >= 35 || fb.rtt_ms >= 180;
        let rtt_inflated =
            self.ema_rtt_ms > (self.baseline_rtt_ms * 1.8).max(self.baseline_rtt_ms + 35.0);
        let crisp_link = fb.loss_permille == 0 && fb.rtt_ms <= 35 && fb.decode_ms <= 12.0;

        let mut action = AbrAction::default();

        if high_loss || rtt_inflated || severe_congestion {
            self.good_streak = 0;
            self.bad_streak = self.bad_streak.saturating_add(1);

            if self.requested_preset == QualityPreset::Auto && self.bad_streak >= 2 {
                if let Some(lower) = step_down_tier(self.effective_tier) {
                    self.effective_tier = lower;
                    self.current_bitrate = lower.bitrate_bps();
                    self.bad_streak = 0;
                    self.last_adjust = Instant::now();
                    action.new_tier = Some(lower);
                    action.new_bitrate = Some(self.current_bitrate);
                    return action;
                }
            }

            let factor = if fb.loss_permille >= 60 { 0.65 } else { 0.78 };
            let next = ((self.current_bitrate as f64 * factor) as u32).max(min_br);
            if next != self.current_bitrate {
                self.current_bitrate = next;
                self.last_adjust = Instant::now();
                action.new_bitrate = Some(next);
            }
        } else if crisp_link {
            self.bad_streak = 0;
            self.good_streak = self.good_streak.saturating_add(1);

            if self.current_bitrate < max_br {
                let bumped = ((self.current_bitrate as f64 * 1.15) as u32)
                    .max(self.current_bitrate + 400_000)
                    .min(max_br);
                if bumped != self.current_bitrate {
                    self.current_bitrate = bumped;
                    self.last_adjust = Instant::now();
                    action.new_bitrate = Some(bumped);
                }
            } else if self.requested_preset == QualityPreset::Auto && self.good_streak >= 3 {
                if let Some(higher) = step_up_tier(self.effective_tier) {
                    self.effective_tier = higher;
                    self.current_bitrate = (higher.bitrate_bps() * 3) / 4;
                    self.good_streak = 0;
                    self.last_adjust = Instant::now();
                    action.new_tier = Some(higher);
                    action.new_bitrate = Some(self.current_bitrate);
                }
            }
        } else if fb.loss_permille <= 5 && self.current_bitrate < max_br {
            self.bad_streak = 0;
            let bumped = ((self.current_bitrate as f64 * 1.10) as u32)
                .max(self.current_bitrate + 300_000)
                .min(max_br);
            if bumped != self.current_bitrate {
                self.current_bitrate = bumped;
                self.last_adjust = Instant::now();
                action.new_bitrate = Some(bumped);
            }
        }

        action
    }
}

fn step_down_tier(tier: QualityPreset) -> Option<QualityPreset> {
    match tier {
        QualityPreset::Ultra => Some(QualityPreset::Detail),
        QualityPreset::Detail => Some(QualityPreset::Balanced),
        QualityPreset::Balanced => Some(QualityPreset::Fast),
        QualityPreset::Fast | QualityPreset::Auto => None,
    }
}

fn step_up_tier(tier: QualityPreset) -> Option<QualityPreset> {
    match tier {
        QualityPreset::Fast => Some(QualityPreset::Balanced),
        QualityPreset::Balanced => Some(QualityPreset::Detail),
        QualityPreset::Detail | QualityPreset::Ultra | QualityPreset::Auto => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn abr_decreases_on_loss_and_tightens_fec() {
        let mut abr = AbrController::new(QualityPreset::Balanced);
        let initial = abr.current_bitrate();
        let act = abr.on_feedback(NetworkFeedback {
            rtt_ms: 25,
            loss_permille: 40, // 4% loss
            recv_fps: 45.0,
            decode_ms: 3.0,
        });
        assert!(act.new_bitrate.expect("should back off bitrate") < initial);
        assert!(act.new_tier.is_none());
        assert_eq!(abr.fec_group_size(), 3);
    }

    #[test]
    fn auto_quality_steps_down_and_up_by_network_signal() {
        let mut abr = AbrController::new(QualityPreset::Auto);
        // Simulate two sustained high-loss windows -> steps down Balanced -> Fast (720p30)
        abr.last_adjust = Instant::now() - Duration::from_secs(5);
        let a1 = abr.on_feedback(NetworkFeedback {
            rtt_ms: 210,
            loss_permille: 45,
            recv_fps: 28.0,
            decode_ms: 6.0,
        });
        assert!(a1.new_tier.is_none());
        abr.last_adjust = Instant::now() - Duration::from_secs(5);
        let a2 = abr.on_feedback(NetworkFeedback {
            rtt_ms: 220,
            loss_permille: 50,
            recv_fps: 24.0,
            decode_ms: 6.0,
        });
        assert_eq!(a2.new_tier, Some(QualityPreset::Fast));

        // Simulate 3 crisp LAN windows -> steps back up Fast -> Balanced (1080p60)
        for step in 0..3 {
            abr.last_adjust = Instant::now() - Duration::from_secs(5);
            let act = abr.on_feedback(NetworkFeedback {
                rtt_ms: 8,
                loss_permille: 0,
                recv_fps: 60.0,
                decode_ms: 3.5,
            });
            if step == 2 {
                assert_eq!(act.new_tier, Some(QualityPreset::Balanced));
            }
        }
    }
}
