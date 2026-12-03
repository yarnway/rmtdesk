use rmtdesk_ffi::platform::{enum_monitors, virtual_screen_rect};
use rmtdesk_proto::session::{MonitorInfo, ALL_MONITORS_INDEX};

#[derive(Debug, Clone, Copy)]
pub enum CaptureSource {
    /// Capture real OS monitor via DXGI/GDI (Windows) or ScreenCaptureKit/CGDisplay (macOS)
    Native,
    /// Single animated synthetic desktop surface for automated E2E CI testing without interactive display
    Synthetic { width: u32, height: u32 },
    /// Dual-display synthetic desktop (Primary 1920x1080 + Secondary 1280x720) for multi-monitor E2E tests
    SyntheticDual,
}

#[derive(Debug, Clone, Copy)]
pub enum AudioSource {
    /// Capture real Windows WASAPI loopback system sound
    NativeLoopback,
    /// Generate a 440 Hz stereo test tone for automated E2E audio verification
    SyntheticTone,
    Disabled,
}

pub(super) fn enumerate_source_monitors(source: CaptureSource) -> Vec<MonitorInfo> {
    match source {
        CaptureSource::Native => {
            let m = enum_monitors();
            if m.is_empty() {
                vec![MonitorInfo {
                    index: 0,
                    name: "Primary Display".into(),
                    left: 0,
                    top: 0,
                    width: 1280,
                    height: 720,
                    is_primary: true,
                }]
            } else {
                m
            }
        }
        CaptureSource::Synthetic { width, height } => vec![MonitorInfo {
            index: 0,
            name: "Synthetic-Display".into(),
            left: 0,
            top: 0,
            width,
            height,
            is_primary: true,
        }],
        CaptureSource::SyntheticDual => vec![
            MonitorInfo {
                index: 0,
                name: "Primary-1080p".into(),
                left: 0,
                top: 0,
                width: 1920,
                height: 1080,
                is_primary: true,
            },
            MonitorInfo {
                index: 1,
                name: "Secondary-720p".into(),
                left: 1920,
                top: 0,
                width: 1280,
                height: 720,
                is_primary: false,
            },
        ],
    }
}

pub(super) fn resolve_monitor_rect(
    source: CaptureSource,
    monitors: &[MonitorInfo],
    active_monitor: u32,
) -> MonitorInfo {
    if active_monitor == ALL_MONITORS_INDEX {
        if matches!(source, CaptureSource::Native) {
            return virtual_screen_rect();
        }
        let min_l = monitors.iter().map(|m| m.left).min().unwrap_or(0);
        let min_t = monitors.iter().map(|m| m.top).min().unwrap_or(0);
        let max_r = monitors
            .iter()
            .map(|m| (m.left as i64).saturating_add(m.width as i64))
            .max()
            .unwrap_or(1920);
        let max_b = monitors
            .iter()
            .map(|m| (m.top as i64).saturating_add(m.height as i64))
            .max()
            .unwrap_or(1080);
        return MonitorInfo {
            index: ALL_MONITORS_INDEX,
            name: "全部屏幕（全景联合视图）".into(),
            left: min_l,
            top: min_t,
            width: (max_r - min_l as i64).clamp(64, u32::MAX as i64) as u32,
            height: (max_b - min_t as i64).clamp(64, u32::MAX as i64) as u32,
            is_primary: false,
        };
    }
    monitors
        .get(active_monitor as usize)
        .or_else(|| monitors.first())
        .cloned()
        .unwrap_or_else(virtual_screen_rect)
}

pub(super) fn normalize_monitor_index(idx: u32, monitors: &[MonitorInfo]) -> u32 {
    if idx == ALL_MONITORS_INDEX {
        if monitors.len() > 1 {
            ALL_MONITORS_INDEX
        } else {
            0
        }
    } else if (idx as usize) < monitors.len() {
        idx
    } else {
        0
    }
}

pub(super) fn draw_synthetic_frame(bgra: &mut [u8], w: u32, h: u32, tick: u32) {
    let w_usize = w as usize;
    let h_usize = h as usize;
    let stride = w_usize * 4;
    let bar_w = 120usize.min(w_usize);
    let bar_x = (tick.wrapping_mul(16) % (w.saturating_sub(120).max(1))) as usize;

    // Initialize static checkerboard + header once on tick 0; subsequent ticks only repaint the 64px moving bar band.
    if tick == 0 {
        for y in 0..h_usize {
            let row = &mut bgra[y * stride..(y + 1) * stride];
            if y < 96 {
                row.as_chunks_mut::<4>().0.fill([55, 45, 25, 255]);
            } else {
                let tile_y = y / 64;
                for (x, px) in row.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                    let v = if ((x / 64) + tile_y) % 2 == 0 { 242 } else { 228 };
                    *px = [v, v, v - 4, 255];
                }
            }
        }
    }

    let y_end = 80usize.min(h_usize);
    for y in 16usize.min(y_end)..y_end {
        let row = &mut bgra[y * stride..(y + 1) * stride];
        row.as_chunks_mut::<4>().0.fill([55, 45, 25, 255]);
        let bx_end = (bar_x + bar_w).min(w_usize);
        row[bar_x * 4..bx_end * 4]
            .as_chunks_mut::<4>()
            .0
            .fill([220, 238, 90, 255]);
    }
}
