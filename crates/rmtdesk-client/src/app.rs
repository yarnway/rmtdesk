use crate::i18n::{peer_notice, text, Language};

use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::{Duration, Instant};

use eframe::egui::{
    self, Align, Color32, ColorImage, Frame, Layout, Margin, RichText, Rounding, Sense, Stroke,
    TextureHandle, TextureOptions, Vec2, ViewportCommand,
};
use tokio::runtime::Handle as TokioHandle;
use tokio::sync::{mpsc, watch, Mutex};

use rmtdesk_ffi::platform::{
    autostart_is_enabled, clipboard_set_text, set_prevent_sleep, window_post_close,
    window_set_visible,
};
use rmtdesk_ffi::tray::{SystemTray, TrayEvent};
use rmtdesk_net::file_transfer::{default_receive_dir, FileTransferProgress};
use rmtdesk_net::session_mgr::{
    run_host_session, start_viewer_session_with_audio, AudioSource, CaptureSource,
    HostConsentDecision, HostConsentRequest, HostControlCmd, HostEvent, HostSessionConfig,
    HostSessionStats, ViewerAudioOptions, ViewerConnectStage, ViewerHandle, ViewerPhase,
    ViewerStats,
};
use rmtdesk_net::signaling_client::{IncomingPairInfo, SignalingClient, SignalingStatus};
use rmtdesk_proto::identity::{DeviceId, DeviceIdentity};
use rmtdesk_proto::invite::{format_invite_text, InviteManager};
use rmtdesk_proto::session::{MonitorInfo, QualityPreset, ALL_MONITORS_INDEX};
use rmtdesk_proto::signaling::OsKind;
use rmtdesk_server::{start_server, ServerConfig};

use crate::config::{AppConfig, SavedDevice};
use crate::connection_form::ConnectionForm;
use crate::icon::build_app_icon;
use crate::icons::{draw_icon, paint_icon, Icon};
use crate::theme::{
    apply_appearance, card_header, compact_input, danger_button, hairline_divider,
    icon_close_button, icon_pill_button, icon_segmented_tabs, inset_plate, install_fonts,
    install_themes, nav_item_button, primary_button, secondary_button, status_pill,
    styled_input_with_action, surface_card, GlassBackdrop, InputAction, Palette, StyledInput,
};
use crate::updater::UpdateState;
use crate::viewer_input::ViewerInputTracker;

mod backend;
mod devices;
mod format;
mod nav;
mod remote;
mod service;
mod session_ui;
mod settings;
mod viewer;

use self::backend::{
    spawn_embedded_server, spawn_host_background_dispatcher, HostDispatcher, HostDispatcherDeps,
};
use self::format::{
    clamp_chars, format_monitor_long_label, format_monitor_short_label, group_temp_code,
    non_empty_opt, set_tray_language, truncate_str,
};
use self::service::ServiceSetup;
use self::settings::SettingsTab;
use self::viewer::spawn_viewer_wakeup_bridge;

const MAIN_WIN_TITLE: &str = "RMTDesk";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum NavTab {
    Remote,
    Devices,
    Settings,
}

#[derive(Debug, Clone, Copy)]
struct HostRuntimePrefs {
    auto_clipboard: bool,
    share_audio_default: bool,
}

struct PendingConsentUi {
    req: HostConsentRequest,
    allow_control: bool,
    allow_audio: bool,
    selected_monitor: u32,
}

struct DeviceAliasEdit {
    device_id: String,
    name: String,
    focus: bool,
}

struct HeaderNotice {
    message: String,
    expires_at: Instant,
}

pub struct RmtDeskApp {
    rt: TokioHandle,
    data_dir: PathBuf,
    config: AppConfig,
    identity: Arc<DeviceIdentity>,
    invites: Arc<Mutex<InviteManager>>,
    capture_source: CaptureSource,

    // Lock-free UI snapshot of active temporary & custom verification codes
    cached_temp_code: Option<(String, u64)>,
    cached_perm_code: Option<String>,

    // Window geometry & minimized autostart tracking
    pending_win_size: Option<(f32, f32, Instant)>,
    pending_minimized_frames: u8,

