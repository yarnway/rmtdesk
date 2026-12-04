use std::time::{Duration, Instant};

use rmtdesk_proto::session::{NetworkFeedback, QualityPreset};

const ADJUST_INTERVAL: Duration = Duration::from_millis(1200);
const PROMOTION_HOLD: Duration = Duration::from_secs(5);
const CLEAN_WINDOWS_TO_PROMOTE: u8 = 6;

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
    last_downgrade: Option<Instant>,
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
            last_downgrade: None,
        }
    }

    pub fn set_preset(&mut self, preset: QualityPreset) -> (QualityPreset, u32) {
        self.requested_preset = preset;
        self.effective_tier = preset.initial_tier();
        self.current_bitrate = self.effective_tier.bitrate_bps();
        self.bad_streak = 0;
        self.good_streak = 0;
        self.last_adjust = Some(Instant::now());
        self.last_downgrade = None;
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
        self.on_feedback_at(fb, Instant::now())
    }

    fn on_feedback_at(&mut self, fb: NetworkFeedback, now: Instant) -> AbrAction {
        let rtt = fb.rtt_ms as f32;
        if rtt > 0.0 {
            if self.baseline_rtt_ms <= 0.0 {
                self.baseline_rtt_ms = rtt;
                self.ema_rtt_ms = rtt;
            } else {
                self.ema_rtt_ms = self.ema_rtt_ms * 0.75 + rtt * 0.25;
                let weight = if rtt < self.baseline_rtt_ms {
                    0.10
                } else {
                    0.005
                };
                self.baseline_rtt_ms += (rtt - self.baseline_rtt_ms) * weight;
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
        // Judge queuing relative to the path's floor. A stable, long RTT still carries video.
        let queue_threshold = self.baseline_rtt_ms + (self.baseline_rtt_ms * 0.35).max(35.0);
        let delayed =
            (rtt > queue_threshold && self.ema_rtt_ms > queue_threshold) || fb.rtt_ms >= 450;
        let lossy = fb.loss_permille >= 20;
        let active_video =
            fb.recv_fps.is_finite() && fb.recv_fps >= self.effective_tier.max_fps() as f32 * 0.45;
        let frame_budget_ms = 1000.0 / self.effective_tier.max_fps() as f32;
        let measured_decode = fb.decode_ms.is_finite() && fb.decode_ms > 0.0;
        let slow_decode =
            automatic && active_video && measured_decode && fb.decode_ms > frame_budget_ms;
        let under_pressure = lossy || delayed || slow_decode;
        let crisp_link = !under_pressure
            && fb.loss_permille <= 2
            && active_video
            && measured_decode
            && fb.decode_ms <= frame_budget_ms * 0.7;

        if under_pressure {
            self.bad_streak = self.bad_streak.saturating_add(1);
        } else {
            self.bad_streak = 0;
        }
        if crisp_link {
            self.good_streak = self.good_streak.saturating_add(1);
        } else {
            self.good_streak = 0;
        }

        if self
            .last_adjust
            .is_some_and(|t| now.duration_since(t) < ADJUST_INTERVAL)
        {
            return AbrAction::default();
        }
        let mut action = AbrAction::default();

        if under_pressure {
            // Viewer feedback runs twice per ping. Delay alone needs more than one RTT measurement.
            let evidence = if lossy || slow_decode { 2 } else { 3 };
            let sustained = self.bad_streak >= evidence;
            if !sustained && fb.loss_permille < 40 && fb.rtt_ms < 600 {
                return action;
            }
            let factor = if fb.loss_permille >= 60 { 0.65 } else { 0.78 };
            let backed_off = (self.current_bitrate as f64 * factor) as u32;
            if automatic && sustained {
                if let Some(lower) = step_down_tier(self.effective_tier) {
                    self.effective_tier = lower;
                    self.current_bitrate =
                        backed_off.clamp(lower.min_abr_bitrate_bps(), lower.bitrate_bps());
                    self.bad_streak = 0;
                    self.last_adjust = Some(now);
                    self.last_downgrade = Some(now);
                    action.new_tier = Some(lower);
                    action.new_bitrate = Some(self.current_bitrate);
                    return action;
                }
            }

            let next = backed_off.max(min_br);
            if next != self.current_bitrate {
                self.current_bitrate = next;
                self.last_adjust = Some(now);
                action.new_bitrate = Some(next);
            }
        } else if crisp_link {
            if self.current_bitrate < max_br {
                let bumped = ((self.current_bitrate as f64 * 1.15) as u32)
                    .max(self.current_bitrate + 400_000)
                    .min(max_br);
                if bumped != self.current_bitrate {
                    self.current_bitrate = bumped;
                    self.last_adjust = Some(now);
                    action.new_bitrate = Some(bumped);
                }
            } else if automatic
                && self.good_streak >= CLEAN_WINDOWS_TO_PROMOTE
                && self
                    .last_downgrade
                    .is_none_or(|t| now.duration_since(t) >= PROMOTION_HOLD)
            {
                if let Some(higher) = step_up_tier(self.effective_tier) {
                    self.effective_tier = higher;
                    self.current_bitrate = (self.current_bitrate * 6 / 5)
                        .clamp(higher.min_abr_bitrate_bps(), higher.bitrate_bps());
                    self.good_streak = 0;
                    self.last_adjust = Some(now);
                    action.new_tier = Some(higher);
                    action.new_bitrate = Some(self.current_bitrate);
                }
            }
        } else if active_video
            && measured_decode
            && fb.loss_permille <= 5
            && self.current_bitrate < max_br
        {
            let bumped = ((self.current_bitrate as f64 * 1.10) as u32)
                .max(self.current_bitrate + 300_000)
                .min(max_br);
            if bumped != self.current_bitrate {
                self.current_bitrate = bumped;
                self.last_adjust = Some(now);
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
        let start = Instant::now();
        // Simulate two sustained high-loss windows -> steps down Balanced -> Fast (720p30)
        let a1 = abr.on_feedback_at(
            NetworkFeedback {
                rtt_ms: 210,
                loss_permille: 45,
                recv_fps: 28.0,
                decode_ms: 6.0,
            },
            start,
        );
        assert!(a1.new_tier.is_none());
        let downgrade = start + Duration::from_millis(1500);
        let a2 = abr.on_feedback_at(
            NetworkFeedback {
                rtt_ms: 220,
                loss_permille: 50,
                recv_fps: 24.0,
                decode_ms: 6.0,
            },
            downgrade,
        );
        assert_eq!(a2.new_tier, Some(QualityPreset::Fast));

        // Recovery requires sustained clean, active video, even on a stable off-site link.
        for step in 0..6 {
            let act = abr.on_feedback_at(
                NetworkFeedback {
                    rtt_ms: 70,
                    loss_permille: 0,
                    recv_fps: 60.0,
                    decode_ms: 3.5,
                },
                downgrade + PROMOTION_HOLD + Duration::from_millis(500 * step),
            );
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

    fn feedback(rtt_ms: u32, loss_permille: u16, recv_fps: f32, decode_ms: f32) -> NetworkFeedback {
        NetworkFeedback {
            rtt_ms,
            loss_permille,
            recv_fps,
            decode_ms,
        }
    }

    fn replay(trace: impl IntoIterator<Item = NetworkFeedback>) -> Vec<(QualityPreset, u32)> {
        let start = Instant::now();
        let mut abr = AbrController::new(QualityPreset::Auto);
        trace
            .into_iter()
            .enumerate()
            .map(|(window, feedback)| {
                abr.on_feedback_at(feedback, start + Duration::from_millis(500 * window as u64));
                (abr.effective_tier, abr.current_bitrate())
            })
            .collect()
    }

    #[test]
    fn replay_stable_long_distance_keeps_quality() {
        let states = replay([feedback(220, 0, 55.0, 4.0); 18]);
        assert!(states
            .iter()
            .all(|&(tier, bitrate)| tier != QualityPreset::Fast
                && bitrate >= QualityPreset::Balanced.bitrate_bps()));
        assert_eq!(states.last().unwrap().0, QualityPreset::Detail);
        println!("Stable 220 ms route at 8.5 s: {:?}", states.last().unwrap());
    }

    #[test]
    fn replay_one_delayed_ping_does_not_reduce_quality() {
        let states = replay(
            [feedback(55, 0, 55.0, 4.0); 3]
                .into_iter()
                .chain([feedback(320, 0, 55.0, 4.0); 2])
                .chain([feedback(55, 0, 55.0, 4.0); 4]),
        );
        let lowest = states.iter().map(|&(_, bitrate)| bitrate).min().unwrap();
        assert_eq!(lowest, QualityPreset::Balanced.bitrate_bps());
        assert!(states
            .iter()
            .all(|&(tier, _)| tier == QualityPreset::Balanced));
        println!("Isolated delayed ping, lowest bitrate: {lowest} bps");
    }

    #[test]
    fn replay_sustained_queue_reduces_quality_then_recovers() {
        let states = replay(
            [feedback(60, 0, 55.0, 4.0); 4]
                .into_iter()
                .chain([feedback(300, 0, 38.0, 5.0); 7])
                .chain([feedback(75, 0, 36.0, 5.0); 20]),
        );
        let first_low = states
            .iter()
            .position(|&(tier, _)| tier == QualityPreset::Fast)
            .unwrap();
        assert!(
            (6..=7).contains(&first_low),
            "expected downshift within three or four delayed windows"
        );
        assert!(states[11..16]
            .iter()
            .all(|&(tier, _)| tier == QualityPreset::Fast));
        assert_eq!(states.last().unwrap().0, QualityPreset::Balanced);
        assert!(states
            .iter()
            .all(
                |&(tier, bitrate)| (tier.min_abr_bitrate_bps()..=tier.bitrate_bps())
                    .contains(&bitrate)
            ));
        println!(
            "Sustained queue downshift at {} ms, recovered to {:?}",
            first_low * 500,
            states.last().unwrap().0
        );
    }

    #[test]
    fn replay_decoder_backlog_triggers_downshift_on_a_healthy_link() {
        let states = replay(
            [feedback(35, 0, 56.0, 4.0); 3]
                .into_iter()
                .chain([feedback(35, 0, 56.0, 25.0)])
                .chain([feedback(35, 0, 56.0, 4.0)])
                .chain([feedback(35, 0, 56.0, 32.0); 4]),
        );
        assert_eq!(
            states[3],
            (
                QualityPreset::Balanced,
                QualityPreset::Balanced.bitrate_bps()
            )
        );
        assert_eq!(states[6].0, QualityPreset::Fast);
    }

    #[test]
    fn replay_missing_and_invalid_samples_do_not_train_the_latency_floor() {
        let states = replay(
            [feedback(0, 0, 0.0, 0.0); 7]
                .into_iter()
                .chain([feedback(0, 0, f32::INFINITY, f32::NAN); 4])
                .chain([feedback(220, 0, 55.0, 4.0); 6]),
        );
        assert!(states[..11].iter().all(|&state| state
            == (
                QualityPreset::Balanced,
                QualityPreset::Balanced.bitrate_bps()
            )));
        assert_eq!(states.last().unwrap().0, QualityPreset::Detail);
    }
}
