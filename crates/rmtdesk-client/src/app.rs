use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::PathBuf;
use std::sync::Arc;

use egui::{
    Align, Align2, Color32, ColorImage, FontData, FontDefinitions, FontFamily, Frame, Layout,
    Margin, RichText, Rounding, Sense, Stroke, TextureHandle, TextureOptions, Vec2,
    ViewportCommand,
};
use tokio::runtime::Handle as TokioHandle;
use tokio::sync::{mpsc, Mutex};

use rmtdesk_ffi::platform::{
    clipboard_get_text, clipboard_set_text, enum_monitors, pick_file_to_send,
};
use rmtdesk_net::file_transfer::{default_receive_dir, FileTransferProgress, TransferStatus};
use rmtdesk_net::session_mgr::{
    run_host_session, start_viewer_session, AudioSource, CaptureSource, HostConsentDecision,
    HostConsentRequest, HostControlCmd, HostEvent, HostSessionConfig, HostSessionStats, ViewerCmd,
    ViewerHandle, ViewerPhase, ViewerStats,
};
use rmtdesk_net::signaling_client::{IncomingPairInfo, SignalingClient, SignalingStatus};
use rmtdesk_proto::identity::{DeviceId, DeviceIdentity};
use rmtdesk_proto::invite::{format_invite_text, parse_invite_text, InviteManager, INVITE_TTL};
use rmtdesk_proto::session::{
    InputEvent, MonitorInfo, MouseMode, QualityPreset, ShortcutKind, ALL_MONITORS_INDEX,
};
use rmtdesk_proto::signaling::{ActiveTransportKind, OsKind, TransportPreference};
use rmtdesk_server::{start_server, RunningServer, ServerConfig};

use crate::config::{AppConfig, SavedDevice};
use crate::viewer_input::ViewerInputTracker;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NavTab {
    Remote,
    Devices,
    Network,
}

struct PendingConsentUi {
    req: HostConsentRequest,
    allow_control: bool,
    allow_audio: bool,
    selected_monitor: u32,
}

pub struct RmtDeskApp {
    rt: TokioHandle,
    data_dir: PathBuf,
    config: AppConfig,
    identity: Arc<DeviceIdentity>,
    invites: Arc<Mutex<InviteManager>>,
    capture_source: CaptureSource,

    // Networking & embedded server
    signaling: Arc<SignalingClient>,
    incoming_pair_rx: mpsc::Receiver<IncomingPairInfo>,
    embedded_server: Option<RunningServer>,
    lan_ip_hint: String,

    // Active Host state
    host_event_rx: Option<mpsc::Receiver<HostEvent>>,
    host_ctrl_tx: Option<mpsc::Sender<HostControlCmd>>,
    pending_consent: Option<PendingConsentUi>,
    active_host_stats: Option<HostSessionStats>,

    // Active Viewer state
    viewer: Option<ViewerHandle>,
    viewer_phase: Option<ViewerPhase>,
    video_texture: Option<TextureHandle>,
    last_frame_seq: u32,
    input_tracker: ViewerInputTracker,
    pill_expanded: bool,
    monitor_popover_open: bool,
    is_fullscreen: bool,
    video_fit_window: bool,
    audio_muted: bool,
    audio_volume: f32,
    latest_transfer: Option<FileTransferProgress>,
    transfer_dismissed_id: u64,

    // Multi-monitor & Window close lifecycle state
    local_monitors: Vec<MonitorInfo>,
    close_confirm_open: bool,
    allow_close_now: bool,

    // UI Form state
    nav_tab: NavTab,
    target_id_input: String,
    code_input: String,
    show_code: bool,
    quality_input: QualityPreset,
    transport_input: TransportPreference,
    unattended_pwd_input: String,
    server_addr_input: String,
    server_token_input: String,
    embedded_port_input: String,
    notice_banner: Option<(String, bool)>,
}

