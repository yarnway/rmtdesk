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
    last_adjust: Option<Instant>,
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
            last_adjust: None,
        }
    }

    pub fn set_preset(&mut self, preset: QualityPreset) -> (QualityPreset, u32) {
        self.requested_preset = preset;
        self.effective_tier = preset.initial_tier();
        self.current_bitrate = self.effective_tier.bitrate_bps();
        self.bad_streak = 0;
        self.good_streak = 0;
        self.last_adjust = Some(Instant::now());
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

        let max_br = self.effective_tier.bitrate_bps();
        let min_br = self.effective_tier.min_abr_bitrate_bps();
        let automatic = self.requested_preset == QualityPreset::Auto;
        let rtt_inflated =
            self.ema_rtt_ms > (self.baseline_rtt_ms * 1.8).max(self.baseline_rtt_ms + 35.0);
        let congested = fb.loss_permille >= 20 || rtt_inflated || fb.rtt_ms >= 180;
        let active_video = fb.recv_fps >= self.effective_tier.max_fps() as f32 * 0.45;
        let frame_budget_ms = 1000.0 / self.effective_tier.max_fps() as f32;
        let slow_decode = automatic && active_video && fb.decode_ms > frame_budget_ms;
        let crisp_link = !congested
            && fb.loss_permille <= 2
            && fb.rtt_ms <= 140
            && active_video
            && (0.0..=frame_budget_ms * 0.7).contains(&fb.decode_ms)
            && fb.decode_ms > 0.0;

        if congested || slow_decode {
            self.bad_streak = self.bad_streak.saturating_add(1);
        } else {
            self.bad_streak = 0;
        }
        if crisp_link {
            self.good_streak = self.good_streak.saturating_add(1);
        } else {
            self.good_streak = 0;
        }

        if self.last_adjust.is_some_and(|t| t.elapsed() < Duration::from_millis(1200)) {
            return AbrAction::default();
        }
        let mut action = AbrAction::default();

        if congested || slow_decode {
            let factor = if fb.loss_permille >= 60 { 0.65 } else { 0.78 };
            let backed_off = (self.current_bitrate as f64 * factor) as u32;
            if automatic && self.bad_streak >= 2 {
                if let Some(lower) = step_down_tier(self.effective_tier) {
                    self.effective_tier = lower;
                    self.current_bitrate =
                        backed_off.clamp(lower.min_abr_bitrate_bps(), lower.bitrate_bps());
                    self.bad_streak = 0;
                    self.last_adjust = Some(Instant::now());
                    action.new_tier = Some(lower);
                    action.new_bitrate = Some(self.current_bitrate);
                    return action;
                }
            }

            let next = backed_off.max(min_br);
            if next != self.current_bitrate {
                self.current_bitrate = next;
                self.last_adjust = Some(Instant::now());
                action.new_bitrate = Some(next);
            }
        } else if crisp_link {
            if self.current_bitrate < max_br {
                let bumped = ((self.current_bitrate as f64 * 1.15) as u32)
                    .max(self.current_bitrate + 400_000)
                    .min(max_br);
                if bumped != self.current_bitrate {
                    self.current_bitrate = bumped;
                    self.last_adjust = Some(Instant::now());
                    action.new_bitrate = Some(bumped);
                }
            } else if automatic && self.good_streak >= 6 {
                if let Some(higher) = step_up_tier(self.effective_tier) {
                    self.effective_tier = higher;
                    self.current_bitrate = (self.current_bitrate * 6 / 5)
                        .clamp(higher.min_abr_bitrate_bps(), higher.bitrate_bps());
                    self.good_streak = 0;
                    self.last_adjust = Some(Instant::now());
                    action.new_tier = Some(higher);
                    action.new_bitrate = Some(self.current_bitrate);
                }
            }
        } else if active_video && fb.loss_permille <= 5 && self.current_bitrate < max_br {
            let bumped = ((self.current_bitrate as f64 * 1.10) as u32)
                .max(self.current_bitrate + 300_000)
                .min(max_br);
            if bumped != self.current_bitrate {
                self.current_bitrate = bumped;
                self.last_adjust = Some(Instant::now());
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
        abr.last_adjust = None;
        let a1 = abr.on_feedback(NetworkFeedback {
            rtt_ms: 210,
            loss_permille: 45,
            recv_fps: 28.0,
            decode_ms: 6.0,
        });
        assert!(a1.new_tier.is_none());
        abr.last_adjust = None;
        let a2 = abr.on_feedback(NetworkFeedback {
            rtt_ms: 220,
            loss_permille: 50,
            recv_fps: 24.0,
            decode_ms: 6.0,
        });
        assert_eq!(a2.new_tier, Some(QualityPreset::Fast));

        // Recovery requires sustained clean, active video, even on a stable off-site link.
        for step in 0..6 {
            abr.last_adjust = None;
            let act = abr.on_feedback(NetworkFeedback {
                rtt_ms: 70,
                loss_permille: 0,
                recv_fps: 60.0,
                decode_ms: 3.5,
            });
            if step == 5 {
                assert_eq!(act.new_tier, Some(QualityPreset::Balanced));
                assert_eq!(act.new_bitrate, Some(3_000_000));
            } else {
                assert!(act.new_tier.is_none());
            }
        }
    }

    #[test]
    fn auto_quality_does_not_raise_bitrate_on_a_lossy_downgrade() {
        let mut abr = AbrController::new(QualityPreset::Auto);
        abr.current_bitrate = QualityPreset::Balanced.min_abr_bitrate_bps();
        let lossy = NetworkFeedback {
            rtt_ms: 85,
            loss_permille: 65,
            recv_fps: 30.0,
            decode_ms: 5.0,
        };
        assert!(abr.on_feedback(lossy).new_tier.is_none());
        let action = abr.on_feedback(lossy);
        assert_eq!(action.new_tier, Some(QualityPreset::Fast));
        assert!(action.new_bitrate.unwrap() < QualityPreset::Balanced.min_abr_bitrate_bps());
    }

    #[test]
    fn idle_feedback_interrupts_a_promotion_streak() {
        let mut abr = AbrController::new(QualityPreset::Auto);
        let mut feedback = NetworkFeedback {
            rtt_ms: 18,
            loss_permille: 0,
            recv_fps: 55.0,
            decode_ms: 4.0,
        };
        for _ in 0..5 {
            assert!(abr.on_feedback(feedback).new_tier.is_none());
        }
        feedback.recv_fps = 0.0;
        assert!(abr.on_feedback(feedback).new_tier.is_none());
        feedback.recv_fps = 55.0;
        assert!(abr.on_feedback(feedback).new_tier.is_none());
        assert_eq!(abr.good_streak, 1);
    }
}
