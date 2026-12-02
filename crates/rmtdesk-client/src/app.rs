use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::{Duration, Instant};

use eframe::egui::{
    self, Align, Align2, Color32, ColorImage, Frame, Layout, Margin, RichText, Rounding, Sense,
    Shadow, Stroke, TextureHandle, TextureOptions, Vec2, ViewportCommand,
};
use tokio::runtime::Handle as TokioHandle;
use tokio::sync::{mpsc, Mutex};

use rmtdesk_ffi::platform::{
    autostart_is_enabled, clipboard_get_text, clipboard_sequence, clipboard_set_text,
    enum_monitors, launch_msi_installer, open_url, pick_file_to_send, set_autostart,
    set_prevent_sleep, window_post_close, window_set_visible,
};
use rmtdesk_ffi::tray::{SystemTray, TrayEvent};
use rmtdesk_net::file_transfer::{default_receive_dir, FileTransferProgress, TransferStatus};
use rmtdesk_net::session_mgr::{
    run_host_session, start_viewer_session, AudioSource, CaptureSource, DecodedVideoFrame,
    HostConsentDecision, HostConsentRequest, HostControlCmd, HostEvent, HostSessionConfig,
    HostSessionStats, ViewerCmd, ViewerHandle, ViewerPhase, ViewerStats,
};
use rmtdesk_net::signaling_client::{IncomingPairInfo, SignalingClient, SignalingStatus};
use rmtdesk_proto::identity::{DeviceId, DeviceIdentity};
use rmtdesk_proto::invite::{
    format_invite_text, parse_invite_text, InviteManager, RemoteAuthMode, INVITE_TTL,
};
use rmtdesk_proto::session::{
    InputEvent, MonitorInfo, MouseMode, QualityPreset, ShortcutKind, ALL_MONITORS_INDEX,
};
use rmtdesk_proto::signaling::{ActiveTransportKind, OsKind, TransportPreference};
use rmtdesk_server::{start_server, RunningServer, ServerConfig};

use crate::config::{AppConfig, MacKeyMapping, SavedDevice};
use crate::icon::build_app_icon;
use crate::theme::{
    apply_theme, compact_input, danger_button, hairline_divider, hero_card, hero_pill_button,
    install_fonts, primary_button, secondary_button, segmented_tabs, status_pill,
    styled_input_with_action, surface_card, toggle_row, toggle_switch, Palette, StyledInput,
};
use crate::updater::{
    spawn_check_update, spawn_download_update, UpdateState, GITHUB_RELEASES_PAGE, GITHUB_REPO_URL,
};
use crate::viewer_input::ViewerInputTracker;

