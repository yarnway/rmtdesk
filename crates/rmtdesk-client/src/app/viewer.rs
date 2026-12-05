use crate::i18n::{peer_notice, text, Language};

use std::{path::PathBuf, time::Duration};

use eframe::egui::{
    self, Align, Align2, Color32, Frame, Layout, Margin, RichText, Rounding, Sense, Stroke, Vec2,
    ViewportCommand,
};
use rmtdesk_ffi::platform::{clipboard_get_text, pick_file_to_send};
use rmtdesk_net::file_transfer::{FileTransferProgress, TransferStatus};
use rmtdesk_net::session_mgr::{DecodedVideoFrame, ViewerCmd, ViewerPhase, ViewerStats};
use rmtdesk_proto::session::{InputEvent, MouseMode, ShortcutKind, ALL_MONITORS_INDEX};
use tokio::{runtime::Handle as TokioHandle, sync::mpsc::error::TrySendError};

use crate::icons::{draw_icon, Icon};
use crate::theme::{
    icon_close_button, icon_pill_button, secondary_button, session_chrome, viewer_overlay_frame,
    Palette, CONTROL, MD, RADIUS, ROW, SM, SMALL_TEXT, STATUS, TOOLBAR, VIDEO_CANVAS, XS,
};

use super::session_ui::{connection_error, session_section_label};
use super::{format_monitor_short_label, truncate_str, RmtDeskApp};

