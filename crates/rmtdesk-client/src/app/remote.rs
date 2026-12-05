use super::session_ui::{
    connection_error, pending_connection_row, session_card, session_heading, session_modal,
    session_section_label,
};
use super::*;
use crate::connection_form::ConnectionField;
use crate::theme::{CONTROL, FIELD, MD, RADIUS, ROW, SM, XS};
use rmtdesk_proto::invite::parse_invite_text;

fn sharing_display_picker(
    ui: &mut egui::Ui,
    language: Language,
    mut current: u32,
    monitors: &[MonitorInfo],
) -> u32 {
    let label = format_monitor_short_label(language, current, monitors);
    egui::ComboBox::from_id_salt("sharing_display")
        .selected_text(label)
        .width(90.0)
        .show_ui(ui, |ui| {
            for monitor in monitors {
                ui.selectable_value(
                    &mut current,
                    monitor.index,
                    format_monitor_long_label(language, monitor.index, monitors),
                );
            }
            if monitors.len() > 1 {
                ui.selectable_value(
                    &mut current,
                    ALL_MONITORS_INDEX,
                    text!(language, AllDisplays),
                );
            }
        });
    current
}

impl RmtDeskApp {
    pub(super) fn initiate_connection(&mut self, ctx: &egui::Context) {
        if self.viewer.is_some() {
            return;
        }
        let language = self.config.language;
        self.connection_form.error = None;
        let target_id = match self.connection_form.normalize_id() {
            Some(id) => id,
            None => {
                self.connection_form
                    .set_field_error(ConnectionField::Device, text!(language, InvalidDeviceId));
                return;
            }
        };
        if target_id == self.identity.device_id() {
            self.connection_form
                .set_field_error(ConnectionField::Device, text!(language, SelfConnection));
            return;
        }
        let code = self.connection_form.code.trim().to_string();
        if !code.is_empty() && !crate::config::is_valid_code(&code) {
            self.connection_form
                .set_field_error(ConnectionField::Code, text!(language, InvalidCodeLength));
            return;
        }
        if !matches!(self.signaling.status(), SignalingStatus::Online { .. }) {
            self.connection_form.set_error(text!(language, OfflineHelp));
            return;
        }

        // Claim the outgoing session under the same lock the host dispatcher uses.
        let reserved = self.host_ctrl_slot.lock().is_ok_and(|slot| {
            if slot.is_some() {
                return false;
            }
            self.viewer_active_flag.store(true, Ordering::SeqCst);
            true
        });
        if !reserved {
            self.connection_form
                .set_error(text!(language, StopSharingBeforeConnecting));
            return;
        }

        if self.config.default_view_only != self.view_only_mode {
            self.config.default_view_only = self.view_only_mode;
            self.persist_config();
        }

        let sig = Arc::clone(&self.signaling);
        let pref = self.config.transport_pref;
        let _guard = self.rt.enter();
        self.audio_muted = true;
        let handle = start_viewer_session_with_audio(
            sig,
            target_id,
            code,
            QualityPreset::Auto,
            pref,
            ViewerAudioOptions {
                play_to_os: true,
                enabled: false,
            },
        );
        handle.set_audio_volume(self.audio_volume);
        handle.set_auto_clipboard(self.config.auto_clipboard && !self.view_only_mode);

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
        self.viewer_phase = Some(ViewerPhase::Connecting(ViewerConnectStage::Locating));
        self.connection_form.clear_code();
        self.notice = None;
    }

    pub(super) fn save_custom_code_action(&mut self) {
        let trimmed = self.permanent_code_input.trim().to_string();
        if !crate::config::is_valid_code(&trimmed) {
            self.show_error(text!(self.config.language, CustomCodeLength));
            return;
        }
        if self.config.set_permanent_code(Some(&trimmed)).is_err() {
            self.show_error(text!(self.config.language, CustomCodeSaveFailed));
            return;
        }
        self.persist_config();
        self.cached_perm_code = Some(trimmed.clone());
        self.invites
            .blocking_lock()
            .set_permanent_code(Some(trimmed));
        self.editing_custom_code = false;
        self.show_custom_code_editor = false;
    }