const MAIN_WIN_TITLE: &str = "RMTDesk";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NavTab {
    Remote,
    Devices,
    Settings,
    About,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SettingsTab {
    General,
    Security,
    Keyboard,
    Network,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CodeTab {
    Temporary,
    Permanent,
}

#[derive(Debug, Clone, Copy)]
struct HostRuntimePrefs {
    auto_clipboard: bool,
    share_audio_default: bool,
    allow_file_transfer: bool,
}

struct PendingConsentUi {
    req: HostConsentRequest,
    allow_control: bool,
    allow_audio: bool,
    selected_monitor: u32,
}

struct ToastNotice {
    message: String,
    is_error: bool,
    expires_at: Instant,
}

pub struct RmtDeskApp {
    rt: TokioHandle,
    data_dir: PathBuf,
    config: AppConfig,
    identity: Arc<DeviceIdentity>,
    invites: Arc<Mutex<InviteManager>>,
    capture_source: CaptureSource,

    // Lock-free UI snapshot of active temporary & permanent verification codes
    cached_temp_code: Option<(String, u64)>,
    cached_perm_code: Option<String>,

    // Window geometry tracking
    pending_win_size: Option<(f32, f32, Instant)>,
    pending_minimized_frames: u8,

    // Passive clipboard invite recognition (zero-overhead sequence check)
    last_clip_seq: u32,
    detected_clip_invite: Option<(DeviceId, String)>,

    // System tray & lifecycle
    tray: Option<SystemTray>,
    tray_quit_flag: Arc<AtomicBool>,
    tray_rx: std::sync::mpsc::Receiver<TrayEvent>,
    last_tray_tip: String,
    close_confirm_open: bool,
    allow_close_now: bool,

    // Networking & embedded server
    signaling: Arc<SignalingClient>,
    embedded_server: Option<RunningServer>,
    lan_ip_hint: String,

    // Active Host state (runs in background Tokio dispatcher even while hidden in tray)
    host_ui_ev_rx: std::sync::mpsc::Receiver<HostEvent>,
    host_ctrl_slot: Arc<StdMutex<Option<mpsc::Sender<HostControlCmd>>>>,
    viewer_active_flag: Arc<AtomicBool>,
    host_prefs: Arc<StdMutex<HostRuntimePrefs>>,
    host_dispatch_task: Option<tokio::task::JoinHandle<()>>,
    pending_consent: Option<PendingConsentUi>,
    active_host_stats: Option<HostSessionStats>,

    // Active Viewer state
    viewer: Option<ViewerHandle>,
    viewer_wake_task: Option<tokio::task::JoinHandle<()>>,
    viewer_phase: Option<ViewerPhase>,
    video_texture: Option<TextureHandle>,
    last_frame_seq: u32,
    input_tracker: ViewerInputTracker,
    view_only_mode: bool,
    pill_expanded: bool,
    monitor_popover_open: bool,
    is_fullscreen: bool,
    video_fit_window: bool,
    audio_muted: bool,
    audio_volume: f32,
    latest_transfer: Option<FileTransferProgress>,
    transfer_dismissed_id: u64,

    // Multi-monitor & Online Updater state
    local_monitors: Vec<MonitorInfo>,
    update_state: Arc<StdMutex<UpdateState>>,

    // UI Form state
    nav_tab: NavTab,
    settings_tab: SettingsTab,
    code_tab: CodeTab,
    target_id_input: String,
    code_input: String,
    show_connect_code: bool,
    permanent_code_input: String,
    show_permanent_code: bool,
    quality_input: QualityPreset,
    transport_input: TransportPreference,
    server_addr_input: String,
    server_token_input: String,
    embedded_port_input: String,
    toast: Option<ToastNotice>,
}

impl RmtDeskApp {
    pub fn new(
        cc: &eframe::CreationContext<'_>,
        rt: TokioHandle,
        data_dir: PathBuf,
        mut config: AppConfig,
        identity: Arc<DeviceIdentity>,
        capture_source: CaptureSource,
        start_minimized: bool,
    ) -> Self {
        install_fonts(&cc.egui_ctx);
        apply_theme(&cc.egui_ctx, config.dark_mode);

        // Sync autostart toggle with live OS registry & apply prevent-sleep preference
        config.autostart_enabled = autostart_is_enabled();
        if config.prevent_sleep {
            let _ = set_prevent_sleep(true);
        }

        let invites = Arc::new(Mutex::new(InviteManager::new()));
        let mut initial_perm_input = String::new();
        let initial_temp_snap;
        let mut initial_perm_snap = None;
        {
            let mut mgr = invites.blocking_lock();
            mgr.set_allow_remote_assist(config.allow_remote_assist);
            mgr.set_auth_mode(config.remote_auth_mode);
            let inv = mgr.generate().clone();
            let rem = inv.remaining_secs();
            initial_temp_snap = Some((inv.code, rem));
            if let Some(pwd) = config.load_permanent_code() {
                initial_perm_input = pwd.clone();
                initial_perm_snap = Some(pwd.clone());
                mgr.set_permanent_code(Some(pwd), config.permanent_code_auto_accept);
            }
        }
        let initial_code_tab = match config.remote_auth_mode {
            RemoteAuthMode::CustomCode => CodeTab::Permanent,
            RemoteAuthMode::TemporaryCode => CodeTab::Temporary,
            _ => {
                if initial_perm_input.is_empty() {
                    CodeTab::Temporary
                } else {
                    CodeTab::Permanent
                }
            }
        };

        // Default auto-start embedded signaling + UDP/TCP relay server (port-sharing safe!)
        let mut embedded_server = None;
        if config.embedded_server_enabled {
            match start_embedded_server_blocking(
                &rt,
                config.embedded_server_port,
                &config.server_token,
            ) {
                Ok(srv) => {
                    config.server_addr = format!("127.0.0.1:{}", srv.tcp_addr.port());
                    embedded_server = Some(srv);
                }
                Err(e) if e.kind() == std::io::ErrorKind::AddrInUse => {
                    config.server_addr = format!("127.0.0.1:{}", config.embedded_server_port);
                }
                Err(_) => {}
            }
        }

        let _rt_guard = rt.enter();
        let token = non_empty_opt(&config.server_token);
        let (sig, pair_rx_async) =
            SignalingClient::connect(config.server_addr.clone(), token, identity.device_id());
        let host_ctrl_slot = Arc::new(StdMutex::new(None));
        let viewer_active_flag = Arc::new(AtomicBool::new(false));
        let host_prefs = Arc::new(StdMutex::new(HostRuntimePrefs {
            auto_clipboard: config.auto_clipboard,
            share_audio_default: config.share_audio_default,
            allow_file_transfer: config.allow_file_transfer,
        }));
        let (host_ui_ev_rx, host_dispatch_task) = spawn_host_background_dispatcher(
            &rt,
            pair_rx_async,
            HostDispatcherDeps {
                identity: Arc::clone(&identity),
                invites: Arc::clone(&invites),
                capture_source,
                host_ctrl_slot: Arc::clone(&host_ctrl_slot),
                viewer_active_flag: Arc::clone(&viewer_active_flag),
                host_prefs: Arc::clone(&host_prefs),
                ctx: cc.egui_ctx.clone(),
            },
        );

        // Native Windows System Tray icon + right-click context menu
        let tray_quit_flag = Arc::new(AtomicBool::new(false));
        let (tray_tx, tray_rx) = std::sync::mpsc::channel::<TrayEvent>();
        let icon_data = build_app_icon();
        let my_id_compact = identity.device_id().to_compact();
        let my_id_grouped = identity.device_id().to_grouped();
        let tray_tip = format!("RMTDesk · {my_id_grouped}");
        let tray_quit_cb = Arc::clone(&tray_quit_flag);
        let tray_ctx = cc.egui_ctx.clone();
        let tray = SystemTray::new(&icon_data.rgba, icon_data.width, &tray_tip, move |ev| {
            match ev {
                TrayEvent::ShowMainWindow => {
                    let _ = window_set_visible(MAIN_WIN_TITLE, true);
                    tray_ctx.request_repaint();
                }
                TrayEvent::CopyDeviceId => {
                    let _ = clipboard_set_text(&my_id_compact);
                }
                TrayEvent::QuitApp => {
                    tray_quit_cb.store(true, Ordering::SeqCst);
                    let _ = window_post_close(MAIN_WIN_TITLE);
                    tray_ctx.request_repaint();
                }
            }
            let _ = tray_tx.send(ev);
        });

        let mut input_tracker = ViewerInputTracker::default();
        input_tracker.mac_key_mapping = config.mac_key_mapping;
        input_tracker.pass_system_shortcuts = config.pass_system_shortcuts;
        let local_monitors = enum_monitors();
        let default_view_only = config.default_view_only;

        Self {
            rt,
            data_dir,
            quality_input: config.default_quality,
            transport_input: config.transport_pref,
            server_addr_input: config.server_addr.clone(),
            server_token_input: config.server_token.clone(),
            embedded_port_input: config.embedded_server_port.to_string(),
            config,
            identity,
            invites,
            capture_source,
            cached_temp_code: initial_temp_snap,
            cached_perm_code: initial_perm_snap,
            pending_win_size: None,
            pending_minimized_frames: if start_minimized { 3 } else { 0 },
            last_clip_seq: clipboard_sequence(),
            detected_clip_invite: None,
            tray,
            tray_quit_flag,
            tray_rx,
            last_tray_tip: tray_tip,
            close_confirm_open: false,
            allow_close_now: false,
            signaling: Arc::new(sig),
            embedded_server,
            lan_ip_hint: detect_lan_ip(),
            host_ui_ev_rx,
            host_ctrl_slot,
            viewer_active_flag,
            host_prefs,
            host_dispatch_task: Some(host_dispatch_task),
            pending_consent: None,
            active_host_stats: None,
            viewer: None,
            viewer_wake_task: None,
            viewer_phase: None,
            video_texture: None,
            last_frame_seq: 0,
            input_tracker,
            view_only_mode: default_view_only,
            pill_expanded: false,
            monitor_popover_open: false,
            is_fullscreen: false,
            video_fit_window: true,
            audio_muted: false,
            audio_volume: 1.0,
            latest_transfer: None,
            transfer_dismissed_id: 0,
            local_monitors,
            update_state: Arc::new(StdMutex::new(UpdateState::Idle)),
            nav_tab: NavTab::Remote,
            settings_tab: SettingsTab::General,
            code_tab: initial_code_tab,
            target_id_input: String::new(),
            code_input: String::new(),
            show_connect_code: false,
            permanent_code_input: initial_perm_input,
            show_permanent_code: false,
            toast: None,
        }
    }

    fn show_toast(&mut self, msg: impl Into<String>, is_error: bool) {
        self.toast = Some(ToastNotice {
            message: msg.into(),
            is_error,
            expires_at: Instant::now() + Duration::from_secs(3),
        });
    }

    fn sync_host_prefs(&self) {
        if let Ok(mut prefs) = self.host_prefs.lock() {
            *prefs = HostRuntimePrefs {
                auto_clipboard: self.config.auto_clipboard,
                share_audio_default: self.config.share_audio_default,
                allow_file_transfer: self.config.allow_file_transfer,
            };
        }
    }

    fn sync_security_policy_to_invites(&self) {
        let mut mgr = self.invites.blocking_lock();
        mgr.set_allow_remote_assist(self.config.allow_remote_assist);
        mgr.set_auth_mode(self.config.remote_auth_mode);
    }

    fn refresh_invite_snapshot(&mut self) {
        if let Ok(mut mgr) = self.invites.try_lock() {
            if mgr.active().is_none() {
                mgr.generate();
            }
            self.cached_temp_code = mgr
                .active()
                .map(|inv| (inv.code.clone(), inv.remaining_secs()));
            self.cached_perm_code = mgr.permanent_code().map(str::to_string);
        }
    }

    fn check_clipboard_invite(&mut self) {
        if !self.config.clipboard_invite_detect || self.viewer.is_some() {
            self.detected_clip_invite = None;
            return;
        }
        let seq = clipboard_sequence();
        if seq == self.last_clip_seq {
            return;
        }
        self.last_clip_seq = seq;
        if let Ok(text) = clipboard_get_text() {
            if let Some((pid, pcode)) = parse_invite_text(&text) {
                if pid != self.identity.device_id() {
                    self.detected_clip_invite = Some((pid, pcode));
                }
            }
        }
    }

    fn refresh_local_monitors(&mut self) {
        self.local_monitors = enum_monitors();
        if self.config.default_host_monitor != ALL_MONITORS_INDEX
            && (self.config.default_host_monitor as usize) >= self.local_monitors.len()
        {
            self.config.default_host_monitor = 0;
        }
    }

    fn start_embedded_server_now(&mut self, ctx: &egui::Context) {
        if let Some(mut old) = self.embedded_server.take() {
            old.shutdown();
        }
        match start_embedded_server_blocking(
            &self.rt,
            self.config.embedded_server_port,
            &self.config.server_token,
        ) {
            Ok(srv) => {
                let port = srv.tcp_addr.port();
                self.config.embedded_server_enabled = true;
                self.config.server_addr = format!("127.0.0.1:{port}");
                self.server_addr_input = self.config.server_addr.clone();
                self.embedded_server = Some(srv);
                self.lan_ip_hint = detect_lan_ip();
                self.config.save(&self.data_dir);
                self.reconnect_signaling(ctx);
                self.show_toast(
                    format!("内置服务已启动 ({}:{})", self.lan_ip_hint, port),
                    false,
                );
            }
            Err(e) => {
                self.show_toast(format!("内置服务启动失败: {e}"), true);
            }
        }
    }

    fn stop_embedded_server_now(&mut self) {
        if let Some(mut srv) = self.embedded_server.take() {
            srv.shutdown();
        }
        self.config.embedded_server_enabled = false;
        self.config.save(&self.data_dir);
    }

    fn disconnect_viewer_now(&mut self, ctx: &egui::Context, notice: Option<String>) {
        if let Some(task) = self.viewer_wake_task.take() {
            task.abort();
        }
        if let Some(v) = self.viewer.take() {
            let _ = v.cmd_tx.try_send(ViewerCmd::Disconnect);
        }
        self.viewer_active_flag.store(false, Ordering::SeqCst);
        self.viewer_phase = None;
        self.video_texture = None;
        self.last_frame_seq = 0;
        self.latest_transfer = None;
        self.pill_expanded = false;
        self.monitor_popover_open = false;
        self.input_tracker.release_focus();
        if self.is_fullscreen {
            self.is_fullscreen = false;
            ctx.send_viewport_cmd(ViewportCommand::Fullscreen(false));
        }
        if let Some(msg) = notice {
            self.show_toast(msg, false);
        }
    }

    fn send_host_cmd(&self, cmd: HostControlCmd) {
        if let Ok(guard) = self.host_ctrl_slot.lock() {
            if let Some(ref tx) = *guard {
                let _ = tx.try_send(cmd);
            }
        }
    }

    fn stop_host_now(&mut self, reason: &str) {
        if let Some(pending) = self.pending_consent.take() {
            let _ = pending.req.decision_tx.send(HostConsentDecision {
                approved: false,
                allow_control: false,
                allow_audio: false,
                monitor_index: 0,
            });
        }
        if let Ok(mut guard) = self.host_ctrl_slot.lock() {
            if let Some(tx) = guard.take() {
                let _ = tx.try_send(HostControlCmd::Stop(reason.to_string()));
            }
        }
        self.active_host_stats = None;
    }

    fn shutdown_all(&mut self) {
        let _ = set_prevent_sleep(false);
        if let Some((w, h, _)) = self.pending_win_size.take() {
            self.config.window_width = w;
            self.config.window_height = h;
        }
        if let Some(task) = self.viewer_wake_task.take() {
            task.abort();
        }
        if let Some(v) = self.viewer.take() {
            let _ = v.cmd_tx.try_send(ViewerCmd::Disconnect);
        }
        self.viewer_active_flag.store(false, Ordering::SeqCst);
        self.stop_host_now("应用已退出");
        if let Some(task) = self.host_dispatch_task.take() {
            task.abort();
        }
        self.signaling.shutdown();
        if let Some(mut srv) = self.embedded_server.take() {
            srv.shutdown();
        }
        self.tray = None;
        self.config.save(&self.data_dir);
    }

    fn request_full_exit(&mut self, ctx: &egui::Context) {
        self.close_confirm_open = false;
        self.tray_quit_flag.store(true, Ordering::SeqCst);
        self.allow_close_now = true;
        self.shutdown_all();
        ctx.send_viewport_cmd(ViewportCommand::Close);
    }

    fn reconnect_signaling(&mut self, ctx: &egui::Context) {
        let _rt_guard = self.rt.enter();
        if let Some(task) = self.host_dispatch_task.take() {
            task.abort();
        }
        self.signaling.shutdown();
        let token = non_empty_opt(&self.config.server_token);
        let (sig, pair_rx_async) = SignalingClient::connect(
            self.config.server_addr.clone(),
            token,
            self.identity.device_id(),
        );
        self.signaling = Arc::new(sig);
        let (rx, task) = spawn_host_background_dispatcher(
            &self.rt,
            pair_rx_async,
            HostDispatcherDeps {
                identity: Arc::clone(&self.identity),
                invites: Arc::clone(&self.invites),
                capture_source: self.capture_source,
                host_ctrl_slot: Arc::clone(&self.host_ctrl_slot),
                viewer_active_flag: Arc::clone(&self.viewer_active_flag),
                host_prefs: Arc::clone(&self.host_prefs),
                ctx: ctx.clone(),
            },
        );
        self.host_ui_ev_rx = rx;
        self.host_dispatch_task = Some(task);
    }

    fn track_window_geometry(&mut self, ctx: &egui::Context) {
        if self.is_fullscreen {
            return;
        }
        let is_maximized = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
        if is_maximized {
            return;
        }
        let sz = ctx.screen_rect().size();
        if sz.x < 460.0 || sz.y < 360.0 || !sz.x.is_finite() || !sz.y.is_finite() {
            return;
        }
        let dw = (sz.x - self.config.window_width).abs();
        let dh = (sz.y - self.config.window_height).abs();
        if dw >= 2.0 || dh >= 2.0 {
            match self.pending_win_size {
                Some((pw, ph, _)) if (pw - sz.x).abs() < 1.0 && (ph - sz.y).abs() < 1.0 => {}
                _ => {
                    self.pending_win_size = Some((sz.x, sz.y, Instant::now()));
                }
            }
        }
        if let Some((pw, ph, since)) = self.pending_win_size {
            if since.elapsed() >= Duration::from_millis(800) {
                self.config.window_width = pw.clamp(460.0, 3840.0);
                self.config.window_height = ph.clamp(360.0, 2160.0);
                self.pending_win_size = None;
                self.config.save(&self.data_dir);
            }
        }
    }

    fn poll_background(&mut self, ctx: &egui::Context) {
        if self.pending_minimized_frames > 0 {
            self.pending_minimized_frames -= 1;
            if self.pending_minimized_frames == 0 {
                if self.tray.is_some() {
                    let _ = window_set_visible(MAIN_WIN_TITLE, false);
                }
            } else {
                ctx.request_repaint();
            }
        }

        if self
            .toast
            .as_ref()
            .is_some_and(|t| Instant::now() >= t.expires_at)
        {
            self.toast = None;
        }

        self.refresh_invite_snapshot();
        self.check_clipboard_invite();

        // 0. Drain System Tray events
        while let Ok(ev) = self.tray_rx.try_recv() {
            match ev {
                TrayEvent::ShowMainWindow => {
                    let _ = window_set_visible(MAIN_WIN_TITLE, true);
                }
                TrayEvent::CopyDeviceId => {
                    self.show_toast("已复制设备 ID", false);
                }
                TrayEvent::QuitApp => {
                    self.request_full_exit(ctx);
                    return;
                }
            }
        }

        // Keep tray tooltip reflecting live status
        if let Some(ref tray) = self.tray {
            let status_txt = if self.viewer.is_some() {
                if self.view_only_mode {
                    "远程观看中"
                } else {
                    "远程控制中"
                }
            } else if self.active_host_stats.is_some() {
                "屏幕共享中"
            } else if matches!(self.signaling.status(), SignalingStatus::Online { .. }) {
                "在线"
            } else {
                "连接中"
            };
            let next_tip = format!(
                "RMTDesk · {} ({})",
                status_txt,
                self.identity.device_id().to_grouped()
            );
            if next_tip != self.last_tray_tip {
                tray.set_tooltip(&next_tip);
                self.last_tray_tip = next_tip;
            }
        }

        // 1. Drain Host session events emitted by the 24/7 background Tokio dispatcher
        let mut host_events = Vec::new();
        while let Ok(ev) = self.host_ui_ev_rx.try_recv() {
            host_events.push(ev);
        }
        let share_audio_def = self.config.share_audio_default;
        let def_monitor = self.config.default_host_monitor;
        for ev in host_events {
            match ev {
                HostEvent::IncomingConsent(req) => {
                    let initial_mon = if def_monitor == ALL_MONITORS_INDEX && req.monitors.len() > 1
                    {
                        ALL_MONITORS_INDEX
                    } else if (def_monitor as usize) < req.monitors.len() {
                        def_monitor
                    } else {
                        0
                    };
                    self.pending_consent = Some(PendingConsentUi {
                        req,
                        allow_control: true,
                        allow_audio: share_audio_def,
                        selected_monitor: initial_mon,
                    });
                    self.nav_tab = NavTab::Remote;
                    let _ = window_set_visible(MAIN_WIN_TITLE, true);
                }
                HostEvent::SharingStarted(st) => {
                    self.pending_consent = None;
                    self.active_host_stats = Some(st);
                    self.refresh_invite_snapshot();
                }
                HostEvent::StatsUpdated(st) => {
                    self.active_host_stats = Some(st);
                }
                HostEvent::FileReceived { message, .. } => {
                    self.show_toast(format!("📁 {message}"), false);
                }
                HostEvent::InputReceived(_) => {}
                HostEvent::Ended(reason) => {
                    self.pending_consent = None;
                    self.active_host_stats = None;
                    self.show_toast(reason, false);
                }
            }
        }

        // 2. Poll Viewer phase, transfer progress & latest decoded RGBA frame
        let mut viewer_ended_msg = None;
        let mut new_recent: Option<(DeviceId, String, OsKind)> = None;
        if let Some(ref mut v) = self.viewer {
            if v.phase_rx.has_changed().unwrap_or(false) || self.viewer_phase.is_none() {
                let phase = v.phase_rx.borrow_and_update().clone();
                match &phase {
                    ViewerPhase::Streaming(st) => {
                        if !matches!(self.viewer_phase, Some(ViewerPhase::Streaming(_))) {
                            new_recent = Some((st.target_id, st.host_name.clone(), st.host_os));
                        }
                    }
                    ViewerPhase::Ended(msg) => {
                        viewer_ended_msg = Some(msg.clone());
                    }
                    _ => {}
                }
                self.viewer_phase = Some(phase);
            }

            if v.transfer_rx.has_changed().unwrap_or(false) {
                if let Some(prog) = v.transfer_rx.borrow_and_update().clone() {
                    if prog.transfer_id != self.transfer_dismissed_id {
                        self.latest_transfer = Some(prog);
                    }
                }
            }

            if v.frame_rx.has_changed().unwrap_or(false) {
                let frame_ref = v.frame_rx.borrow_and_update();
                if let Some(ref frame) = *frame_ref {
                    if frame.seq != self.last_frame_seq && frame.width > 0 && frame.height > 0 {
                        self.last_frame_seq = frame.seq;
                        let img = ColorImage::from_rgba_unmultiplied(
                            [frame.width as usize, frame.height as usize],
                            &frame.rgba,
                        );
                        if let Some(ref mut tex) = self.video_texture {
                            tex.set(img, TextureOptions::LINEAR);
                        } else {
                            self.video_texture =
                                Some(ctx.load_texture("remote_frame", img, TextureOptions::LINEAR));
                        }
                    }
                }
            }
        }

        if let Some((tid, host_name, host_os)) = new_recent {
            self.config.record_recent_device(tid, &host_name, host_os);
            self.config.save(&self.data_dir);
        }

        if let Some(msg) = viewer_ended_msg {
            self.disconnect_viewer_now(ctx, Some(msg));
        }
    }

    fn initiate_connection(&mut self, ctx: &egui::Context) {
        if let Some((parsed_id, parsed_code)) = parse_invite_text(&self.target_id_input) {
            self.target_id_input = parsed_id.to_grouped();
            self.code_input = parsed_code;
        }
        let target_id = match DeviceId::parse_flexible(&self.target_id_input) {
            Ok(id) => id,
            Err(_) => {
                self.show_toast("请输入完整的 9 位设备 ID", true);
                return;
            }
        };
        if target_id == self.identity.device_id() {
            self.show_toast("不能连接本机自身的设备 ID", true);
            return;
        }
        let code = self.code_input.trim().to_string();
        // Allow empty code so hosts configured in "仅本机手动确认" mode can accept interactive approval;
        // if a code is typed, validate 6..=32 length.
        if !code.is_empty() && (code.len() < 6 || code.len() > 32) {
            self.show_toast("验证码长度需为 6~32 位（仅手动确认模式可留空）", true);
            return;
        }
        if !matches!(self.signaling.status(), SignalingStatus::Online { .. }) {
            self.show_toast("信令尚未在线，请在「设置 → 网络」检查服务配置", true);
            return;
        }

        self.config.default_quality = self.quality_input;
        self.config.transport_pref = self.transport_input;
        self.config.default_view_only = self.view_only_mode;
        self.config.save(&self.data_dir);

        let sig = Arc::clone(&self.signaling);
        let q = self.quality_input;
        let pref = self.transport_input;
        let _guard = self.rt.enter();
        let handle = start_viewer_session(sig, target_id, code, q, pref, true);
        let _ = handle.cmd_tx.try_send(ViewerCmd::SetAutoClipboard(
            self.config.auto_clipboard && !self.view_only_mode,
        ));

        let wake_task = spawn_viewer_wakeup_bridge(
            &self.rt,
            handle.frame_rx.clone(),
            handle.phase_rx.clone(),
            handle.transfer_rx.clone(),
            ctx.clone(),
        );
        if let Some(old) = self.viewer_wake_task.replace(wake_task) {
            old.abort();
        }
        self.viewer = Some(handle);
        self.viewer_active_flag.store(true, Ordering::SeqCst);
        self.viewer_phase = Some(ViewerPhase::Connecting("正在连接远端设备…".into()));
        self.code_input.clear();
        self.detected_clip_invite = None;
        self.toast = None;
    }

    fn save_permanent_code_action(&mut self) {
        let trimmed = self.permanent_code_input.trim().to_string();
        if trimmed.len() < 6 || trimmed.len() > 32 {
            self.show_toast("自定义验证码长度需为 6~32 位", true);
            return;
        }
        let auto = self.config.permanent_code_auto_accept;
        self.config.set_permanent_code(Some(&trimmed), auto);
        self.config.save(&self.data_dir);
        self.cached_perm_code = Some(trimmed.clone());
        self.invites
            .blocking_lock()
            .set_permanent_code(Some(trimmed), auto);
        self.show_toast("自定义永久验证码已加密保存", false);
    }

    fn clear_permanent_code_action(&mut self) {
        self.config.set_permanent_code(None, true);
        self.config.save(&self.data_dir);
        self.cached_perm_code = None;
        self.invites.blocking_lock().set_permanent_code(None, false);
        self.permanent_code_input.clear();
        self.show_toast("已清除自定义永久验证码", false);
    }

    fn render_viewer_mode(&mut self, ctx: &egui::Context) {
        let phase = self.viewer_phase.clone();
        let mut disconnect_clicked = false;
        let mut cmd_queue: Vec<ViewerCmd> = Vec::new();

        // Functional Viewer Hotkeys (configurable under Settings -> Keyboard)
        if self.config.enable_remote_hotkeys {
            let (f11, toggle_watch, next_mon, disc_key) = ctx.input(|i| {
                let ctrl_alt = i.modifiers.ctrl && i.modifiers.alt;
                (
                    i.key_pressed(egui::Key::F11),
                    ctrl_alt && i.key_pressed(egui::Key::V),
                    ctrl_alt && i.key_pressed(egui::Key::M),
                    ctrl_alt && i.key_pressed(egui::Key::D),
                )
            });
            if f11 {
                self.is_fullscreen = !self.is_fullscreen;
                ctx.send_viewport_cmd(ViewportCommand::Fullscreen(self.is_fullscreen));
            }
            if toggle_watch {
                self.view_only_mode = !self.view_only_mode;
                if self.view_only_mode {
                    if let Some(rel) = self.input_tracker.release_focus() {
                        cmd_queue.push(ViewerCmd::SendInput(rel));
                    }
                }
            }
            if next_mon {
                if let Some(ViewerPhase::Streaming(ref st)) = phase {
                    if st.monitors.len() > 1 {
                        cmd_queue.push(ViewerCmd::SwitchMonitor(cycle_monitor(
                            st.active_monitor,
                            st.monitors.len(),
                            true,
                        )));
                    }
                }
            }
            if disc_key {
                disconnect_clicked = true;
            }
        }
        if ctx.input(|i| i.key_pressed(egui::Key::Escape)) && self.monitor_popover_open {
            self.monitor_popover_open = false;
        }

        // Only allow drag-and-drop file transfer when NOT in read-only Watch Mode
        let (hovering_files, dropped_paths): (bool, Vec<PathBuf>) = if self.view_only_mode {
            (false, Vec::new())
        } else {
            ctx.input(|i| {
                let hov = !i.raw.hovered_files.is_empty();
                let dropped = i
                    .raw
                    .dropped_files
                    .iter()
                    .filter_map(|f| f.path.clone())
                    .filter(|p| p.is_file())
                    .collect();
                (hov, dropped)
            })
        };
        for p in dropped_paths {
            self.transfer_dismissed_id = 0;
            cmd_queue.push(ViewerCmd::SendFile(p));
        }

        egui::CentralPanel::default()
            .frame(Frame::none().fill(Color32::from_rgb(7, 10, 16)))
            .show(ctx, |ui| {
                let avail = ui.available_rect_before_wrap();
                let mut active_draw_rect = None;
                if let Some(ref tex) = self.video_texture {
                    let tex_size = tex.size_vec2();
                    let draw_rect = if self.video_fit_window {
                        fit_rect(avail, tex_size)
                    } else {
                        egui::Rect::from_center_size(avail.center(), tex_size)
                    };
                    active_draw_rect = Some(draw_rect);
                }

                match &phase {
                    Some(ViewerPhase::Streaming(stats)) => {
                        let effective_control = stats.allow_control && !self.view_only_mode;
                        if let (Some(ref tex), Some(draw_rect)) =
                            (&self.video_texture, active_draw_rect)
                        {
                            let sense = if effective_control {
                                Sense::click_and_drag()
                            } else {
                                Sense::hover()
                            };
                            let resp = ui.allocate_rect(draw_rect, sense);
                            ui.painter().image(
                                tex.id(),
                                draw_rect,
                                egui::Rect::from_min_max(
                                    egui::pos2(0.0, 0.0),
                                    egui::pos2(1.0, 1.0),
                                ),
                                Color32::WHITE,
                            );

                            let events = self.input_tracker.collect_events(
                                ctx,
                                draw_rect,
                                effective_control,
                                stats.host_os,
                                resp.hovered(),
                            );
                            for ev in events {
                                cmd_queue.push(ViewerCmd::SendInput(ev));
                            }
                        } else {
                            ui.centered_and_justified(|ui| {
                                ui.spinner();
                            });
                        }

                        if hovering_files && effective_control {
                            egui::Area::new(egui::Id::new("drag_drop_overlay"))
                                .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
                                .show(ctx, |ui| {
                                    Frame::none()
                                        .fill(Color32::from_rgba_unmultiplied(12, 42, 46, 238))
                                        .stroke(Stroke::new(
                                            2.0_f32,
                                            Color32::from_rgb(52, 211, 153),
                                        ))
                                        .rounding(Rounding::same(16.0))
                                        .inner_margin(Margin::symmetric(34.0, 22.0))
                                        .show(ui, |ui| {
                                            ui.label(
                                                RichText::new("松开鼠标即可加密发送文件至远端")
                                                    .size(16.0)
                                                    .strong()
                                                    .color(Color32::WHITE),
                                            );
                                        });
                                });
                        }

                        if let Some(prog) = self.latest_transfer.clone() {
                            egui::Area::new(egui::Id::new("file_transfer_toast"))
                                .anchor(Align2::RIGHT_BOTTOM, Vec2::new(-16.0, -16.0))
                                .show(ctx, |ui| {
                                    Frame::none()
                                        .fill(Color32::from_rgba_unmultiplied(13, 21, 33, 242))
                                        .stroke(Stroke::new(
                                            1.0_f32,
                                            Color32::from_rgb(42, 68, 92),
                                        ))
                                        .rounding(Rounding::same(12.0))
                                        .inner_margin(Margin::symmetric(14.0, 11.0))
                                        .shadow(Shadow {
                                            offset: Vec2::new(0.0, 6.0),
                                            blur: 18.0,
                                            spread: 0.0,
                                            color: Color32::from_black_alpha(110),
                                        })
                                        .show(ui, |ui| {
                                            ui.set_min_width(250.0);
                                            ui.horizontal(|ui| {
                                                ui.label(
                                                    RichText::new(truncate_str(
                                                        &prog.file_name,
                                                        26,
                                                    ))
                                                    .strong()
                                                    .size(12.5)
                                                    .color(Color32::WHITE),
                                                );
                                                ui.with_layout(
                                                    Layout::right_to_left(Align::Center),
                                                    |ui| {
                                                        if ui.small_button("×").clicked() {
                                                            self.transfer_dismissed_id =
                                                                prog.transfer_id;
                                                            self.latest_transfer = None;
                                                        }
                                                    },
                                                );
                                            });
                                            let frac = if prog.total_bytes > 0 {
                                                (prog.transferred_bytes as f32
                                                    / prog.total_bytes as f32)
                                                    .clamp(0.0, 1.0)
                                            } else {
                                                1.0
                                            };
                                            ui.add_space(5.0);
                                            ui.add(
                                                egui::ProgressBar::new(frac)
                                                    .desired_height(5.0)
                                                    .fill(Color32::from_rgb(16, 185, 129)),
                                            );
                                            ui.add_space(5.0);
                                            let status_line = match &prog.status {
                                                TransferStatus::Transferring => format!(
                                                    "{:.0}% · {:.1} MB/s",
                                                    frac * 100.0,
                                                    prog.speed_mbps
                                                ),
                                                TransferStatus::Completed(m) => m.clone(),
                                                TransferStatus::Failed(e) => e.clone(),
                                                TransferStatus::Cancelled => "已取消".into(),
                                            };
                                            ui.label(
                                                RichText::new(status_line)
                                                    .size(11.5)
                                                    .color(Color32::from_rgb(167, 243, 208)),
                                            );
                                        });
                                });
                        }

                        self.render_floating_pill(
                            ctx,
                            stats,
                            &mut cmd_queue,
                            &mut disconnect_clicked,
                        );
                    }
                    Some(ViewerPhase::Reconnecting { attempt, reason }) => {
                        if let (Some(ref tex), Some(draw_rect)) =
                            (&self.video_texture, active_draw_rect)
                        {
                            ui.painter().image(
                                tex.id(),
                                draw_rect,
                                egui::Rect::from_min_max(
                                    egui::pos2(0.0, 0.0),
                                    egui::pos2(1.0, 1.0),
                                ),
                                Color32::from_gray(110),
                            );
                        }
                        egui::Area::new(egui::Id::new("reconnect_overlay"))
                            .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
                            .show(ctx, |ui| {
                                Frame::none()
                                    .fill(Color32::from_rgba_unmultiplied(14, 22, 34, 244))
                                    .stroke(Stroke::new(
                                        1.2_f32,
                                        Color32::from_rgb(245, 158, 11),
                                    ))
                                    .rounding(Rounding::same(14.0))
                                    .inner_margin(Margin::symmetric(28.0, 20.0))
                                    .show(ui, |ui| {
                                        ui.vertical_centered(|ui| {
                                            ui.spinner();
                                            ui.add_space(10.0);
                                            ui.label(
                                                RichText::new(format!(
                                                    "网络波动，第 {attempt} 次自动重连中…"
                                                ))
                                                .size(15.0)
                                                .strong()
                                                .color(Color32::from_rgb(253, 230, 138)),
                                            );
                                            ui.add_space(4.0);
                                            ui.label(
                                                RichText::new(reason)
                                                    .size(12.0)
                                                    .color(Color32::from_rgb(148, 163, 184)),
                                            );
                                            ui.add_space(12.0);
                                            if secondary_button(
                                                ui,
                                                Palette::for_mode(true),
                                                "断开并返回",
                                                32.0,
                                            )
                                            .clicked()
                                            {
                                                disconnect_clicked = true;
                                            }
                                        });
                                    });
                            });
                    }
                    Some(ViewerPhase::Connecting(status)) => {
                        ui.centered_and_justified(|ui| {
                            ui.vertical_centered(|ui| {
                                ui.spinner();
                                ui.add_space(12.0);
                                ui.label(RichText::new(status).size(15.5).color(Color32::WHITE));
                                ui.add_space(14.0);
                                if secondary_button(ui, Palette::for_mode(true), "取消", 32.0)
                                    .clicked()
                                {
                                    disconnect_clicked = true;
                                }
                            });
                        });
                    }
                    Some(ViewerPhase::WaitingHostConsent { host_name, .. }) => {
                        ui.centered_and_justified(|ui| {
                            ui.vertical_centered(|ui| {
                                ui.spinner();
                                ui.add_space(12.0);
                                ui.label(
                                    RichText::new(format!("等待 {host_name} 确认连接…"))
                                        .size(15.5)
                                        .color(Color32::from_rgb(167, 243, 208)),
                                );
                                ui.add_space(14.0);
                                if secondary_button(ui, Palette::for_mode(true), "取消", 32.0)
                                    .clicked()
                                {
                                    disconnect_clicked = true;
                                }
                            });
                        });
                    }
                    _ => {}
                }
            });

        if disconnect_clicked {
            self.disconnect_viewer_now(ctx, None);
            return;
        }

        if let Some(ref v) = self.viewer {
            for cmd in cmd_queue {
                let _ = v.cmd_tx.try_send(cmd);
            }
        }
    }

    fn render_floating_pill(
        &mut self,
        ctx: &egui::Context,
        stats: &ViewerStats,
        cmd_queue: &mut Vec<ViewerCmd>,
        disconnect_clicked: &mut bool,
    ) {
        let mon_count = stats.monitors.len();
        let active_mon_label = format_monitor_short_label(stats.active_monitor, &stats.monitors);
        let screen_w = ctx.screen_rect().width();
        let compact = screen_w < 680.0;
        let is_watch_only = self.view_only_mode || !stats.allow_control;

        egui::Area::new(egui::Id::new("uu_floating_pill"))
            .anchor(Align2::CENTER_TOP, Vec2::new(0.0, 10.0))
            .show(ctx, |ui| {
                Frame::none()
                    .fill(Color32::from_rgba_unmultiplied(12, 19, 30, 240))
                    .stroke(Stroke::new(1.0_f32, Color32::from_rgb(44, 68, 94)))
                    .rounding(Rounding::same(18.0))
                    .inner_margin(Margin::symmetric(if compact { 10.0 } else { 14.0 }, 7.0))
                    .shadow(Shadow {
                        offset: Vec2::new(0.0, 6.0),
                        blur: 18.0,
                        spread: 0.0,
                        color: Color32::from_black_alpha(120),
                    })
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = if compact { 5.0 } else { 7.0 };
                            let badge_color = match stats.transport {
                                ActiveTransportKind::DirectUdpP2p => {
                                    Color32::from_rgb(16, 185, 129)
                                }
                                ActiveTransportKind::UdpRelay => Color32::from_rgb(56, 189, 248),
                                ActiveTransportKind::TcpRelay => Color32::from_rgb(251, 191, 36),
                            };
                            ui.label(RichText::new("●").color(badge_color).size(10.0));
                            let telemetry = if compact {
                                format!("{:.0}fps · {}ms", stats.fps, stats.rtt_ms)
                            } else {
                                format!(
                                    "{}×{} · {:.0}fps · {}ms",
                                    stats.width, stats.height, stats.fps, stats.rtt_ms
                                )
                            };
                            ui.label(
                                RichText::new(telemetry)
                                    .monospace()
                                    .color(Color32::from_rgb(226, 232, 240))
                                    .size(12.0),
                            );

                            // Live Watch Mode (只观看) <-> Control Mode toggle button
                            let (mode_lbl, mode_bg, mode_fg, mode_tip) = if is_watch_only {
                                (
                                    "👁 观看模式",
                                    Color32::from_rgb(78, 52, 18),
                                    Color32::from_rgb(253, 230, 138),
                                    if stats.allow_control {
                                        "当前仅观看（不操作鼠标键盘）· 点击或按 Ctrl+Alt+V 切换回控制模式"
                                    } else {
                                        "被控端当前仅授予观看权限"
                                    },
                                )
                            } else {
                                (
                                    "🖱 控制中",
                                    Color32::from_rgb(16, 68, 58),
                                    Color32::from_rgb(167, 243, 208),
                                    "当前可操作键鼠 · 点击或按 Ctrl+Alt+V 切换至仅观看模式",
                                )
                            };
                            let mode_btn = egui::Button::new(
                                RichText::new(mode_lbl).size(11.5).color(mode_fg),
                            )
                            .fill(mode_bg)
                            .stroke(Stroke::NONE)
                            .rounding(Rounding::same(8.0));
                            if ui
                                .add_enabled(stats.allow_control, mode_btn)
                                .on_hover_text(mode_tip)
                                .clicked()
                            {
                                self.view_only_mode = !self.view_only_mode;
                                if self.view_only_mode {
                                    if let Some(rel) = self.input_tracker.release_focus() {
                                        cmd_queue.push(ViewerCmd::SendInput(rel));
                                    }
                                }
                                cmd_queue.push(ViewerCmd::SetAutoClipboard(
                                    self.config.auto_clipboard && !self.view_only_mode,
                                ));
                            }

                            if !compact
                                && mon_count > 1
                                && ui
                                    .small_button("◀")
                                    .on_hover_text("上一个显示器")
                                    .clicked()
                            {
                                cmd_queue.push(ViewerCmd::SwitchMonitor(cycle_monitor(
                                    stats.active_monitor,
                                    mon_count,
                                    false,
                                )));
                            }
                            let mon_btn = egui::Button::new(
                                RichText::new(format!("🖥 {active_mon_label} ▾"))
                                    .size(11.5)
                                    .color(if self.monitor_popover_open {
                                        Color32::from_rgb(110, 231, 183)
                                    } else {
                                        Color32::from_rgb(226, 232, 240)
                                    }),
                            )
                            .fill(if self.monitor_popover_open {
                                Color32::from_rgb(16, 68, 58)
                            } else {
                                Color32::from_rgb(24, 38, 56)
                            })
                            .stroke(Stroke::NONE)
                            .rounding(Rounding::same(8.0));
                            if ui.add(mon_btn).clicked() {
                                self.monitor_popover_open = !self.monitor_popover_open;
                            }
                            if !compact
                                && mon_count > 1
                                && ui
                                    .small_button("▶")
                                    .on_hover_text("下一个显示器")
                                    .clicked()
                            {
                                cmd_queue.push(ViewerCmd::SwitchMonitor(cycle_monitor(
                                    stats.active_monitor,
                                    mon_count,
                                    true,
                                )));
                            }

                            if stats.allow_audio {
                                let snd_lbl = if self.audio_muted { "🔇" } else { "🔊" };
                                if ui.small_button(snd_lbl).clicked() {
                                    self.audio_muted = !self.audio_muted;
                                    cmd_queue.push(ViewerCmd::SetAudio {
                                        muted: self.audio_muted,
                                        volume: self.audio_volume,
                                    });
                                }
                            }
                            if ui
                                .small_button(if self.pill_expanded { "▲" } else { "更多" })
                                .clicked()
                            {
                                self.pill_expanded = !self.pill_expanded;
                            }
                            if ui
                                .small_button(if self.is_fullscreen { "退出全屏" } else { "全屏" })
                                .clicked()
                            {
                                self.is_fullscreen = !self.is_fullscreen;
                                ctx.send_viewport_cmd(ViewportCommand::Fullscreen(
                                    self.is_fullscreen,
                                ));
                            }
                            if ui
                                .add(
                                    egui::Button::new(
                                        RichText::new("断开")
                                            .color(Color32::WHITE)
                                            .strong()
                                            .size(11.5),
                                    )
                                    .fill(Color32::from_rgb(214, 48, 58))
                                    .stroke(Stroke::NONE)
                                    .rounding(Rounding::same(8.0)),
                                )
                                .clicked()
                            {
                                *disconnect_clicked = true;
                            }
                        });

                        if self.pill_expanded {
                            ui.add_space(6.0);
                            hairline_divider(ui, Color32::from_rgba_unmultiplied(148, 178, 208, 38));
                            ui.add_space(6.0);

                            ui.label(
                                RichText::new(format!(
                                    "{} · {} · {} · {:.1} Mbps · 解码 {:.1}ms · 丢包 {:.1}%",
                                    stats.host_name,
                                    stats.transport.label_zh(),
                                    if stats.encoder_hardware { "硬编" } else { "软编" },
                                    stats.bitrate_mbps,
                                    stats.decode_ms,
                                    stats.loss_percent
                                ))
                                .color(Color32::from_rgb(156, 174, 194))
                                .size(11.5),
                            );

                            ui.add_space(6.0);
                            ui.horizontal_wrapped(|ui| {
                                ui.label(
                                    RichText::new("画质")
                                        .size(12.0)
                                        .color(Color32::from_rgb(203, 213, 225)),
                                );
                                let mut selected_q = stats.quality;
                                egui::ComboBox::from_id_salt("live_quality_combo")
                                    .selected_text(selected_q.short_label())
                                    .width(78.0)
                                    .show_ui(ui, |ui| {
                                        for q in QualityPreset::ALL {
                                            if ui
                                                .selectable_value(&mut selected_q, q, q.label_zh())
                                                .clicked()
                                            {
                                                cmd_queue.push(ViewerCmd::SetQuality(q));
                                            }
                                        }
                                    });

                                if stats.allow_audio {
                                    let resp = ui.add(
                                        egui::Slider::new(&mut self.audio_volume, 0.0..=1.5)
                                            .show_value(false)
                                            .max_decimals(1),
                                    );
                                    if resp.changed() {
                                        self.audio_muted = self.audio_volume <= 0.01;
                                        cmd_queue.push(ViewerCmd::SetAudio {
                                            muted: self.audio_muted,
                                            volume: self.audio_volume,
                                        });
                                    }
                                }

                                let mm_lbl = match self.input_tracker.mouse_mode {
                                    MouseMode::Absolute => "绝对鼠标",
                                    MouseMode::Relative => "相对鼠标",
                                };
                                if ui.add_enabled(!is_watch_only, egui::Button::new(mm_lbl).small()).clicked() {
                                    self.input_tracker.mouse_mode =
                                        match self.input_tracker.mouse_mode {
                                            MouseMode::Absolute => MouseMode::Relative,
                                            MouseMode::Relative => MouseMode::Absolute,
                                        };
                                }

                                if ui
                                    .small_button(if self.video_fit_window {
                                        "适应窗口"
                                    } else {
                                        "1:1 像素"
                                    })
                                    .clicked()
                                {
                                    self.video_fit_window = !self.video_fit_window;
                                }

                                if ui
                                    .add_enabled(!is_watch_only, egui::Button::new("📁 传文件").small())
                                    .clicked()
                                {
                                    if let Some(path) = pick_file_to_send() {
                                        self.transfer_dismissed_id = 0;
                                        cmd_queue.push(ViewerCmd::SendFile(path));
                                    }
                                }

                                if ui.small_button("刷新画面").clicked() {
                                    cmd_queue.push(ViewerCmd::RequestKeyframe);
                                }
                            });

                            if !is_watch_only {
                                ui.add_space(4.0);
                                ui.horizontal_wrapped(|ui| {
                                    for (label, kind) in [
                                        ("Esc", ShortcutKind::Escape),
                                        ("Alt+Tab", ShortcutKind::AltTab),
                                        ("Win+D", ShortcutKind::WinD),
                                        ("任务管理器", ShortcutKind::CtrlShiftEsc),
                                        ("资源管理器", ShortcutKind::FileExplorer),
                                        ("锁屏", ShortcutKind::LockScreen),
                                    ] {
                                        if ui.small_button(label).clicked() {
                                            cmd_queue.push(ViewerCmd::SendInput(
                                                InputEvent::Shortcut(kind),
                                            ));
                                        }
                                    }
                                    if ui.small_button("发剪贴板").clicked() {
                                        if let Ok(text) = clipboard_get_text() {
                                            cmd_queue.push(ViewerCmd::SendClipboard(text));
                                        }
                                    }
                                });
                            }
                        }
                    });
            });

        if self.monitor_popover_open {
            self.render_monitor_topology_popover(ctx, stats, cmd_queue);
        }
    }

    fn render_monitor_topology_popover(
        &mut self,
        ctx: &egui::Context,
        stats: &ViewerStats,
        cmd_queue: &mut Vec<ViewerCmd>,
    ) {
        let mut close_popover = false;
        let offset_y = if self.pill_expanded { 148.0 } else { 54.0 };
        let pop_w = (ctx.screen_rect().width() - 36.0).clamp(280.0, 360.0);

        egui::Area::new(egui::Id::new("monitor_topology_popover"))
            .anchor(Align2::CENTER_TOP, Vec2::new(0.0, offset_y))
            .order(egui::Order::Foreground)
            .show(ctx, |ui| {
                Frame::none()
                    .fill(Color32::from_rgba_unmultiplied(13, 21, 33, 248))
                    .stroke(Stroke::new(1.2_f32, Color32::from_rgb(28, 152, 122)))
                    .rounding(Rounding::same(14.0))
                    .inner_margin(Margin::same(14.0))
                    .shadow(Shadow {
                        offset: Vec2::new(0.0, 8.0),
                        blur: 24.0,
                        spread: 0.0,
                        color: Color32::from_black_alpha(130),
                    })
                    .show(ui, |ui| {
                        ui.set_width(pop_w);
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new(format!("远端显示器（{} 块）", stats.monitors.len()))
                                    .size(13.5)
                                    .strong()
                                    .color(Color32::WHITE),
                            );
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if ui.small_button("×").clicked() {
                                    close_popover = true;
                                }
                                if ui.small_button("🔄 刷新").clicked() {
                                    cmd_queue.push(ViewerCmd::RefreshMonitors);
                                }
                            });
                        });
                        ui.add_space(8.0);

                        let map_size = Vec2::new(pop_w - 4.0, 120.0);
                        let (map_rect, _) = ui.allocate_exact_size(map_size, Sense::hover());
                        ui.painter().rect(
                            map_rect,
                            Rounding::same(10.0),
                            Color32::from_rgb(9, 15, 24),
                            Stroke::new(1.0_f32, Color32::from_rgb(34, 49, 68)),
                        );

                        if !stats.monitors.is_empty() {
                            let min_l =
                                stats.monitors.iter().map(|m| m.left).min().unwrap_or(0) as f32;
                            let min_t =
                                stats.monitors.iter().map(|m| m.top).min().unwrap_or(0) as f32;
                            let max_r = stats
                                .monitors
                                .iter()
                                .map(|m| m.left + m.width as i32)
                                .max()
                                .unwrap_or(1920) as f32;
                            let max_b = stats
                                .monitors
                                .iter()
                                .map(|m| m.top + m.height as i32)
                                .max()
                                .unwrap_or(1080) as f32;
                            let total_w = (max_r - min_l).max(1.0);
                            let total_h = (max_b - min_t).max(1.0);
                            let inner = map_rect.shrink(12.0);
                            let scale = (inner.width() / total_w).min(inner.height() / total_h);
                            let offset = egui::pos2(
                                inner.center().x - (total_w * scale) * 0.5,
                                inner.center().y - (total_h * scale) * 0.5,
                            );

                            for m in &stats.monitors {
                                let r = egui::Rect::from_min_size(
                                    egui::pos2(
                                        offset.x + (m.left as f32 - min_l) * scale,
                                        offset.y + (m.top as f32 - min_t) * scale,
                                    ),
                                    Vec2::new(
                                        (m.width as f32 * scale).max(28.0),
                                        (m.height as f32 * scale).max(22.0),
                                    ),
                                )
                                .shrink(2.0);
                                let resp = ui.interact(
                                    r,
                                    egui::Id::new(("mon_tile", m.index)),
                                    Sense::click(),
                                );
                                let is_active = stats.active_monitor == m.index
                                    || stats.active_monitor == ALL_MONITORS_INDEX;
                                let fill = if stats.active_monitor == m.index {
                                    Color32::from_rgb(16, 128, 98)
                                } else if stats.active_monitor == ALL_MONITORS_INDEX {
                                    Color32::from_rgb(20, 88, 96)
                                } else if resp.hovered() {
                                    Color32::from_rgb(32, 62, 92)
                                } else {
                                    Color32::from_rgb(22, 34, 49)
                                };
                                let stroke_col = if is_active {
                                    Color32::from_rgb(110, 231, 183)
                                } else if resp.hovered() {
                                    Color32::from_rgb(56, 189, 248)
                                } else {
                                    Color32::from_rgb(64, 86, 110)
                                };
                                ui.painter().rect(
                                    r,
                                    Rounding::same(6.0),
                                    fill,
                                    Stroke::new(1.5_f32, stroke_col),
                                );
                                ui.painter().text(
                                    egui::pos2(r.center().x, r.center().y - 7.0),
                                    Align2::CENTER_CENTER,
                                    if m.is_primary {
                                        format!("屏 {} · 主", m.index + 1)
                                    } else {
                                        format!("屏 {}", m.index + 1)
                                    },
                                    egui::FontId::proportional(12.5),
                                    Color32::WHITE,
                                );
                                ui.painter().text(
                                    egui::pos2(r.center().x, r.center().y + 9.0),
                                    Align2::CENTER_CENTER,
                                    format!("{}×{}", m.width, m.height),
                                    egui::FontId::proportional(10.5),
                                    Color32::from_rgb(203, 213, 225),
                                );
                                if resp
                                    .on_hover_text(format!("{} ({}×{})", m.name, m.width, m.height))
                                    .clicked()
                                {
                                    cmd_queue.push(ViewerCmd::SwitchMonitor(m.index));
                                    close_popover = true;
                                }
                            }
                        }

                        if stats.monitors.len() > 1 {
                            ui.add_space(8.0);
                            let all_sel = stats.active_monitor == ALL_MONITORS_INDEX;
                            let all_btn = egui::Button::new(
                                RichText::new("🖥 全部屏幕（全景联合）")
                                    .size(12.0)
                                    .color(Color32::WHITE),
                            )
                            .fill(if all_sel {
                                Color32::from_rgb(16, 152, 118)
                            } else {
                                Color32::from_rgb(30, 52, 74)
                            })
                            .stroke(Stroke::NONE)
                            .min_size(Vec2::new(ui.available_width(), 30.0))
                            .rounding(Rounding::same(8.0));
                            if ui.add(all_btn).clicked() {
                                cmd_queue.push(ViewerCmd::SwitchMonitor(ALL_MONITORS_INDEX));
                                close_popover = true;
                            }
                        }
                    });
            });

        if close_popover {
            self.monitor_popover_open = false;
        }
    }

    fn signaling_badge_info(&self, p: Palette) -> (Color32, &'static str, Color32, Color32) {
        match self.signaling.status() {
            SignalingStatus::Online { .. } => (
                Color32::from_rgb(16, 185, 129),
                "在线",
                p.accent_soft_bg,
                p.accent_text,
            ),
            SignalingStatus::Connecting => (
                p.warning,
                "连接中",
                Color32::from_rgba_unmultiplied(245, 158, 11, 24),
                p.warning,
            ),
            SignalingStatus::Reconnecting(_) => (
                p.warning,
                "重连中",
                Color32::from_rgba_unmultiplied(245, 158, 11, 24),
                p.warning,
            ),
            SignalingStatus::Disconnected => (p.text_muted, "离线", p.track_bg, p.text_muted),
        }
    }

    fn has_pending_update(&self) -> bool {
        self.update_state
            .lock()
            .map(|s| {
                matches!(
                    *s,
                    UpdateState::Available(_) | UpdateState::ReadyToInstall { .. }
                )
            })
            .unwrap_or(false)
    }

    fn render_compact_top_nav(&mut self, ctx: &egui::Context, p: Palette) {
        let has_update = self.has_pending_update();
        let (dot, st_txt, pill_bg, pill_fg) = self.signaling_badge_info(p);

        egui::TopBottomPanel::top("compact_top_nav")
            .frame(
                Frame::none()
                    .fill(p.rail_bg)
                    .stroke(Stroke::new(1.0_f32, p.rail_border))
                    .inner_margin(Margin::symmetric(14.0, 10.0)),
            )
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    Frame::none()
                        .fill(p.accent)
                        .rounding(Rounding::same(7.0))
                        .inner_margin(Margin::symmetric(7.0, 3.0))
                        .show(ui, |ui| {
                            ui.label(
                                RichText::new("R")
                                    .size(13.0)
                                    .strong()
                                    .color(Color32::WHITE),
                            );
                        });
                    ui.label(RichText::new("RMTDesk").size(15.0).strong());
                    status_pill(ui, dot, st_txt, pill_bg, pill_fg);

                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.label(
                            RichText::new(format!("v{}", env!("CARGO_PKG_VERSION")))
                                .monospace()
                                .size(11.0)
                                .color(p.text_muted),
                        );
                    });
                });

                ui.add_space(8.0);
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    for (tab, label) in [
                        (NavTab::Remote, "远程控制"),
                        (NavTab::Devices, "我的设备"),
                        (NavTab::Settings, "设置"),
                        (
                            NavTab::About,
                            if has_update { "关于 · 新版" } else { "关于" },
                        ),
                    ] {
                        let sel = self.nav_tab == tab;
                        let btn = egui::Button::new(RichText::new(label).size(12.5).color(
                            if sel {
                                Color32::WHITE
                            } else {
                                p.text_secondary
                            },
                        ))
                        .fill(if sel { p.accent } else { p.btn_secondary_bg })
                        .stroke(Stroke::NONE)
                        .rounding(Rounding::same(8.0))
                        .min_size(Vec2::new(0.0, 28.0));
                        if ui.add(btn).clicked() {
                            self.nav_tab = tab;
                        }
                    }
                });
            });
    }

    fn render_nav_rail(&mut self, ctx: &egui::Context, p: Palette) {
        let has_update = self.has_pending_update();
        let (dot, st_txt, pill_bg, pill_fg) = self.signaling_badge_info(p);

        egui::SidePanel::left("nav_rail")
            .resizable(false)
            .exact_width(192.0)
            .frame(
                Frame::none()
                    .fill(p.rail_bg)
                    .stroke(Stroke::new(1.0_f32, p.rail_border))
                    .inner_margin(Margin::symmetric(14.0, 20.0)),
            )
            .show(ctx, |ui| {
                // Brand Identity Header
                ui.horizontal(|ui| {
                    Frame::none()
                        .fill(p.accent)
                        .rounding(Rounding::same(9.0))
                        .inner_margin(Margin::symmetric(9.0, 5.0))
                        .show(ui, |ui| {
                            ui.label(
                                RichText::new("R")
                                    .size(16.0)
                                    .strong()
                                    .color(Color32::WHITE),
                            );
                        });
                    ui.add_space(4.0);
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 3.0;
                        ui.label(
                            RichText::new("RMTDesk")
                                .size(16.5)
                                .strong()
                                .color(p.text_primary),
                        );
                        status_pill(ui, dot, st_txt, pill_bg, pill_fg);
                    });
                });

                ui.add_space(22.0);
                ui.spacing_mut().item_spacing.y = 5.0;

                for (tab, icon, label) in [
                    (NavTab::Remote, "⚡", "远程控制"),
                    (NavTab::Devices, "🖥", "我的设备"),
                    (NavTab::Settings, "⚙", "设置"),
                    (
                        NavTab::About,
                        "ℹ",
                        if has_update { "关于 · 新版" } else { "关于" },
                    ),
                ] {
                    let selected = self.nav_tab == tab;
                    let fill = if selected {
                        p.accent
                    } else {
                        Color32::TRANSPARENT
                    };
                    let txt_color = if selected {
                        Color32::WHITE
                    } else {
                        p.text_secondary
                    };
                    let btn = egui::Button::new(
                        RichText::new(format!("  {icon}   {label}"))
                            .size(13.5)
                            .color(txt_color),
                    )
                    .fill(fill)
                    .stroke(Stroke::NONE)
                    .min_size(Vec2::new(164.0, 38.0))
                    .rounding(Rounding::same(10.0));
                    if ui.add(btn).clicked() {
                        self.nav_tab = tab;
                    }
                }

                // Bottom footer: embedded LAN service badge + version only (Exit moved to System Tray right-click menu)
                ui.with_layout(Layout::bottom_up(Align::LEFT), |ui| {
                    ui.label(
                        RichText::new(format!("RMTDesk v{}", env!("CARGO_PKG_VERSION")))
                            .monospace()
                            .size(11.0)
                            .color(p.text_muted),
                    )
                    .on_hover_text("右键系统托盘图标可退出 RMTDesk 并停止所有服务");

                    if self.embedded_server.is_some() {
                        ui.add_space(8.0);
                        let lan_addr =
                            format!("{}:{}", self.lan_ip_hint, self.config.embedded_server_port);
                        if ui
                            .add(
                                egui::Button::new(
                                    RichText::new(format!("● {lan_addr}"))
                                        .monospace()
                                        .size(11.0)
                                        .color(p.accent_text),
                                )
                                .fill(p.accent_soft_bg)
                                .stroke(Stroke::NONE)
                                .rounding(Rounding::same(8.0))
                                .min_size(Vec2::new(164.0, 28.0)),
                            )
                            .on_hover_text("内置信令服务运行中 · 点击复制局域网地址")
                            .clicked()
                        {
                            let _ = clipboard_set_text(&lan_addr);
                            self.show_toast("已复制局域网服务地址", false);
                        }
                    }
                });
            });
    }

    fn render_remote_tab(&mut self, ctx: &egui::Context, ui: &mut egui::Ui, p: Palette) {
        // 0. Smart Clipboard Invite Detection Strip (when enabled under Settings -> General)
        if let Some((clip_id, clip_code)) = self.detected_clip_invite.clone() {
            let mut dismiss_clip = false;
            let mut fill_and_connect = false;
            Frame::none()
                .fill(p.accent_soft_bg)
                .stroke(Stroke::new(1.0_f32, p.accent))
                .rounding(Rounding::same(12.0))
                .inner_margin(Margin::symmetric(16.0, 10.0))
                .show(ui, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(
                            RichText::new(format!(
                                "📋 识别到剪贴板远控邀请：{}",
                                clip_id.to_grouped()
                            ))
                            .size(13.0)
                            .strong()
                            .color(p.accent_text),
                        );
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if secondary_button(ui, p, "×", 26.0).clicked() {
                                dismiss_clip = true;
                            }
                            if secondary_button(ui, p, "仅填入", 26.0).clicked() {
                                self.target_id_input = clip_id.to_grouped();
                                self.code_input = clip_code.clone();
                                dismiss_clip = true;
                            }
                            if primary_button(ui, p, "填入并连接", Vec2::new(88.0, 26.0)).clicked()
                            {
                                self.target_id_input = clip_id.to_grouped();
                                self.code_input = clip_code.clone();
                                dismiss_clip = true;
                                fill_and_connect = true;
                            }
                        });
                    });
                });
            if dismiss_clip {
                self.detected_clip_invite = None;
            }
            if fill_and_connect {
                self.initiate_connection(ctx);
                return;
            }
            ui.add_space(12.0);
        }

        // 1. Incoming Host Consent Card
        if let Some(mut pending) = self.pending_consent.take() {
            let mut decision_out: Option<HostConsentDecision> = None;
            Frame::none()
                .fill(Color32::from_rgb(16, 40, 38))
                .stroke(Stroke::new(1.4_f32, p.accent_hover))
                .rounding(Rounding::same(14.0))
                .inner_margin(Margin::same(18.0))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new(format!(
                                "设备 {} 请求远程协助",
                                pending.req.from_device_id.to_grouped()
                            ))
                            .size(15.5)
                            .strong()
                            .color(Color32::WHITE),
                        );
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            status_pill(
                                ui,
                                p.accent_hover,
                                pending.req.transport.label_zh(),
                                Color32::from_rgba_unmultiplied(16, 185, 129, 36),
                                Color32::from_rgb(167, 243, 208),
                            );
                        });
                    });
                    ui.add_space(10.0);
                    ui.horizontal_wrapped(|ui| {
                        ui.checkbox(&mut pending.allow_control, "允许控制键鼠");
                        ui.add_space(10.0);
                        ui.checkbox(&mut pending.allow_audio, "共享系统声音");
                        ui.add_space(10.0);
                        let consent_mon_txt = format_monitor_long_label(
                            pending.selected_monitor,
                            &pending.req.monitors,
                        );
                        egui::ComboBox::from_id_salt("consent_mon_combo")
                            .selected_text(consent_mon_txt)
                            .show_ui(ui, |ui| {
                                for m in &pending.req.monitors {
                                    ui.selectable_value(
                                        &mut pending.selected_monitor,
                                        m.index,
                                        format_monitor_long_label(m.index, &pending.req.monitors),
                                    );
                                }
                                if pending.req.monitors.len() > 1 {
                                    ui.selectable_value(
                                        &mut pending.selected_monitor,
                                        ALL_MONITORS_INDEX,
                                        "🖥 全部屏幕（全景联合）",
                                    );
                                }
                            });
                    });
                    ui.add_space(12.0);
                    ui.horizontal(|ui| {
                        if primary_button(ui, p, "接受连接", Vec2::new(116.0, 34.0)).clicked() {
                            decision_out = Some(HostConsentDecision {
                                approved: true,
                                allow_control: pending.allow_control,
                                allow_audio: pending.allow_audio,
                                monitor_index: pending.selected_monitor,
                            });
                        }
                        if hero_pill_button(ui, "仅允许观看").clicked() {
                            decision_out = Some(HostConsentDecision {
                                approved: true,
                                allow_control: false,
                                allow_audio: pending.allow_audio,
                                monitor_index: pending.selected_monitor,
                            });
                        }
                        if danger_button(ui, p, "拒绝", 34.0).clicked() {
                            decision_out = Some(HostConsentDecision {
                                approved: false,
                                allow_control: false,
                                allow_audio: false,
                                monitor_index: 0,
                            });
                        }
                    });
                });
            if let Some(d) = decision_out {
                let _ = pending.req.decision_tx.send(d);
            } else {
                self.pending_consent = Some(pending);
            }
            ui.add_space(14.0);
        }

        // 2. Active Host Sharing Bar
        if let Some(st) = self.active_host_stats.clone() {
            let shared_mon_lbl = format_monitor_short_label(st.active_monitor, &st.monitors);
            Frame::none()
                .fill(Color32::from_rgb(15, 42, 37))
                .stroke(Stroke::new(1.2_f32, p.accent))
                .rounding(Rounding::same(14.0))
                .inner_margin(Margin::symmetric(16.0, 12.0))
                .show(ui, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        status_pill(
                            ui,
                            Color32::from_rgb(52, 211, 153),
                            &format!("共享中 · {}", st.viewer_id.to_grouped()),
                            Color32::from_rgba_unmultiplied(16, 185, 129, 36),
                            Color32::from_rgb(167, 243, 208),
                        );
                        ui.label(
                            RichText::new(format!(
                                "{} · {:.0}fps · {:.1}Mbps",
                                shared_mon_lbl, st.fps, st.bitrate_mbps
                            ))
                            .monospace()
                            .size(12.0)
                            .color(Color32::from_rgb(209, 250, 229)),
                        );
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if danger_button(ui, p, "断开", 28.0).clicked() {
                                self.stop_host_now("已停止本机共享");
                            }
                            if hero_pill_button(ui, if st.allow_audio { "静音" } else { "开声" })
                                .clicked()
                            {
                                self.send_host_cmd(HostControlCmd::SetAllowAudio(!st.allow_audio));
                            }
                            if hero_pill_button(
                                ui,
                                if st.allow_control {
                                    "暂停控制"
                                } else {
                                    "恢复控制"
                                },
                            )
                            .clicked()
                            {
                                self.send_host_cmd(HostControlCmd::SetAllowControl(
                                    !st.allow_control,
                                ));
                            }
                            if st.monitors.len() > 1 {
                                let mut sel_host_mon = st.active_monitor;
                                egui::ComboBox::from_id_salt("active_host_mon_combo")
                                    .selected_text(format!("🖥 {shared_mon_lbl}"))
                                    .width(96.0)
                                    .show_ui(ui, |ui| {
                                        for m in &st.monitors {
                                            if ui
                                                .selectable_value(
                                                    &mut sel_host_mon,
                                                    m.index,
                                                    format_monitor_long_label(
                                                        m.index,
                                                        &st.monitors,
                                                    ),
                                                )
                                                .clicked()
                                            {
                                                self.send_host_cmd(HostControlCmd::SwitchMonitor(
                                                    m.index,
                                                ));
                                            }
                                        }
                                        if ui
                                            .selectable_value(
                                                &mut sel_host_mon,
                                                ALL_MONITORS_INDEX,
                                                "🖥 全部屏幕",
                                            )
                                            .clicked()
                                        {
                                            self.send_host_cmd(HostControlCmd::SwitchMonitor(
                                                ALL_MONITORS_INDEX,
                                            ));
                                        }
                                    });
                            }
                        });
                    });
                });
            ui.add_space(14.0);
        }

        // 3. Responsive 2-Column (wide) / Stacked 1-Column (narrow) Workspace
        let avail_w = ui.available_width();
        if avail_w >= 680.0 {
            ui.columns(2, |cols| {
                cols[0].set_min_width(310.0);
                cols[1].set_min_width(310.0);
                self.render_host_identity_card(&mut cols[0], p);
                self.render_connect_remote_card(ctx, &mut cols[1], p);
            });
        } else {
            self.render_connect_remote_card(ctx, ui, p);
            ui.add_space(14.0);
            self.render_host_identity_card(ui, p);
        }
    }

    fn render_host_identity_card(&mut self, ui: &mut egui::Ui, p: Palette) {
        let my_id = self.identity.device_id();
        let compact_id = my_id.to_compact();
        let grouped_id = my_id.to_grouped();

        hero_card(p).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new("本机设备")
                        .size(17.5)
                        .strong()
                        .color(Color32::WHITE),
                );
                if !self.config.allow_remote_assist {
                    status_pill(
                        ui,
                        p.warning,
                        "已暂停被控",
                        Color32::from_rgba_unmultiplied(245, 158, 11, 34),
                        Color32::from_rgb(253, 230, 138),
                    );
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if hero_pill_button(ui, "复制 ID").clicked() {
                        let _ = clipboard_set_text(&compact_id);
                        self.show_toast("已复制本机设备 ID", false);
                    }
                });
            });
            ui.add_space(14.0);

            // Signature Inset Device ID Plate (click directly to copy!)
            let id_plate = Frame::none()
                .fill(p.hero_bg_inner)
                .stroke(Stroke::new(1.0_f32, Color32::from_rgb(28, 78, 92)))
                .rounding(Rounding::same(12.0))
                .inner_margin(Margin::symmetric(16.0, 14.0))
                .show(ui, |ui| {
                    ui.set_width((ui.available_width()).max(120.0));
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new("设备 ID（点击复制）")
                                .size(11.5)
                                .color(p.hero_muted),
                        );
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.label(
                                RichText::new(self.config.remote_auth_mode.label_zh())
                                    .size(11.0)
                                    .color(Color32::from_rgb(110, 231, 183)),
                            );
                        });
                    });
                    ui.add_space(4.0);
                    let id_size = if ui.available_width() < 280.0 {
                        24.0
                    } else {
                        30.0
                    };
                    ui.label(
                        RichText::new(&grouped_id)
                            .monospace()
                            .size(id_size)
                            .strong()
                            .color(Color32::WHITE),
                    );
                });
            if id_plate
                .response
                .interact(Sense::click())
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .clicked()
            {
                let _ = clipboard_set_text(&compact_id);
                self.show_toast("已复制本机设备 ID", false);
            }

            ui.add_space(16.0);
            hairline_divider(ui, Color32::from_rgba_unmultiplied(156, 204, 212, 34));
            ui.add_space(14.0);

            if !self.config.allow_remote_assist {
                Frame::none()
                    .fill(p.hero_bg_inner)
                    .stroke(Stroke::new(
                        1.0_f32,
                        Color32::from_rgba_unmultiplied(245, 158, 11, 90),
                    ))
                    .rounding(Rounding::same(12.0))
                    .inner_margin(Margin::same(14.0))
                    .show(ui, |ui| {
                        ui.set_width((ui.available_width()).max(120.0));
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new("当前已关闭「允许他人远程协助」")
                                    .size(12.5)
                                    .color(Color32::from_rgb(253, 230, 138)),
                            );
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if hero_pill_button(ui, "去安全设置").clicked() {
                                    self.nav_tab = NavTab::Settings;
                                    self.settings_tab = SettingsTab::Security;
                                }
                            });
                        });
                    });
            } else if self.config.remote_auth_mode == RemoteAuthMode::ManualConfirmOnly {
                Frame::none()
                    .fill(p.hero_bg_inner)
                    .stroke(Stroke::new(1.0_f32, Color32::from_rgb(28, 78, 92)))
                    .rounding(Rounding::same(12.0))
                    .inner_margin(Margin::same(14.0))
                    .show(ui, |ui| {
                        ui.set_width((ui.available_width()).max(120.0));
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new("仅本机手动确认模式：对方输入设备 ID 发起请求后弹窗同意")
                                    .size(12.0)
                                    .color(p.hero_muted),
                            );
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if hero_pill_button(ui, "调整").clicked() {
                                    self.nav_tab = NavTab::Settings;
                                    self.settings_tab = SettingsTab::Security;
                                }
                            });
                        });
                    });
            } else {
                // Verification Code Mode Switcher (Segmented Pill Track)
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new("连接验证码").size(12.5).color(p.hero_muted));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        segmented_tabs(
                            ui,
                            p,
                            &mut self.code_tab,
                            &[
                                (CodeTab::Temporary, "临时验证码"),
                                (CodeTab::Permanent, "自定义永久码"),
                            ],
                            true,
                        );
                    });
                });
                ui.add_space(12.0);

                match self.code_tab {
                    CodeTab::Temporary => {
                        if let Some((code, rem)) = self.cached_temp_code.clone() {
                            Frame::none()
                                .fill(p.hero_bg_inner)
                                .stroke(Stroke::new(1.0_f32, Color32::from_rgb(28, 78, 92)))
                                .rounding(Rounding::same(12.0))
                                .inner_margin(Margin::symmetric(16.0, 12.0))
                                .show(ui, |ui| {
                                    ui.set_width((ui.available_width()).max(120.0));
                                    ui.horizontal(|ui| {
                                        ui.label(
                                            RichText::new(format!(
                                                "{} {}",
                                                &code[0..4],
                                                &code[4..8]
                                            ))
                                            .monospace()
                                            .size(25.0)
                                            .strong()
                                            .color(Color32::from_rgb(110, 231, 183)),
                                        );
                                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                            if hero_pill_button(ui, "换一组").clicked() {
                                                if let Ok(mut mgr) = self.invites.try_lock() {
                                                    let inv = mgr.generate().clone();
                                                    let rem_new = inv.remaining_secs();
                                                    self.cached_temp_code =
                                                        Some((inv.code, rem_new));
                                                }
                                            }
                                        });
                                    });
                                    let frac =
                                        (rem as f32 / INVITE_TTL.as_secs() as f32).clamp(0.0, 1.0);
                                    ui.add_space(8.0);
                                    ui.add(
                                        egui::ProgressBar::new(frac)
                                            .desired_height(3.5)
                                            .fill(Color32::from_rgb(16, 185, 129)),
                                    );
                                    ui.add_space(8.0);
                                    ui.horizontal(|ui| {
                                        ui.label(
                                            RichText::new(format!(
                                                "有效 {:02}:{:02}",
                                                rem / 60,
                                                rem % 60
                                            ))
                                            .monospace()
                                            .size(11.5)
                                            .color(p.hero_muted),
                                        );
                                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                            if hero_pill_button(ui, "复制邀请").clicked() {
                                                let _ = clipboard_set_text(&format_invite_text(
                                                    &my_id, &code,
                                                ));
                                                self.show_toast("已复制设备 ID 与临时验证码", false);
                                            }
                                        });
                                    });
                                });
                        }
                    }
                    CodeTab::Permanent => {
                        let saved_perm = self.cached_perm_code.clone();
                        let (_perm_resp, toggle_vis) = styled_input_with_action(
                            ui,
                            p,
                            StyledInput {
                                id: "hero_perm_code_input",
                                value: &mut self.permanent_code_input,
                                hint: "输入 6~32 位固定永久验证码",
                                password: !self.show_permanent_code,
                                monospace: true,
                                font_size: 15.0,
                                height: 40.0,
                                on_hero_dark: true,
                            },
                            Some(if self.show_permanent_code {
                                "隐藏"
                            } else {
                                "显示"
                            }),
                        );
                        if toggle_vis {
                            self.show_permanent_code = !self.show_permanent_code;
                        }

                        ui.add_space(10.0);
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new("验证通过后免确认直连")
                                    .size(12.5)
                                    .color(Color32::from_rgb(209, 240, 232)),
                            );
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if toggle_switch(
                                    ui,
                                    p,
                                    &mut self.config.permanent_code_auto_accept,
                                )
                                .changed()
                                {
                                    let auto = self.config.permanent_code_auto_accept;
                                    if let Some(ref cur) = saved_perm {
                                        self.config.set_permanent_code(Some(cur), auto);
                                        self.config.save(&self.data_dir);
                                        if let Ok(mut mgr) = self.invites.try_lock() {
                                            mgr.set_permanent_code(Some(cur.clone()), auto);
                                        }
                                    }
                                }
                            });
                        });

                        ui.add_space(10.0);
                        ui.horizontal_wrapped(|ui| {
                            if primary_button(ui, p, "保存永久码", Vec2::new(112.0, 34.0)).clicked()
                            {
                                self.save_permanent_code_action();
                            }
                            if let Some(ref cur) = saved_perm {
                                if hero_pill_button(ui, "复制邀请").clicked() {
                                    let _ = clipboard_set_text(&format_invite_text(&my_id, cur));
                                    self.show_toast("已复制设备 ID 与永久验证码", false);
                                }
                                if hero_pill_button(ui, "清除").clicked() {
                                    self.clear_permanent_code_action();
                                }
                            }
                        });
                        if saved_perm.is_some() {
                            ui.add_space(8.0);
                            status_pill(
                                ui,
                                Color32::from_rgb(52, 211, 153),
                                "永久验证码已生效 · 重启长期有效",
                                Color32::from_rgba_unmultiplied(16, 185, 129, 32),
                                Color32::from_rgb(167, 243, 208),
                            );
                        }
                    }
                }
            }

            ui.add_space(16.0);
            hairline_divider(ui, Color32::from_rgba_unmultiplied(156, 204, 212, 34));
            ui.add_space(12.0);

            // Responsive Local Display Selector
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(format!("🖥 共享屏幕 ({})", self.local_monitors.len()))
                        .size(12.0)
                        .color(p.hero_muted),
                );
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if hero_pill_button(ui, "🔄")
                        .on_hover_text("刷新显示器列表")
                        .clicked()
                    {
                        self.refresh_local_monitors();
                    }
                    let combo_w = (ui.available_width() - 8.0).clamp(110.0, 220.0);
                    let default_mon_label = format_monitor_long_label(
                        self.config.default_host_monitor,
                        &self.local_monitors,
                    );
                    let mut sel_def_mon = self.config.default_host_monitor;
                    egui::ComboBox::from_id_salt("host_default_mon_combo")
                        .width(combo_w)
                        .selected_text(default_mon_label)
                        .show_ui(ui, |ui| {
                            for m in &self.local_monitors {
                                if ui
                                    .selectable_value(
                                        &mut sel_def_mon,
                                        m.index,
                                        format_monitor_long_label(m.index, &self.local_monitors),
                                    )
                                    .clicked()
                                {
                                    self.config.default_host_monitor = sel_def_mon;
                                    self.config.save(&self.data_dir);
                                }
                            }
                            if self.local_monitors.len() > 1
                                && ui
                                    .selectable_value(
                                        &mut sel_def_mon,
                                        ALL_MONITORS_INDEX,
                                        "🖥 全部屏幕（全景联合）",
                                    )
                                    .clicked()
                            {
                                self.config.default_host_monitor = ALL_MONITORS_INDEX;
                                self.config.save(&self.data_dir);
                            }
                        });
                });
            });
        });
    }

    fn render_connect_remote_card(&mut self, ctx: &egui::Context, ui: &mut egui::Ui, p: Palette) {
        surface_card(p).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new("远程连接")
                        .size(17.5)
                        .strong()
                        .color(p.text_primary),
                );
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    // Control Mode vs Watch-Only Mode segmented selector
                    segmented_tabs(
                        ui,
                        p,
                        &mut self.view_only_mode,
                        &[(false, "控制模式"), (true, "👁 观看模式")],
                        false,
                    );
                });
            });
            ui.add_space(14.0);

            if !self.config.recent_devices.is_empty() {
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = Vec2::new(6.0, 6.0);
                    let mut picked_id: Option<String> = None;
                    for dev in self.config.recent_devices.iter().take(4) {
                        let chip_txt = if dev.alias.is_empty() {
                            DeviceId::parse_flexible(&dev.device_id)
                                .map(DeviceId::to_grouped)
                                .unwrap_or_else(|_| dev.device_id.clone())
                        } else {
                            truncate_str(&dev.alias, 12)
                        };
                        if secondary_button(ui, p, &format!("🖥 {chip_txt}"), 26.0).clicked() {
                            picked_id = Some(
                                DeviceId::parse_flexible(&dev.device_id)
                                    .map(DeviceId::to_grouped)
                                    .unwrap_or_else(|_| dev.device_id.clone()),
                            );
                        }
                    }
                    if let Some(id_str) = picked_id {
                        self.target_id_input = id_str;
                    }
                });
                ui.add_space(12.0);
            }

            // Target 9-digit Device ID Input
            ui.label(RichText::new("对方设备 ID").size(12.5).color(p.text_muted));
            ui.add_space(5.0);
            let (id_resp, paste_clicked) = styled_input_with_action(
                ui,
                p,
                StyledInput {
                    id: "connect_target_id_input",
                    value: &mut self.target_id_input,
                    hint: "输入 9 位设备 ID，如 482 917 305",
                    password: false,
                    monospace: true,
                    font_size: 16.0,
                    height: 44.0,
                    on_hero_dark: false,
                },
                Some("粘贴"),
            );
            if paste_clicked {
                if let Ok(clip) = clipboard_get_text() {
                    if let Some((pid, pcode)) = parse_invite_text(&clip) {
                        self.target_id_input = pid.to_grouped();
                        self.code_input = pcode;
                    } else if let Ok(pid) = DeviceId::parse_flexible(&clip) {
                        self.target_id_input = pid.to_grouped();
                    } else {
                        self.target_id_input = clip.trim().to_string();
                    }
                }
            }
            if id_resp.changed() {
                if let Some((pid, pcode)) = parse_invite_text(&self.target_id_input) {
                    self.target_id_input = pid.to_grouped();
                    self.code_input = pcode;
                } else if let Ok(pid) = DeviceId::parse_flexible(&self.target_id_input) {
                    let grouped = pid.to_grouped();
                    if self
                        .target_id_input
                        .chars()
                        .filter(|c| c.is_ascii_digit())
                        .count()
                        == 9
                        && self.target_id_input != grouped
                    {
                        self.target_id_input = grouped;
                    }
                }
            }

            ui.add_space(14.0);

            // Verification Code Input
            ui.label(RichText::new("连接验证码").size(12.5).color(p.text_muted));
            ui.add_space(5.0);
            let (code_resp, toggle_vis) = styled_input_with_action(
                ui,
                p,
                StyledInput {
                    id: "connect_code_input",
                    value: &mut self.code_input,
                    hint: "临时验证码 / 永久验证码（仅手动确认可留空）",
                    password: !self.show_connect_code,
                    monospace: true,
                    font_size: 15.0,
                    height: 44.0,
                    on_hero_dark: false,
                },
                Some(if self.show_connect_code { "隐藏" } else { "显示" }),
            );
            if toggle_vis {
                self.show_connect_code = !self.show_connect_code;
            }
            let enter_pressed =
                code_resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));

            ui.add_space(16.0);
            ui.label(RichText::new("画质档位").size(12.5).color(p.text_muted));
            ui.add_space(6.0);
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = Vec2::new(6.0, 6.0);
                for q in QualityPreset::ALL {
                    let selected = self.quality_input == q;
                    let btn = egui::Button::new(
                        RichText::new(q.short_label())
                            .size(12.5)
                            .color(if selected {
                                Color32::WHITE
                            } else {
                                p.text_secondary
                            }),
                    )
                    .fill(if selected {
                        p.accent
                    } else {
                        p.btn_secondary_bg
                    })
                    .stroke(Stroke::new(
                        1.0_f32,
                        if selected {
                            p.accent_hover
                        } else {
                            p.btn_secondary_border
                        },
                    ))
                    .rounding(Rounding::same(8.0))
                    .min_size(Vec2::new(0.0, 30.0));
                    if ui.add(btn).on_hover_text(q.label_zh()).clicked() {
                        self.quality_input = q;
                    }
                }
            });

            ui.add_space(22.0);
            let btn_w = ui.available_width().max(120.0);
            let cta_label = if self.view_only_mode {
                "发起远程观看（只看不控）"
            } else {
                "发起远程控制"
            };
            if primary_button(ui, p, cta_label, Vec2::new(btn_w, 46.0)).clicked() || enter_pressed {
                self.initiate_connection(ctx);
            }
        });
    }

    fn render_devices_tab(&mut self, ui: &mut egui::Ui, p: Palette) {
        ui.label(
            RichText::new("我的设备")
                .size(20.0)
                .strong()
                .color(p.text_primary),
        );
        ui.add_space(14.0);

        if self.config.recent_devices.is_empty() {
            surface_card(p).show(ui, |ui| {
                ui.set_width((ui.available_width()).max(120.0));
                ui.vertical_centered(|ui| {
                    ui.add_space(16.0);
                    ui.label(
                        RichText::new("暂无已连接过的设备")
                            .size(14.5)
                            .color(p.text_muted),
                    );
                    ui.add_space(16.0);
                });
            });
            return;
        }

        let mut remove_idx: Option<usize> = None;
        let mut fill_device: Option<SavedDevice> = None;
        let mut changed = false;

        for (idx, dev) in self.config.recent_devices.iter_mut().enumerate() {
            surface_card(p)
                .inner_margin(Margin::symmetric(16.0, 12.0))
                .show(ui, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        let pin_txt = if dev.pinned { "★" } else { "☆" };
                        if secondary_button(ui, p, pin_txt, 30.0).clicked() {
                            dev.pinned = !dev.pinned;
                            changed = true;
                        }
                        if compact_input(
                            ui,
                            p,
                            ("dev_alias", idx),
                            &mut dev.alias,
                            "设备备注",
                            148.0,
                            false,
                        )
                        .changed()
                        {
                            changed = true;
                        }
                        let grouped = DeviceId::parse_flexible(&dev.device_id)
                            .map(DeviceId::to_grouped)
                            .unwrap_or_else(|_| dev.device_id.clone());
                        ui.label(
                            RichText::new(grouped)
                                .monospace()
                                .strong()
                                .size(15.0)
                                .color(p.text_primary),
                        );
                        status_pill(ui, p.info, dev.os.label(), p.track_bg, p.text_muted);

                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if secondary_button(ui, p, "删除", 30.0).clicked() {
                                remove_idx = Some(idx);
                            }
                            if primary_button(ui, p, "连接", Vec2::new(68.0, 30.0)).clicked() {
                                fill_device = Some(dev.clone());
                            }
                        });
                    });
                });
            ui.add_space(8.0);
        }

        if let Some(i) = remove_idx {
            self.config.recent_devices.remove(i);
            changed = true;
        }
        if changed {
            self.config.save(&self.data_dir);
        }
        if let Some(dev) = fill_device {
            self.target_id_input = DeviceId::parse_flexible(&dev.device_id)
                .map(DeviceId::to_grouped)
                .unwrap_or(dev.device_id);
            self.nav_tab = NavTab::Remote;
        }
    }

    fn render_settings_tab(&mut self, ctx: &egui::Context, ui: &mut egui::Ui, p: Palette) {
        ui.horizontal_wrapped(|ui| {
            ui.label(
                RichText::new("设置")
                    .size(20.0)
                    .strong()
                    .color(p.text_primary),
            );
            ui.add_space(12.0);
            segmented_tabs(
                ui,
                p,
                &mut self.settings_tab,
                &[
                    (SettingsTab::General, "常规"),
                    (SettingsTab::Security, "安全"),
                    (SettingsTab::Keyboard, "键盘"),
                    (SettingsTab::Network, "网络"),
                ],
                false,
            );
        });
        ui.add_space(16.0);

        match self.settings_tab {
            SettingsTab::General => self.render_settings_general(ctx, ui, p),
            SettingsTab::Security => self.render_settings_security(ui, p),
            SettingsTab::Keyboard => self.render_settings_keyboard(ui, p),
            SettingsTab::Network => self.render_settings_network(ctx, ui, p),
        }
    }

    fn render_settings_general(&mut self, ctx: &egui::Context, ui: &mut egui::Ui, p: Palette) {
        surface_card(p).show(ui, |ui| {
            ui.label(
                RichText::new("启动与系统行为")
                    .size(15.5)
                    .strong()
                    .color(p.text_primary),
            );
            ui.add_space(14.0);

            let mut dirty = false;
            if toggle_row(
                ui,
                p,
                "开机自启动",
                Some("系统登录时自动在托盘静默运行并保持信令在线"),
                &mut self.config.autostart_enabled,
            ) {
                match set_autostart(self.config.autostart_enabled) {
                    Ok(()) => {
                        dirty = true;
                        self.show_toast(
                            if self.config.autostart_enabled {
                                "已开启开机自启动"
                            } else {
                                "已关闭开机自启动"
                            },
                            false,
                        );
                    }
                    Err(_) => {
                        self.config.autostart_enabled = autostart_is_enabled();
                        self.show_toast("修改开机自启动失败，请检查系统权限", true);
                    }
                }
            }

            ui.add_space(10.0);
            hairline_divider(ui, p.hairline);
            ui.add_space(10.0);

            if toggle_row(
                ui,
                p,
                "防止电脑休眠",
                Some("程序运行期间保持系统与显示器唤醒，避免远程连接中断"),
                &mut self.config.prevent_sleep,
            ) {
                let _ = set_prevent_sleep(self.config.prevent_sleep);
                dirty = true;
            }

            ui.add_space(10.0);
            hairline_divider(ui, p.hairline);
            ui.add_space(10.0);

            if toggle_row(
                ui,
                p,
                "远程协助剪贴板识别",
                Some("自动识别剪贴板中的 RMTDesk 邀请信息，支持一键填入连接"),
                &mut self.config.clipboard_invite_detect,
            ) {
                if !self.config.clipboard_invite_detect {
                    self.detected_clip_invite = None;
                }
                dirty = true;
            }

            ui.add_space(10.0);
            hairline_divider(ui, p.hairline);
            ui.add_space(10.0);

            if toggle_row(
                ui,
                p,
                "关闭窗口时默认隐藏至菜单栏",
                Some("关闭主界面后驻留系统托盘保持信令在线，右键托盘图标可完全退出"),
                &mut self.config.close_to_tray,
            ) {
                dirty = true;
            }

            if dirty {
                self.config.save(&self.data_dir);
            }
        });

        ui.add_space(12.0);

        surface_card(p).show(ui, |ui| {
            ui.label(
                RichText::new("外观与远控偏好")
                    .size(15.5)
                    .strong()
                    .color(p.text_primary),
            );
            ui.add_space(12.0);
            let mut dirty = false;

            ui.horizontal(|ui| {
                ui.label(RichText::new("主题外观").size(13.5).color(p.text_primary));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let mut dark_mode = self.config.dark_mode;
                    if segmented_tabs(
                        ui,
                        p,
                        &mut dark_mode,
                        &[(true, "深色"), (false, "浅色")],
                        false,
                    ) {
                        self.config.dark_mode = dark_mode;
                        apply_theme(ctx, dark_mode);
                        dirty = true;
                    }
                });
            });

            ui.add_space(10.0);
            hairline_divider(ui, p.hairline);
            ui.add_space(10.0);

            if toggle_row(
                ui,
                p,
                "自动双向同步剪贴板",
                Some("远控控制模式下自动同步主被控端文本剪贴板"),
                &mut self.config.auto_clipboard,
            ) {
                dirty = true;
            }

            ui.add_space(10.0);
            hairline_divider(ui, p.hairline);
            ui.add_space(10.0);

            if toggle_row(
                ui,
                p,
                "默认共享本机系统声音 (WASAPI)",
                None,
                &mut self.config.share_audio_default,
            ) {
                dirty = true;
            }

            if dirty {
                self.sync_host_prefs();
                self.config.save(&self.data_dir);
            }
        });
    }

    fn render_settings_security(&mut self, ui: &mut egui::Ui, p: Palette) {
        surface_card(p).show(ui, |ui| {
            ui.label(
                RichText::new("远程协助安全策略")
                    .size(15.5)
                    .strong()
                    .color(p.text_primary),
            );
            ui.add_space(14.0);

            let mut dirty = false;
            if toggle_row(
                ui,
                p,
                "允许他人远程协助",
                Some("开启后，其他设备可通过本机设备 ID 与安全验证发起远程连接"),
                &mut self.config.allow_remote_assist,
            ) {
                self.sync_security_policy_to_invites();
                dirty = true;
            }

            ui.add_space(12.0);
            hairline_divider(ui, p.hairline);
            ui.add_space(12.0);

            ui.label(
                RichText::new("远程协助连接本设备的方式")
                    .size(13.5)
                    .strong()
                    .color(p.text_primary),
            );
            ui.add_space(8.0);

            for mode in RemoteAuthMode::ALL {
                let selected = self.config.remote_auth_mode == mode;
                let border = if selected {
                    p.accent
                } else {
                    p.card_border
                };
                let fill = if selected {
                    p.accent_soft_bg
                } else {
                    p.input_bg
                };
                let card = Frame::none()
                    .fill(fill)
                    .stroke(Stroke::new(if selected { 1.4_f32 } else { 1.0_f32 }, border))
                    .rounding(Rounding::same(11.0))
                    .inner_margin(Margin::symmetric(14.0, 11.0))
                    .show(ui, |ui| {
                        ui.set_width((ui.available_width()).max(120.0));
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new(if selected { "●" } else { "○" })
                                    .size(13.0)
                                    .color(if selected { p.accent } else { p.text_muted }),
                            );
                            ui.vertical(|ui| {
                                ui.spacing_mut().item_spacing.y = 2.0;
                                ui.label(
                                    RichText::new(mode.label_zh())
                                        .size(13.5)
                                        .strong()
                                        .color(p.text_primary),
                                );
                                ui.label(
                                    RichText::new(mode.desc_zh())
                                        .size(11.5)
                                        .color(p.text_muted),
                                );
                            });
                        });
                    });
                if card
                    .response
                    .interact(Sense::click())
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .clicked()
                    && !selected
                {
                    self.config.remote_auth_mode = mode;
                    self.sync_security_policy_to_invites();
                    if mode == RemoteAuthMode::CustomCode {
                        self.code_tab = CodeTab::Permanent;
                    } else if mode == RemoteAuthMode::TemporaryCode {
                        self.code_tab = CodeTab::Temporary;
                    }
                    dirty = true;
                }
                ui.add_space(6.0);
            }

            // Inline custom permanent code management when relevant
            if matches!(
                self.config.remote_auth_mode,
                RemoteAuthMode::CustomCode | RemoteAuthMode::CodeAndManualConfirm
            ) {
                ui.add_space(6.0);
                Frame::none()
                    .fill(p.card_elevated)
                    .stroke(Stroke::new(1.0_f32, p.card_border))
                    .rounding(Rounding::same(12.0))
                    .inner_margin(Margin::same(14.0))
                    .show(ui, |ui| {
                        ui.label(
                            RichText::new("自定义永久验证码管理")
                                .size(13.0)
                                .strong()
                                .color(p.text_primary),
                        );
                        ui.add_space(8.0);
                        let (_r, toggle_vis) = styled_input_with_action(
                            ui,
                            p,
                            StyledInput {
                                id: "sec_perm_code_input",
                                value: &mut self.permanent_code_input,
                                hint: "输入 6~32 位永久固定验证码",
                                password: !self.show_permanent_code,
                                monospace: true,
                                font_size: 14.5,
                                height: 38.0,
                                on_hero_dark: false,
                            },
                            Some(if self.show_permanent_code {
                                "隐藏"
                            } else {
                                "显示"
                            }),
                        );
                        if toggle_vis {
                            self.show_permanent_code = !self.show_permanent_code;
                        }
                        if self.config.remote_auth_mode == RemoteAuthMode::CustomCode {
                            ui.add_space(8.0);
                            if toggle_row(
                                ui,
                                p,
                                "自定义验证码验证通过后免确认直连（无人值守）",
                                None,
                                &mut self.config.permanent_code_auto_accept,
                            ) {
                                let auto = self.config.permanent_code_auto_accept;
                                if let Some(ref cur) = self.cached_perm_code.clone() {
                                    self.config.set_permanent_code(Some(cur), auto);
                                    if let Ok(mut mgr) = self.invites.try_lock() {
                                        mgr.set_permanent_code(Some(cur.clone()), auto);
                                    }
                                }
                                dirty = true;
                            }
                        }
                        ui.add_space(8.0);
                        ui.horizontal_wrapped(|ui| {
                            if primary_button(ui, p, "保存永久验证码", Vec2::new(124.0, 32.0))
                                .clicked()
                            {
                                self.save_permanent_code_action();
                            }
                            if self.cached_perm_code.is_some()
                                && secondary_button(ui, p, "清除", 32.0).clicked()
                            {
                                self.clear_permanent_code_action();
                            }
                        });
                    });
            }

            ui.add_space(12.0);
            hairline_divider(ui, p.hairline);
            ui.add_space(12.0);

            if toggle_row(
                ui,
                p,
                "被远程协助时允许文件互传",
                Some("开启后，可通过复制粘贴、拖拽与主控端双向传输文件"),
                &mut self.config.allow_file_transfer,
            ) {
                self.sync_host_prefs();
                dirty = true;
            }

            if dirty {
                self.config.save(&self.data_dir);
            }
        });
    }

    fn render_settings_keyboard(&mut self, ui: &mut egui::Ui, p: Palette) {
        // 1. Functional Shortcuts
        surface_card(p).show(ui, |ui| {
            ui.label(
                RichText::new("功能快捷键")
                    .size(15.5)
                    .strong()
                    .color(p.text_primary),
            );
            ui.add_space(12.0);

            let mut dirty = false;
            if toggle_row(
                ui,
                p,
                "启用远控窗口快捷热键",
                Some("在远程桌面窗口内通过快捷键快速切屏、全屏、切换观看模式或断开"),
                &mut self.config.enable_remote_hotkeys,
            ) {
                dirty = true;
            }

            ui.add_space(10.0);
            hairline_divider(ui, p.hairline);
            ui.add_space(10.0);

            if toggle_row(
                ui,
                p,
                "透传系统组合键至远端",
                Some("开启后，将 Win 键、Alt+Tab、Alt+F4 等系统组合键直接发送给被控端"),
                &mut self.config.pass_system_shortcuts,
            ) {
                self.input_tracker.pass_system_shortcuts = self.config.pass_system_shortcuts;
                dirty = true;
            }

            ui.add_space(12.0);
            Frame::none()
                .fill(p.input_bg)
                .stroke(Stroke::new(1.0_f32, p.card_border))
                .rounding(Rounding::same(11.0))
                .inner_margin(Margin::same(14.0))
                .show(ui, |ui| {
                    ui.set_width((ui.available_width()).max(120.0));
                    for (idx, (keys, desc)) in [
                        ("F11", "进入 / 退出全屏"),
                        ("Ctrl + Alt + V", "切换「观看模式」与「控制模式」"),
                        ("Ctrl + Alt + M", "切换下一个远端显示器"),
                        ("Ctrl + Alt + D", "断开当前远程连接"),
                        ("Esc", "释放远端键鼠焦点 / 关闭浮层"),
                    ]
                    .iter()
                    .enumerate()
                    {
                        if idx > 0 {
                            ui.add_space(6.0);
                            hairline_divider(ui, p.hairline);
                            ui.add_space(6.0);
                        }
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(*desc).size(12.5).color(p.text_secondary));
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                Frame::none()
                                    .fill(p.btn_secondary_bg)
                                    .stroke(Stroke::new(1.0_f32, p.btn_secondary_border))
                                    .rounding(Rounding::same(6.0))
                                    .inner_margin(Margin::symmetric(8.0, 2.0))
                                    .show(ui, |ui| {
                                        ui.label(
                                            RichText::new(*keys)
                                                .monospace()
                                                .size(11.5)
                                                .strong()
                                                .color(p.text_primary),
                                        );
                                    });
                            });
                        });
                    }
                });

            if dirty {
                self.config.save(&self.data_dir);
            }
        });

        ui.add_space(12.0);

        // 2. macOS Remote Key Mapping
        surface_card(p).show(ui, |ui| {
            ui.label(
                RichText::new("远控 macOS 按键映射")
                    .size(15.5)
                    .strong()
                    .color(p.text_primary),
            );
            ui.add_space(12.0);

            for mapping in MacKeyMapping::ALL {
                let selected = self.config.mac_key_mapping == mapping;
                let border = if selected {
                    p.accent
                } else {
                    p.card_border
                };
                let fill = if selected {
                    p.accent_soft_bg
                } else {
                    p.input_bg
                };
                let card = Frame::none()
                    .fill(fill)
                    .stroke(Stroke::new(if selected { 1.4_f32 } else { 1.0_f32 }, border))
                    .rounding(Rounding::same(11.0))
                    .inner_margin(Margin::symmetric(14.0, 11.0))
                    .show(ui, |ui| {
                        ui.set_width((ui.available_width()).max(120.0));
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new(if selected { "●" } else { "○" })
                                    .size(13.0)
                                    .color(if selected { p.accent } else { p.text_muted }),
                            );
                            ui.vertical(|ui| {
                                ui.spacing_mut().item_spacing.y = 2.0;
                                ui.label(
                                    RichText::new(mapping.label_zh())
                                        .size(13.5)
                                        .strong()
                                        .color(p.text_primary),
                                );
                                ui.label(
                                    RichText::new(mapping.desc_zh())
                                        .size(11.5)
                                        .color(p.text_muted),
                                );
                            });
                        });
                    });
                if card
                    .response
                    .interact(Sense::click())
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .clicked()
                    && !selected
                {
                    self.config.mac_key_mapping = mapping;
                    self.input_tracker.mac_key_mapping = mapping;
                    self.config.save(&self.data_dir);
                }
                ui.add_space(6.0);
            }
        });
    }

    fn render_settings_network(&mut self, ctx: &egui::Context, ui: &mut egui::Ui, p: Palette) {
        surface_card(p).show(ui, |ui| {
            ui.label(
                RichText::new("网络与内置服务")
                    .size(15.5)
                    .strong()
                    .color(p.text_primary),
            );
            ui.add_space(12.0);

            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("内置端口").size(13.0).color(p.text_secondary));
                compact_input(
                    ui,
                    p,
                    "settings_emb_port",
                    &mut self.embedded_port_input,
                    "21116",
                    88.0,
                    false,
                );
                if self.embedded_server.is_some() {
                    if danger_button(ui, p, "停止服务", 32.0).clicked() {
                        self.stop_embedded_server_now();
                        self.show_toast("内置服务已停止", false);
                    }
                    let lan_addr =
                        format!("{}:{}", self.lan_ip_hint, self.config.embedded_server_port);
                    status_pill(
                        ui,
                        Color32::from_rgb(16, 185, 129),
                        &lan_addr,
                        p.accent_soft_bg,
                        p.accent_text,
                    );
                    if secondary_button(ui, p, "复制", 30.0).clicked() {
                        let _ = clipboard_set_text(&lan_addr);
                        self.show_toast("已复制局域网地址", false);
                    }
                } else if primary_button(ui, p, "启动内置服务", Vec2::new(112.0, 32.0)).clicked() {
                    if let Ok(port) = self.embedded_port_input.trim().parse::<u16>() {
                        self.config.embedded_server_port = port;
                    }
                    self.start_embedded_server_now(ctx);
                }
            });

            ui.add_space(12.0);
            hairline_divider(ui, p.hairline);
            ui.add_space(12.0);

            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("信令地址").size(13.0).color(p.text_secondary));
                let addr_w = (ui.available_width() - 60.0).clamp(160.0, 230.0);
                compact_input(
                    ui,
                    p,
                    "settings_sig_addr",
                    &mut self.server_addr_input,
                    "host:21116",
                    addr_w,
                    false,
                );
                ui.label(RichText::new("令牌").size(13.0).color(p.text_secondary));
                compact_input(
                    ui,
                    p,
                    "settings_sig_token",
                    &mut self.server_token_input,
                    "可选",
                    128.0,
                    true,
                );
                if primary_button(ui, p, "保存并重连", Vec2::new(98.0, 32.0)).clicked() {
                    self.config.server_addr = self.server_addr_input.trim().to_string();
                    self.config.server_token = self.server_token_input.trim().to_string();
                    self.config.save(&self.data_dir);
                    self.reconnect_signaling(ctx);
                    self.show_toast("信令配置已保存", false);
                }
            });

            ui.add_space(12.0);
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("链路策略").size(13.0).color(p.text_secondary));
                let combo_w = (ui.available_width() - 70.0).clamp(180.0, 290.0);
                egui::ComboBox::from_id_salt("settings_transport_combo")
                    .width(combo_w)
                    .selected_text(self.transport_input.label_zh())
                    .show_ui(ui, |ui| {
                        for pref in [
                            TransportPreference::AutoDirectFirst,
                            TransportPreference::UdpRelayFirst,
                            TransportPreference::TcpRelayOnly,
                        ] {
                            if ui
                                .selectable_value(&mut self.transport_input, pref, pref.label_zh())
                                .clicked()
                            {
                                self.config.transport_pref = pref;
                                self.config.save(&self.data_dir);
                            }
                        }
                    });
            });

            ui.add_space(12.0);
            hairline_divider(ui, p.hairline);
            ui.add_space(8.0);
            ui.label(
                RichText::new(format!(
                    "文件默认保存目录：{}",
                    default_receive_dir().display()
                ))
                .size(11.5)
                .color(p.text_muted),
            );
        });
    }

    fn render_about_tab(&mut self, ctx: &egui::Context, ui: &mut egui::Ui, p: Palette) {
        ui.label(
            RichText::new("关于 RMTDesk")
                .size(20.0)
                .strong()
                .color(p.text_primary),
        );
        ui.add_space(14.0);

        surface_card(p).show(ui, |ui| {
            ui.horizontal(|ui| {
                Frame::none()
                    .fill(p.accent)
                    .rounding(Rounding::same(14.0))
                    .inner_margin(Margin::symmetric(18.0, 12.0))
                    .show(ui, |ui| {
                        ui.label(
                            RichText::new("R")
                                .size(28.0)
                                .strong()
                                .color(Color32::WHITE),
                        );
                    });
                ui.add_space(12.0);
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 3.0;
                    ui.label(
                        RichText::new(format!("RMTDesk v{}", env!("CARGO_PKG_VERSION")))
                            .size(19.0)
                            .strong()
                            .color(p.text_primary),
                    );
                    ui.label(
                        RichText::new("跨平台高性能原生远程桌面 · C11 + Rust · 零信任 E2EE")
                            .size(12.5)
                            .color(p.text_secondary),
                    );
                    ui.label(
                        RichText::new("开源协议：MIT License · 支持 Windows / macOS")
                            .size(12.0)
                            .color(p.text_muted),
                    );
                });
            });
            ui.add_space(14.0);
            ui.horizontal_wrapped(|ui| {
                if secondary_button(ui, p, "打开 GitHub 仓库", 32.0).clicked() {
                    let _ = open_url(GITHUB_REPO_URL);
                }
                if secondary_button(ui, p, "查看发布版本", 32.0).clicked() {
                    let _ = open_url(GITHUB_RELEASES_PAGE);
                }
            });
        });

        ui.add_space(12.0);

        let current_state = self
            .update_state
            .lock()
            .map(|s| s.clone())
            .unwrap_or(UpdateState::Idle);
        let mut install_msi_path: Option<PathBuf> = None;

        surface_card(p).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new("软件更新")
                        .size(15.5)
                        .strong()
                        .color(p.text_primary),
                );
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let busy = matches!(
                        current_state,
                        UpdateState::Checking | UpdateState::Downloading { .. }
                    );
                    ui.add_enabled_ui(!busy, |ui| {
                        if secondary_button(ui, p, "检查更新", 32.0).clicked() {
                            spawn_check_update(Arc::clone(&self.update_state), ctx.clone());
                        }
                    });
                });
            });
            ui.add_space(12.0);

            match current_state {
                UpdateState::Idle => {
                    ui.label(
                        RichText::new(format!(
                            "当前版本：v{}（点击「检查更新」自动检测 GitHub 最新版本）",
                            env!("CARGO_PKG_VERSION")
                        ))
                        .size(13.0)
                        .color(p.text_muted),
                    );
                }
                UpdateState::Checking => {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(
                            RichText::new("正在连接 GitHub Releases 检查最新版本…")
                                .size(13.0)
                                .color(p.text_secondary),
                        );
                    });
                }
                UpdateState::UpToDate { latest } => {
                    status_pill(
                        ui,
                        Color32::from_rgb(16, 185, 129),
                        &format!(
                            "当前已是最新版本（v{} / 远端 v{}）",
                            env!("CARGO_PKG_VERSION"),
                            latest
                        ),
                        p.accent_soft_bg,
                        p.accent_text,
                    );
                }
                UpdateState::Available(info) => {
                    ui.label(
                        RichText::new(format!(
                            "发现新版本 v{}（当前 v{}）",
                            info.version,
                            env!("CARGO_PKG_VERSION")
                        ))
                        .size(14.5)
                        .strong()
                        .color(p.info),
                    );
                    if !info.notes.is_empty() {
                        ui.add_space(8.0);
                        Frame::none()
                            .fill(p.input_bg)
                            .stroke(Stroke::new(1.0_f32, p.card_border))
                            .rounding(Rounding::same(10.0))
                            .inner_margin(Margin::same(12.0))
                            .show(ui, |ui| {
                                ui.label(
                                    RichText::new(truncate_str(&info.notes, 320))
                                        .size(12.0)
                                        .color(p.text_secondary),
                                );
                            });
                    }
                    ui.add_space(12.0);
                    ui.horizontal_wrapped(|ui| {
                        if info.msi_url.is_some()
                            && primary_button(ui, p, "下载并在线升级", Vec2::new(132.0, 36.0))
                                .clicked()
                        {
                            spawn_download_update(
                                info.clone(),
                                Arc::clone(&self.update_state),
                                ctx.clone(),
                            );
                        }
                        if secondary_button(ui, p, "在浏览器打开", 36.0).clicked() {
                            let _ = open_url(&info.html_url);
                        }
                    });
                }
                UpdateState::Downloading {
                    info,
                    downloaded,
                    total,
                } => {
                    let frac = if total > 0 {
                        (downloaded as f32 / total as f32).clamp(0.0, 1.0)
                    } else {
                        0.0
                    };
                    ui.label(
                        RichText::new(format!(
                            "正在下载 RMTDesk v{}（{:.2} MB / {:.2} MB）…",
                            info.version,
                            downloaded as f64 / (1024.0 * 1024.0),
                            total as f64 / (1024.0 * 1024.0)
                        ))
                        .size(13.0)
                        .color(p.text_primary),
                    );
                    ui.add_space(8.0);
                    ui.add(
                        egui::ProgressBar::new(frac)
                            .show_percentage()
                            .desired_height(8.0)
                            .fill(p.accent),
                    );
                }
                UpdateState::ReadyToInstall { info, msi_path } => {
                    status_pill(
                        ui,
                        Color32::from_rgb(16, 185, 129),
                        &format!("RMTDesk v{} 安装包已下载完成", info.version),
                        p.accent_soft_bg,
                        p.accent_text,
                    );
                    ui.add_space(12.0);
                    if primary_button(ui, p, "立即安装并重启升级", Vec2::new(160.0, 38.0)).clicked()
                    {
                        install_msi_path = Some(msi_path);
                    }
                }
                UpdateState::Error(err) => {
                    ui.label(
                        RichText::new(err)
                            .size(13.0)
                            .color(Color32::from_rgb(248, 113, 113)),
                    );
                }
            }
        });

        if let Some(msi_path) = install_msi_path {
            if launch_msi_installer(&msi_path).is_ok() {
                self.request_full_exit(ctx);
            } else {
                self.show_toast("启动安装程序失败，请手动运行下载的 MSI", true);
            }
        }
    }

    fn render_floating_toast(&mut self, ctx: &egui::Context) {
        let Some(ref toast) = self.toast else {
            return;
        };
        let (bg, border, txt) = if toast.is_error {
            (
                Color32::from_rgba_unmultiplied(64, 18, 24, 244),
                Color32::from_rgb(220, 56, 62),
                Color32::from_rgb(254, 202, 202),
            )
        } else {
            (
                Color32::from_rgba_unmultiplied(13, 34, 34, 244),
                Color32::from_rgb(16, 185, 129),
                Color32::from_rgb(167, 243, 208),
            )
        };
        egui::Area::new(egui::Id::new("floating_toast"))
            .anchor(Align2::RIGHT_BOTTOM, Vec2::new(-18.0, -18.0))
            .order(egui::Order::Foreground)
            .show(ctx, |ui| {
                Frame::none()
                    .fill(bg)
                    .stroke(Stroke::new(1.0_f32, border))
                    .rounding(Rounding::same(10.0))
                    .inner_margin(Margin::symmetric(15.0, 10.0))
                    .shadow(Shadow {
                        offset: Vec2::new(0.0, 6.0),
                        blur: 18.0,
                        spread: 0.0,
                        color: Color32::from_black_alpha(110),
                    })
                    .show(ui, |ui| {
                        ui.label(RichText::new(&toast.message).color(txt).size(12.5));
                    });
            });
    }

    fn render_close_confirm_modal(&mut self, ctx: &egui::Context, p: Palette) {
        if !self.close_confirm_open {
            return;
        }
        if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            self.close_confirm_open = false;
            return;
        }
        egui::Area::new(egui::Id::new("close_confirm_backdrop"))
            .fixed_pos(egui::pos2(0.0, 0.0))
            .order(egui::Order::Foreground)
            .show(ctx, |ui| {
                ui.painter().rect_filled(
                    ctx.screen_rect(),
                    Rounding::ZERO,
                    Color32::from_rgba_unmultiplied(5, 9, 15, 176),
                );
            });

        egui::Window::new("当前正在远程会话中")
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
            .order(egui::Order::Foreground)
            .show(ctx, |ui| {
                ui.set_min_width(330.0);
                ui.label(
                    RichText::new("请选择如何处理当前远程会话：")
                        .size(13.5)
                        .color(p.text_primary),
                );
                ui.add_space(16.0);
                ui.horizontal_wrapped(|ui| {
                    if self.config.close_to_tray
                        && primary_button(ui, p, "断开并隐藏到托盘", Vec2::new(146.0, 34.0))
                            .clicked()
                    {
                        self.close_confirm_open = false;
                        self.disconnect_viewer_now(ctx, None);
                        let _ = window_set_visible(MAIN_WIN_TITLE, false);
                    }
                    if danger_button(ui, p, "断开并返回", 34.0).clicked() {
                        self.close_confirm_open = false;
                        self.disconnect_viewer_now(ctx, None);
                    }
                    if secondary_button(ui, p, "取消", 34.0).clicked() {
                        self.close_confirm_open = false;
                    }
                });
            });
    }
}