impl RmtDeskApp {
    pub(super) fn render_viewer_mode(&mut self, ctx: &egui::Context, dp: Palette) {
        let language = self.config.language;
        let phase = self.viewer_phase.clone();
        let video_ready = self
            .viewer
            .as_ref()
            .is_some_and(|viewer| viewer.frame_rx.borrow().is_some());
        let mut disconnect_clicked = false;
        let mut cmd_queue: Vec<ViewerCmd> = Vec::new();

        if self.config.enable_remote_hotkeys && !self.close_confirm_open {
            let (f11, toggle_watch, next_mon, disc_key) = ctx.input(session_hotkeys);
            if f11 {
                self.is_fullscreen = !self.is_fullscreen;
                ctx.send_viewport_cmd(ViewportCommand::Fullscreen(self.is_fullscreen));
            }
            if toggle_watch
                && matches!(&phase, Some(ViewerPhase::Streaming(stats)) if stats.allow_control)
            {
                self.toggle_view_only_mode(&mut cmd_queue);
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
        let dismissible = self.monitor_popover_open || self.session_options_open;
        if !self.close_confirm_open
            && dismissible
            && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
        {
            if self.monitor_popover_open {
                self.monitor_popover_open = false;
            } else if self.session_options_open {
                self.session_options_open = false;
            }
        }

        let allow_drop = matches!(&phase, Some(ViewerPhase::Streaming(s)) if s.allow_control)
            && video_ready
            && !self.view_only_mode
            && !self.close_confirm_open;
        let (hovering_files, dropped_paths): (bool, Vec<PathBuf>) = if !allow_drop {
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
            cmd_queue.push(ViewerCmd::SendFile(p));
        }

        let reconnect_stats = self.viewer_reconnect_stats.clone();
        let header = match &phase {
            Some(ViewerPhase::Streaming(stats)) => Some((stats, None)),
            Some(ViewerPhase::Reconnecting { attempt, .. }) => reconnect_stats
                .as_ref()
                .map(|stats| (stats, Some(*attempt))),
            _ => None,
        };
        if let Some((stats, attempt)) = header {
            let overlay = self.is_fullscreen && self.auto_hide_viewer_toolbar && attempt.is_none();
            let header_height = TOOLBAR + if stats.monitors.len() > 1 { ROW } else { 0.0 };
            let show_toolbar = !overlay || self.reveal_fullscreen_toolbar(ctx, header_height);
            if show_toolbar {
                self.render_session_header(
                    ctx,
                    stats,
                    attempt,
                    dp,
                    (overlay, &mut cmd_queue, &mut disconnect_clicked),
                );
            }
            if !overlay {
                render_session_status(ctx, dp, language, stats, attempt);
                self.viewer_toolbar_revealed = false;
            }
        }

        egui::CentralPanel::default()
            .frame(Frame::none().fill(VIDEO_CANVAS))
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
                        let effective_control = video_ready
                            && stats.allow_control
                            && !self.view_only_mode
                            && !self.close_confirm_open;
                        if let (Some(ref tex), Some(draw_rect)) =
                            (&self.video_texture, active_draw_rect)
                        {
                            let sense = if effective_control {
                                Sense::click_and_drag()
                            } else {
                                Sense::hover()
                            };
                            // Keep actual-pixel frames clipped to the video viewport, including their hit area.
                            let resp = ui.allocate_rect(draw_rect.intersect(avail), sense);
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
                                self.config.enable_remote_hotkeys,
                            );
                            for ev in events {
                                cmd_queue.push(ViewerCmd::SendInput(ev));
                            }
                        }

                        if hovering_files && effective_control {
                            egui::Area::new(egui::Id::new("drag_drop_overlay"))
                                .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
                                .show(ctx, |ui| {
                                    viewer_overlay_frame(dp)
                                        .stroke(Stroke::new(1.0_f32, dp.input_focus))
                                        .show(ui, |ui| {
                                            ui.horizontal(|ui| {
                                                draw_icon(ui, Icon::Download, 20.0, dp.accent_text);
                                                ui.label(
                                                    RichText::new(text!(language, DropToSend))
                                                        .size(16.0)
                                                        .strong()
                                                        .color(dp.text_primary),
                                                );
                                            });
                                        });
                                });
                        }
                    }
                    Some(ViewerPhase::Reconnecting { .. }) => {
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
                                Color32::WHITE,
                            );
                        }
                    }
                    _ => {}
                }
            });

        if disconnect_clicked {
            self.disconnect_viewer_now(ctx);
            return;
        }

        if let Some(ref v) = self.viewer {
            // Release behind previously queued input. Never forward more user input
            // while a saturated queue could have dropped a key/button release.
            if self.release_input_pending {
                self.release_input_pending = matches!(
                    v.cmd_tx
                        .try_send(ViewerCmd::SendInput(InputEvent::ReleaseAll)),
                    Err(TrySendError::Full(_))
                );
            }
            for cmd in cmd_queue {
                if self.release_input_pending && matches!(cmd, ViewerCmd::SendInput(_)) {
                    continue;
                }
                match v.cmd_tx.try_send(cmd) {
                    Ok(()) => {}
                    Err(TrySendError::Full(ViewerCmd::SendInput(_))) => {
                        self.input_tracker.release_focus();
                        self.release_input_pending = true;
                    }
                    Err(TrySendError::Full(other_cmd)) => {
                        let tx = v.cmd_tx.clone();
                        self.rt.spawn(async move {
                            let _ = tx.send(other_cmd).await;
                        });
                    }
                    Err(TrySendError::Closed(_)) => {}
                }
            }
            if self.release_input_pending {
                ctx.request_repaint_after(Duration::from_millis(12));
            }
        }
    }

    fn toggle_view_only_mode(&mut self, commands: &mut Vec<ViewerCmd>) {
        self.view_only_mode = !self.view_only_mode;
        if self.view_only_mode {
            if let Some(release) = self.input_tracker.release_focus() {
                commands.push(ViewerCmd::SendInput(release));
            }
        }
        if let Some(viewer) = &self.viewer {
            viewer.set_auto_clipboard(self.config.auto_clipboard && !self.view_only_mode);
        }
    }

    fn reveal_fullscreen_toolbar(&mut self, ctx: &egui::Context, height: f32) -> bool {
        if self.session_options_open || self.monitor_popover_open || self.close_confirm_open {
            return true;
        }
        let top = ctx.screen_rect().top();
        let (pos, held) = ctx.input(|i| (i.pointer.hover_pos(), i.pointer.any_down()));
        let reveal_area = if self.viewer_toolbar_revealed {
            height
        } else {
            XS
        };
        if !held {
            self.viewer_toolbar_revealed = pos.is_some_and(|pos| pos.y <= top + reveal_area);
        }
        self.viewer_toolbar_revealed
    }

    fn render_session_header(
        &mut self,
        ctx: &egui::Context,
        stats: &ViewerStats,
        reconnect_attempt: Option<u32>,
        palette: Palette,
        (overlay, commands, disconnect_clicked): (bool, &mut Vec<ViewerCmd>, &mut bool),
    ) {
        let language = self.config.language;
        let wide = ctx.screen_rect().width() >= 720.0;
        let has_tabs = stats.monitors.len() > 1;
        let interactive = reconnect_attempt.is_none();
        let watch_only = self.view_only_mode || !stats.allow_control;
        let panel = session_chrome(palette).inner_margin(Margin::symmetric(MD, 0.0));
        let mut contents = |ui: &mut egui::Ui| {
            if self.close_confirm_open {
                ui.disable();
            }
            ui.spacing_mut().item_spacing = Vec2::new(XS, 0.0);
            ui.allocate_ui_with_layout(
                Vec2::new(ui.available_width(), TOOLBAR),
                Layout::right_to_left(Align::Center),
                |ui| {
                    let end = text!(language, Disconnect);
                    if session_icon(ui, palette, Icon::Close, end, false).clicked() {
                        *disconnect_clicked = true;
                    }
                    let fullscreen = if self.is_fullscreen {
                        text!(language, ExitFullscreen)
                    } else {
                        text!(language, Fullscreen)
                    };
                    if session_icon(
                        ui,
                        palette,
                        Icon::Fullscreen,
                        fullscreen,
                        self.is_fullscreen,
                    )
                    .clicked()
                    {
                        self.is_fullscreen = !self.is_fullscreen;
                        self.viewer_toolbar_revealed = true;
                        ctx.send_viewport_cmd(ViewportCommand::Fullscreen(self.is_fullscreen));
                    }

                    if interactive {
                        let options_tip = if self.session_options_open {
                            text!(language, HideSessionOptions)
                        } else {
                            text!(language, ShowSessionOptions)
                        };
                        let options = if wide {
                            icon_pill_button(
                                ui,
                                palette,
                                Icon::Sliders,
                                text!(language, SessionOptions),
                                self.session_options_open,
                            )
                            .on_hover_text(options_tip)
                        } else {
                            session_icon(
                                ui,
                                palette,
                                Icon::Sliders,
                                options_tip,
                                self.session_options_open,
                            )
                        };
                        let options = if self.latest_transfer.as_ref().is_some_and(|progress| {
                            matches!(progress.status, TransferStatus::Failed(_))
                        }) {
                            let dot = options.rect.right_top() + Vec2::new(-5.0, 5.0);
                            ui.painter().circle_filled(dot, 2.5, palette.danger);
                            options.on_hover_text(text!(language, TransferNeedsAttention))
                        } else {
                            options
                        };
                        if options.clicked() {
                            self.session_options_open = !self.session_options_open;
                            self.monitor_popover_open = false;
                        }

                        let audio_tip = if !stats.allow_audio {
                            text!(language, RemoteAudioUnavailable)
                        } else if self.audio_muted {
                            text!(language, EnableRemoteAudio)
                        } else {
                            text!(language, DisableRemoteAudio)
                        };
                        let audio_icon = if stats.allow_audio && !self.audio_muted {
                            Icon::VolumeOn
                        } else {
                            Icon::VolumeOff
                        };
                        let audio = ui
                            .add_enabled_ui(stats.allow_audio, |ui| {
                                session_icon(ui, palette, audio_icon, audio_tip, !self.audio_muted)
                            })
                            .inner;
                        if audio.clicked() {
                            self.audio_muted = !self.audio_muted;
                            if let Some(viewer) = &self.viewer {
                                viewer.set_audio_enabled(!self.audio_muted);
                            }
                        }

                        let layout_hint = format!(
                            "{} · {}",
                            text!(language, DisplayLayout),
                            format_monitor_short_label(
                                language,
                                stats.active_monitor,
                                &stats.monitors
                            )
                        );
                        if session_icon(
                            ui,
                            palette,
                            Icon::Monitor,
                            &layout_hint,
                            self.monitor_popover_open,
                        )
                        .clicked()
                        {
                            self.monitor_popover_open = !self.monitor_popover_open;
                            self.session_options_open = false;
                        }

                        let mode_label = if watch_only {
                            text!(language, ViewingMode)
                        } else {
                            text!(language, ControllingMode)
                        };
                        let mode_hint = if !stats.allow_control {
                            text!(language, RemoteControlUnavailable)
                        } else if watch_only {
                            text!(language, ViewingModeHint)
                        } else {
                            text!(language, ControllingModeHint)
                        };
                        let mode_icon = if watch_only { Icon::Eye } else { Icon::Mouse };
                        let mode = ui
                            .add_enabled_ui(stats.allow_control, |ui| {
                                let response = icon_pill_button(
                                    ui,
                                    palette,
                                    mode_icon,
                                    if wide { mode_label } else { "" },
                                    !watch_only,
                                );
                                response.widget_info(|| {
                                    egui::WidgetInfo::labeled(
                                        egui::WidgetType::Button,
                                        ui.is_enabled(),
                                        mode_label,
                                    )
                                });
                                response
                                    .on_hover_text(mode_hint)
                                    .on_disabled_hover_text(mode_hint)
                            })
                            .inner;
                        if mode.clicked() {
                            self.toggle_view_only_mode(commands);
                        }
                    }

                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        render_session_identity(
                            ui,
                            palette,
                            language,
                            stats,
                            reconnect_attempt,
                            overlay,
                        );
                    });
                },
            );

            if has_tabs {
                ui.add_enabled_ui(interactive, |ui| {
                    self.render_viewer_monitor_tabs(ui, palette, stats, commands)
                });
            }
        };

        let header_bottom = if overlay {
            let screen = ctx.screen_rect();
            egui::Area::new(egui::Id::new("fullscreen_session_toolbar"))
                .order(egui::Order::Foreground)
                .fixed_pos(screen.min)
                .movable(false)
                .show(ctx, |ui| {
                    panel.show(ui, |ui| {
                        ui.set_width(screen.width() - 2.0 * MD);
                        contents(ui);
                    });
                })
                .response
                .rect
                .bottom()
        } else {
            egui::TopBottomPanel::top("viewer_session_header")
                .frame(panel)
                .show(ctx, contents)
                .response
                .rect
                .bottom()
        };

        if interactive && !self.close_confirm_open {
            if self.monitor_popover_open {
                self.render_monitor_topology_popover(ctx, palette, stats, commands, header_bottom);
            } else if self.session_options_open {
                let width = (ctx.screen_rect().width() - MD * 4.0).min(480.0);
                egui::Area::new(egui::Id::new("session_options_popover"))
                    .anchor(Align2::RIGHT_TOP, Vec2::new(-SM, header_bottom + XS))
                    .order(egui::Order::Foreground)
                    .movable(false)
                    .show(ctx, |ui| {
                        viewer_overlay_frame(palette).show(ui, |ui| {
                            ui.set_width(width);
                            egui::ScrollArea::vertical()
                                .max_height(
                                    (ctx.screen_rect().height() - header_bottom - MD * 3.0)
                                        .max(100.0),
                                )
                                .show(ui, |ui| {
                                    self.render_session_options(
                                        ui, stats, palette, watch_only, commands,
                                    );
                                });
                        });
                    });
            }
        }
    }

    fn render_viewer_monitor_tabs(
        &self,
        ui: &mut egui::Ui,
        palette: Palette,
        stats: &ViewerStats,
        commands: &mut Vec<ViewerCmd>,
    ) {
        let language = self.config.language;
        egui::ScrollArea::horizontal()
            .id_salt("viewer_monitor_pages")
            .max_height(ROW)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                ui.spacing_mut().interact_size.y = CONTROL;
                ui.horizontal(|ui| {
                    let mut tab = |index, label: &str, hint: &str| {
                        let selected = stats.active_monitor == index;
                        let response =
                            egui::Button::new(RichText::new(label).size(12.0).color(if selected {
                                palette.accent_text
                            } else {
                                palette.text_secondary
                            }))
                            .selected(selected)
                            .rounding(Rounding::same(RADIUS))
                            .min_size(Vec2::new(65.0, CONTROL));
                        if ui.add(response).on_hover_text(hint).clicked() && !selected {
                            commands.push(ViewerCmd::SwitchMonitor(index));
                        }
                    };
                    tab(
                        ALL_MONITORS_INDEX,
                        text!(language, AllDisplays),
                        text!(language, AllDisplaysWide),
                    );
                    for monitor in &stats.monitors {
                        let label = if monitor.is_primary {
                            text!(language, PrimaryDisplay, monitor.index + 1)
                        } else {
                            text!(language, DisplayTab, monitor.index + 1)
                        };
                        let hint =
                            format!("{} · {}×{}", monitor.name, monitor.width, monitor.height);
                        tab(monitor.index, &label, &hint);
                    }
                });
            });
    }

    fn render_session_options(
        &mut self,
        ui: &mut egui::Ui,
        stats: &ViewerStats,
        palette: Palette,
        watch_only: bool,
        commands: &mut Vec<ViewerCmd>,
    ) {
        let language = self.config.language;
        ui.allocate_ui_with_layout(
            Vec2::new(ui.available_width(), CONTROL),
            Layout::right_to_left(Align::Center),
            |ui| {
                if icon_close_button(ui, palette, text!(language, Close)).clicked() {
                    self.session_options_open = false;
                }
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    session_section_label(ui, palette, text!(language, SessionOptions));
                });
            },
        );
        ui.label(
            RichText::new(text!(
                language,
                StreamDetails,
                stats.host_name,
                language.transport(stats.transport),
                if stats.encoder_hardware {
                    text!(language, HardwareEncoder)
                } else {
                    text!(language, SoftwareEncoder)
                },
                stats.bitrate_mbps,
                stats.decode_ms,
                stats.loss_percent
            ))
            .color(palette.viewer_text_muted)
            .size(11.5),
        );

        let mut hide = self.auto_hide_viewer_toolbar;
        if ui
            .checkbox(&mut hide, text!(language, AutoHideToolbar))
            .on_hover_text(text!(language, RevealSessionToolbar))
            .changed()
        {
            self.auto_hide_viewer_toolbar = hide;
            self.viewer_toolbar_revealed = true;
        }

        ui.add_space(3.0);
        session_section_label(ui, palette, text!(language, SessionDisplayTools));
        ui.horizontal_wrapped(|ui| {
            let mouse_mode = match self.input_tracker.mouse_mode {
                MouseMode::Absolute => text!(language, AbsoluteMouse),
                MouseMode::Relative => text!(language, RelativeMouse),
            };
            if ui
                .add_enabled_ui(!watch_only, |ui| {
                    secondary_button(ui, palette, mouse_mode, 26.0)
                })
                .inner
                .clicked()
            {
                self.input_tracker.mouse_mode = match self.input_tracker.mouse_mode {
                    MouseMode::Absolute => MouseMode::Relative,
                    MouseMode::Relative => MouseMode::Absolute,
                };
            }
            if secondary_button(
                ui,
                palette,
                if self.video_fit_window {
                    text!(language, FitWindow)
                } else {
                    text!(language, ActualPixels)
                },
                26.0,
            )
            .clicked()
            {
                self.video_fit_window = !self.video_fit_window;
            }
            if secondary_button(ui, palette, text!(language, RefreshVideo), 26.0).clicked() {
                commands.push(ViewerCmd::RequestKeyframe);
            }
            if stats.allow_audio {
                draw_icon(ui, Icon::VolumeOn, 14.0, palette.text_secondary);
                let slider =
                    ui.add(egui::Slider::new(&mut self.audio_volume, 0.0..=1.5).show_value(false));
                if let Some(viewer) = self.viewer.as_ref().filter(|_| slider.changed()) {
                    viewer.set_audio_volume(self.audio_volume);
                }
            }
        });

        if !watch_only {
            ui.add_space(3.0);
            session_section_label(ui, palette, text!(language, SessionRemoteActions));
            ui.horizontal_wrapped(|ui| {
                for (label, kind) in [
                    ("Esc", ShortcutKind::Escape),
                    ("Alt+Tab", ShortcutKind::AltTab),
                    ("Win+D", ShortcutKind::WinD),
                    (text!(language, TaskManager), ShortcutKind::CtrlShiftEsc),
                    (text!(language, FileExplorer), ShortcutKind::FileExplorer),
                    (text!(language, LockScreen), ShortcutKind::LockScreen),
                ] {
                    if secondary_button(ui, palette, label, 26.0).clicked() {
                        commands.push(ViewerCmd::SendInput(InputEvent::Shortcut(kind)));
                    }
                }
                if secondary_button(ui, palette, text!(language, SendClipboard), 26.0).clicked() {
                    if let Ok(text) = clipboard_get_text() {
                        commands.push(ViewerCmd::SendClipboard(text));
                    }
                }
                if secondary_button(ui, palette, text!(language, SendFiles), 26.0).clicked() {
                    if let Some(path) = pick_file_to_send() {
                        commands.push(ViewerCmd::SendFile(path));
                    }
                }
            });
        }

        if let Some(progress) = &self.latest_transfer {
            match &progress.status {
                TransferStatus::Transferring => {
                    ui.add_space(4.0);
                    let fraction = if progress.total_bytes == 0 {
                        0.0
                    } else {
                        (progress.transferred_bytes as f32 / progress.total_bytes as f32)
                            .clamp(0.0, 1.0)
                    };
                    ui.add(
                        egui::ProgressBar::new(fraction)
                            .text(truncate_str(&progress.file_name, 28))
                            .desired_height(14.0)
                            .desired_width(ui.available_width().min(300.0))
                            .fill(palette.accent),
                    );
                }
                TransferStatus::Failed(message) => {
                    ui.add_space(4.0);
                    connection_error(ui, palette, &peer_notice(language, message));
                }
                TransferStatus::Completed(_) | TransferStatus::Cancelled => {}
            }
        }
    }

    fn render_monitor_topology_popover(
        &mut self,
        ctx: &egui::Context,
        dp: Palette,
        stats: &ViewerStats,
        cmd_queue: &mut Vec<ViewerCmd>,
        header_bottom: f32,
    ) {
        let language = self.config.language;
        let mut close_popover = false;
        let pop_w = (ctx.screen_rect().width() - 36.0).clamp(280.0, 360.0);

        egui::Area::new(egui::Id::new("monitor_topology_popover"))
            .anchor(Align2::RIGHT_TOP, Vec2::new(-10.0, header_bottom + 6.0))
            .order(egui::Order::Foreground)
            .show(ctx, |ui| {
                viewer_overlay_frame(dp).show(ui, |ui| {
                    ui.set_width(pop_w);
                    ui.horizontal(|ui| {
                        draw_icon(ui, Icon::Monitor, 15.0, dp.accent_text);
                        ui.label(
                            RichText::new(text!(language, RemoteDisplays, stats.monitors.len()))
                                .size(13.5)
                                .strong()
                                .color(dp.text_primary),
                        );
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if icon_close_button(ui, dp, text!(language, Close)).clicked() {
                                close_popover = true;
                            }
                            if ui
                                .small_button(text!(language, RefreshDisplays))
                                .on_hover_text(text!(language, RefreshDisplaysHint))
                                .clicked()
                            {
                                cmd_queue.push(ViewerCmd::RefreshMonitors);
                            }
                        });
                    });
                    ui.add_space(8.0);

                    let map_size = Vec2::new(pop_w - 4.0, 120.0);
                    let (map_rect, _) = ui.allocate_exact_size(map_size, Sense::hover());
                    ui.painter().rect(
                        map_rect,
                        Rounding::same(RADIUS),
                        dp.plate_bg,
                        Stroke::new(1.0_f32, dp.card_border),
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
                            let fill = if is_active {
                                dp.accent_soft_bg
                            } else if resp.hovered() {
                                dp.hover_bg
                            } else {
                                dp.card_elevated
                            };
                            let stroke_col = if is_active {
                                dp.accent_text
                            } else if resp.hovered() {
                                dp.input_focus
                            } else {
                                dp.card_border
                            };
                            ui.painter().rect(
                                r,
                                Rounding::same(RADIUS),
                                fill,
                                Stroke::new(1.5_f32, stroke_col),
                            );
                            let clipped = ui.painter().with_clip_rect(r);
                            clipped.text(
                                egui::pos2(r.center().x, r.center().y - 7.0),
                                Align2::CENTER_CENTER,
                                if m.is_primary {
                                    text!(language, PrimaryScreen, m.index + 1)
                                } else {
                                    text!(language, DisplayIndex, m.index + 1)
                                },
                                egui::FontId::proportional(12.5),
                                dp.text_primary,
                            );
                            clipped.text(
                                egui::pos2(r.center().x, r.center().y + 9.0),
                                Align2::CENTER_CENTER,
                                format!("{}×{}", m.width, m.height),
                                egui::FontId::proportional(10.5),
                                dp.text_secondary,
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
                            RichText::new(text!(language, AllDisplaysWide))
                                .size(12.0)
                                .color(dp.text_primary),
                        )
                        .fill(if all_sel {
                            dp.accent_soft_bg
                        } else {
                            dp.btn_secondary_bg
                        })
                        .stroke(Stroke::NONE)
                        .min_size(Vec2::new(ui.available_width(), 30.0))
                        .rounding(Rounding::same(RADIUS));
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
}

fn session_hotkeys(input: &egui::InputState) -> (bool, bool, bool, bool) {
    let mut fullscreen = false;
    let mut watch = false;
    let mut next_monitor = false;
    let mut disconnect = false;
    for event in &input.events {
        let egui::Event::Key {
            key,
            pressed,
            repeat,
            modifiers,
            ..
        } = event
        else {
            continue;
        };
        let session_modifier = modifiers.ctrl && modifiers.alt;
        // egui-winit turns the V key-down into a Paste event on Windows.
        // The key-up still reports the chord, even with an empty clipboard.
        match *key {
            egui::Key::V if session_modifier && !pressed => watch = true,
            egui::Key::F11 if *pressed && !repeat => fullscreen = true,
            egui::Key::M if session_modifier && *pressed && !repeat => next_monitor = true,
            egui::Key::D if session_modifier && *pressed && !repeat => disconnect = true,
            _ => {}
        }
    }
    (fullscreen, watch, next_monitor, disconnect)
}

fn session_icon(
    ui: &mut egui::Ui,
    palette: Palette,
    icon: Icon,
    hint: &str,
    active: bool,
) -> egui::Response {
    let response = icon_pill_button(ui, palette, icon, "", active);
    response
        .widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), hint));
    response.on_hover_text(hint).on_disabled_hover_text(hint)
}