    tray: Option<SystemTray>,
    tray_quit_flag: Arc<AtomicBool>,
    tray_rx: std::sync::mpsc::Receiver<TrayEvent>,
    last_tray_tip: String,
    close_confirm_open: bool,
    allow_close_now: bool,
    is_shut_down: bool,

    // Networking & embedded server
    signaling: Arc<SignalingClient>,
    embedded_server_task: Option<tokio::task::JoinHandle<()>>,

    // Active Host state
    host_ui_ev_tx: std::sync::mpsc::Sender<HostEvent>,
    host_ui_ev_rx: std::sync::mpsc::Receiver<HostEvent>,
    host_ctrl_slot: Arc<StdMutex<Option<mpsc::Sender<HostControlCmd>>>>,
    viewer_active_flag: Arc<AtomicBool>,
    host_prefs: Arc<StdMutex<HostRuntimePrefs>>,
    file_receive_dir_tx: watch::Sender<PathBuf>,
    file_permission_tx: watch::Sender<bool>,
    host_dispatch_task: Option<HostDispatcher>,
    pending_consent: Option<PendingConsentUi>,
    active_host_stats: Option<HostSessionStats>,

    // Active Viewer state
    viewer: Option<ViewerHandle>,
    viewer_wake_task: Option<tokio::task::JoinHandle<()>>,
    viewer_phase: Option<ViewerPhase>,
    viewer_reconnect_stats: Option<ViewerStats>,
    video_texture: Option<TextureHandle>,
    viewer_connected: bool,
    input_tracker: ViewerInputTracker,
    view_only_mode: bool,
    session_options_open: bool,
    monitor_popover_open: bool,
    is_fullscreen: bool,
    auto_hide_viewer_toolbar: bool,
    viewer_toolbar_revealed: bool,
    video_fit_window: bool,
    audio_muted: bool,
    release_input_pending: bool,
    audio_volume: f32,
    latest_transfer: Option<FileTransferProgress>,

    // Online Updater state
    update_state: Arc<StdMutex<UpdateState>>,

    // UI Form state
    glass_backdrop: GlassBackdrop,
    #[cfg(windows)]
    native_caption: crate::theme::NativeCaption,
    nav_tab: NavTab,
    rail_collapsed: bool,
    focus_quick_connect: bool,
    editing_device: Option<DeviceAliasEdit>,
    settings_tab: SettingsTab,
    service_setup: Option<ServiceSetup>,
    connection_form: ConnectionForm,
    favorites_only: bool,
    device_order: devices::DeviceOrder,
    permanent_code_input: String,
    editing_custom_code: bool,
    reveal_custom_code: bool,
    show_custom_code_editor: bool,
    notice: Option<HeaderNotice>,
    last_removed_device: Option<(usize, SavedDevice, Instant)>,
}