impl eframe::App for RmtDeskApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        let p = Palette::for_mode(self.config.dark_mode);
        self.poll_background(ctx);
        self.track_window_geometry(ctx);

        if ctx.input(|i| i.viewport().close_requested()) && !self.allow_close_now {
            if self.tray_quit_flag.load(Ordering::SeqCst) {
                self.allow_close_now = true;
                self.shutdown_all();
            } else if self.viewer.is_some() {
                ctx.send_viewport_cmd(ViewportCommand::CancelClose);
                self.close_confirm_open = true;
            } else if self.config.close_to_tray && self.tray.is_some() {
                ctx.send_viewport_cmd(ViewportCommand::CancelClose);
                let _ = window_set_visible(MAIN_WIN_TITLE, false);
            } else {
                self.allow_close_now = true;
                self.shutdown_all();
            }
        }

        if self.viewer.is_some() {
            ctx.request_repaint_after(Duration::from_millis(50));
            self.render_viewer_mode(ctx);
            self.render_close_confirm_modal(ctx, p);
            return;
        }

        let active_anim = self.toast.is_some()
            || self.active_host_stats.is_some()
            || self.pending_win_size.is_some();
        ctx.request_repaint_after(Duration::from_millis(if active_anim { 250 } else { 1000 }));

        let win_w = ctx.screen_rect().width();
        if win_w < 720.0 {
            self.render_compact_top_nav(ctx, p);
        } else {
            self.render_nav_rail(ctx, p);
        }

        let pad = if win_w < 600.0 { 14.0 } else { 24.0 };
        egui::CentralPanel::default()
            .frame(Frame::none().fill(p.canvas).inner_margin(Margin::same(pad)))
            .show(ctx, |ui| {
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        let avail = ui.available_width();
                        let max_content = 1040.0_f32;
                        let side_margin = ((avail - max_content) * 0.5).max(0.0);
                        Frame::none()
                            .inner_margin(Margin::symmetric(side_margin, 0.0))
                            .show(ui, |ui| match self.nav_tab {
                                NavTab::Remote => self.render_remote_tab(ctx, ui, p),
                                NavTab::Devices => self.render_devices_tab(ui, p),
                                NavTab::Settings => self.render_settings_tab(ctx, ui, p),
                                NavTab::About => self.render_about_tab(ctx, ui, p),
                            });
                    });
            });

        self.render_floating_toast(ctx);
        self.render_close_confirm_modal(ctx, p);
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.shutdown_all();
    }
}