fn render_session_identity(
    ui: &mut egui::Ui,
    p: Palette,
    language: Language,
    stats: &ViewerStats,
    reconnecting: Option<u32>,
    overlay: bool,
) {
    let width = ui.available_width();
    if width < 18.0 {
        return;
    }
    let label = if width >= 235.0 && !stats.host_name.trim().is_empty() {
        &stats.host_name
    } else {
        &stats.target_id.to_grouped()
    };
    let response = ui
        .horizontal(|ui| {
            let (rect, _) = ui.allocate_exact_size(Vec2::splat(6.0), Sense::hover());
            ui.painter().circle_filled(
                rect.center(),
                2.5,
                if reconnecting.is_some() {
                    p.warning
                } else {
                    p.success
                },
            );
            draw_icon(ui, Icon::Remote, 15.0, p.accent_text);
            ui.add(
                egui::Label::new(
                    RichText::new(label)
                        .size(13.0)
                        .strong()
                        .color(p.text_primary),
                )
                .truncate(),
            );
        })
        .response;
    response.on_hover_ui(|ui| {
        ui.label(format!(
            "{} · {}",
            stats.host_name,
            stats.target_id.to_grouped()
        ));
        if let Some(attempt) = reconnecting {
            ui.label(text!(language, AutoReconnect, attempt = attempt));
        } else {
            ui.label(text!(language, LiveSession));
            ui.label(language.transport(stats.transport));
        }
        if reconnecting.is_none() && overlay {
            ui.label(session_metrics(stats, true));
        }
    });
}