impl RmtDeskApp {
    pub fn new(
        cc: &eframe::CreationContext<'_>,
        rt: TokioHandle,
        data_dir: PathBuf,
        mut config: AppConfig,
        identity: Arc<DeviceIdentity>,
        capture_source: CaptureSource,
    ) -> Self {
        install_cjk_fonts(&cc.egui_ctx);
        apply_theme(&cc.egui_ctx, config.dark_mode);

        let invites = Arc::new(Mutex::new(InviteManager::new()));
        if let Some(pwd) = config.load_unattended_password() {
            invites.blocking_lock().set_unattended_password(Some(pwd));
        }

        let mut embedded_server = None;
        if config.embedded_server_enabled {
            if let Ok(srv) =
                start_embedded_server_blocking(&rt, config.embedded_server_port, &config.server_token)
            {
                config.server_addr = format!("127.0.0.1:{}", srv.tcp_addr.port());
                embedded_server = Some(srv);
            }
        }

        let _rt_guard = rt.enter();
        let token = non_empty_opt(&config.server_token);
        let (sig, incoming_rx) =
            SignalingClient::connect(config.server_addr.clone(), token, identity.device_id());

        let mut input_tracker = ViewerInputTracker::default();
        input_tracker.cross_os_swap = config.cross_os_shortcut_swap;
        let local_monitors = enum_monitors();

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
            signaling: Arc::new(sig),
            incoming_pair_rx: incoming_rx,
            embedded_server,
            lan_ip_hint: detect_lan_ip(),
            host_event_rx: None,
            host_ctrl_tx: None,
            pending_consent: None,
            active_host_stats: None,
            viewer: None,
            viewer_phase: None,
            video_texture: None,
            last_frame_seq: 0,
            input_tracker,
            pill_expanded: false,
            monitor_popover_open: false,
            is_fullscreen: false,
            video_fit_window: true,
            audio_muted: false,
            audio_volume: 1.0,
            latest_transfer: None,
            transfer_dismissed_id: 0,
            local_monitors,
            close_confirm_open: false,
            allow_close_now: false,
            nav_tab: NavTab::Remote,
            target_id_input: String::new(),
            code_input: String::new(),
            show_code: false,
            unattended_pwd_input: String::new(),
            notice_banner: None,
        }
    }

    fn set_notice(&mut self, msg: impl Into<String>, is_error: bool) {
        self.notice_banner = Some((msg.into(), is_error));
    }

    fn refresh_local_monitors(&mut self) {
        self.local_monitors = enum_monitors();
        if self.config.default_host_monitor != ALL_MONITORS_INDEX
            && (self.config.default_host_monitor as usize) >= self.local_monitors.len()
        {
            self.config.default_host_monitor = 0;
        }
    }

    fn start_embedded_server_now(&mut self) {
        if self.embedded_server.is_some() {
            return;
        }
        let port = self.config.embedded_server_port;
        match start_embedded_server_blocking(&self.rt, port, &self.config.server_token) {
            Ok(srv) => {
                let addr = format!("127.0.0.1:{}", srv.tcp_addr.port());
                self.embedded_server = Some(srv);
                self.config.embedded_server_enabled = true;
                self.config.server_addr = addr.clone();
                self.server_addr_input = addr;
                self.config.save(&self.data_dir);
                self.reconnect_signaling();
                self.set_notice(
                    format!(
                        "本机信令与中继服务已启动（局域网地址 {}:{}）",
                        self.lan_ip_hint, port
                    ),
                    false,
                );
            }
            Err(e) => {
                self.set_notice(format!("启动本机服务失败：{e}"), true);
            }
        }
    }

    fn disconnect_viewer_now(&mut self, ctx: &egui::Context, notice: Option<String>) {
        if let Some(v) = self.viewer.take() {
            let _ = v.cmd_tx.try_send(ViewerCmd::Disconnect);
        }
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
            self.set_notice(msg, false);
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
        if let Some(tx) = self.host_ctrl_tx.take() {
            let _ = tx.try_send(HostControlCmd::Stop(reason.to_string()));
        }
        self.host_event_rx = None;
        self.active_host_stats = None;
    }

    fn shutdown_all(&mut self) {
        if let Some(v) = self.viewer.take() {
            let _ = v.cmd_tx.try_send(ViewerCmd::Disconnect);
        }
        self.stop_host_now("应用已关闭，共享自动结束");
        self.signaling.shutdown();
        if let Some(mut srv) = self.embedded_server.take() {
            srv.shutdown();
        }
        self.config.save(&self.data_dir);
    }

    fn reconnect_signaling(&mut self) {
        let _rt_guard = self.rt.enter();
        self.signaling.shutdown();
        let token = non_empty_opt(&self.config.server_token);
        let (sig, incoming_rx) = SignalingClient::connect(
            self.config.server_addr.clone(),
            token,
            self.identity.device_id(),
        );
        self.signaling = Arc::new(sig);
        self.incoming_pair_rx = incoming_rx;
    }

    fn poll_background(&mut self, ctx: &egui::Context) {
        // 1. Accept incoming remote pair requests when idle
        while let Ok(pair) = self.incoming_pair_rx.try_recv() {
            if self.viewer.is_some() || self.host_ctrl_tx.is_some() {
                continue;
            }
            let (ev_tx, ev_rx) = mpsc::channel::<HostEvent>(64);
            let (ctrl_tx, ctrl_rx) = mpsc::channel::<HostControlCmd>(32);
            self.host_event_rx = Some(ev_rx);
            self.host_ctrl_tx = Some(ctrl_tx);

            let id = Arc::clone(&self.identity);
            let inv = Arc::clone(&self.invites);
            let cfg = HostSessionConfig {
                capture_source: self.capture_source,
                audio_source: AudioSource::NativeLoopback,
                file_receive_dir: default_receive_dir(),
                auto_clipboard: self.config.auto_clipboard,
                auto_accept: false,
                auto_accept_allow_control: true,
                auto_accept_allow_audio: self.config.share_audio_default,
                inject_os_input: true,
            };
            self.rt.spawn(async move {
                let _ = run_host_session(id, inv, pair, cfg, ev_tx, ctrl_rx).await;
            });
        }

        // 2. Poll Host session events
        let mut host_ended = false;
        let mut host_events = Vec::new();
        if let Some(ref mut rx) = self.host_event_rx {
            while let Ok(ev) = rx.try_recv() {
                host_events.push(ev);
            }
        }
        let share_audio_def = self.config.share_audio_default;
        let def_monitor = self.config.default_host_monitor;
        for ev in host_events {
            match ev {
                HostEvent::IncomingConsent(req) => {
                    let initial_mon = if def_monitor == ALL_MONITORS_INDEX && req.monitors.len() > 1 {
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
                }
                HostEvent::SharingStarted(st) => {
                    self.pending_consent = None;
                    self.active_host_stats = Some(st);
                    self.set_notice("已开始远程桌面共享", false);
                }
                HostEvent::StatsUpdated(st) => {
                    self.active_host_stats = Some(st);
                }
                HostEvent::FileReceived { path, message } => {
                    self.set_notice(format!("📁 {message} ({path})"), false);
                }
                HostEvent::InputReceived(_) => {}
                HostEvent::Ended(reason) => {
                    self.pending_consent = None;
                    self.active_host_stats = None;
                    self.set_notice(reason, false);
                    host_ended = true;
                }
            }
        }
        if host_ended {
            self.host_event_rx = None;
            self.host_ctrl_tx = None;
        }

        // 3. Poll Viewer phase, transfer progress & latest decoded RGBA frame (change-driven to avoid 125Hz idle clones)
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
                            self.video_texture = Some(ctx.load_texture(
                                "remote_desktop_frame",
                                img,
                                TextureOptions::LINEAR,
                            ));
                        }
                    }
                }
            }
        }

        if let Some((tid, name, os)) = new_recent {
            self.config.record_recent_device(tid, &name, os);
            self.config.save(&self.data_dir);
        }

        if let Some(msg) = viewer_ended_msg {
            self.disconnect_viewer_now(ctx, Some(msg));
        }
    }

    fn initiate_connection(&mut self) {
        if let Some((parsed_id, parsed_code)) = parse_invite_text(&self.target_id_input) {
            self.target_id_input = parsed_id.to_grouped();
            self.code_input = parsed_code;
        }
        let target_id = match DeviceId::parse_flexible(&self.target_id_input) {
            Ok(id) => id,
            Err(_) => {
                self.set_notice("请输入完整的 20 位十六进制对方设备 ID（或粘贴完整邀请文本）", true);
                return;
            }
        };
        if target_id == self.identity.device_id() {
            self.set_notice("不能连接本机自身的设备 ID", true);
            return;
        }
        let code = self.code_input.trim().to_string();
        if code.len() < 6 {
            self.set_notice("请输入 8 位动态验证码或至少 6 位无人值守密码", true);
            return;
        }
        if !matches!(self.signaling.status(), SignalingStatus::Online { .. }) {
            self.set_notice("当前未连接信令服务器，请先在「网络与服务」检查配置或启用本机内置服务", true);
            return;
        }

        self.config.default_quality = self.quality_input;
        self.config.transport_pref = self.transport_input;
        self.config.save(&self.data_dir);

        let sig = Arc::clone(&self.signaling);
        let q = self.quality_input;
        let pref = self.transport_input;
        let _guard = self.rt.enter();
        let handle = start_viewer_session(sig, target_id, code, q, pref, true);
        let _ = handle
            .cmd_tx
            .try_send(ViewerCmd::SetAutoClipboard(self.config.auto_clipboard));
        self.viewer = Some(handle);
        self.viewer_phase = Some(ViewerPhase::Connecting("正在发起远程连接…".into()));
        self.code_input.clear();
        self.notice_banner = None;
    }

    fn render_viewer_mode(&mut self, ctx: &egui::Context) {
        let phase = self.viewer_phase.clone();
        let mut disconnect_clicked = false;
        let mut cmd_queue: Vec<ViewerCmd> = Vec::new();

        // Support F11 fullscreen toggle while viewing remote screen
        if ctx.input(|i| i.key_pressed(egui::Key::F11)) {
            self.is_fullscreen = !self.is_fullscreen;
            ctx.send_viewport_cmd(ViewportCommand::Fullscreen(self.is_fullscreen));
        }

        // Detect OS drag-and-drop files directly onto remote desktop canvas!
        let (hovering_files, dropped_paths): (bool, Vec<PathBuf>) = ctx.input(|i| {
            let hov = !i.raw.hovered_files.is_empty();
            let dropped = i
                .raw
                .dropped_files
                .iter()
                .filter_map(|f| f.path.clone())
                .filter(|p| p.is_file())
                .collect();
            (hov, dropped)
        });
        for p in dropped_paths {
            self.transfer_dismissed_id = 0;
            cmd_queue.push(ViewerCmd::SendFile(p));
        }

        egui::CentralPanel::default()
            .frame(Frame::none().fill(Color32::from_rgb(8, 12, 16)))
            .show(ctx, |ui| {
                let avail = ui.available_rect_before_wrap();

                // Always draw last video texture behind overlays (so seamless reconnect never flashes black!)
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
                        if let (Some(ref tex), Some(draw_rect)) = (&self.video_texture, active_draw_rect) {
                            let resp = ui.allocate_rect(draw_rect, Sense::click_and_drag());
                            ui.painter().image(
                                tex.id(),
                                draw_rect,
                                egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                                Color32::WHITE,
                            );

                            let events = self.input_tracker.collect_events(
                                ctx,
                                draw_rect,
                                stats.allow_control && !hovering_files,
                                stats.host_os,
                                resp.hovered(),
                            );
                            for ev in events {
                                cmd_queue.push(ViewerCmd::SendInput(ev));
                            }
                        } else {
                            ui.centered_and_justified(|ui| {
                                ui.vertical_centered(|ui| {
                                    ui.spinner();
                                    ui.add_space(10.0);
                                    ui.label(
                                        RichText::new("已建立加密视频链路，等待首帧渲染…")
                                            .size(16.0)
                                            .color(Color32::from_rgb(203, 213, 225)),
                                    );
                                });
                            });
                        }

                        // Drag-and-Drop Overlay
                        if hovering_files && stats.allow_control {
                            egui::Area::new(egui::Id::new("dropzone_overlay"))
                                .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
                                .show(ctx, |ui| {
                                    Frame::none()
                                        .fill(Color32::from_rgba_unmultiplied(12, 42, 46, 235))
                                        .stroke(Stroke::new(2.0_f32, Color32::from_rgb(16, 185, 129)))
                                        .rounding(Rounding::same(16.0))
                                        .inner_margin(Margin::symmetric(32.0, 22.0))
                                        .show(ui, |ui| {
                                            ui.vertical_centered(|ui| {
                                                ui.label(
                                                    RichText::new("📁 松开鼠标即可安全传输文件至远端主机")
                                                        .size(18.0)
                                                        .strong()
                                                        .color(Color32::from_rgb(167, 243, 208)),
                                                );
                                                ui.add_space(4.0);
                                                ui.label(
                                                    RichText::new("SHA-256 端到端校验 · 智能流控不卡顿远控画面 · 默认保存至远端 Downloads\\RMTDesk")
                                                        .size(12.5)
                                                        .color(Color32::from_rgb(203, 213, 225)),
                                                );
                                            });
                                        });
                                });
                        }

                        // Bottom-left focus & control badge
                        egui::Area::new(egui::Id::new("focus_chip"))
                            .anchor(Align2::LEFT_BOTTOM, Vec2::new(14.0, -14.0))
                            .show(ctx, |ui| {
                                let (txt, dot_color) = if !stats.allow_control {
                                    ("仅观看模式（未开启键鼠控制）", Color32::from_rgb(148, 163, 184))
                                } else if self.input_tracker.captured_focus {
                                    (
                                        match self.input_tracker.mouse_mode {
                                            MouseMode::Absolute => "键鼠已接管（绝对模式） · 按 Esc 返回本机 · 支持拖入文件",
                                            MouseMode::Relative => "键鼠已接管（相对指针） · 按 Esc 返回本机",
                                        },
                                        Color32::from_rgb(16, 185, 129),
                                    )
                                } else {
                                    ("点击画面接管键鼠 · 拖入文件可直传远端", Color32::from_rgb(245, 158, 11))
                                };
                                Frame::none()
                                    .fill(Color32::from_rgba_unmultiplied(15, 23, 34, 215))
                                    .stroke(Stroke::new(1.0_f32, Color32::from_rgb(45, 62, 82)))
                                    .rounding(Rounding::same(14.0))
                                    .inner_margin(Margin::symmetric(12.0, 6.0))
                                    .show(ui, |ui| {
                                        ui.horizontal(|ui| {
                                            ui.label(RichText::new("●").color(dot_color).size(11.0));
                                            ui.label(RichText::new(txt).color(Color32::from_rgb(226, 232, 240)).size(12.5));
                                        });
                                    });
                            });

                        // Bottom-right File Transfer Progress Toast
                        if let Some(prog) = self.latest_transfer.clone() {
                            egui::Area::new(egui::Id::new("file_transfer_toast"))
                                .anchor(Align2::RIGHT_BOTTOM, Vec2::new(-14.0, -14.0))
                                .show(ctx, |ui| {
                                    Frame::none()
                                        .fill(Color32::from_rgba_unmultiplied(15, 25, 36, 235))
                                        .stroke(Stroke::new(1.0_f32, Color32::from_rgb(16, 185, 129)))
                                        .rounding(Rounding::same(12.0))
                                        .inner_margin(Margin::same(12.0))
                                        .show(ui, |ui| {
                                            ui.set_max_width(320.0);
                                            ui.horizontal(|ui| {
                                                ui.label(
                                                    RichText::new(format!("📁 {}", prog.file_name))
                                                        .strong()
                                                        .color(Color32::WHITE)
                                                        .size(13.0),
                                                );
                                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                                    if ui.small_button("×").clicked() {
                                                        self.transfer_dismissed_id = prog.transfer_id;
                                                        self.latest_transfer = None;
                                                    }
                                                });
                                            });
                                            let frac = if prog.total_bytes > 0 {
                                                (prog.transferred_bytes as f32 / prog.total_bytes as f32).clamp(0.0, 1.0)
                                            } else {
                                                1.0
                                            };
                                            ui.add_space(4.0);
                                            ui.add(
                                                egui::ProgressBar::new(frac)
                                                    .desired_height(6.0)
                                                    .fill(Color32::from_rgb(16, 185, 129)),
                                            );
                                            ui.add_space(4.0);
                                            let status_txt = match &prog.status {
                                                TransferStatus::Transferring => format!(
                                                    "{:.1}%  ·  {:.1} MB/s",
                                                    frac * 100.0,
                                                    prog.speed_mbps
                                                ),
                                                TransferStatus::Completed(msg) => msg.clone(),
                                                TransferStatus::Failed(err) => format!("失败：{err}"),
                                                TransferStatus::Cancelled => "已取消".into(),
                                            };
                                            ui.label(
                                                RichText::new(status_txt)
                                                    .size(11.5)
                                                    .color(Color32::from_rgb(186, 210, 218)),
                                            );
                                        });
                                });
                        }

                        // UU-Remote Style Floating Top Control Pill
                        self.render_floating_pill(ctx, stats, &mut cmd_queue, &mut disconnect_clicked);
                    }
                    Some(ViewerPhase::Reconnecting { attempt, reason }) => {
                        if let (Some(ref tex), Some(draw_rect)) = (&self.video_texture, active_draw_rect) {
                            ui.painter().image(
                                tex.id(),
                                draw_rect,
                                egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                                Color32::from_gray(110),
                            );
                        }
                        egui::Area::new(egui::Id::new("reconnect_overlay"))
                            .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
                            .show(ctx, |ui| {
                                Frame::none()
                                    .fill(Color32::from_rgba_unmultiplied(15, 23, 34, 240))
                                    .stroke(Stroke::new(1.5_f32, Color32::from_rgb(245, 158, 11)))
                                    .rounding(Rounding::same(14.0))
                                    .inner_margin(Margin::symmetric(28.0, 20.0))
                                    .show(ui, |ui| {
                                        ui.vertical_centered(|ui| {
                                            ui.spinner();
                                            ui.add_space(10.0);
                                            ui.label(
                                                RichText::new(format!(
                                                    "网络波动，正在第 {attempt} 次无感自动重连（无需重输验证码）…"
                                                ))
                                                .size(15.5)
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
                                            if ui.button("停止重连并返回").clicked() {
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
                                ui.add_space(14.0);
                                ui.label(RichText::new(status).size(17.0).color(Color32::WHITE));
                                ui.add_space(16.0);
                                if ui.button("取消连接").clicked() {
                                    disconnect_clicked = true;
                                }
                            });
                        });
                    }
                    Some(ViewerPhase::WaitingHostConsent { host_name, host_os }) => {
                        ui.centered_and_justified(|ui| {
                            ui.vertical_centered(|ui| {
                                ui.spinner();
                                ui.add_space(14.0);
                                ui.label(
                                    RichText::new(format!(
                                        "验证码已通过！等待对方设备 {} ({}) 确认共享…",
                                        host_name,
                                        host_os.label()
                                    ))
                                    .size(17.0)
                                    .color(Color32::from_rgb(167, 243, 208)),
                                );
                                ui.add_space(16.0);
                                if ui.button("取消等待").clicked() {
                                    disconnect_clicked = true;
                                }
                            });
                        });
                    }
                    _ => {}
                }
            });

        if disconnect_clicked {
            self.disconnect_viewer_now(ctx, Some("已断开远程连接".into()));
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

        egui::Area::new(egui::Id::new("uu_floating_pill"))
            .anchor(Align2::CENTER_TOP, Vec2::new(0.0, 10.0))
            .show(ctx, |ui| {
                Frame::none()
                    .fill(Color32::from_rgba_unmultiplied(12, 19, 29, 238))
                    .stroke(Stroke::new(1.0_f32, Color32::from_rgb(46, 68, 92)))
                    .rounding(Rounding::same(16.0))
                    .inner_margin(Margin::symmetric(14.0, 7.0))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            let badge_color = match stats.transport {
                                ActiveTransportKind::DirectUdpP2p => Color32::from_rgb(16, 185, 129),
                                ActiveTransportKind::UdpRelay => Color32::from_rgb(56, 189, 248),
                                ActiveTransportKind::TcpRelay => Color32::from_rgb(251, 191, 36),
                            };
                            ui.label(RichText::new("●").color(badge_color).size(11.0));
                            ui.label(
                                RichText::new(format!(
                                    "{} · {}×{} · {:.0} fps · {} ms",
                                    stats.transport.label_zh(),
                                    stats.width,
                                    stats.height,
                                    stats.fps,
                                    stats.rtt_ms
                                ))
                                .color(Color32::from_rgb(226, 232, 240))
                                .size(12.5),
                            );
                            ui.separator();

                            // Always-accessible Multi-Monitor Quick Switcher on main pill!
                            if mon_count > 1
                                && ui
                                    .small_button("◀")
                                    .on_hover_text("切换到上一个显示器")
                                    .clicked()
                            {
                                let prev = cycle_monitor(stats.active_monitor, mon_count, false);
                                cmd_queue.push(ViewerCmd::SwitchMonitor(prev));
                            }
                            let mon_btn = egui::Button::new(
                                RichText::new(format!("🖥 {active_mon_label} ▾"))
                                    .size(12.0)
                                    .color(if self.monitor_popover_open {
                                        Color32::from_rgb(110, 231, 183)
                                    } else {
                                        Color32::from_rgb(226, 232, 240)
                                    }),
                            )
                            .fill(if self.monitor_popover_open {
                                Color32::from_rgb(16, 64, 56)
                            } else {
                                Color32::from_rgb(24, 38, 54)
                            })
                            .rounding(Rounding::same(8.0));
                            if ui
                                .add(mon_btn)
                                .on_hover_text("打开多显示器可视化拓扑切换面板")
                                .clicked()
                            {
                                self.monitor_popover_open = !self.monitor_popover_open;
                            }
                            if mon_count > 1
                                && ui
                                    .small_button("▶")
                                    .on_hover_text("切换到下一个显示器")
                                    .clicked()
                            {
                                let next = cycle_monitor(stats.active_monitor, mon_count, true);
                                cmd_queue.push(ViewerCmd::SwitchMonitor(next));
                            }

                            ui.separator();
                            if stats.allow_audio {
                                let snd_lbl = if self.audio_muted { "🔇" } else { "🔊" };
                                if ui
                                    .small_button(snd_lbl)
                                    .on_hover_text("静音 / 取消静音远端声音")
                                    .clicked()
                                {
                                    self.audio_muted = !self.audio_muted;
                                    cmd_queue.push(ViewerCmd::SetAudio {
                                        muted: self.audio_muted,
                                        volume: self.audio_volume,
                                    });
                                }
                            }
                            let toggle_lbl = if self.pill_expanded { "收起 ▲" } else { "工具栏 ▾" };
                            if ui.small_button(toggle_lbl).clicked() {
                                self.pill_expanded = !self.pill_expanded;
                            }
                            if ui
                                .small_button(if self.is_fullscreen { "退出全屏" } else { "全屏" })
                                .on_hover_text("快捷键 F11 切换全屏")
                                .clicked()
                            {
                                self.is_fullscreen = !self.is_fullscreen;
                                ctx.send_viewport_cmd(ViewportCommand::Fullscreen(self.is_fullscreen));
                            }
                            if ui
                                .add(
                                    egui::Button::new(
                                        RichText::new("断开").color(Color32::WHITE).strong().size(12.0),
                                    )
                                    .fill(Color32::from_rgb(200, 32, 32))
                                    .rounding(Rounding::same(8.0)),
                                )
                                .clicked()
                            {
                                *disconnect_clicked = true;
                            }
                        });

                        if self.pill_expanded {
                            ui.add_space(6.0);
                            ui.separator();
                            ui.add_space(4.0);

                            ui.horizontal(|ui| {
                                ui.label(
                                    RichText::new(format!(
                                        "远端: {} ({})  |  编码: {} ({})  |  码率: {:.1} Mbps  |  解码: {:.1} ms  |  丢包: {:.1}%  |  FEC: {}  |  重连: {}",
                                        stats.host_name,
                                        stats.host_os.label(),
                                        stats.encoder_name,
                                        if stats.encoder_hardware { "硬编" } else { "软编" },
                                        stats.bitrate_mbps,
                                        stats.decode_ms,
                                        stats.loss_percent,
                                        stats.fec_recovered,
                                        stats.reconnect_count
                                    ))
                                    .color(Color32::from_rgb(148, 163, 184))
                                    .size(11.5),
                                );
                            });

                            ui.add_space(6.0);
                            ui.horizontal_wrapped(|ui| {
                                ui.label(RichText::new("画质:").size(12.0).color(Color32::from_rgb(203, 213, 225)));
                                let mut selected_q = stats.quality;
                                egui::ComboBox::from_id_salt("live_quality_combo")
                                    .selected_text(selected_q.short_label())
                                    .width(86.0)
                                    .show_ui(ui, |ui| {
                                        for q in QualityPreset::ALL {
                                            if ui.selectable_value(&mut selected_q, q, q.label_zh()).clicked() {
                                                cmd_queue.push(ViewerCmd::SetQuality(q));
                                            }
                                        }
                                    });

                                if stats.allow_audio {
                                    ui.label(RichText::new("音量:").size(12.0).color(Color32::from_rgb(203, 213, 225)));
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
                                    MouseMode::Absolute => "鼠标: 绝对定位",
                                    MouseMode::Relative => "鼠标: 相对指针",
                                };
                                if ui.small_button(mm_lbl).clicked() {
                                    self.input_tracker.mouse_mode = match self.input_tracker.mouse_mode {
                                        MouseMode::Absolute => MouseMode::Relative,
                                        MouseMode::Relative => MouseMode::Absolute,
                                    };
                                }

                                if ui
                                    .small_button(if self.video_fit_window { "缩放: 适应窗口" } else { "缩放: 1:1" })
                                    .clicked()
                                {
                                    self.video_fit_window = !self.video_fit_window;
                                }

                                if ui
                                    .small_button(if self.config.auto_clipboard { "自动剪贴板: 开" } else { "自动剪贴板: 关" })
                                    .clicked()
                                {
                                    self.config.auto_clipboard = !self.config.auto_clipboard;
                                    self.config.save(&self.data_dir);
                                    cmd_queue.push(ViewerCmd::SetAutoClipboard(self.config.auto_clipboard));
                                }

                                if ui
                                    .small_button("📁 发送文件")
                                    .on_hover_text("选择本地文件加密发送到远端（也支持直接拖放到画面）")
                                    .clicked()
                                {
                                    if let Some(path) = pick_file_to_send() {
                                        self.transfer_dismissed_id = 0;
                                        cmd_queue.push(ViewerCmd::SendFile(path));
                                    }
                                }

                                if ui.small_button("刷新关键帧").clicked() {
                                    cmd_queue.push(ViewerCmd::RequestKeyframe);
                                }
                            });

                            ui.add_space(4.0);
                            ui.horizontal_wrapped(|ui| {
                                ui.label(RichText::new("快捷操作:").size(12.0).color(Color32::from_rgb(203, 213, 225)));
                                for (label, kind) in [
                                    ("Esc", ShortcutKind::Escape),
                                    ("Alt+Tab", ShortcutKind::AltTab),
                                    ("Win+D", ShortcutKind::WinD),
                                    ("任务管理器", ShortcutKind::CtrlShiftEsc),
                                    ("文件资源管理器", ShortcutKind::FileExplorer),
                                    ("锁屏", ShortcutKind::LockScreen),
                                ] {
                                    if ui.small_button(label).clicked() {
                                        cmd_queue.push(ViewerCmd::SendInput(InputEvent::Shortcut(kind)));
                                    }
                                }
                                if ui.small_button("立即发剪贴板").clicked() {
                                    if let Ok(text) = clipboard_get_text() {
                                        cmd_queue.push(ViewerCmd::SendClipboard(text));
                                    }
                                }
                            });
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

        egui::Area::new(egui::Id::new("monitor_topology_popover"))
            .anchor(Align2::CENTER_TOP, Vec2::new(0.0, offset_y))
            .order(egui::Order::Foreground)
            .show(ctx, |ui| {
                Frame::none()
                    .fill(Color32::from_rgba_unmultiplied(13, 21, 32, 246))
                    .stroke(Stroke::new(1.2_f32, Color32::from_rgb(32, 148, 122)))
                    .rounding(Rounding::same(14.0))
                    .inner_margin(Margin::same(14.0))
                    .show(ui, |ui| {
                        ui.set_min_width(360.0);
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new(format!(
                                    "🖥 远端显示器布局（共 {} 块）",
                                    stats.monitors.len()
                                ))
                                .size(13.5)
                                .strong()
                                .color(Color32::WHITE),
                            );
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if ui.small_button("×").clicked() {
                                    close_popover = true;
                                }
                                if ui
                                    .small_button("🔄 刷新显示器")
                                    .on_hover_text("热插拔外接显示器后重新检测远端屏幕")
                                    .clicked()
                                {
                                    cmd_queue.push(ViewerCmd::RefreshMonitors);
                                }
                            });
                        });
                        ui.add_space(8.0);

                        // Proportional interactive visual topology map
                        let map_size = Vec2::new(340.0, 128.0);
                        let (map_rect, _) = ui.allocate_exact_size(map_size, Sense::hover());
                        ui.painter().rect(
                            map_rect,
                            Rounding::same(10.0),
                            Color32::from_rgb(9, 15, 24),
                            Stroke::new(1.0_f32, Color32::from_rgb(34, 49, 68)),
                        );

                        if !stats.monitors.is_empty() {
                            let min_l = stats.monitors.iter().map(|m| m.left).min().unwrap_or(0) as f32;
                            let min_t = stats.monitors.iter().map(|m| m.top).min().unwrap_or(0) as f32;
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
                                let label_top = if m.is_primary {
                                    format!("屏 {} · 主", m.index + 1)
                                } else {
                                    format!("屏 {}", m.index + 1)
                                };
                                ui.painter().text(
                                    egui::pos2(r.center().x, r.center().y - 7.0),
                                    Align2::CENTER_CENTER,
                                    label_top,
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
                                    .on_hover_text(format!(
                                        "{}\n分辨率: {}×{}  坐标: ({}, {})",
                                        m.name, m.width, m.height, m.left, m.top
                                    ))
                                    .clicked()
                                {
                                    cmd_queue.push(ViewerCmd::SwitchMonitor(m.index));
                                    close_popover = true;
                                }
                            }
                        }

                        ui.add_space(8.0);
                        ui.horizontal_wrapped(|ui| {
                            for m in &stats.monitors {
                                let selected = stats.active_monitor == m.index;
                                let txt = format!(
                                    "屏 {}{}",
                                    m.index + 1,
                                    if m.is_primary { "(主)" } else { "" }
                                );
                                if ui.selectable_label(selected, txt).clicked() {
                                    cmd_queue.push(ViewerCmd::SwitchMonitor(m.index));
                                    close_popover = true;
                                }
                            }
                            if stats.monitors.len() > 1 {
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
                                .rounding(Rounding::same(7.0));
                                if ui.add(all_btn).clicked() {
                                    cmd_queue.push(ViewerCmd::SwitchMonitor(ALL_MONITORS_INDEX));
                                    close_popover = true;
                                }
                            }
                        });
                    });
            });

        if close_popover {
            self.monitor_popover_open = false;
        }
    }

    fn render_top_bar(&mut self, ctx: &egui::Context) {
        let dark = self.config.dark_mode;
        let bg = if dark {
            Color32::from_rgb(13, 20, 29)
        } else {
            Color32::from_rgb(17, 45, 56)
        };
        egui::TopBottomPanel::top("header_bar")
            .exact_height(52.0)
            .frame(Frame::none().fill(bg).inner_margin(Margin::symmetric(18.0, 10.0)))
            .show(ctx, |ui| {
                ui.horizontal_centered(|ui| {
                    ui.label(
                        RichText::new("RMTDesk")
                            .size(20.0)
                            .strong()
                            .color(Color32::from_rgb(110, 231, 183)),
                    );
                    ui.label(
                        RichText::new(format!(
                            "v{} 原生高性能远程桌面 · C11 + Rust · 多屏全景 + 硬件编码 + 音频 + 文件直传",
                            env!("CARGO_PKG_VERSION")
                        ))
                        .size(12.5)
                        .color(Color32::from_rgb(186, 210, 218)),
                    );

                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let theme_txt = if dark { "☀ 浅色" } else { "🌙 深色" };
                        if ui.small_button(theme_txt).clicked() {
                            self.config.dark_mode = !self.config.dark_mode;
                            apply_theme(ctx, self.config.dark_mode);
                            self.config.save(&self.data_dir);
                        }

                        ui.add_space(10.0);

                        let sig_status = self.signaling.status();
                        let is_online = matches!(sig_status, SignalingStatus::Online { .. });
                        let (dot, text) = match sig_status {
                            SignalingStatus::Online { public_udp_addr, .. } => {
                                let p2p = if public_udp_addr.is_some() {
                                    "P2P / 中继就绪"
                                } else {
                                    "中继就绪"
                                };
                                (
                                    Color32::from_rgb(16, 185, 129),
                                    format!("信令在线 · {p2p}"),
                                )
                            }
                            SignalingStatus::Connecting => (
                                Color32::from_rgb(245, 158, 11),
                                "正在连接信令服务…".to_string(),
                            ),
                            SignalingStatus::Reconnecting(reason) => (
                                Color32::from_rgb(239, 68, 68),
                                format!("未连信令 ({})", truncate_str(&reason, 18)),
                            ),
                            SignalingStatus::Disconnected => {
                                (Color32::from_rgb(148, 163, 184), "离线".to_string())
                            }
                        };
                        ui.label(RichText::new(text).color(Color32::from_rgb(226, 232, 240)).size(12.5));
                        ui.label(RichText::new("●").color(dot).size(11.0));

                        if self.embedded_server.is_some() {
                            ui.add_space(8.0);
                            Frame::none()
                                .fill(Color32::from_rgba_unmultiplied(16, 185, 129, 36))
                                .rounding(Rounding::same(10.0))
                                .inner_margin(Margin::symmetric(8.0, 3.0))
                                .show(ui, |ui| {
                                    ui.label(
                                        RichText::new("内置服务运行中")
                                            .size(11.5)
                                            .color(Color32::from_rgb(110, 231, 183)),
                                    );
                                });
                        } else if !is_online {
                            ui.add_space(8.0);
                            if ui
                                .add(
                                    egui::Button::new(
                                        RichText::new("⚡ 一键启本机服务")
                                            .size(11.5)
                                            .color(Color32::WHITE)
                                            .strong(),
                                    )
                                    .fill(Color32::from_rgb(14, 132, 102))
                                    .rounding(Rounding::same(8.0)),
                                )
                                .on_hover_text("在本机启动信令与中继服务，适合局域网零配置直连或本机测试")
                                .clicked()
                            {
                                self.start_embedded_server_now();
                            }
                        }
                    });
                });
            });
    }

    fn render_nav_rail(&mut self, ctx: &egui::Context) {
        let dark = self.config.dark_mode;
        let bg = if dark {
            Color32::from_rgb(16, 24, 35)
        } else {
            Color32::from_rgb(241, 245, 249)
        };
        let border = if dark {
            Color32::from_rgb(31, 44, 60)
        } else {
            Color32::from_rgb(212, 224, 230)
        };

        egui::SidePanel::left("nav_rail")
            .resizable(false)
            .exact_width(176.0)
            .frame(
                Frame::none()
                    .fill(bg)
                    .stroke(Stroke::new(1.0_f32, border))
                    .inner_margin(Margin::symmetric(12.0, 16.0)),
            )
            .show(ctx, |ui| {
                ui.spacing_mut().item_spacing.y = 8.0;
                for (tab, title) in [
                    (NavTab::Remote, "远程控制"),
                    (
                        NavTab::Devices,
                        if self.config.recent_devices.is_empty() {
                            "我的设备"
                        } else {
                            "我的设备 ★"
                        },
                    ),
                    (NavTab::Network, "网络与服务"),
                ] {
                    let selected = self.nav_tab == tab;
                    let fill = if selected {
                        if dark {
                            Color32::from_rgb(14, 116, 95)
                        } else {
                            Color32::from_rgb(8, 105, 83)
                        }
                    } else {
                        Color32::TRANSPARENT
                    };
                    let txt_color = if selected {
                        Color32::WHITE
                    } else if dark {
                        Color32::from_rgb(203, 213, 225)
                    } else {
                        Color32::from_rgb(30, 50, 62)
                    };
                    let btn = egui::Button::new(RichText::new(title).size(14.5).color(txt_color))
                        .fill(fill)
                        .min_size(Vec2::new(150.0, 38.0))
                        .rounding(Rounding::same(9.0));
                    if ui.add(btn).clicked() {
                        self.nav_tab = tab;
                    }
                }

                ui.with_layout(Layout::bottom_up(Align::LEFT), |ui| {
                    ui.label(
                        RichText::new(format!("系统: {} · 零信任 E2EE", OsKind::current().label()))
                            .size(11.0)
                            .color(Color32::from_rgb(120, 140, 155)),
                    );
                    ui.add_space(4.0);
                    ui.label(
                        RichText::new(format!("服务器: {}", self.config.server_addr))
                            .size(11.0)
                            .color(Color32::from_rgb(120, 140, 155)),
                    );
                });
            });
    }

    fn render_remote_tab(&mut self, ui: &mut egui::Ui) {
        let dark = self.config.dark_mode;

        // 1. Incoming Host Consent Card
        if let Some(mut pending) = self.pending_consent.take() {
            let mut decision_out: Option<HostConsentDecision> = None;
            Frame::none()
                .fill(Color32::from_rgb(26, 48, 42))
                .stroke(Stroke::new(1.5_f32, Color32::from_rgb(16, 185, 129)))
                .rounding(Rounding::same(12.0))
                .inner_margin(Margin::same(16.0))
                .show(ui, |ui| {
                    ui.label(
                        RichText::new("🔔 收到已验证的远程协助请求")
                            .size(16.0)
                            .strong()
                            .color(Color32::from_rgb(167, 243, 208)),
                    );
                    ui.add_space(6.0);
                    ui.label(
                        RichText::new(format!(
                            "控制端设备 ID: {}  ({})  ·  链路: {}  ·  请求画质: {}",
                            pending.req.from_device_id.to_grouped(),
                            pending.req.peer_os.label(),
                            pending.req.transport.label_zh(),
                            pending.req.requested_quality.short_label()
                        ))
                        .color(Color32::from_rgb(226, 232, 240)),
                    );
                    ui.add_space(8.0);
                    ui.horizontal_wrapped(|ui| {
                        ui.checkbox(&mut pending.allow_control, "允许对方控制本机键鼠与文件");
                        ui.add_space(12.0);
                        ui.checkbox(&mut pending.allow_audio, "共享本机系统声音 (WASAPI)");
                        ui.add_space(12.0);
                        ui.label("共享显示器:");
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
                                        "🖥 全部屏幕（全景联合视图）",
                                    );
                                }
                            });
                    });
                    ui.add_space(10.0);
                    ui.horizontal(|ui| {
                        if ui
                            .add(
                                egui::Button::new(
                                    RichText::new("同意并开始共享").color(Color32::WHITE).strong(),
                                )
                                .fill(Color32::from_rgb(16, 185, 129))
                                .min_size(Vec2::new(136.0, 34.0)),
                            )
                            .clicked()
                        {
                            decision_out = Some(HostConsentDecision {
                                approved: true,
                                allow_control: pending.allow_control,
                                allow_audio: pending.allow_audio,
                                monitor_index: pending.selected_monitor,
                            });
                        }
                        if ui
                            .add(
                                egui::Button::new(RichText::new("拒绝").color(Color32::WHITE))
                                    .fill(Color32::from_rgb(185, 28, 28))
                                    .min_size(Vec2::new(84.0, 34.0)),
                            )
                            .clicked()
                        {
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

        // 2. Active Host Sharing Emergency Control Bar (with live multi-monitor switch!)
        if let Some(st) = self.active_host_stats.clone() {
            let shared_mon_lbl = format_monitor_short_label(st.active_monitor, &st.monitors);
            Frame::none()
                .fill(Color32::from_rgb(46, 24, 24))
                .stroke(Stroke::new(1.5_f32, Color32::from_rgb(239, 68, 68)))
                .rounding(Rounding::same(12.0))
                .inner_margin(Margin::same(14.0))
                .show(ui, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(
                            RichText::new(format!(
                                "● 正在共享 [{shared_mon_lbl}] 给 {}  |  {}  |  {}×{} {:.0} fps ({:.1} Mbps)  |  {}",
                                st.viewer_id.to_grouped(),
                                st.transport.label_zh(),
                                st.width,
                                st.height,
                                st.fps,
                                st.bitrate_mbps,
                                if st.allow_control { "键鼠已开启" } else { "仅观看" }
                            ))
                            .color(Color32::from_rgb(254, 226, 226))
                            .strong(),
                        );
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if ui
                                .add(
                                    egui::Button::new(
                                        RichText::new("立即停止共享").color(Color32::WHITE).strong(),
                                    )
                                    .fill(Color32::from_rgb(220, 38, 38)),
                                )
                                .clicked()
                            {
                                self.stop_host_now("被控方已在本机结束共享");
                            }
                            let aud_lbl = if st.allow_audio { "静音声音" } else { "开启声音" };
                            if ui.button(aud_lbl).clicked() {
                                if let Some(ref tx) = self.host_ctrl_tx {
                                    let _ = tx.try_send(HostControlCmd::SetAllowAudio(!st.allow_audio));
                                }
                            }
                            let ctrl_lbl = if st.allow_control {
                                "暂停键鼠控制"
                            } else {
                                "恢复键鼠控制"
                            };
                            if ui.button(ctrl_lbl).clicked() {
                                if let Some(ref tx) = self.host_ctrl_tx {
                                    let _ = tx.try_send(HostControlCmd::SetAllowControl(
                                        !st.allow_control,
                                    ));
                                }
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
                                                    format_monitor_long_label(m.index, &st.monitors),
                                                )
                                                .clicked()
                                            {
                                                if let Some(ref tx) = self.host_ctrl_tx {
                                                    let _ = tx.try_send(HostControlCmd::SwitchMonitor(m.index));
                                                }
                                            }
                                        }
                                        if ui
                                            .selectable_value(
                                                &mut sel_host_mon,
                                                ALL_MONITORS_INDEX,
                                                "🖥 全部屏幕（全景）",
                                            )
                                            .clicked()
                                        {
                                            if let Some(ref tx) = self.host_ctrl_tx {
                                                let _ = tx.try_send(HostControlCmd::SwitchMonitor(ALL_MONITORS_INDEX));
                                            }
                                        }
                                    });
                            }
                        });
                    });
                });
            ui.add_space(14.0);
        }

        // 3. Main Dual-Column Cockpit
        let card_bg = if dark {
            Color32::from_rgb(21, 31, 43)
        } else {
            Color32::WHITE
        };
        let card_border = if dark {
            Color32::from_rgb(38, 53, 71)
        } else {
            Color32::from_rgb(209, 221, 225)
        };
        let host_bg = if dark {
            Color32::from_rgb(16, 44, 52)
        } else {
            Color32::from_rgb(20, 56, 66)
        };

        ui.columns(2, |cols| {
            // Left Card: Connect Remote Device
            Frame::none()
                .fill(card_bg)
                .stroke(Stroke::new(1.0_f32, card_border))
                .rounding(Rounding::same(14.0))
                .inner_margin(Margin::same(22.0))
                .show(&mut cols[0], |ui| {
                    ui.label(RichText::new("连接远程设备").size(19.0).strong());
                    ui.add_space(4.0);
                    ui.label(
                        RichText::new("输入对方设备 ID 与 8 位动态验证码（或无人值守密码）即可直连。")
                            .size(12.5)
                            .color(Color32::from_rgb(138, 158, 174)),
                    );
                    ui.add_space(14.0);

                    if !self.config.recent_devices.is_empty() {
                        ui.horizontal_wrapped(|ui| {
                            ui.label(
                                RichText::new("快捷选择:")
                                    .size(11.5)
                                    .color(Color32::from_rgb(138, 158, 174)),
                            );
                            let mut picked_id: Option<String> = None;
                            for dev in self.config.recent_devices.iter().take(4) {
                                let chip_txt = if dev.alias.is_empty() {
                                    truncate_str(&dev.device_id, 8)
                                } else {
                                    truncate_str(&dev.alias, 12)
                                };
                                if ui.small_button(format!("🖥 {chip_txt}")).clicked() {
                                    picked_id = Some(
                                        DeviceId::parse_flexible(&dev.device_id)
                                            .map(|id| id.to_grouped())
                                            .unwrap_or_else(|_| dev.device_id.clone()),
                                    );
                                }
                            }
                            if let Some(id_str) = picked_id {
                                self.target_id_input = id_str;
                            }
                        });
                        ui.add_space(8.0);
                    }

                    ui.horizontal(|ui| {
                        ui.label(RichText::new("对方设备 ID").strong());
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if ui.small_button("粘贴完整邀请").clicked() {
                                if let Ok(clip) = clipboard_get_text() {
                                    if let Some((pid, pcode)) = parse_invite_text(&clip) {
                                        self.target_id_input = pid.to_grouped();
                                        self.code_input = pcode;
                                        self.set_notice("已自动填入对方设备 ID 和验证码", false);
                                    } else {
                                        self.target_id_input = clip.trim().to_string();
                                    }
                                }
                            }
                        });
                    });
                    ui.add_space(4.0);
                    let id_resp = ui.add_sized(
                        Vec2::new(ui.available_width(), 34.0),
                        egui::TextEdit::singleline(&mut self.target_id_input)
                            .hint_text("例如: a1b2 c3d4 e5f6 7890 abcd 或粘贴 RMTDesk 邀请"),
                    );
                    if id_resp.changed() {
                        if let Some((pid, pcode)) = parse_invite_text(&self.target_id_input) {
                            self.target_id_input = pid.to_grouped();
                            self.code_input = pcode;
                            self.set_notice("已识别完整邀请并自动填入", false);
                        }
                    }

                    ui.add_space(12.0);
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("临时验证码 / 访问密码").strong());
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            let eye = if self.show_code { "隐藏" } else { "显示" };
                            if ui.small_button(eye).clicked() {
                                self.show_code = !self.show_code;
                            }
                        });
                    });
                    ui.add_space(4.0);
                    let code_resp = ui.add_sized(
                        Vec2::new(ui.available_width(), 34.0),
                        egui::TextEdit::singleline(&mut self.code_input)
                            .password(!self.show_code)
                            .hint_text("8 位数字动态验证码 或 无人值守密码"),
                    );
                    let enter_pressed = code_resp.lost_focus()
                        && ui.input(|i| i.key_pressed(egui::Key::Enter));

                    ui.add_space(12.0);
                    ui.label(RichText::new("画质档位").strong());
                    ui.add_space(4.0);
                    ui.horizontal_wrapped(|ui| {
                        for q in QualityPreset::ALL {
                            let selected = self.quality_input == q;
                            let btn = egui::Button::new(
                                RichText::new(q.short_label())
                                    .size(12.5)
                                    .color(if selected {
                                        Color32::WHITE
                                    } else if dark {
                                        Color32::from_rgb(203, 213, 225)
                                    } else {
                                        Color32::from_rgb(30, 50, 62)
                                    }),
                            )
                            .fill(if selected {
                                Color32::from_rgb(14, 132, 102)
                            } else if dark {
                                Color32::from_rgb(30, 44, 60)
                            } else {
                                Color32::from_rgb(226, 236, 240)
                            })
                            .rounding(Rounding::same(8.0));
                            if ui.add(btn).on_hover_text(q.label_zh()).clicked() {
                                self.quality_input = q;
                            }
                        }
                    });

                    ui.add_space(10.0);
                    ui.label(RichText::new("网络链路策略").strong());
                    ui.add_space(4.0);
                    egui::ComboBox::from_id_salt("home_transport_combo")
                        .width(ui.available_width())
                        .selected_text(self.transport_input.label_zh())
                        .show_ui(ui, |ui| {
                            for p in [
                                TransportPreference::AutoDirectFirst,
                                TransportPreference::UdpRelayFirst,
                                TransportPreference::TcpRelayOnly,
                            ] {
                                ui.selectable_value(&mut self.transport_input, p, p.label_zh());
                            }
                        });

                    ui.add_space(18.0);
                    let connect_btn = egui::Button::new(
                        RichText::new("发起远程连接")
                            .size(15.5)
                            .strong()
                            .color(Color32::WHITE),
                    )
                    .fill(Color32::from_rgb(16, 152, 118))
                    .rounding(Rounding::same(9.0))
                    .min_size(Vec2::new(ui.available_width(), 42.0));

                    if ui.add(connect_btn).clicked() || enter_pressed {
                        self.initiate_connection();
                    }
                });

            // Right Card: Share This Device (Host)
            Frame::none()
                .fill(host_bg)
                .stroke(Stroke::new(1.0_f32, Color32::from_rgb(35, 84, 96)))
                .rounding(Rounding::same(14.0))
                .inner_margin(Margin::same(22.0))
                .show(&mut cols[1], |ui| {
                    ui.label(
                        RichText::new("允许远程协助本机")
                            .size(19.0)
                            .strong()
                            .color(Color32::WHITE),
                    );
                    ui.add_space(4.0);
                    ui.label(
                        RichText::new("端到端加密 · 硬件编码 · 支持无感重连、音频与拖放文件直传。")
                            .size(12.5)
                            .color(Color32::from_rgb(180, 214, 218)),
                    );
                    ui.add_space(16.0);

                    ui.label(
                        RichText::new("本机设备 ID")
                            .size(13.0)
                            .color(Color32::from_rgb(180, 214, 218)),
                    );
                    ui.add_space(4.0);
                    let my_id = self.identity.device_id();
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new(my_id.to_grouped())
                                .monospace()
                                .size(20.0)
                                .strong()
                                .color(Color32::WHITE),
                        );
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if ui.button("复制 ID").clicked() {
                                let _ = clipboard_set_text(&my_id.to_hex());
                                self.set_notice("已复制本机设备 ID", false);
                            }
                        });
                    });
                    ui.separator();
                    ui.add_space(10.0);

                    ui.label(
                        RichText::new("一次性 8 位动态验证码")
                            .size(13.0)
                            .color(Color32::from_rgb(180, 214, 218)),
                    );
                    ui.add_space(4.0);

                    let active_inv = {
                        let mut mgr = self.invites.blocking_lock();
                        mgr.active().cloned()
                    };

                    ui.horizontal(|ui| {
                        let code_txt = active_inv
                            .as_ref()
                            .map(|i| format!("{} {}", &i.code[0..4], &i.code[4..8]))
                            .unwrap_or_else(|| "— — — —".to_string());
                        ui.label(
                            RichText::new(code_txt)
                                .monospace()
                                .size(24.0)
                                .strong()
                                .color(Color32::from_rgb(110, 231, 183)),
                        );
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            let gen_lbl = if active_inv.is_some() { "换一组" } else { "生成验证码" };
                            if ui.button(gen_lbl).clicked() {
                                self.invites.blocking_lock().generate();
                                self.set_notice("已生成新的 8 位一次性验证码（5 分钟内有效）", false);
                            }
                        });
                    });

                    if let Some(inv) = active_inv {
                        let rem = inv.remaining_secs();
                        let frac = (rem as f32 / INVITE_TTL.as_secs() as f32).clamp(0.0, 1.0);
                        ui.add_space(6.0);
                        ui.add(
                            egui::ProgressBar::new(frac)
                                .desired_height(6.0)
                                .fill(Color32::from_rgb(16, 185, 129)),
                        );
                        ui.add_space(6.0);
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new(format!("剩余 {} 分 {:02} 秒 · 配对后立即失效", rem / 60, rem % 60))
                                    .size(12.0)
                                    .color(Color32::from_rgb(180, 214, 218)),
                            );
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if ui.small_button("撤销").clicked() {
                                    self.invites.blocking_lock().revoke();
                                    self.set_notice("一次性验证码已撤销", false);
                                }
                                if ui.small_button("复制完整邀请").clicked() {
                                    let text = format_invite_text(&my_id, &inv.code);
                                    let _ = clipboard_set_text(&text);
                                    self.set_notice("已复制完整邀请（设备 ID + 验证码），对方粘贴即可填入", false);
                                }
                            });
                        });
                    } else {
                        ui.add_space(4.0);
                        ui.label(
                            RichText::new("需要他人协助时点击「生成验证码」，有效期 5 分钟，配对即失效。")
                                .size(12.0)
                                .color(Color32::from_rgb(165, 198, 204)),
                        );
                    }

                    ui.add_space(14.0);
                    ui.separator();
                    ui.add_space(10.0);

                    // Local Multi-Monitor Overview & Default Shared Display Selector
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new(format!(
                                "🖥 本机显示器（检测到 {} 块）",
                                self.local_monitors.len()
                            ))
                            .size(13.0)
                            .strong()
                            .color(Color32::from_rgb(209, 250, 229)),
                        );
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if ui
                                .small_button("🔄 刷新")
                                .on_hover_text("重新检测本机连接的多块显示器")
                                .clicked()
                            {
                                self.refresh_local_monitors();
                            }
                        });
                    });
                    ui.add_space(4.0);
                    let default_mon_label = format_monitor_long_label(
                        self.config.default_host_monitor,
                        &self.local_monitors,
                    );
                    let mut sel_def_mon = self.config.default_host_monitor;
                    egui::ComboBox::from_id_salt("host_default_mon_combo")
                        .width(ui.available_width())
                        .selected_text(format!("默认共享: {default_mon_label}"))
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
                                        "🖥 全部屏幕（全景联合视图）",
                                    )
                                    .clicked()
                            {
                                self.config.default_host_monitor = ALL_MONITORS_INDEX;
                                self.config.save(&self.data_dir);
                            }
                        });

                    ui.add_space(14.0);
                    ui.separator();
                    ui.add_space(10.0);

                    ui.label(
                        RichText::new("个人常用设备 · 无人值守访问密码（可选）")
                            .size(13.0)
                            .strong()
                            .color(Color32::from_rgb(209, 250, 229)),
                    );
                    ui.add_space(4.0);
                    let has_unattended = self.invites.blocking_lock().has_unattended_password();
                    if has_unattended {
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new("● 已启用无人值守固定密码（系统级加密保存，验证通过自动开始共享）")
                                    .size(12.0)
                                    .color(Color32::from_rgb(110, 231, 183)),
                            );
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if ui.small_button("关闭").clicked() {
                                    self.config.set_unattended_password(None);
                                    self.config.save(&self.data_dir);
                                    self.invites.blocking_lock().set_unattended_password(None);
                                    self.set_notice("已关闭无人值守访问密码", false);
                                }
                            });
                        });
                    } else {
                        ui.horizontal(|ui| {
                            ui.add(
                                egui::TextEdit::singleline(&mut self.unattended_pwd_input)
                                    .password(true)
                                    .desired_width(185.0)
                                    .hint_text("设置 6 位以上固定密码"),
                            );
                            if ui.button("启用无人值守").clicked() {
                                if self.unattended_pwd_input.trim().len() < 6 {
                                    self.set_notice("无人值守密码至少需要 6 个字符", true);
                                } else {
                                    let pwd = self.unattended_pwd_input.trim().to_string();
                                    self.config.set_unattended_password(Some(&pwd));
                                    self.config.save(&self.data_dir);
                                    self.invites.blocking_lock().set_unattended_password(Some(pwd));
                                    self.unattended_pwd_input.clear();
                                    self.set_notice("已启用无人值守密码（由 Windows DPAPI / Keychain 加密保存）", false);
                                }
                            }
                        });
                    }
                });
        });
    }

    fn render_devices_tab(&mut self, ui: &mut egui::Ui) {
        ui.label(RichText::new("我的设备与最近连接").size(20.0).strong());
        ui.add_space(4.0);
        ui.label(
            RichText::new("已连接过的设备会自动记录在此，支持备注名称、置顶收藏与一键发起连接。")
                .size(13.0)
                .color(Color32::from_rgb(138, 158, 174)),
        );
        ui.add_space(14.0);

        if self.config.recent_devices.is_empty() {
            Frame::none()
                .fill(if self.config.dark_mode { Color32::from_rgb(21, 31, 43) } else { Color32::WHITE })
                .rounding(Rounding::same(12.0))
                .inner_margin(Margin::same(28.0))
                .show(ui, |ui| {
                    ui.vertical_centered(|ui| {
                        ui.label(RichText::new("暂无已保存的远程设备").size(15.0));
                        ui.add_space(6.0);
                        ui.label(
                            RichText::new("在「远程控制」中输入对方设备 ID 和验证码连接成功后，会自动出现在这里。")
                                .size(12.5)
                                .color(Color32::from_rgb(138, 158, 174)),
                        );
                    });
                });
            return;
        }

        let mut remove_idx: Option<usize> = None;
        let mut fill_device: Option<SavedDevice> = None;
        let mut changed = false;

        egui::ScrollArea::vertical().show(ui, |ui| {
            for (idx, dev) in self.config.recent_devices.iter_mut().enumerate() {
                Frame::none()
                    .fill(if self.config.dark_mode { Color32::from_rgb(21, 31, 43) } else { Color32::WHITE })
                    .stroke(Stroke::new(1.0_f32, if self.config.dark_mode { Color32::from_rgb(38, 53, 71) } else { Color32::from_rgb(209, 221, 225) }))
                    .rounding(Rounding::same(10.0))
                    .inner_margin(Margin::same(14.0))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            let pin_txt = if dev.pinned { "★" } else { "☆" };
                            if ui.small_button(pin_txt).clicked() {
                                dev.pinned = !dev.pinned;
                                changed = true;
                            }
                            ui.vertical(|ui| {
                                ui.horizontal(|ui| {
                                    if ui
                                        .add(
                                            egui::TextEdit::singleline(&mut dev.alias)
                                                .desired_width(180.0)
                                                .hint_text("添加设备备注名…"),
                                        )
                                        .changed()
                                    {
                                        changed = true;
                                    }
                                    ui.label(
                                        RichText::new(format!("[{}]", dev.os.label()))
                                            .size(12.0)
                                            .color(Color32::from_rgb(56, 189, 248)),
                                    );
                                });
                                let grouped = DeviceId::parse_flexible(&dev.device_id)
                                    .map(|id| id.to_grouped())
                                    .unwrap_or_else(|_| dev.device_id.clone());
                                ui.label(RichText::new(grouped).monospace().size(13.0));
                            });

                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if ui.small_button("删除").clicked() {
                                    remove_idx = Some(idx);
                                }
                                if ui
                                    .add(
                                        egui::Button::new(
                                            RichText::new("一键填入连接").color(Color32::WHITE),
                                        )
                                        .fill(Color32::from_rgb(16, 152, 118)),
                                    )
                                    .clicked()
                                {
                                    fill_device = Some(dev.clone());
                                }
                            });
                        });
                    });
                ui.add_space(8.0);
            }
        });

        if let Some(i) = remove_idx {
            self.config.recent_devices.remove(i);
            changed = true;
        }
        if changed {
            self.config.save(&self.data_dir);
        }
        if let Some(dev) = fill_device {
            self.target_id_input = DeviceId::parse_flexible(&dev.device_id)
                .map(|id| id.to_grouped())
                .unwrap_or(dev.device_id);
            self.nav_tab = NavTab::Remote;
            self.set_notice(format!("已填入设备 {}，请输入验证码或访问密码发起连接", dev.alias), false);
        }
    }

    fn render_network_tab(&mut self, ui: &mut egui::Ui) {
        let dark = self.config.dark_mode;
        let card_bg = if dark { Color32::from_rgb(21, 31, 43) } else { Color32::WHITE };
        let card_border = if dark { Color32::from_rgb(38, 53, 71) } else { Color32::from_rgb(209, 221, 225) };

        ui.label(RichText::new("网络、信令与中继服务").size(20.0).strong());
        ui.add_space(12.0);

        // Card 1: Embedded Server
        Frame::none()
            .fill(card_bg)
            .stroke(Stroke::new(1.0_f32, card_border))
            .rounding(Rounding::same(12.0))
            .inner_margin(Margin::same(18.0))
            .show(ui, |ui| {
                ui.label(RichText::new("本机内置信令与零知识中继服务（局域网免部署）").size(15.5).strong());
                ui.add_space(4.0);
                ui.label(
                    RichText::new("在局域网或内网环境下，可在任意一台电脑开启内置服务，另一台电脑直接填写下方局域网地址即可通过设备 ID + 验证码连接。")
                        .size(12.5)
                        .color(Color32::from_rgb(138, 158, 174)),
                );
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    ui.label("监听端口:");
                    ui.add(egui::TextEdit::singleline(&mut self.embedded_port_input).desired_width(80.0));
                    if self.embedded_server.is_some() {
                        if ui
                            .add(
                                egui::Button::new(RichText::new("停止内置服务").color(Color32::WHITE))
                                    .fill(Color32::from_rgb(185, 28, 28)),
                            )
                            .clicked()
                        {
                            if let Some(mut srv) = self.embedded_server.take() {
                                srv.shutdown();
                            }
                            self.config.embedded_server_enabled = false;
                            self.config.save(&self.data_dir);
                            self.set_notice("已停止本机内置信令服务", false);
                        }
                    } else if ui
                        .add(
                            egui::Button::new(RichText::new("启动本机信令与中继服务").color(Color32::WHITE))
                                .fill(Color32::from_rgb(16, 152, 118)),
                        )
                        .clicked()
                    {
                        let port = self.embedded_port_input.trim().parse::<u16>().unwrap_or(21116);
                        match start_embedded_server_blocking(&self.rt, port, &self.server_token_input) {
                            Ok(srv) => {
                                let actual_port = srv.tcp_addr.port();
                                self.embedded_server = Some(srv);
                                self.config.embedded_server_enabled = true;
                                self.config.embedded_server_port = actual_port;
                                self.config.server_addr = format!("127.0.0.1:{actual_port}");
                                self.server_addr_input = self.config.server_addr.clone();
                                self.config.save(&self.data_dir);
                                self.reconnect_signaling();
                                self.set_notice(
                                    format!(
                                        "内置服务已启动！同局域网其他设备可连接 {}:{}",
                                        self.lan_ip_hint, actual_port
                                    ),
                                    false,
                                );
                            }
                            Err(e) => {
                                self.set_notice(format!("启动内置服务失败：{e}"), true);
                            }
                        }
                    }
                });
                if let Some(ref srv) = self.embedded_server {
                    ui.add_space(6.0);
                    ui.label(
                        RichText::new(format!(
                            "● 正在监听 TCP/UDP 0.0.0.0:{}  |  其他局域网设备请填服务器地址: {}:{}",
                            srv.tcp_addr.port(),
                            self.lan_ip_hint,
                            srv.tcp_addr.port()
                        ))
                        .monospace()
                        .size(12.5)
                        .color(Color32::from_rgb(110, 231, 183)),
                    );
                }
            });

        ui.add_space(12.0);

        // Card 2: External Public/Private Signaling Server Config
        Frame::none()
            .fill(card_bg)
            .stroke(Stroke::new(1.0_f32, card_border))
            .rounding(Rounding::same(12.0))
            .inner_margin(Margin::same(18.0))
            .show(ui, |ui| {
                ui.label(RichText::new("公网 / 私有信令服务器地址").size(15.5).strong());
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    ui.label("服务器地址 (host:port):");
                    ui.add(
                        egui::TextEdit::singleline(&mut self.server_addr_input)
                            .desired_width(260.0)
                            .hint_text("例如 relay.yourdomain.com:21116"),
                    );
                });
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    ui.label("访问令牌 (可选):          ");
                    ui.add(
                        egui::TextEdit::singleline(&mut self.server_token_input)
                            .password(true)
                            .desired_width(260.0)
                            .hint_text("若服务端未设 --token 请留空"),
                    );
                });
                ui.add_space(10.0);
                if ui.button("保存配置并重新连接").clicked() {
                    self.config.server_addr = self.server_addr_input.trim().to_string();
                    self.config.server_token = self.server_token_input.trim().to_string();
                    self.config.save(&self.data_dir);
                    self.reconnect_signaling();
                    self.set_notice("已更新信令服务器地址并触发重连", false);
                }

                if let SignalingStatus::Online {
                    observed_ip,
                    public_udp_addr,
                    ..
                } = self.signaling.status()
                {
                    ui.add_space(8.0);
                    ui.label(
                        RichText::new(format!(
                            "当前连接 IP: {}  |  NAT 公网 UDP 映射: {}",
                            observed_ip,
                            public_udp_addr
                                .map(|a| a.to_string())
                                .unwrap_or_else(|| "检测中/受限".into())
                        ))
                        .size(12.0)
                        .color(Color32::from_rgb(138, 158, 174)),
                    );
                }
            });

        ui.add_space(12.0);

        // Card 3: Usability, Audio & Clipboard preferences
        Frame::none()
            .fill(card_bg)
            .stroke(Stroke::new(1.0_f32, card_border))
            .rounding(Rounding::same(12.0))
            .inner_margin(Margin::same(18.0))
            .show(ui, |ui| {
                ui.label(RichText::new("操作、音频与剪贴板体验偏好").size(15.5).strong());
                ui.add_space(6.0);
                let mut dirty = false;
                if ui
                    .checkbox(
                        &mut self.config.cross_os_shortcut_swap,
                        "跨系统自动映射快捷键（Windows Ctrl ↔ macOS Command）",
                    )
                    .changed()
                {
                    self.input_tracker.cross_os_swap = self.config.cross_os_shortcut_swap;
                    dirty = true;
                }
                if ui
                    .checkbox(
                        &mut self.config.auto_clipboard,
                        "会话内自动双向同步文本剪贴板（基于系统变更序号零开销监听）",
                    )
                    .changed()
                {
                    dirty = true;
                }
                if ui
                    .checkbox(
                        &mut self.config.share_audio_default,
                        "作为被控端时默认勾选「共享系统声音 (WASAPI)」",
                    )
                    .changed()
                {
                    dirty = true;
                }
                if dirty {
                    self.config.save(&self.data_dir);
                }
                ui.add_space(4.0);
                ui.label(
                    RichText::new(format!(
                        "远端拖入文件默认接收目录：{}",
                        default_receive_dir().display()
                    ))
                    .size(11.5)
                    .color(Color32::from_rgb(138, 158, 174)),
                );
            });
    }
    fn render_close_confirm_modal(&mut self, ctx: &egui::Context) {
        if !self.close_confirm_open {
            return;
        }
        egui::Area::new(egui::Id::new("close_confirm_backdrop"))
            .fixed_pos(egui::pos2(0.0, 0.0))
            .order(egui::Order::Foreground)
            .show(ctx, |ui| {
                let screen = ctx.screen_rect();
                ui.painter().rect_filled(
                    screen,
                    Rounding::ZERO,
                    Color32::from_rgba_unmultiplied(5, 9, 15, 175),
                );
            });

        egui::Window::new("确认退出 RMTDesk")
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
            .order(egui::Order::Foreground)
            .show(ctx, |ui| {
                ui.set_min_width(340.0);
                let active_desc = if self.viewer.is_some() && self.active_host_stats.is_some() {
                    "当前同时存在远程控制与屏幕共享会话。"
                } else if self.viewer.is_some() {
                    "当前正在进行远程控制会话，关闭窗口将立即断开连接。"
                } else {
                    "当前正在共享本机桌面，关闭窗口将立即结束远程共享。"
                };
                ui.label(RichText::new(active_desc).size(13.5));
                ui.add_space(14.0);
                ui.horizontal(|ui| {
                    if ui
                        .add(
                            egui::Button::new(
                                RichText::new("断开并退出").color(Color32::WHITE).strong(),
                            )
                            .fill(Color32::from_rgb(200, 32, 32))
                            .rounding(Rounding::same(8.0)),
                        )
                        .clicked()
                    {
                        self.close_confirm_open = false;
                        self.shutdown_all();
                        self.allow_close_now = true;
                        ctx.send_viewport_cmd(ViewportCommand::Close);
                    }
                    if ui
                        .add(
                            egui::Button::new("仅断开返回主页").rounding(Rounding::same(8.0)),
                        )
                        .clicked()
                    {
                        self.close_confirm_open = false;
                        if self.viewer.is_some() {
                            self.disconnect_viewer_now(ctx, Some("已断开远程连接".into()));
                        }
                        if self.active_host_stats.is_some() || self.pending_consent.is_some() {
                            self.stop_host_now("已停止本机远程共享");
                            self.set_notice("已停止本机远程共享", false);
                        }
                    }
                    if ui
                        .add(egui::Button::new("取消").rounding(Rounding::same(8.0)))
                        .clicked()
                    {
                        self.close_confirm_open = false;
                    }
                });
            });
    }
}

