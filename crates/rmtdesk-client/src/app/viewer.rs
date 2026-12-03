use crate::i18n::{peer_notice, text};

use std::{path::PathBuf, time::Duration};

use eframe::egui::{
    self, Align, Align2, Color32, Frame, Layout, Margin, RichText, Rounding, Sense, Stroke, Vec2,
    ViewportCommand,
};
use rmtdesk_ffi::platform::{clipboard_get_text, pick_file_to_send};
use rmtdesk_net::file_transfer::{FileTransferProgress, TransferStatus};
use rmtdesk_net::session_mgr::{DecodedVideoFrame, ViewerCmd, ViewerPhase, ViewerStats};
use rmtdesk_proto::session::{InputEvent, MouseMode, ShortcutKind, ALL_MONITORS_INDEX};
use rmtdesk_proto::signaling::ActiveTransportKind;
use tokio::{runtime::Handle as TokioHandle, sync::mpsc::error::TrySendError};

use crate::icons::{draw_icon, paint_icon, Icon};
use crate::theme::{
    danger_button, hairline_divider, icon_close_button, icon_pill_button, secondary_button,
    status_pill, viewer_overlay_frame, Palette,
};

use super::{format_monitor_short_label, truncate_str, RmtDeskApp};

impl RmtDeskApp {
    pub(super) fn render_viewer_mode(&mut self, ctx: &egui::Context) {
        let language = self.config.language;
        let dp = Palette::for_mode(true);
        let phase = self.viewer_phase.clone();
        let mut disconnect_clicked = false;
        let mut cmd_queue: Vec<ViewerCmd> = Vec::new();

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
        if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            if self.monitor_popover_open {
                self.monitor_popover_open = false;
            } else if self.pill_expanded {
                self.pill_expanded = false;
            }
        }