fn session_metrics(stats: &ViewerStats, wide: bool) -> String {
    let mut values = Vec::with_capacity(3);
    if wide && stats.width > 0 && stats.height > 0 {
        values.push(format!("{}×{}", stats.width, stats.height));
    }
    if stats.fps.is_finite() && stats.fps > 0.0 {
        values.push(format!("{:.0} FPS", stats.fps));
    }
    // Zero indicates no RTT sample has arrived yet.
    if stats.rtt_ms > 0 {
        values.push(format!("{} ms", stats.rtt_ms));
    }
    values.join("  ·  ")
}

fn render_session_status(
    ctx: &egui::Context,
    p: Palette,
    language: Language,
    stats: &ViewerStats,
    reconnecting: Option<u32>,
) {
    egui::TopBottomPanel::bottom("viewer_session_status")
        .exact_height(STATUS)
        .frame(session_chrome(p).inner_margin(Margin::symmetric(MD, 0.0)))
        .show(ctx, |ui| {
            let bounds = ui.max_rect();
            ui.painter().hline(
                bounds.x_range(),
                bounds.top() + 0.5,
                Stroke::new(1.0_f32, p.hairline),
            );
            ui.allocate_ui_with_layout(
                Vec2::new(ui.available_width(), STATUS),
                Layout::left_to_right(Align::Center),
                |ui| {
                    let (state, color) = if let Some(attempt) = reconnecting {
                        ui.add(egui::Spinner::new().size(12.0).color(p.warning));
                        let label = ui.label(
                            RichText::new(text!(language, Reconnecting))
                                .size(SMALL_TEXT)
                                .color(p.warning_text),
                        );
                        label.on_hover_text(text!(language, AutoReconnect, attempt = attempt));
                        (None, p.warning_text)
                    } else {
                        draw_icon(ui, Icon::Network, 13.0, p.text_muted);
                        (Some(language.transport(stats.transport)), p.text_secondary)
                    };
                    if let Some(state) = state {
                        ui.label(RichText::new(state).size(SMALL_TEXT).color(color));
                        let available = ui.available_width();
                        let metrics = session_metrics(stats, available >= 240.0);
                        if !metrics.is_empty() {
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(metrics)
                                            .size(SMALL_TEXT)
                                            .monospace()
                                            .color(p.text_secondary),
                                    )
                                    .truncate(),
                                );
                            });
                        }
                    }
                },
            );
        });
}

