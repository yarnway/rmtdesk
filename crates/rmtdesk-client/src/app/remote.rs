use super::*;

impl RmtDeskApp {
    pub(super) fn initiate_connection(&mut self, ctx: &egui::Context) {
        let language = self.config.language;
        self.connection_form.error = None;
        let target_id = match self.connection_form.normalize_id() {
            Some(id) => id,
            None => {
                self.connection_form
                    .set_error(text!(language, InvalidDeviceId));
                return;
            }
        };
        if target_id == self.identity.device_id() {
            self.connection_form
                .set_error(text!(language, SelfConnection));
            return;
        }
        let code = self.connection_form.code.trim().to_string();
        if !code.is_empty() && !crate::config::is_valid_code(&code) {
            self.connection_form
                .set_error(text!(language, InvalidCodeLength));
            return;
        }
        if !matches!(self.signaling.status(), SignalingStatus::Online { .. }) {
            self.connection_form.set_error(text!(language, OfflineHelp));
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
        self.viewer_active_flag.store(true, Ordering::SeqCst);
        self.viewer_phase = Some(ViewerPhase::Connecting(
            text!(language, ConnectingToDevice).into(),
        ));
        self.connection_form.clear_code();
        self.detected_clip_invite = None;
        self.notice = None;
    }

    pub(super) fn save_custom_code_action(&mut self) {
        let trimmed = self.permanent_code_input.trim().to_string();
        if !crate::config::is_valid_code(&trimmed) {
            self.show_notice(text!(self.config.language, CustomCodeLength), true);
            return;
        }
        if self.config.set_permanent_code(Some(&trimmed)).is_err() {
            self.show_notice(text!(self.config.language, CustomCodeSaveFailed), true);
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
                    height: 38.0,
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
                        && clipboard_set_text(&format_invite_text(&my_id, code)).is_ok()
                    {
                        self.show_notice(text!(language, Copied), false);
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

    pub(super) fn render_remote_tab(&mut self, ctx: &egui::Context, ui: &mut egui::Ui, p: Palette) {
        let language = self.config.language;
        // 0. Smart Clipboard Invite Detection Strip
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
                        draw_icon(ui, Icon::Paste, 15.0, p.accent_text);
                        ui.label(
                            RichText::new(text!(language, ClipboardInvite, clip_id.to_grouped()))
                                .size(13.0)
                                .strong()
                                .color(p.accent_text),
                        );
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if icon_close_button(ui, p, text!(language, Close)).clicked() {
                                dismiss_clip = true;
                            }
                            if secondary_button(ui, p, text!(language, FillOnly), 26.0).clicked() {
                                self.connection_form.set_invite(clip_id, clip_code.clone());
                                dismiss_clip = true;
                            }
                            if primary_button(
                                ui,
                                p,
                                Some(Icon::ArrowRight),
                                text!(language, FillAndConnect),
                                Vec2::new(104.0, 26.0),
                            )
                            .clicked()
                            {
                                self.connection_form.set_invite(clip_id, clip_code.clone());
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
            surface_card(p)
                .stroke(Stroke::new(1.4_f32, p.accent))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        card_header(
                            ui,
                            p,
                            Icon::Shield,
                            &text!(
                                language,
                                IncomingRequest,
                                pending.req.from_device_id.to_grouped()
                            ),
                            None,
                        );
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            status_pill(
                                ui,
                                p.accent,
                                language.transport(pending.req.transport),
                                p.accent_soft_bg,
                                p.accent_text,
                            );
                        });
                    });
                    ui.add_space(10.0);
                    ui.horizontal_wrapped(|ui| {
                        ui.checkbox(&mut pending.allow_control, text!(language, AllowControl));
                        ui.add_space(10.0);
                        ui.checkbox(&mut pending.allow_audio, text!(language, ShareAudio));
                        ui.add_space(10.0);
                        let consent_mon_txt = format_monitor_long_label(
                            language,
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
                                        format_monitor_long_label(
                                            language,
                                            m.index,
                                            &pending.req.monitors,
                                        ),
                                    );
                                }
                                if pending.req.monitors.len() > 1 {
                                    ui.selectable_value(
                                        &mut pending.selected_monitor,
                                        ALL_MONITORS_INDEX,
                                        text!(language, AllDisplaysWide),
                                    );
                                }
                            });
                    });
                    ui.add_space(12.0);
                    ui.horizontal(|ui| {
                        if primary_button(
                            ui,
                            p,
                            Some(Icon::Check),
                            text!(language, AcceptConnection),
                            Vec2::new(112.0, 34.0),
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
                        if secondary_button(ui, p, text!(language, AllowViewingOnly), 34.0)
                            .clicked()
                        {
                            decision_out = Some(HostConsentDecision {
                                approved: true,
                                allow_control: false,
                                allow_audio: pending.allow_audio,
                                monitor_index: pending.selected_monitor,
                            });
                        }
                        if danger_button(ui, p, text!(language, Decline), 34.0).clicked() {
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
            let shared_mon_lbl =
                format_monitor_short_label(language, st.active_monitor, &st.monitors);
            surface_card(p)
                .stroke(Stroke::new(1.2_f32, p.success))
                .inner_margin(Margin::symmetric(16.0, 12.0))
                .show(ui, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        status_pill(
                            ui,
                            p.success,
                            &text!(language, SharingWith, st.viewer_id.to_grouped()),
                            p.success_soft_bg,
                            p.success_text,
                        );
                        ui.label(
                            RichText::new(format!(
                                "{} · {:.0}fps · {:.1}Mbps",
                                shared_mon_lbl, st.fps, st.bitrate_mbps
                            ))
                            .monospace()
                            .size(12.0)
                            .color(p.text_secondary),
                        );
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if danger_button(ui, p, text!(language, Disconnect), 28.0).clicked() {
                                self.stop_host_now(text!(Language::Chinese, SharingStopped));
                            }
                            if secondary_button(
                                ui,
                                p,
                                if st.allow_audio {
                                    text!(language, Mute)
                                } else {
                                    text!(language, EnableAudio)
                                },
                                28.0,
                            )
                            .clicked()
                            {
                                self.send_host_cmd(HostControlCmd::SetAllowAudio(!st.allow_audio));
                            }
                            if secondary_button(
                                ui,
                                p,
                                if st.allow_control {
                                    text!(language, PauseControl)
                                } else {
                                    text!(language, ResumeControl)
                                },
                                28.0,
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
                                    .selected_text(shared_mon_lbl.clone())
                                    .width(96.0)
                                    .show_ui(ui, |ui| {
                                        for m in &st.monitors {
                                            if ui
                                                .selectable_value(
                                                    &mut sel_host_mon,
                                                    m.index,
                                                    format_monitor_long_label(
                                                        language,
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
                                                text!(language, AllDisplays),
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
        if avail_w >= 740.0 {
            ui.scope(|ui| {
                ui.spacing_mut().item_spacing.x = 16.0;
                ui.columns(2, |cols| {
                    self.render_connect_remote_card(ctx, &mut cols[0], p);
                    self.render_host_identity_card(&mut cols[1], p);
                });
            });
        } else {
            self.render_connect_remote_card(ctx, ui, p);
            ui.add_space(14.0);
            self.render_host_identity_card(ui, p);
        }

        self.render_recent_quick_connect_card(ui, p);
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

        ui.add_space(12.0);
        surface_card(p)
            .inner_margin(Margin::symmetric(18.0, 14.0))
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
                                .rounding(Rounding::same(10.0))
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
        let mut copied = false;

        surface_card(p).show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                card_header(
                    ui,
                    p,
                    Icon::Monitor,
                    text!(language, ReceiveSupport),
                    Some(text!(language, ShareDeviceDetails)),
                );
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
            ui.add_space(14.0);

            // Unified Inset Device ID Plate (click directly to copy!)
            let id_plate = inset_plate(p).show(ui, |ui| {
                ui.set_width((ui.available_width()).max(120.0));
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(text!(language, CopyableDeviceId))
                            .size(12.0)
                            .color(p.text_muted),
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if icon_pill_button(ui, p, Icon::Copy, text!(language, CopyId), true)
                            .clicked()
                            && clipboard_set_text(&compact_id).is_ok()
                        {
                            copied = true;
                        }
                    });
                });
                ui.add_space(4.0);
                let id_size = if ui.available_width() < 280.0 {
                    24.0
                } else {
                    29.0
                };
                ui.label(
                    RichText::new(&grouped_id)
                        .monospace()
                        .size(id_size)
                        .strong()
                        .color(p.text_primary),
                );
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    icon_badge(
                        ui,
                        Icon::Lock,
                        text!(language, EndToEndEncryption),
                        p.track_bg,
                        p.text_muted,
                    );
                });
            });
            if id_plate
                .response
                .interact(Sense::click())
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .clicked()
                && clipboard_set_text(&compact_id).is_ok()
            {
                copied = true;
            }

            ui.add_space(14.0);

            if !self.config.allow_remote_assist {
                inset_plate(p).show(ui, |ui| {
                    ui.set_width((ui.available_width()).max(120.0));
                    ui.horizontal_wrapped(|ui| {
                        draw_icon(ui, Icon::Shield, 15.0, p.warning_text);
                        ui.label(
                            RichText::new(text!(language, SupportDisabled))
                                .size(12.5)
                                .color(p.warning_text),
                        );
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if icon_pill_button(
                                ui,
                                p,
                                Icon::Settings,
                                text!(language, SecuritySettings),
                                true,
                            )
                            .clicked()
                            {
                                self.nav_tab = NavTab::Settings;
                                self.settings_tab = SettingsTab::Security;
                            }
                        });
                    });
                });
            } else if !self.config.connect_auth_mode.uses_code() {
                inset_plate(p).show(ui, |ui| {
                    ui.set_width((ui.available_width()).max(120.0));
                    ui.horizontal_wrapped(|ui| {
                        draw_icon(ui, Icon::Shield, 15.0, p.accent_text);
                        ui.label(
                            RichText::new(text!(language, ManualApprovalInfo))
                                .size(12.5)
                                .color(p.text_secondary),
                        );
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if icon_pill_button(ui, p, Icon::Sliders, text!(language, Adjust), true)
                                .clicked()
                            {
                                self.nav_tab = NavTab::Settings;
                                self.settings_tab = SettingsTab::Security;
                            }
                        });
                    });
                });
            } else {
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
                                    if icon_pill_button(
                                        ui,
                                        p,
                                        Icon::Copy,
                                        text!(language, CopyInvite),
                                        true,
                                    )
                                    .clicked()
                                        && clipboard_set_text(&format_invite_text(&my_id, &code))
                                            .is_ok()
                                    {
                                        copied = true;
                                    }
                                });
                            });
                            let frac = (rem as f32 / INVITE_TTL.as_secs() as f32).clamp(0.0, 1.0);
                            ui.add_space(8.0);
                            ui.add(
                                egui::ProgressBar::new(frac)
                                    .desired_height(3.0)
                                    .fill(p.accent),
                            );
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
        if copied {
            self.show_notice(text!(language, Copied), false);
        }
    }

    pub(super) fn render_connect_remote_card(
        &mut self,
        ctx: &egui::Context,
        ui: &mut egui::Ui,
        p: Palette,
    ) {
        let language = self.config.language;
        let compact = ctx.screen_rect().height() < 500.0;
        let field_height = if compact { 34.0 } else { 38.0 };
        let form_gap = if compact { 5.0 } else { 8.0 };
        let card = surface_card(p);
        let card = if compact {
            card.inner_margin(Margin::symmetric(12.0, 8.0))
        } else {
            card
        };
        card.show(ui, |ui| {
            if compact {
                ui.spacing_mut().item_spacing.y = 3.0;
            }
            ui.horizontal_wrapped(|ui| {
                card_header(ui, p, Icon::Remote, text!(language, ConnectToDevice), None);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    icon_segmented_tabs(
                        ui,
                        p,
                        &mut self.view_only_mode,
                        &[
                            (false, Icon::Mouse, text!(language, Control), false),
                            (true, Icon::Eye, text!(language, Watch), false),
                        ],
                    );
                });
            });
            ui.add_space(form_gap);

            ui.horizontal(|ui| {
                draw_icon(ui, Icon::Devices, 13.0, p.text_muted);
                ui.label(
                    RichText::new(text!(language, PartnerDeviceId))
                        .size(12.5)
                        .color(p.text_muted),
                );
            });
            if !compact {
                ui.add_space(5.0);
            }
            let (id_resp, _) = styled_input_with_action(
                ui,
                p,
                StyledInput {
                    id: "connect_target_id_input",
                    value: &mut self.connection_form.id,
                    hint: text!(language, DeviceIdHint),
                    password: false,
                    monospace: true,
                    font_size: 16.0,
                    height: field_height,
                },
                None,
            );
            if id_resp.changed() {
                self.connection_form.error = None;
                clamp_chars(&mut self.connection_form.id, 64);
                if parse_invite_text(&self.connection_form.id).is_some() {
                    self.connection_form.normalize_id();
                }
            }
            if id_resp.lost_focus() {
                self.connection_form.normalize_id();
            }
            let id_enter =
                id_resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));

            ui.add_space(form_gap);

            ui.horizontal(|ui| {
                draw_icon(ui, Icon::Key, 13.0, p.text_muted);
                ui.label(
                    RichText::new(text!(language, ConnectionCode))
                        .size(12.5)
                        .color(p.text_muted),
                );
            });
            if !compact {
                ui.add_space(5.0);
            }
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
            let enter_pressed = id_enter
                || (code_resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)));

            ui.add_space(if compact { 6.0 } else { 12.0 });
            let btn_w = ui.available_width().max(120.0);
            let (cta_icon, cta_label) = if self.view_only_mode {
                (Icon::Eye, text!(language, StartWatching))
            } else {
                (Icon::ArrowRight, text!(language, StartControl))
            };
            if primary_button(
                ui,
                p,
                Some(cta_icon),
                cta_label,
                Vec2::new(btn_w, field_height),
            )
            .clicked()
                || enter_pressed
            {
                self.initiate_connection(ctx);
            }

            if let Some(ref err_msg) = self.connection_form.error {
                ui.add_space(6.0);
                let banner = Frame::none()
                    .fill(p.danger_soft_bg)
                    .stroke(Stroke::new(1.0_f32, p.danger))
                    .rounding(Rounding::same(8.0))
                    .inner_margin(Margin::symmetric(10.0, 7.0))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            draw_icon(ui, Icon::Info, 14.0, p.danger_text);
                            let message = peer_notice(language, err_msg);
                            ui.add(
                                egui::Label::new(
                                    RichText::new(message.as_ref())
                                        .size(12.0)
                                        .color(p.danger_text),
                                )
                                .wrap(),
                            );
                        });
                    });
                if std::mem::take(&mut self.connection_form.scroll_to_error) {
                    banner.response.scroll_to_me(Some(Align::BOTTOM));
                }
            }
        });
    }
}