fn spawn_viewer_wakeup_bridge(
    rt: &TokioHandle,
    mut frame_rx: tokio::sync::watch::Receiver<Option<DecodedVideoFrame>>,
    mut phase_rx: tokio::sync::watch::Receiver<ViewerPhase>,
    mut transfer_rx: tokio::sync::watch::Receiver<Option<FileTransferProgress>>,
    ctx: egui::Context,
) -> tokio::task::JoinHandle<()> {
    rt.spawn(async move {
        loop {
            tokio::select! {
                r = frame_rx.changed() => {
                    if r.is_err() { break; }
                    ctx.request_repaint();
                }
                r = phase_rx.changed() => {
                    if r.is_err() { break; }
                    ctx.request_repaint();
                }
                r = transfer_rx.changed() => {
                    if r.is_err() { break; }
                    ctx.request_repaint();
                }
            }
        }
    })
}

struct HostDispatcherDeps {
    identity: Arc<DeviceIdentity>,
    invites: Arc<Mutex<InviteManager>>,
    capture_source: CaptureSource,
    host_ctrl_slot: Arc<StdMutex<Option<mpsc::Sender<HostControlCmd>>>>,
    viewer_active_flag: Arc<AtomicBool>,
    host_prefs: Arc<StdMutex<HostRuntimePrefs>>,
    ctx: egui::Context,
}