impl eframe::App for RmtDeskApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.poll_background(ctx);

        // Graceful Window Close interception: confirm before dropping an active remote session,
        // and guarantee clean signaling/server teardown when exiting.
        if ctx.input(|i| i.viewport().close_requested()) && !self.allow_close_now {
            if self.viewer.is_some() || self.active_host_stats.is_some() {
                ctx.send_viewport_cmd(ViewportCommand::CancelClose);
                self.close_confirm_open = true;
            } else {
                self.shutdown_all();
            }
        }

        if self.viewer.is_some() {
            ctx.request_repaint_after(std::time::Duration::from_millis(8));
            self.render_viewer_mode(ctx);
            self.render_close_confirm_modal(ctx);
            return;
        }

        ctx.request_repaint_after(std::time::Duration::from_millis(250));
        self.render_top_bar(ctx);
        self.render_nav_rail(ctx);

        egui::CentralPanel::default()
            .frame(
                Frame::none()
                    .fill(if self.config.dark_mode {
                        Color32::from_rgb(11, 16, 23)
                    } else {
                        Color32::from_rgb(238, 243, 245)
                    })
                    .inner_margin(Margin::same(20.0)),
            )
            .show(ctx, |ui| {
                egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                    if let Some((ref msg, is_err)) = self.notice_banner.clone() {
                        let (bg, border, txt) = if is_err {
                            (
                                Color32::from_rgba_unmultiplied(153, 27, 27, 45),
                                Color32::from_rgb(239, 68, 68),
                                Color32::from_rgb(252, 165, 165),
                            )
                        } else {
                            (
                                Color32::from_rgba_unmultiplied(16, 185, 129, 32),
                                Color32::from_rgb(16, 185, 129),
                                if self.config.dark_mode {
                                    Color32::from_rgb(167, 243, 208)
                                } else {
                                    Color32::from_rgb(6, 95, 70)
                                },
                            )
                        };
                        Frame::none()
                            .fill(bg)
                            .stroke(Stroke::new(1.0_f32, border))
                            .rounding(Rounding::same(8.0))
                            .inner_margin(Margin::symmetric(12.0, 8.0))
                            .show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    ui.label(RichText::new(msg).color(txt).size(13.0));
                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                        if ui.small_button("×").clicked() {
                                            self.notice_banner = None;
                                        }
                                    });
                                });
                            });
                        ui.add_space(12.0);
                    }

                    match self.nav_tab {
                        NavTab::Remote => self.render_remote_tab(ui),
                        NavTab::Devices => self.render_devices_tab(ui),
                        NavTab::Network => self.render_network_tab(ui),
                    }
                });
            });

        self.render_close_confirm_modal(ctx);
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.shutdown_all();
    }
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
        return "全部屏幕（全景联合视图）".to_string();
    }
    if let Some(m) = monitors.get(idx as usize) {
        let name = truncate_str(&m.name, 18);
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
    // Cycle order: 0, 1, ..., count-1, ALL_MONITORS_INDEX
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
    let size = content * scale;
    egui::Rect::from_center_size(container.center(), size)
}