        let allow_drop = matches!(&phase, Some(ViewerPhase::Streaming(s)) if s.allow_control)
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
            self.transfer_dismissed_id = 0;
            cmd_queue.push(ViewerCmd::SendFile(p));
        }

        let monitor_stats = match &phase {
            Some(ViewerPhase::Streaming(stats)) => Some((stats, true)),
            Some(ViewerPhase::Reconnecting { .. }) => {
                self.viewer_reconnect_stats.as_ref().map(|stats| (stats, false))
            }
            _ => None,
        };
        let has_monitor_tabs = monitor_stats.is_some_and(|(stats, _)| stats.monitors.len() > 1);
        if let Some((stats, interactive)) = monitor_stats.filter(|_| has_monitor_tabs) {
            self.render_viewer_monitor_tabs(ctx, stats, interactive, &mut cmd_queue);
        }

        egui::CentralPanel::default()
            .frame(Frame::none().fill(Color32::from_rgb(8, 10, 15)))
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
                        let effective_control =
                            stats.allow_control && !self.view_only_mode && !self.close_confirm_open;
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
                                self.config.enable_remote_hotkeys,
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
                                    ui.set_style(ctx.style_of(egui::Theme::Dark));
                                    viewer_overlay_frame(dp)
                                        .stroke(Stroke::new(2.0_f32, dp.input_focus))
                                        .rounding(Rounding::same(16.0))
                                        .inner_margin(Margin::symmetric(34.0, 22.0))
                                        .show(ui, |ui| {
                                            ui.horizontal(|ui| {
                                                draw_icon(
                                                    ui,
                                                    Icon::Download,
                                                    20.0,
                                                    dp.accent_text,
                                                );
                                                ui.label(
                                                    RichText::new(text!(language, DropToSend))
                                                        .size(16.0)
                                                        .strong()
                                                        .color(Color32::WHITE),
                                                );
                                            });
                                        });
                                });
                        }

                        if let Some(prog) = self.latest_transfer.clone() {
                            egui::Area::new(egui::Id::new("file_transfer_toast"))
                                .anchor(Align2::RIGHT_BOTTOM, Vec2::new(-16.0, -16.0))
                                .show(ctx, |ui| {
                                    ui.set_style(ctx.style_of(egui::Theme::Dark));
                                    viewer_overlay_frame(dp)
                                        .rounding(Rounding::same(12.0))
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
                                                        if icon_close_button(
                                                            ui,
                                                            dp,
                                                            text!(language, Close),
                                                        )
                                                        .clicked()
                                                        {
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
                                                    .fill(dp.input_focus),
                                            );
                                            ui.add_space(5.0);
                                            let status_color = match &prog.status {
                                                TransferStatus::Failed(_) => dp.danger_text,
                                                TransferStatus::Completed(_) => dp.success_text,
                                                TransferStatus::Transferring
                                                | TransferStatus::Cancelled => dp.accent_text,
                                            };
                                            let status_line = match &prog.status {
                                                TransferStatus::Transferring => format!(
                                                    "{:.0}% · {:.1} MB/s",
                                                    frac * 100.0,
                                                    prog.speed_mbps
                                                ),
                                                TransferStatus::Completed(message)
                                                | TransferStatus::Failed(message) => {
                                                    peer_notice(language, message).into_owned()
                                                }
                                                TransferStatus::Cancelled => {
                                                    text!(language, TransferCancelled).into()
                                                }
                                            };
                                            ui.label(
                                                RichText::new(status_line)
                                                    .size(11.5)
                                                    .color(status_color),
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
                    Some(ViewerPhase::Reconnecting { attempt, .. }) => {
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
                        egui::Area::new(egui::Id::new("reconnect_overlay"))
                            .anchor(
                                Align2::RIGHT_TOP,
                                Vec2::new(-12.0, if has_monitor_tabs { 48.0 } else { 12.0 }),
                            )
                            .show(ctx, |ui| {
                                ui.set_style(ctx.style_of(egui::Theme::Dark));
                                viewer_overlay_frame(dp)
                                    .inner_margin(Margin::symmetric(10.0, 6.0))
                                    .show(ui, |ui| {
                                        ui.horizontal(|ui| {
                                            ui.add(egui::Spinner::new().size(14.0).color(dp.warning));
                                            ui.label(RichText::new(text!(language, Reconnecting))
                                                .color(dp.warning_text))
                                                .on_hover_text(text!(language, AutoReconnect, attempt = attempt));
                                            if secondary_button(
                                                ui,
                                                dp,
                                                text!(language, Disconnect),
                                                28.0,
                                            )
                                            .on_hover_text(text!(language, DisconnectAndReturn))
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
                                ui.label(
                                    RichText::new(peer_notice(language, status).as_ref())
                                        .size(15.5)
                                        .color(Color32::WHITE),
                                );
                                ui.add_space(14.0);
                                if secondary_button(ui, dp, text!(language, Cancel), 32.0)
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
                                    RichText::new(text!(
                                        language,
                                        WaitingForApproval,
                                        host_name = peer_notice(language, host_name)
                                    ))
                                    .size(15.5)
                                    .color(dp.accent_text),
                                );
                                ui.add_space(14.0);
                                if secondary_button(ui, dp, text!(language, Cancel), 32.0)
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
            // Release behind previously queued input. Never forward more user input
            // while a saturated queue could have dropped a key/button release.
            if self.release_input_pending {
                self.release_input_pending = matches!(
                    v.cmd_tx.try_send(ViewerCmd::SendInput(InputEvent::ReleaseAll)),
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

    fn render_viewer_monitor_tabs(
        &self,
        ctx: &egui::Context,
        stats: &ViewerStats,
        interactive: bool,
        cmd_queue: &mut Vec<ViewerCmd>,
    ) {
        let language = self.config.language;
        let dp = Palette::for_mode(true);
        let compact = ctx.screen_rect().width() < 650.0;
        egui::TopBottomPanel::top("viewer_monitor_tabs")
            .exact_height(38.0)
            .frame(
                Frame::none()
                    .fill(Color32::from_rgb(13, 18, 28))
                    .stroke(Stroke::new(1.0_f32, Color32::from_rgb(30, 41, 60)))
                    .inner_margin(Margin {
                        left: 12.0,
                        right: 12.0,
                        top: 5.0,
                        bottom: 0.0,
                    }),
            )
            .show(ctx, |ui| {
                if !interactive {
                    ui.disable();
                }
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;

                    let paint_page_tab = |ui: &mut egui::Ui,
                                          icon: Icon,
                                          title: &str,
                                          sub: Option<&str>,
                                          active: bool|
                     -> egui::Response {
                        let title_galley = ui.painter().layout_no_wrap(
                            title.to_string(),
                            egui::FontId::proportional(12.5),
                            if active {
                                Color32::WHITE
                            } else {
                                dp.text_secondary
                            },
                        );
                        let sub_galley = sub.map(|s| {
                            ui.painter().layout_no_wrap(
                                s.to_string(),
                                egui::FontId::monospace(10.5),
                                if active {
                                    dp.accent_text
                                } else {
                                    dp.text_muted
                                },
                            )
                        });
                        let sub_w = sub_galley.as_ref().map(|g| g.size().x + 6.0).unwrap_or(0.0);
                        let w =
                            (12.0 + 13.0 + 6.0 + title_galley.size().x + sub_w + 12.0).max(86.0);
                        let (rect, resp) =
                            ui.allocate_exact_size(Vec2::new(w, 32.0), Sense::click());
                        let fill = if active {
                            Color32::from_rgb(24, 34, 54)
                        } else if resp.hovered() {
                            Color32::from_rgba_unmultiplied(37, 52, 82, 130)
                        } else {
                            Color32::TRANSPARENT
                        };
                        let tab_rounding = Rounding {
                            nw: 8.0,
                            ne: 8.0,
                            sw: 0.0,
                            se: 0.0,
                        };
                        ui.painter().rect_filled(rect, tab_rounding, fill);
                        if active {
                            ui.painter().rect_stroke(
                                rect,
                                tab_rounding,
                                Stroke::new(1.0_f32, Color32::from_rgb(46, 62, 94)),
                            );
                            let bar = egui::Rect::from_min_max(
                                egui::pos2(rect.left() + 8.0, rect.bottom() - 2.5),
                                egui::pos2(rect.right() - 8.0, rect.bottom()),
                            );
                            ui.painter()
                                .rect_filled(bar, Rounding::same(1.5), dp.accent);
                        }
                        let icon_rect = egui::Rect::from_center_size(
                            egui::pos2(rect.left() + 18.5, rect.center().y),
                            Vec2::splat(13.0),
                        );
                        paint_icon(
                            ui.painter(),
                            icon_rect,
                            icon,
                            if active {
                                dp.accent_text
                            } else {
                                dp.text_muted
                            },
                        );
                        let text_x = rect.left() + 30.0;
                        let title_y = rect.center().y - title_galley.size().y * 0.5;
                        let title_w = title_galley.size().x;
                        ui.painter().galley(
                            egui::pos2(text_x, title_y),
                            title_galley,
                            Color32::WHITE,
                        );
                        if let Some(sg) = sub_galley {
                            let sy = rect.center().y - sg.size().y * 0.5 + 0.5;
                            ui.painter().galley(
                                egui::pos2(text_x + title_w + 6.0, sy),
                                sg,
                                dp.text_muted,
                            );
                        }
                        resp.widget_info(|| {
                            egui::WidgetInfo::selected(
                                egui::WidgetType::SelectableLabel,
                                ui.is_enabled(),
                                active,
                                title,
                            )
                        });
                        resp.on_hover_cursor(egui::CursorIcon::PointingHand)
                    };

                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let refresh_label = text!(language, RefreshDisplays);
                        let refresh = icon_pill_button(
                            ui,
                            dp,
                            Icon::Refresh,
                            if compact { "" } else { refresh_label },
                            false,
                        );
                        refresh.widget_info(|| {
                            egui::WidgetInfo::labeled(
                                egui::WidgetType::Button,
                                ui.is_enabled(),
                                refresh_label,
                            )
                        });
                        if refresh
                            .on_hover_text(text!(language, RefreshDisplaysHint))
                            .clicked()
                        {
                            cmd_queue.push(ViewerCmd::RefreshMonitors);
                        }

                        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                            egui::ScrollArea::horizontal()
                                .id_salt("viewer_monitor_pages")
                                .max_height(32.0)
                                .auto_shrink([false, true])
                                .show(ui, |ui| {
                                    ui.horizontal(|ui| {
                                        ui.spacing_mut().item_spacing.x = 6.0;
                                        let all_active = stats.active_monitor == ALL_MONITORS_INDEX;
                                        if paint_page_tab(
                                            ui,
                                            Icon::Devices,
                                            text!(language, AllDisplays),
                                            None,
                                            all_active,
                                        )
                                        .clicked()
                                            && !all_active
                                        {
                                            cmd_queue
                                                .push(ViewerCmd::SwitchMonitor(ALL_MONITORS_INDEX));
                                        }

                                        let show_res = ctx.screen_rect().width() >= 760.0;
                                        for monitor in &stats.monitors {
                                            let active = stats.active_monitor == monitor.index;
                                            let number = monitor.index + 1;
                                            let title = if monitor.is_primary && compact {
                                                text!(language, CompactPrimaryDisplay, number)
                                            } else if monitor.is_primary {
                                                text!(language, PrimaryDisplay, number)
                                            } else {
                                                text!(language, DisplayTab, number)
                                            };
                                            let resolution =
                                                format!("{}×{}", monitor.width, monitor.height);
                                            let response = paint_page_tab(
                                                ui,
                                                Icon::Monitor,
                                                &title,
                                                show_res.then_some(resolution.as_str()),
                                                active,
                                            )
                                            .on_hover_text(format!(
                                                "{} · {} · {}",
                                                title, monitor.name, resolution
                                            ));
                                            if response.clicked() && !active {
                                                cmd_queue
                                                    .push(ViewerCmd::SwitchMonitor(monitor.index));
                                            }
                                        }
                                    });
                                });
                        });
                    });
                });
            });
    }

    fn render_floating_pill(
        &mut self,
        ctx: &egui::Context,
        stats: &ViewerStats,
        cmd_queue: &mut Vec<ViewerCmd>,
        disconnect_clicked: &mut bool,
    ) {
        let language = self.config.language;
        let dp = Palette::for_mode(true);
        let mon_count = stats.monitors.len();
        let active_mon_label =
            format_monitor_short_label(language, stats.active_monitor, &stats.monitors);
        let screen_w = ctx.screen_rect().width();
        let compact = screen_w < 700.0;
        let is_watch_only = self.view_only_mode || !stats.allow_control;
        let pill_top = if mon_count > 1 { 48.0 } else { 10.0 };

        let pill_resp = egui::Area::new(egui::Id::new("uu_floating_pill"))
            .anchor(Align2::CENTER_TOP, Vec2::new(0.0, pill_top))
            .show(ctx, |ui| {
                ui.set_style(ctx.style_of(egui::Theme::Dark));
                viewer_overlay_frame(dp)
                    .rounding(Rounding::same(18.0))
                    .inner_margin(Margin::symmetric(if compact { 10.0 } else { 14.0 }, 7.0))
                    .show(ui, |ui| {
                        ui.set_max_width((screen_w - 32.0).min(650.0));
                        ui.horizontal_wrapped(|ui| {
                            ui.spacing_mut().item_spacing.x = if compact { 5.0 } else { 7.0 };
                            let badge_color = match stats.transport {
                                ActiveTransportKind::DirectUdpP2p => dp.success,
                                ActiveTransportKind::UdpRelay => dp.accent,
                                ActiveTransportKind::TcpRelay => dp.warning,
                            };
                            ui.label(RichText::new("●").color(badge_color).size(10.0));
                            let telemetry = if stats.width == 0 || stats.height == 0 {
                                if compact {
                                    text!(language, StartingVideo)
                                } else {
                                    text!(language, WaitingForVideo)
                                }
                                .to_owned()
                            } else if compact {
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
                                    .color(dp.text_primary)
                                    .size(12.0),
                            );

                            ui.add_enabled_ui(stats.allow_control, |ui| {
                                let (ic, lbl) = if is_watch_only {
                                    (Icon::Eye, text!(language, ViewingMode))
                                } else {
                                    (Icon::Mouse, text!(language, ControllingMode))
                                };
                                let tip = if is_watch_only {
                                    text!(language, ViewingModeHint)
                                } else {
                                    text!(language, ControllingModeHint)
                                };
                                if icon_pill_button(ui, dp, ic, lbl, !is_watch_only)
                                    .on_hover_text(tip)
                                    .clicked()
                                {
                                    self.toggle_view_only_mode(cmd_queue);
                                }
                            });

                            if icon_pill_button(
                                ui,
                                dp,
                                Icon::Monitor,
                                if compact && mon_count > 1 {
                                    ""
                                } else {
                                    &active_mon_label
                                },
                                self.monitor_popover_open,
                            )
                            .on_hover_text(text!(language, DisplayLayout))
                            .clicked()
                            {
                                self.monitor_popover_open = !self.monitor_popover_open;
                            }

                            let audio_label = if !stats.allow_audio {
                                text!(language, RemoteAudioUnavailable)
                            } else if self.audio_muted {
                                text!(language, EnableRemoteAudio)
                            } else {
                                text!(language, DisableRemoteAudio)
                            };
                            let audio_button = ui
                                .add_enabled_ui(stats.allow_audio, |ui| {
                                    icon_pill_button(
                                        ui,
                                        dp,
                                        if self.audio_muted || !stats.allow_audio {
                                            Icon::VolumeOff
                                        } else {
                                            Icon::VolumeOn
                                        },
                                        "",
                                        stats.allow_audio && !self.audio_muted,
                                    )
                                })
                                .inner;
                            audio_button.widget_info(|| {
                                egui::WidgetInfo::selected(
                                    egui::WidgetType::Checkbox,
                                    stats.allow_audio,
                                    stats.allow_audio && !self.audio_muted,
                                    audio_label,
                                )
                            });
                            if audio_button
                                .on_hover_text(audio_label)
                                .on_disabled_hover_text(audio_label)
                                .clicked()
                            {
                                self.audio_muted = !self.audio_muted;
                                if let Some(viewer) = &self.viewer {
                                    viewer.set_audio_enabled(!self.audio_muted);
                                }
                            }
                            let details_label = if self.pill_expanded {
                                text!(language, Collapse)
                            } else {
                                text!(language, More)
                            };
                            if icon_pill_button(
                                ui,
                                dp,
                                Icon::Sliders,
                                if compact { "" } else { details_label },
                                self.pill_expanded,
                            )
                            .on_hover_text(if self.pill_expanded {
                                text!(language, HideSessionOptions)
                            } else {
                                text!(language, ShowSessionOptions)
                            })
                            .clicked()
                            {
                                self.pill_expanded = !self.pill_expanded;
                            }
                            if icon_pill_button(ui, dp, Icon::Fullscreen, "", self.is_fullscreen)
                                .on_hover_text(if self.is_fullscreen {
                                    text!(language, ExitFullscreen)
                                } else {
                                    text!(language, Fullscreen)
                                })
                                .clicked()
                            {
                                self.is_fullscreen = !self.is_fullscreen;
                                ctx.send_viewport_cmd(ViewportCommand::Fullscreen(
                                    self.is_fullscreen,
                                ));
                            }
                            if danger_button(ui, dp, text!(language, Disconnect), 28.0).clicked() {
                                *disconnect_clicked = true;
                            }
                        });

                        if self.pill_expanded {
                            ui.add_space(6.0);
                            hairline_divider(ui, dp.viewer_hairline);
                            ui.add_space(6.0);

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
                                .color(dp.viewer_text_muted)
                                .size(11.5),
                            );

                            ui.add_space(6.0);
                            ui.horizontal_wrapped(|ui| {
                                status_pill(
                                    ui,
                                    dp.accent,
                                    text!(language, AutoQuality),
                                    dp.accent_soft_bg,
                                    dp.accent_text,
                                );

                                if stats.allow_audio {
                                    draw_icon(ui, Icon::VolumeOn, 14.0, dp.text_secondary);
                                    let resp = ui.add(
                                        egui::Slider::new(&mut self.audio_volume, 0.0..=1.5)
                                            .show_value(false)
                                            .max_decimals(1),
                                    );
                                    if let Some(viewer) = self.viewer.as_ref().filter(|_| resp.changed()) {
                                        viewer.set_audio_volume(self.audio_volume);
                                    }
                                }

                                let mm_lbl = match self.input_tracker.mouse_mode {
                                    MouseMode::Absolute => text!(language, AbsoluteMouse),
                                    MouseMode::Relative => text!(language, RelativeMouse),
                                };
                                if ui
                                    .add_enabled(!is_watch_only, egui::Button::new(mm_lbl).small())
                                    .clicked()
                                {
                                    self.input_tracker.mouse_mode =
                                        match self.input_tracker.mouse_mode {
                                            MouseMode::Absolute => MouseMode::Relative,
                                            MouseMode::Relative => MouseMode::Absolute,
                                        };
                                }

                                if ui
                                    .small_button(if self.video_fit_window {
                                        text!(language, FitWindow)
                                    } else {
                                        text!(language, ActualPixels)
                                    })
                                    .clicked()
                                {
                                    self.video_fit_window = !self.video_fit_window;
                                }

                                if ui
                                    .add_enabled(
                                        !is_watch_only,
                                        egui::Button::new(text!(language, SendFiles)).small(),
                                    )
                                    .clicked()
                                {
                                    if let Some(path) = pick_file_to_send() {
                                        self.transfer_dismissed_id = 0;
                                        cmd_queue.push(ViewerCmd::SendFile(path));
                                    }
                                }

                                if ui.small_button(text!(language, RefreshVideo)).clicked() {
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
                                        (text!(language, TaskManager), ShortcutKind::CtrlShiftEsc),
                                        (text!(language, FileExplorer), ShortcutKind::FileExplorer),
                                        (text!(language, LockScreen), ShortcutKind::LockScreen),
                                    ] {
                                        if ui.small_button(label).clicked() {
                                            cmd_queue.push(ViewerCmd::SendInput(
                                                InputEvent::Shortcut(kind),
                                            ));
                                        }
                                    }
                                    if ui.small_button(text!(language, SendClipboard)).clicked() {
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
            self.render_monitor_topology_popover(
                ctx,
                stats,
                cmd_queue,
                pill_resp.response.rect.bottom(),
            );
        }
    }

    fn render_monitor_topology_popover(
        &mut self,
        ctx: &egui::Context,
        stats: &ViewerStats,
        cmd_queue: &mut Vec<ViewerCmd>,
        pill_bottom: f32,
    ) {
        let language = self.config.language;
        let dp = Palette::for_mode(true);
        let mut close_popover = false;
        let pop_w = (ctx.screen_rect().width() - 36.0).clamp(280.0, 360.0);

        egui::Area::new(egui::Id::new("monitor_topology_popover"))
            .anchor(Align2::CENTER_TOP, Vec2::new(0.0, pill_bottom + 8.0))
            .order(egui::Order::Foreground)
            .show(ctx, |ui| {
                ui.set_style(ctx.style_of(egui::Theme::Dark));
                viewer_overlay_frame(dp)
                    .stroke(Stroke::new(1.2_f32, dp.input_focus))
                    .inner_margin(Margin::same(14.0))
                    .show(ui, |ui| {
                        ui.set_width(pop_w);
                        ui.horizontal(|ui| {
                            draw_icon(ui, Icon::Monitor, 15.0, dp.accent_text);
                            ui.label(
                                RichText::new(text!(
                                    language,
                                    RemoteDisplays,
                                    stats.monitors.len()
                                ))
                                .size(13.5)
                                .strong()
                                .color(Color32::WHITE),
                            );
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if icon_close_button(ui, dp, text!(language, Close)).clicked() {
                                    close_popover = true;
                                }
                                if ui.small_button(text!(language, Refresh)).clicked() {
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
                            Color32::from_rgb(10, 14, 22),
                            Stroke::new(1.0_f32, Color32::from_rgb(35, 45, 65)),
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
                                    Color32::from_rgb(37, 99, 235)
                                } else if stats.active_monitor == ALL_MONITORS_INDEX {
                                    Color32::from_rgb(30, 64, 130)
                                } else if resp.hovered() {
                                    Color32::from_rgb(36, 52, 82)
                                } else {
                                    Color32::from_rgb(22, 30, 46)
                                };
                                let stroke_col = if is_active {
                                    Color32::from_rgb(147, 197, 253)
                                } else if resp.hovered() {
                                    Color32::from_rgb(96, 165, 250)
                                } else {
                                    Color32::from_rgb(60, 74, 102)
                                };
                                ui.painter().rect(
                                    r,
                                    Rounding::same(6.0),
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
                                    Color32::WHITE,
                                );
                                clipped.text(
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
                                RichText::new(text!(language, AllDisplaysWide))
                                    .size(12.0)
                                    .color(Color32::WHITE),
                            )
                            .fill(if all_sel {
                                Color32::from_rgb(37, 99, 235)
                            } else {
                                Color32::from_rgb(30, 42, 66)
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