fn spawn_host_background_dispatcher(
    rt: &TokioHandle,
    mut pair_rx_async: mpsc::Receiver<IncomingPairInfo>,
    deps: HostDispatcherDeps,
) -> (
    std::sync::mpsc::Receiver<HostEvent>,
    tokio::task::JoinHandle<()>,
) {
    let (ui_tx, ui_rx) = std::sync::mpsc::channel::<HostEvent>();
    let rt_inner = rt.clone();
    let task = rt.spawn(async move {
        while let Some(pair) = pair_rx_async.recv().await {
            if deps.viewer_active_flag.load(Ordering::SeqCst) {
                continue;
            }
            let (ev_tx, mut ev_rx) = mpsc::channel::<HostEvent>(64);
            let (ctrl_tx, ctrl_rx) = mpsc::channel::<HostControlCmd>(32);
            {
                let Ok(mut slot) = deps.host_ctrl_slot.lock() else {
                    continue;
                };
                if slot.is_some() {
                    continue;
                }
                *slot = Some(ctrl_tx);
            }

            let prefs = deps.host_prefs.lock().map(|g| *g).unwrap_or(HostRuntimePrefs {
                auto_clipboard: true,
                share_audio_default: true,
                allow_file_transfer: true,
            });
            let cfg = HostSessionConfig {
                capture_source: deps.capture_source,
                audio_source: AudioSource::NativeLoopback,
                file_receive_dir: default_receive_dir(),
                auto_clipboard: prefs.auto_clipboard,
                allow_file_transfer: prefs.allow_file_transfer,
                auto_accept: false,
                auto_accept_allow_control: true,
                auto_accept_allow_audio: prefs.share_audio_default,
                inject_os_input: true,
            };

            let ui_tx_fwd = ui_tx.clone();
            let ctx_fwd = deps.ctx.clone();
            let slot_fwd = Arc::clone(&deps.host_ctrl_slot);
            rt_inner.spawn(async move {
                while let Some(ev) = ev_rx.recv().await {
                    let is_consent = matches!(ev, HostEvent::IncomingConsent(_));
                    let is_ended = matches!(ev, HostEvent::Ended(_));
                    if is_consent {
                        let _ = window_set_visible(MAIN_WIN_TITLE, true);
                    }
                    if is_ended {
                        if let Ok(mut slot) = slot_fwd.lock() {
                            *slot = None;
                        }
                    }
                    let _ = ui_tx_fwd.send(ev);
                    ctx_fwd.request_repaint();
                }
                if let Ok(mut slot) = slot_fwd.lock() {
                    *slot = None;
                }
            });

            let id = Arc::clone(&deps.identity);
            let inv = Arc::clone(&deps.invites);
            let slot_done = Arc::clone(&deps.host_ctrl_slot);
            let ctx_done = deps.ctx.clone();
            rt_inner.spawn(async move {
                let _ = run_host_session(id, inv, pair, cfg, ev_tx, ctrl_rx).await;
                if let Ok(mut slot) = slot_done.lock() {
                    *slot = None;
                }
                ctx_done.request_repaint();
            });
        }
    });
    (ui_rx, task)
}