impl RmtDeskApp {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        cc: &eframe::CreationContext<'_>,
        rt: TokioHandle,
        data_dir: PathBuf,
        mut config: AppConfig,
        identity: Arc<DeviceIdentity>,
        capture_source: CaptureSource,
        start_minimized: bool,
        config_recovered: bool,
    ) -> Self {
        install_fonts(&cc.egui_ctx);
        install_themes(&cc.egui_ctx);
        apply_appearance(&cc.egui_ctx, config.appearance());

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
            mgr.set_auth_policy(config.connect_auth_mode, config.code_verification_kind);
            let inv = mgr.generate().clone();
            let rem = inv.remaining_secs();
            initial_temp_snap = Some((inv.code, rem));
            if let Some(pwd) = config.load_permanent_code() {
                initial_perm_input = pwd.clone();
                initial_perm_snap = Some(pwd.clone());
                mgr.set_permanent_code(Some(pwd));
            }
        }

        let embedded_server_task = config
            .uses_embedded_server()
            .then(|| spawn_embedded_server(&rt, config.embedded_server_port, &config.server_token));

        let _rt_guard = rt.enter();
        let token = non_empty_opt(&config.server_token);
        let (sig, pair_rx_async) = SignalingClient::connect_with_identity(
            config.server_addr.clone(),
            token,
            Arc::clone(&identity),
            config.proxy_mode,
        );
        let host_ctrl_slot = Arc::new(StdMutex::new(None));
        let viewer_active_flag = Arc::new(AtomicBool::new(false));
        let host_prefs = Arc::new(StdMutex::new(HostRuntimePrefs {
            auto_clipboard: config.auto_clipboard,
            share_audio_default: config.share_audio_default,
        }));
        let initial_receive_dir = config
            .file_receive_dir
            .clone()
            .unwrap_or_else(default_receive_dir);
        let (file_receive_dir_tx, file_receive_dir_rx) = watch::channel(initial_receive_dir);
        let (file_permission_tx, file_permission_rx) = watch::channel(config.allow_file_transfer);
        let (host_ui_ev_tx, host_ui_ev_rx) = std::sync::mpsc::channel();
        let host_dispatch_task = spawn_host_background_dispatcher(
            &rt,
            pair_rx_async,
            HostDispatcherDeps {
                identity: Arc::clone(&identity),
                invites: Arc::clone(&invites),
                capture_source,
                host_ctrl_slot: Arc::clone(&host_ctrl_slot),
                viewer_active_flag: Arc::clone(&viewer_active_flag),
                host_prefs: Arc::clone(&host_prefs),
                file_receive_dir_rx,
                file_permission_rx,
                ctx: cc.egui_ctx.clone(),
                ui_events: host_ui_ev_tx.clone(),
            },
        );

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
        if let Some(tray) = &tray {
            set_tray_language(tray, config.language);
        }

        let mut input_tracker = ViewerInputTracker::default();
        input_tracker.mac_key_mapping = config.mac_key_mapping;
        input_tracker.pass_system_shortcuts = config.pass_system_shortcuts;
        let default_view_only = config.default_view_only;

        let mut app = Self {
            rt,
            data_dir,
            config,
            identity,
            invites,
            capture_source,
            cached_temp_code: initial_temp_snap,
            cached_perm_code: initial_perm_snap,
            pending_win_size: None,
            pending_minimized_frames: if start_minimized { 3 } else { 0 },
            tray,
            tray_quit_flag,
            tray_rx,
            last_tray_tip: tray_tip,
            close_confirm_open: false,
            allow_close_now: false,
            is_shut_down: false,
            signaling: Arc::new(sig),
            embedded_server_task,
            host_ui_ev_tx,
            host_ui_ev_rx,
            host_ctrl_slot,
            viewer_active_flag,
            host_prefs,
            file_receive_dir_tx,
            file_permission_tx,
            host_dispatch_task: Some(host_dispatch_task),
            pending_consent: None,
            active_host_stats: None,
            viewer: None,
            viewer_wake_task: None,
            viewer_phase: None,
            viewer_reconnect_stats: None,
            video_texture: None,
            viewer_connected: false,
            input_tracker,
            view_only_mode: default_view_only,
            session_options_open: false,
            monitor_popover_open: false,
            is_fullscreen: false,
            auto_hide_viewer_toolbar: false,
            viewer_toolbar_revealed: false,
            video_fit_window: true,
            audio_muted: true,
            release_input_pending: false,
            audio_volume: 1.0,
            latest_transfer: None,
            update_state: Arc::new(StdMutex::new(UpdateState::Idle)),
            glass_backdrop: GlassBackdrop::default(),
            #[cfg(windows)]
            native_caption: crate::theme::NativeCaption::default(),
            nav_tab: NavTab::Remote,
            rail_collapsed: false,
            focus_quick_connect: false,
            editing_device: None,
            settings_tab: SettingsTab::General,
            service_setup: None,
            connection_form: ConnectionForm::default(),
            favorites_only: false,
            device_order: devices::DeviceOrder::default(),
            permanent_code_input: initial_perm_input,
            editing_custom_code: false,
            reveal_custom_code: false,
            show_custom_code_editor: false,
            notice: None,
            last_removed_device: None,
        };
        if config_recovered {
            let lang = app.config.language;
            app.show_error(text!(lang, ConfigRecovered));
        }
        app
    }

    pub(super) fn show_error(&mut self, msg: impl Into<String>) {
        self.notice = Some(HeaderNotice {
            message: msg.into(),
            expires_at: Instant::now() + Duration::from_secs(8),
        });
    }

    pub(super) fn sync_host_prefs(&self) {
        self.file_permission_tx.send_if_modified(|allowed| {
            let changed = *allowed != self.config.allow_file_transfer;
            *allowed = self.config.allow_file_transfer;
            changed
        });
        if let Ok(mut prefs) = self.host_prefs.lock() {
            *prefs = HostRuntimePrefs {
                auto_clipboard: self.config.auto_clipboard,
                share_audio_default: self.config.share_audio_default,
            };
        }
    }

    pub(super) fn sync_security_policy_to_invites(&self) {
        let mut mgr = self.invites.blocking_lock();
        mgr.set_allow_remote_assist(self.config.allow_remote_assist);
        mgr.set_auth_policy(
            self.config.connect_auth_mode,
            self.config.code_verification_kind,
        );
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

    pub(super) fn disconnect_viewer_now(&mut self, ctx: &egui::Context) {
        self.close_confirm_open = false;
        if let Some(task) = self.viewer_wake_task.take() {
            task.abort();
        }
        if let Some(v) = self.viewer.take() {
            v.disconnect();
        }
        self.viewer_active_flag.store(false, Ordering::SeqCst);
        self.viewer_phase = None;
        self.viewer_reconnect_stats = None;
        self.video_texture = None;
        self.viewer_connected = false;
        self.view_only_mode = self.config.default_view_only;
        self.latest_transfer = None;
        self.session_options_open = false;
        self.monitor_popover_open = false;
        self.input_tracker.release_focus();
        self.release_input_pending = false;
        if self.is_fullscreen {
            self.is_fullscreen = false;
            ctx.send_viewport_cmd(ViewportCommand::Fullscreen(false));
        }
    }

    pub(super) fn send_host_cmd(&self, cmd: HostControlCmd) {
        if let Ok(guard) = self.host_ctrl_slot.lock() {
            if let Some(ref tx) = *guard {
                let _ = tx.try_send(cmd);
            }
        }
    }

    pub(super) fn stop_host_now(&mut self, reason: &str) {
        if let Some(pending) = self.pending_consent.take() {
            let _ = pending.req.decision_tx.send(HostConsentDecision {
                approved: false,
                allow_control: false,
                allow_audio: false,
                monitor_index: 0,
            });
        }
        let control = self
            .host_ctrl_slot
            .lock()
            .ok()
            .and_then(|slot| slot.clone());
        if let Some(tx) = control {
            if let Err(mpsc::error::TrySendError::Full(command)) =
                tx.try_send(HostControlCmd::Stop(reason.to_string()))
            {
                self.rt.spawn(async move {
                    let _ = tx.send(command).await;
                });
            }
        }
        self.active_host_stats = None;
    }

    pub(super) fn persist_config(&mut self) {
        let language = self.config.language;
        if self.config.try_save(&self.data_dir).is_err() {
            self.show_error(text!(language, SaveFailed));
        }
    }

    pub(super) fn remove_recent_device_with_undo(&mut self, device_id: &str) {
        let language = self.config.language;
        let Some((idx, removed)) = self
            .config
            .recent_devices
            .iter()
            .enumerate()
            .find(|(_, d)| d.device_id == device_id)
            .map(|(i, d)| (i, d.clone()))
        else {
            return;
        };
        if self
            .config
            .remove_recent_device(&self.data_dir, device_id)
            .is_err()
        {
            self.show_error(text!(language, SaveFailed));
            return;
        }
        self.last_removed_device = Some((idx, removed, Instant::now() + Duration::from_secs(8)));
    }

    pub(super) fn undo_remove_device(&mut self) {
        if let Some((idx, dev, _)) = self.last_removed_device.take() {
            let pos = idx.min(self.config.recent_devices.len());
            self.config.recent_devices.insert(pos, dev);
            self.config.sort_recent_devices();
            self.persist_config();
        }
    }

    fn shutdown_all(&mut self) {
        if self.is_shut_down {
            return;
        }
        self.is_shut_down = true;
        let _ = set_prevent_sleep(false);
        if let Some((w, h, _)) = self.pending_win_size.take() {
            self.config.window_width = w;
            self.config.window_height = h;
        }
        if let Some(task) = self.viewer_wake_task.take() {
            task.abort();
        }
        if let Some(v) = self.viewer.take() {
            v.disconnect();
        }
        self.viewer_active_flag.store(false, Ordering::SeqCst);
        self.stop_host_now(text!(Language::Chinese, AppExited));
        drop(self.host_dispatch_task.take());
        self.signaling.shutdown();
        if let Some(task) = self.embedded_server_task.take() {
            task.abort();
        }
        self.tray = None;
        self.config.save(&self.data_dir);
    }

    pub(super) fn request_full_exit(&mut self, ctx: &egui::Context) {
        self.close_confirm_open = false;
        self.tray_quit_flag.store(true, Ordering::SeqCst);
        self.allow_close_now = true;
        self.shutdown_all();
        ctx.send_viewport_cmd(ViewportCommand::Close);
    }

    pub(super) fn reconnect_signaling(&mut self, ctx: &egui::Context) {
        let _rt_guard = self.rt.enter();
        drop(self.host_dispatch_task.take());
        self.signaling.shutdown();
        let token = non_empty_opt(&self.config.server_token);
        let (sig, pair_rx_async) = SignalingClient::connect_with_identity(
            self.config.server_addr.clone(),
            token,
            Arc::clone(&self.identity),
            self.config.proxy_mode,
        );
        self.signaling = Arc::new(sig);
        let task = spawn_host_background_dispatcher(
            &self.rt,
            pair_rx_async,
            HostDispatcherDeps {
                identity: Arc::clone(&self.identity),
                invites: Arc::clone(&self.invites),
                capture_source: self.capture_source,
                host_ctrl_slot: Arc::clone(&self.host_ctrl_slot),
                viewer_active_flag: Arc::clone(&self.viewer_active_flag),
                host_prefs: Arc::clone(&self.host_prefs),
                file_receive_dir_rx: self.file_receive_dir_tx.subscribe(),
                file_permission_rx: self.file_permission_tx.subscribe(),
                ctx: ctx.clone(),
                ui_events: self.host_ui_ev_tx.clone(),
            },
        );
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
                self.persist_config();
            }
        }
    }

    fn poll_background(&mut self, ctx: &egui::Context) {
        let language = self.config.language;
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
            .notice
            .as_ref()
            .is_some_and(|t| Instant::now() >= t.expires_at)
        {
            self.notice = None;
        }
        if self
            .last_removed_device
            .as_ref()
            .is_some_and(|(_, _, exp)| Instant::now() >= *exp)
        {
            self.last_removed_device = None;
        }

        self.refresh_invite_snapshot();
        self.poll_service_check(ctx);

        while let Ok(ev) = self.tray_rx.try_recv() {
            match ev {
                TrayEvent::ShowMainWindow => {
                    self.pending_minimized_frames = 0;
                    let _ = window_set_visible(MAIN_WIN_TITLE, true);
                }
                TrayEvent::CopyDeviceId => {}
                TrayEvent::QuitApp => {
                    self.request_full_exit(ctx);
                    return;
                }
            }
        }

        if let Some(ref tray) = self.tray {
            let status_txt = if self.viewer.is_some() {
                if self.view_only_mode {
                    text!(language, WatchingRemotely)
                } else {
                    text!(language, ControllingRemotely)
                }
            } else if self.active_host_stats.is_some() {
                text!(language, SharingScreen)
            } else if matches!(self.signaling.status(), SignalingStatus::Online { .. }) {
                text!(language, Online)
            } else {
                text!(language, Connecting)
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

        let mut host_events = Vec::new();
        while let Ok(ev) = self.host_ui_ev_rx.try_recv() {
            host_events.push(ev);
        }
        let share_audio_def = self.config.share_audio_default;
        for ev in host_events {
            match ev {
                HostEvent::IncomingConsent(req) => {
                    let initial_mon = if req.monitors.len() > 1 {
                        ALL_MONITORS_INDEX
                    } else {
                        0
                    };
                    self.pending_consent = Some(PendingConsentUi {
                        req,
                        allow_control: true,
                        allow_audio: share_audio_def,
                        selected_monitor: initial_mon,
                    });
                    self.pending_minimized_frames = 0;
                    self.nav_tab = NavTab::Remote;
                    let _ = window_set_visible(MAIN_WIN_TITLE, true);
                }
                HostEvent::SharingStarted(st) => {
                    self.pending_consent = None;
                    self.active_host_stats = Some(st);
                    self.refresh_invite_snapshot();
                }
                HostEvent::StatsUpdated(st) if self.active_host_stats.is_some() => {
                    self.active_host_stats = Some(st);
                }
                HostEvent::StatsUpdated(_)
                | HostEvent::FileReceived { .. }
                | HostEvent::InputReceived(_) => {}
                HostEvent::Ended(_) => {
                    self.pending_consent = None;
                    self.active_host_stats = None;
                }
            }
        }

        let mut viewer_ended_msg = None;
        let mut new_recent: Option<(DeviceId, String, OsKind)> = None;
        if let Some(ref mut v) = self.viewer {
            let phase_changed = v.phase_rx.has_changed();
            if !matches!(phase_changed, Ok(false)) || self.viewer_phase.is_none() {
                let phase = v.phase_rx.borrow_and_update().clone();
                match &phase {
                    ViewerPhase::Ended(msg) => {
                        viewer_ended_msg = Some(msg.clone());
                    }
                    ViewerPhase::PeerOffline => {
                        viewer_ended_msg = Some(
                            if rmtdesk_net::proxy::is_loopback_server(&self.config.server_addr) {
                                text!(language, TargetMissingOnLocalService).into()
                            } else {
                                text!(language, TargetMissingOnSharedService).into()
                            },
                        );
                    }
                    _ if phase_changed.is_err() => {
                        viewer_ended_msg = Some(text!(language, SessionClosed).into());
                    }
                    ViewerPhase::Reconnecting { .. } => {
                        if let Some(ViewerPhase::Streaming(stats)) = &self.viewer_phase {
                            self.viewer_reconnect_stats = Some(stats.clone());
                        }
                        self.input_tracker.release_focus();
                        self.release_input_pending = false;
                    }
                    ViewerPhase::Streaming(st) if !self.viewer_connected => {
                        self.viewer_connected = true;
                        new_recent = Some((st.target_id, st.host_name.clone(), st.host_os));
                    }
                    ViewerPhase::Streaming(_) => self.viewer_reconnect_stats = None,
                    _ => {}
                }
                self.viewer_phase = Some(phase);
            }

            if v.transfer_rx.has_changed().unwrap_or(false) {
                self.latest_transfer = v.transfer_rx.borrow_and_update().clone();
            }

            if v.frame_rx.has_changed().unwrap_or(false) {
                let frame = v.frame_rx.borrow_and_update().clone();
                if let Some(frame) = frame {
                    let expected_len = (frame.width as usize)
                        .checked_mul(frame.height as usize)
                        .and_then(|n| n.checked_mul(4));
                    if frame.width > 0 && frame.height > 0 && expected_len == Some(frame.rgba.len())
                    {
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
                    } else if frame.width > 0 && frame.height > 0 {
                        tracing::debug!(
                            width = frame.width,
                            height = frame.height,
                            len = frame.rgba.len(),
                            "skipping video frame with mismatched RGBA byte length"
                        );
                    }
                }
            }
        }

        if let Some((tid, host_name, host_os)) = new_recent {
            self.connection_form.error = None;
            self.config.record_recent_device(tid, &host_name, host_os);
            self.persist_config();
        }

        if let Some(msg) = viewer_ended_msg {
            let normal = matches!(
                msg.as_str(),
                "已结束远程会话"
                    | "被控方已结束共享"
                    | "已停止本机共享"
                    | "应用已退出"
                    | "被控端已关闭远程协助"
            ) || (msg.is_empty() && self.viewer_connected);
            if !normal && !msg.trim().is_empty() {
                self.connection_form.set_error(msg);
            }
            self.disconnect_viewer_now(ctx);
        }
    }
}

impl eframe::App for RmtDeskApp {
    fn update(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        let p = Palette::for_mode(ctx.theme() == egui::Theme::Dark);
        #[cfg(windows)]
        self.native_caption.sync(
            frame,
            p,
            ctx.input(|i| i.viewport().focused.unwrap_or(true)),
        );
        #[cfg(not(windows))]
        let _ = frame;
        self.poll_background(ctx);
        self.track_window_geometry(ctx);

        let show_viewer =
            self.viewer.is_some() && self.viewer_connected && self.video_texture.is_some();
        let preparing_viewer = self.viewer.is_some() && !show_viewer;
        if ctx.input(|i| i.viewport().close_requested()) && !self.allow_close_now {
            if self.tray_quit_flag.load(Ordering::SeqCst) {
                self.allow_close_now = true;
                self.shutdown_all();
            } else if preparing_viewer {
                ctx.send_viewport_cmd(ViewportCommand::CancelClose);
                self.disconnect_viewer_now(ctx);
            } else if self.viewer.is_some()
                || (self.active_host_stats.is_some()
                    && !(self.config.close_to_tray && self.tray.is_some()))
            {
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

        if show_viewer {
            self.render_viewer_mode(ctx, p);
            self.render_close_confirm_modal(ctx, p);
            return;
        }

        if preparing_viewer
            && self.viewer.is_some()
            && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
        {
            self.disconnect_viewer_now(ctx);
        }

        let active_anim = self.active_host_stats.is_some() || self.pending_win_size.is_some();
        ctx.request_repaint_after(Duration::from_millis(if active_anim { 250 } else { 1000 }));
        if let Some(notice) = &self.notice {
            ctx.request_repaint_after(notice.expires_at.saturating_duration_since(Instant::now()));
        }
        if let Some((_, _, exp)) = &self.last_removed_device {
            ctx.request_repaint_after(exp.saturating_duration_since(Instant::now()));
        }

        self.glass_backdrop.paint(ctx, p);
        self.handle_workspace_shortcuts(ctx);
        self.render_workspace_bar(ctx, p);
        self.render_workspace_nav(ctx, p);

        let pad = crate::theme::MD;
        let vertical_pad = if ctx.screen_rect().height() < 500.0 {
            crate::theme::XS
        } else {
            crate::theme::SM
        };
        egui::CentralPanel::default()
            .frame(Frame::none().inner_margin(Margin::symmetric(pad, vertical_pad)))
            .show(ctx, |ui| {
                if self.close_confirm_open
                    || self.pending_consent.is_some()
                    || self.editing_device.is_some()
                {
                    ui.disable();
                }
                let available = ui.available_rect_before_wrap();
                let max_width = match self.nav_tab {
                    NavTab::Devices => 1440.0,
                    NavTab::Remote | NavTab::Settings => 1100.0,
                };
                let content = egui::Rect::from_min_size(
                    available.min,
                    Vec2::new(available.width().min(max_width), available.height()),
                );
                ui.scope_builder(egui::UiBuilder::new().max_rect(content), |ui| {
                    self.render_main_header(ui, p);
                    self.render_host_sharing(ui, p);
                    egui::ScrollArea::vertical()
                        .id_salt(("main_scroll", self.nav_tab))
                        .auto_shrink([false, false])
                        .show(ui, |ui| match self.nav_tab {
                            NavTab::Remote => self.render_remote_tab(ctx, ui, p),
                            NavTab::Devices => self.render_devices_tab(ui, p),
                            NavTab::Settings => self.render_settings_tab(ctx, ui, p),
                        });
                });
            });

        if self.close_confirm_open {
            self.render_close_confirm_modal(ctx, p);
        } else if self.pending_consent.is_some() {
            self.render_host_consent(ctx, p);
        } else {
            self.render_device_alias_editor(ctx, p);
        }
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.shutdown_all();
    }
}