pub(super) fn spawn_viewer_wakeup_bridge(
    rt: &TokioHandle,
    mut frame_rx: tokio::sync::watch::Receiver<Option<DecodedVideoFrame>>,
    mut phase_rx: tokio::sync::watch::Receiver<ViewerPhase>,
    mut transfer_rx: tokio::sync::watch::Receiver<Option<FileTransferProgress>>,
    ctx: egui::Context,
) -> tokio::task::JoinHandle<()> {
    rt.spawn(async move {
        let mut frame_open = true;
        let mut transfer_open = true;
        loop {
            tokio::select! {
                r = frame_rx.changed(), if frame_open => {
                    ctx.request_repaint();
                    if r.is_err() {
                        frame_open = false;
                    }
                }
                r = phase_rx.changed() => {
                    ctx.request_repaint();
                    if r.is_err() {
                        break;
                    }
                }
                r = transfer_rx.changed(), if transfer_open => {
                    ctx.request_repaint();
                    if r.is_err() {
                        transfer_open = false;
                    }
                }
            }
        }
    })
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

fn fit_rect(container: egui::Rect, content: Vec2) -> egui::Rect {
    if content.x <= 0.0 || content.y <= 0.0 {
        return container;
    }
    let scale = (container.width() / content.x).min(container.height() / content.y);
    egui::Rect::from_center_size(container.center(), content * scale)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn watch_shortcut_survives_the_platform_paste_mapping() {
        let ctx = egui::Context::default();
        let _ = ctx.run(
            egui::RawInput {
                modifiers: egui::Modifiers::NONE,
                events: vec![egui::Event::Key {
                    key: egui::Key::V,
                    physical_key: None,
                    pressed: false,
                    repeat: false,
                    modifiers: egui::Modifiers::CTRL | egui::Modifiers::ALT,
                }],
                ..Default::default()
            },
            |ctx| {
                assert_eq!(ctx.input(session_hotkeys), (false, true, false, false));
            },
        );
    }
}