fn format_monitor_short_label(active: u32, monitors: &[MonitorInfo]) -> String {
    if active == ALL_MONITORS_INDEX {
        "全部屏幕".to_string()
    } else if monitors.len() > 1 {
        format!("屏 {}/{}", active + 1, monitors.len())
    } else {
        format!("屏 {}", active + 1)
    }
}

fn format_monitor_long_label(idx: u32, monitors: &[MonitorInfo]) -> String {
    if idx == ALL_MONITORS_INDEX {
        return "全部屏幕（全景联合）".to_string();
    }
    if let Some(m) = monitors.get(idx as usize) {
        let name = truncate_str(&m.name, 16);
        format!(
            "屏 {} · {} ({}×{}){}",
            m.index + 1,
            name,
            m.width,
            m.height,
            if m.is_primary { " [主]" } else { "" }
        )
    } else {
        format!("屏 {}", idx + 1)
    }
}

fn cycle_monitor(current: u32, count: usize, forward: bool) -> u32 {
    if count <= 1 {
        return 0;
    }
    let total = count + 1;
    let pos = if current == ALL_MONITORS_INDEX {
        count
    } else {
        (current as usize).min(count - 1)
    };
    let next_pos = if forward {
        (pos + 1) % total
    } else {
        (pos + total - 1) % total
    };
    if next_pos == count {
        ALL_MONITORS_INDEX
    } else {
        next_pos as u32
    }
}