    pub(super) fn clear_custom_code_action(&mut self) {
        let _ = self.config.set_permanent_code(None);
        self.persist_config();
        self.cached_perm_code = None;
        self.invites.blocking_lock().set_permanent_code(None);
        self.permanent_code_input.clear();
        self.editing_custom_code = false;
        self.reveal_custom_code = false;
    }

    /// Reusable custom verification code block (view / set / modify / clear) with crisp vector icons.
    pub(super) fn render_custom_code_block(
        &mut self,
        ui: &mut egui::Ui,
        p: Palette,
        input_id: &'static str,
        show_copy_invite: bool,
    ) {
        let language = self.config.language;
        let saved = self.cached_perm_code.clone();
        let my_id = self.identity.device_id();

        if self.editing_custom_code {
            let (resp, toggle_vis) = styled_input_with_action(
                ui,
                p,
                StyledInput {
                    id: input_id,
                    value: &mut self.permanent_code_input,
                    hint: text!(language, CustomCodeHint),
                    password: !self.show_custom_code_editor,
                    monospace: true,
                    font_size: 14.5,
                    height: FIELD,
                },
                Some(if self.show_custom_code_editor {
                    InputAction::Labeled(Icon::EyeOff, text!(language, Hide))
                } else {
                    InputAction::Labeled(Icon::Eye, text!(language, Show))
                }),
            );
            if resp.changed() {
                clamp_chars(&mut self.permanent_code_input, 32);
            }
            if toggle_vis {
                self.show_custom_code_editor = !self.show_custom_code_editor;
            }
            let cancel_esc = resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Escape));
            let enter =
                !cancel_esc && resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));

            ui.add_space(8.0);
            ui.horizontal_wrapped(|ui| {
                if primary_button(
                    ui,
                    p,
                    Some(Icon::Check),
                    text!(language, Save),
                    Vec2::new(78.0, 30.0),
                )
                .clicked()
                    || enter
                {
                    self.save_custom_code_action();
                }
                if secondary_button(ui, p, text!(language, Cancel), 30.0).clicked() || cancel_esc {
                    self.permanent_code_input = saved.unwrap_or_default();
                    self.editing_custom_code = false;
                    self.show_custom_code_editor = false;
                }
                if self.cached_perm_code.is_some()
                    && secondary_button(ui, p, text!(language, Remove), 30.0).clicked()
                {
                    self.clear_custom_code_action();
                }
            });
            return;
        }

        ui.horizontal_wrapped(|ui| {
            if let Some(ref code) = saved {
                let display = if self.reveal_custom_code {
                    code.as_str()
                } else {
                    "••••••••"
                };
                ui.label(
                    RichText::new(display)
                        .monospace()
                        .size(16.0)
                        .strong()
                        .color(p.text_primary),
                );
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if icon_pill_button(ui, p, Icon::Edit, text!(language, Edit), false).clicked() {
                        self.permanent_code_input = code.clone();
                        self.editing_custom_code = true;
                        self.show_custom_code_editor = false;
                    }
                    let (eye_ic, eye_lbl) = if self.reveal_custom_code {
                        (Icon::EyeOff, text!(language, Hide))
                    } else {
                        (Icon::Eye, text!(language, Show))
                    };
                    if icon_pill_button(ui, p, eye_ic, eye_lbl, true).clicked() {
                        self.reveal_custom_code = !self.reveal_custom_code;
                    }
                    if show_copy_invite
                        && icon_pill_button(ui, p, Icon::Copy, text!(language, Invite), false)
                            .clicked()
                    {
                        let _ = clipboard_set_text(&format_invite_text(&my_id, code));
                    }
                });
            } else {
                ui.label(
                    RichText::new(text!(language, NoCustomCode))
                        .size(12.5)
                        .color(p.text_muted),
                );
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if icon_pill_button(ui, p, Icon::Key, text!(language, SetCode), true).clicked()
                    {
                        self.permanent_code_input.clear();
                        self.editing_custom_code = true;
                        self.show_custom_code_editor = false;
                    }
                });
            }
        });
    }

    pub(super) fn render_host_consent(&mut self, ctx: &egui::Context, p: Palette) {
        let Some(mut pending) = self.pending_consent.take() else {
            return;
        };
        if pending.req.decision_tx.is_closed() {
            return;
        }
        let language = self.config.language;
        let mut approve = None;
        session_modal(ctx, "host_consent", p, |ui| {
            session_heading(
                ui,
                p,
                Icon::Shield,
                text!(language, SessionConsentTitle),
                None,
            );
            ui.add_space(8.0);
            inset_plate(p).show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.horizontal_wrapped(|ui| {
                    draw_icon(ui, Icon::Monitor, 15.0, p.accent_text);
                    ui.label(
                        RichText::new(pending.req.from_device_id.to_grouped())
                            .monospace()
                            .size(16.0)
                            .strong()
                            .color(p.text_primary),
                    );
                    ui.label(
                        RichText::new(pending.req.peer_os.label())
                            .size(12.0)
                            .color(p.text_secondary),
                    );
                });
            });
            ui.add_space(8.0);
            session_section_label(ui, p, text!(language, SessionPermissions));
            ui.horizontal_wrapped(|ui| {
                icon_segmented_tabs(
                    ui,
                    p,
                    &mut pending.allow_control,
                    &[
                        (false, Icon::Eye, text!(language, Watch), false),
                        (true, Icon::Mouse, text!(language, Control), false),
                    ],
                );
                ui.checkbox(&mut pending.allow_audio, text!(language, ShareAudio));
            });
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                session_section_label(ui, p, text!(language, SessionShareDisplay));
                pending.selected_monitor = sharing_display_picker(
                    ui,
                    language,
                    pending.selected_monitor,
                    &pending.req.monitors,
                );
            });
            ui.add_space(8.0);
            hairline_divider(ui, p.hairline);
            ui.add_space(4.0);
            ui.allocate_ui_with_layout(
                Vec2::new(ui.available_width(), 32.0),
                Layout::right_to_left(Align::Center),
                |ui| {
                    let allow = if pending.allow_control {
                        text!(language, SessionAllowControl)
                    } else {
                        text!(language, SessionAllowWatch)
                    };
                    if primary_button(ui, p, Some(Icon::Check), allow, Vec2::new(112.0, 32.0))
                        .clicked()
                    {
                        approve = Some(true);
                    }
                    if secondary_button(ui, p, text!(language, Decline), 32.0).clicked() {
                        approve = Some(false);
                    }
                },
            );
        });
        if let Some(approved) = approve {
            let _ = pending.req.decision_tx.send(HostConsentDecision {
                approved,
                allow_control: approved && pending.allow_control,
                allow_audio: approved && pending.allow_audio,
                monitor_index: pending.selected_monitor,
            });
        } else {
            self.pending_consent = Some(pending);
        }
    }

    pub(super) fn render_host_sharing(&mut self, ui: &mut egui::Ui, p: Palette) {
        let Some(stats) = self.active_host_stats.clone() else {
            return;
        };
        let language = self.config.language;
        session_card(p).show(ui, |ui| {
            ui.allocate_ui_with_layout(
                Vec2::new(ui.available_width(), 30.0),
                Layout::right_to_left(Align::Center),
                |ui| {
                    if danger_button(ui, p, text!(language, SessionStopSharing), 30.0).clicked() {
                        self.stop_host_now(text!(Language::Chinese, SharingStopped));
                    }
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        status_pill(
                            ui,
                            p.success,
                            text!(language, SharingScreen),
                            p.success_soft_bg,
                            p.success_text,
                        );
                        let peer_id = stats.viewer_id.to_grouped();
                        ui.add(
                            egui::Label::new(
                                RichText::new(&peer_id)
                                    .monospace()
                                    .size(13.0)
                                    .color(p.text_primary),
                            )
                            .truncate(),
                        )
                        .on_hover_text(text!(
                            language,
                            SharingWith,
                            peer_id
                        ));
                    });
                },
            );
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                session_section_label(ui, p, text!(language, SessionShareDisplay));
                if stats.monitors.len() > 1 {
                    let monitor =
                        sharing_display_picker(ui, language, stats.active_monitor, &stats.monitors);
                    if monitor != stats.active_monitor {
                        self.send_host_cmd(HostControlCmd::SwitchMonitor(monitor));
                    }
                } else {
                    ui.label(
                        RichText::new(format_monitor_short_label(
                            language,
                            stats.active_monitor,
                            &stats.monitors,
                        ))
                        .size(12.0)
                        .color(p.text_secondary),
                    );
                }
                ui.add_space(5.0);
                if secondary_button(
                    ui,
                    p,
                    if stats.allow_control {
                        text!(language, PauseControl)
                    } else {
                        text!(language, ResumeControl)
                    },
                    27.0,
                )
                .clicked()
                {
                    self.send_host_cmd(HostControlCmd::SetAllowControl(!stats.allow_control));
                }
                if secondary_button(
                    ui,
                    p,
                    if stats.allow_audio {
                        text!(language, Mute)
                    } else {
                        text!(language, EnableAudio)
                    },
                    27.0,
                )
                .clicked()
                {
                    self.send_host_cmd(HostControlCmd::SetAllowAudio(!stats.allow_audio));
                }
            });
        });
        ui.add_space(8.0);
    }

    pub(super) fn render_remote_tab(&mut self, ctx: &egui::Context, ui: &mut egui::Ui, p: Palette) {
        // Responsive 2-Column (wide) / Stacked 1-Column (narrow) Workspace
        let avail_w = ui.available_width();
        if avail_w >= 608.0 {
            ui.scope(|ui| {
                ui.spacing_mut().item_spacing.x = MD;
                ui.columns(2, |cols| {
                    self.render_connect_remote_card(ctx, &mut cols[0], p);
                    self.render_host_identity_card(&mut cols[1], p);
                });
            });
        } else {
            self.render_connect_remote_card(ctx, ui, p);
            ui.add_space(SM);
            self.render_host_identity_card(ui, p);
        }

        ui.add_enabled_ui(self.viewer.is_none(), |ui| {
            self.render_recent_quick_connect_card(ui, p);
        });
    }

    pub(super) fn select_recent_device(&mut self, dev: &SavedDevice) {
        if let Ok(id) = DeviceId::parse_flexible(&dev.device_id) {
            self.connection_form.set_device(id);
            self.connection_form.focus_code = true;
        }
    }

    pub(super) fn render_recent_quick_connect_card(&mut self, ui: &mut egui::Ui, p: Palette) {
        let language = self.config.language;
        if self.config.recent_devices.is_empty() && self.last_removed_device.is_none() {
            return;
        }
        let mut selected_device = None;
        let mut remove_id = None;
        let selected = DeviceId::parse_flexible(&self.connection_form.id).ok();

        ui.add_space(SM);
        surface_card(p)
            .inner_margin(Margin::same(MD))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(text!(language, RecentConnections))
                            .size(15.0)
                            .strong()
                            .color(p.text_primary),
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if icon_pill_button(ui, p, Icon::Devices, text!(language, ViewAll), false)
                            .clicked()
                        {
                            self.nav_tab = NavTab::Devices;
                        }
                    });
                });
                if self.render_undo_removed_banner(ui, p) {
                    ui.add_space(6.0);
                }
                if self.config.recent_devices.is_empty() {
                    return;
                }
                ui.add_space(4.0);
                ui.horizontal_wrapped(|ui| {
                    for device in &self.config.recent_devices {
                        let id = DeviceId::parse_flexible(&device.device_id).ok();
                        let grouped = id
                            .map(DeviceId::to_grouped)
                            .unwrap_or_else(|| device.device_id.clone());
                        let title = if device.alias.trim().is_empty() {
                            grouped.clone()
                        } else {
                            truncate_str(device.alias.trim(), 12)
                        };
                        let active = id.is_some() && id == selected;
                        ui.push_id(&device.device_id, |ui| {
                            Frame::none()
                                .fill(if active { p.accent_soft_bg } else { p.plate_bg })
                                .stroke(Stroke::new(
                                    1.0_f32,
                                    if active { p.accent } else { p.plate_border },
                                ))
                                .rounding(Rounding::same(RADIUS))
                                .inner_margin(Margin::symmetric(3.0, 2.0))
                                .show(ui, |ui| {
                                    ui.horizontal(|ui| {
                                        ui.spacing_mut().item_spacing.x = 2.0;
                                        let connect =
                                            icon_pill_button(ui, p, Icon::Monitor, &title, active);
                                        connect.widget_info(|| {
                                            egui::WidgetInfo::labeled(
                                                egui::WidgetType::Button,
                                                true,
                                                text!(language, FillDeviceTitle, title = title),
                                            )
                                        });
                                        if connect
                                            .on_hover_text(text!(
                                                language,
                                                FillDeviceId,
                                                grouped = grouped
                                            ))
                                            .clicked()
                                        {
                                            selected_device = Some(device.clone());
                                        }
                                        let remove_label =
                                            text!(language, RemoveDeviceTitle, title = title);
                                        let remove = icon_close_button(ui, p, &remove_label);
                                        if remove
                                            .on_hover_text(text!(
                                                language,
                                                RemoveRecentDevice,
                                                grouped = grouped
                                            ))
                                            .clicked()
                                        {
                                            remove_id = Some(device.device_id.clone());
                                        }
                                    });
                                });
                        });
                    }
                });
            });

        if let Some(id) = remove_id {
            self.remove_recent_device_with_undo(&id);
        }
        if let Some(device) = selected_device {
            self.select_recent_device(&device);
        }
    }

    pub(super) fn render_host_identity_card(&mut self, ui: &mut egui::Ui, p: Palette) {
        let language = self.config.language;
        let my_id = self.identity.device_id();
        let compact_id = my_id.to_compact();
        let grouped_id = my_id.to_grouped();
        session_card(p).show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                card_header(ui, p, Icon::Monitor, text!(language, ReceiveSupport), None);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if self.config.allow_remote_assist {
                        status_pill(
                            ui,
                            p.accent,
                            language.auth_mode(self.config.connect_auth_mode),
                            p.accent_soft_bg,
                            p.accent_text,
                        );
                    } else {
                        status_pill(
                            ui,
                            p.warning,
                            text!(language, RemoteAccessPaused),
                            p.warning_soft_bg,
                            p.warning_text,
                        );
                    }
                });
            });
            ui.add_space(SM);

            let id_plate = inset_plate(p).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(
                    RichText::new(text!(language, LocalDeviceId))
                        .size(12.0)
                        .color(p.text_muted),
                );
                ui.allocate_ui_with_layout(
                    Vec2::new(ui.available_width(), ROW),
                    Layout::right_to_left(Align::Center),
                    |ui| {
                        if icon_pill_button(ui, p, Icon::Copy, "", false)
                            .on_hover_text(text!(language, CopyId))
                            .clicked()
                        {
                            let _ = clipboard_set_text(&compact_id);
                        }
                        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                            ui.label(
                                RichText::new(&grouped_id)
                                    .monospace()
                                    .size(24.0)
                                    .strong()
                                    .color(p.text_primary),
                            );
                        });
                    },
                );
            });
            if id_plate
                .response
                .interact(Sense::click())
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .clicked()
            {
                let _ = clipboard_set_text(&compact_id);
            }

            if self.config.allow_remote_assist && self.config.connect_auth_mode.uses_code() {
                ui.add_space(10.0);
                if self.config.code_verification_kind.allows_temporary() {
                    if let Some((code, rem)) = self.cached_temp_code.clone() {
                        inset_plate(p).show(ui, |ui| {
                            ui.set_width((ui.available_width()).max(120.0));
                            ui.horizontal(|ui| {
                                draw_icon(ui, Icon::Key, 13.0, p.text_muted);
                                ui.label(
                                    RichText::new(text!(language, TemporaryCode))
                                        .size(12.0)
                                        .color(p.text_muted),
                                );
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    ui.label(
                                        RichText::new(format!("{:02}:{:02}", rem / 60, rem % 60))
                                            .monospace()
                                            .size(11.5)
                                            .color(p.text_muted),
                                    );
                                });
                            });
                            ui.add_space(6.0);
                            ui.horizontal_wrapped(|ui| {
                                ui.label(
                                    RichText::new(group_temp_code(&code))
                                        .monospace()
                                        .size(23.0)
                                        .strong()
                                        .color(p.accent_text),
                                );
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    if icon_pill_button(ui, p, Icon::Refresh, "", false)
                                        .on_hover_text(text!(language, RegenerateTemporaryCode))
                                        .clicked()
                                    {
                                        let mut mgr = self.invites.blocking_lock();
                                        let inv = mgr.generate().clone();
                                        let rem_new = inv.remaining_secs();
                                        self.cached_temp_code = Some((inv.code, rem_new));
                                    }
                                    if icon_pill_button(ui, p, Icon::Copy, "", false)
                                        .on_hover_text(text!(language, CopyInvite))
                                        .clicked()
                                    {
                                        let _ =
                                            clipboard_set_text(&format_invite_text(&my_id, &code));
                                    }
                                });
                            });
                        });
                    }
                }

                if self.config.code_verification_kind.allows_custom() {
                    if self.config.code_verification_kind.allows_temporary() {
                        ui.add_space(10.0);
                    }
                    inset_plate(p).show(ui, |ui| {
                        ui.set_width((ui.available_width()).max(120.0));
                        ui.horizontal(|ui| {
                            draw_icon(ui, Icon::Lock, 13.0, p.text_muted);
                            ui.label(
                                RichText::new(text!(language, CustomCode))
                                    .size(12.0)
                                    .color(p.text_muted),
                            );
                        });
                        ui.add_space(6.0);
                        self.render_custom_code_block(ui, p, "home_custom_code_input", true);
                    });
                }
            }
        });
    }

    pub(super) fn render_connect_remote_card(
        &mut self,
        ctx: &egui::Context,
        ui: &mut egui::Ui,
        p: Palette,
    ) {
        let language = self.config.language;
        let field_height = FIELD;
        session_card(p).show(ui, |ui| {
            let pending = self.viewer.is_some();
            let enter_pressed = ui
                .add_enabled_ui(!pending, |ui| {
                    ui.allocate_ui_with_layout(
                        Vec2::new(ui.available_width(), CONTROL),
                        Layout::right_to_left(Align::Center),
                        |ui| {
                            icon_segmented_tabs(
                                ui,
                                p,
                                &mut self.view_only_mode,
                                &[
                                    (false, Icon::Mouse, text!(language, Control), false),
                                    (true, Icon::Eye, text!(language, Watch), false),
                                ],
                            );
                            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                                card_header(
                                    ui,
                                    p,
                                    Icon::Remote,
                                    text!(language, ConnectToDevice),
                                    None,
                                );
                            });
                        },
                    );
                    ui.add_space(XS);

                    ui.horizontal(|ui| {
                        draw_icon(ui, Icon::Devices, 13.0, p.text_muted);
                        session_section_label(ui, p, text!(language, PartnerDeviceId));
                    });
                    let (id_resp, _) = styled_input_with_action(
                        ui,
                        p,
                        StyledInput {
                            id: "connect_target_id_input",
                            value: &mut self.connection_form.id,
                            hint: text!(language, DeviceIdHint),
                            password: false,
                            monospace: true,
                            font_size: 15.0,
                            height: field_height,
                        },
                        None,
                    );
                    if std::mem::take(&mut self.focus_quick_connect) {
                        id_resp.request_focus();
                        id_resp.scroll_to_me(None);
                    }
                    if id_resp.changed() {
                        self.connection_form.error = None;
                        clamp_chars(&mut self.connection_form.id, 64);
                        if parse_invite_text(&self.connection_form.id).is_some() {
                            self.connection_form.normalize_id();
                        }
                    }
                    if !pending && id_resp.lost_focus() {
                        self.connection_form.normalize_id();
                    }
                    let id_enter =
                        id_resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));

                    self.render_connection_error(ui, p, Some(ConnectionField::Device));

                    ui.add_space(XS);

                    ui.horizontal(|ui| {
                        draw_icon(ui, Icon::Key, 13.0, p.text_muted);
                        session_section_label(ui, p, text!(language, ConnectionCode));
                    });
                    let (code_resp, toggle_vis) = styled_input_with_action(
                        ui,
                        p,
                        StyledInput {
                            id: "connect_code_input",
                            value: &mut self.connection_form.code,
                            hint: text!(language, ConnectionCodeHint),
                            password: !self.connection_form.reveal_code,
                            monospace: true,
                            font_size: 15.0,
                            height: field_height,
                        },
                        Some(if self.connection_form.reveal_code {
                            InputAction::IconOnly(Icon::EyeOff, text!(language, HideCode))
                        } else {
                            InputAction::IconOnly(Icon::Eye, text!(language, ShowCode))
                        }),
                    );
                    if self.connection_form.focus_code {
                        code_resp.request_focus();
                        code_resp.scroll_to_me(None);
                        self.connection_form.focus_code = false;
                    }
                    if code_resp.changed() {
                        self.connection_form.error = None;
                        clamp_chars(&mut self.connection_form.code, 32);
                    }
                    if toggle_vis {
                        self.connection_form.reveal_code = !self.connection_form.reveal_code;
                    }
                    self.render_connection_error(ui, p, Some(ConnectionField::Code));
                    id_enter
                        || (code_resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)))
                })
                .inner;

            ui.add_space(XS);
            if pending {
                let status = match self.viewer_phase {
                    Some(ViewerPhase::Connecting(ViewerConnectStage::Securing)) => {
                        text!(language, SecuringSession)
                    }
                    Some(ViewerPhase::Connecting(ViewerConnectStage::Verifying)) => {
                        text!(language, WaitingForAuth)
                    }
                    Some(ViewerPhase::WaitingHostConsent { .. }) => {
                        text!(language, SessionWaitApproval)
                    }
                    Some(ViewerPhase::Streaming(_)) => text!(language, WaitingForVideo),
                    Some(ViewerPhase::Reconnecting { .. }) => text!(language, Reconnecting),
                    _ => text!(language, Connecting),
                };
                if pending_connection_row(ui, p, field_height, status, text!(language, Cancel)) {
                    self.disconnect_viewer_now(ctx);
                }
            } else {
                let btn_w = ui.available_width().max(120.0);
                let (icon, label) = if self.view_only_mode {
                    (Icon::Eye, text!(language, StartWatching))
                } else {
                    (Icon::ArrowRight, text!(language, StartControl))
                };
                if primary_button(ui, p, Some(icon), label, Vec2::new(btn_w, field_height))
                    .clicked()
                    || (ui.is_enabled() && enter_pressed)
                {
                    self.initiate_connection(ctx);
                }
            }

            self.render_connection_error(ui, p, None);
        });
    }

    fn render_connection_error(
        &mut self,
        ui: &mut egui::Ui,
        p: Palette,
        field: Option<ConnectionField>,
    ) {
        let form = &mut self.connection_form;
        let Some(error) = form.error.as_deref().filter(|_| form.error_field == field) else {
            return;
        };
        let language = self.config.language;
        let display = if language == Language::Chinese {
            error.strip_prefix("signaling error: ").unwrap_or(error)
        } else {
            error
        };
        let message = peer_notice(language, display);
        let banner = connection_error(ui, p, &message);
        if std::mem::take(&mut form.scroll_to_error) {
            banner.scroll_to_me(Some(Align::BOTTOM));
        }
    }
}