fn truncate_str(s: &str, max_chars: usize) -> String {
    let mut out: String = s.chars().take(max_chars).collect();
    if s.chars().count() > max_chars {
        out.push('…');
    }
    out
}

fn apply_theme(ctx: &egui::Context, dark: bool) {
    let mut visuals = if dark {
        egui::Visuals::dark()
    } else {
        egui::Visuals::light()
    };
    visuals.widgets.active.rounding = Rounding::same(7.0);
    visuals.widgets.hovered.rounding = Rounding::same(7.0);
    visuals.widgets.inactive.rounding = Rounding::same(7.0);
    if dark {
        visuals.panel_fill = Color32::from_rgb(14, 20, 27);
        visuals.window_fill = Color32::from_rgb(21, 31, 43);
        visuals.extreme_bg_color = Color32::from_rgb(11, 17, 24);
    }
    ctx.set_visuals(visuals);
}

fn install_cjk_fonts(ctx: &egui::Context) {
    let candidates: &[&str] = &[
        r"C:\Windows\Fonts\msyh.ttc",
        r"C:\Windows\Fonts\msyh.ttf",
        r"C:\Windows\Fonts\simhei.ttf",
        r"C:\Windows\Fonts\simsun.ttc",
        "/System/Library/Fonts/PingFang.ttc",
        "/System/Library/Fonts/STHeiti Light.ttc",
    ];
    for path in candidates {
        if let Ok(bytes) = std::fs::read(path) {
            let mut fonts = FontDefinitions::default();
            fonts
                .font_data
                .insert("system_cjk".to_owned(), FontData::from_owned(bytes));
            fonts
                .families
                .entry(FontFamily::Proportional)
                .or_default()
                .insert(0, "system_cjk".to_owned());
            fonts
                .families
                .entry(FontFamily::Monospace)
                .or_default()
                .push("system_cjk".to_owned());
            ctx.set_fonts(fonts);
            return;
        }
    }
}