fn start_embedded_server_blocking(
    rt: &TokioHandle,
    port: u16,
    token: &str,
) -> std::io::Result<RunningServer> {
    let bind = SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), port);
    let cfg = ServerConfig {
        tcp_bind: bind,
        udp_bind: bind,
        auth_token: non_empty_opt(token),
    };
    rt.block_on(start_server(cfg))
}

fn non_empty_opt(s: &str) -> Option<String> {
    let t = s.trim();
    if t.is_empty() {
        None
    } else {
        Some(t.to_string())
    }
}

fn detect_lan_ip() -> String {
    if let Ok(sock) = std::net::UdpSocket::bind("0.0.0.0:0") {
        if sock.connect("8.8.8.8:80").is_ok() {
            if let Ok(addr) = sock.local_addr() {
                return addr.ip().to_string();
            }
        }
    }
    "127.0.0.1".to_string()
}

fn fit_rect(container: egui::Rect, content: Vec2) -> egui::Rect {
    if content.x <= 0.0 || content.y <= 0.0 {
        return container;
    }
    let scale = (container.width() / content.x).min(container.height() / content.y);
    egui::Rect::from_center_size(container.center(), content * scale)
}

fn truncate_str(s: &str, max_chars: usize) -> String {
    let mut out: String = s.chars().take(max_chars).collect();
    if s.chars().count() > max_chars {
        out.push('…');
    }
    out
}
