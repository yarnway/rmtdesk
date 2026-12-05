use crate::i18n::{text, Language};

use std::{path::PathBuf, sync::Arc};

use eframe::egui::{self, Align, Frame, Layout, Margin, RichText, Rounding, Stroke, Vec2};
use rmtdesk_ffi::platform::{
    autostart_is_enabled, launch_msi_installer, open_folder, open_url, pick_receive_folder,
    set_autostart, set_prevent_sleep,
};
use rmtdesk_net::file_transfer::default_receive_dir;
use rmtdesk_net::proxy::ProxyMode;
use rmtdesk_proto::invite::{CodeVerificationKind, ConnectAuthMode};

use crate::config::{MacKeyMapping, ThemeMode};
use crate::icons::{draw_icon, Icon};
use crate::theme::{
    apply_appearance, brand_badge, card_header, hairline_divider, icon_pill_button,
    icon_segmented_tabs, inset_plate, primary_button, segmented_tabs, settings_row, status_pill,
    surface_card, toggle_row, Palette, MD, RADIUS, SM, XS,
};
use crate::updater::{
    spawn_check_update, spawn_download_update, ReleaseInstaller, UpdateError, UpdateState,
    GITHUB_RELEASES_PAGE, GITHUB_REPO_URL,
};

use super::{set_tray_language, RmtDeskApp};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum SettingsTab {
    General,
    Security,
    Keyboard,
    Network,
    About,
}

impl RmtDeskApp {
    pub(super) fn render_settings_tab(
        &mut self,
        ctx: &egui::Context,
        ui: &mut egui::Ui,
        p: Palette,
    ) {
        let language = self.config.language;
        let has_update = self.has_pending_update();
        let categories = [
            (
                SettingsTab::General,
                Icon::Sliders,
                text!(language, General),
                false,
            ),
            (
                SettingsTab::Security,
                Icon::Shield,
                text!(language, Security),
                false,
            ),
            (
                SettingsTab::Keyboard,
                Icon::Keyboard,
                text!(language, Keyboard),
                false,
            ),
            (
                SettingsTab::Network,
                Icon::Network,
                text!(language, Network),
                false,
            ),
            (
                SettingsTab::About,
                Icon::Info,
                text!(language, About),
                has_update,
            ),
        ];
        if ui.available_width() >= 720.0 {
            ui.horizontal_top(|ui| {
                ui.allocate_ui_with_layout(
                    Vec2::new(144.0, 0.0),
                    Layout::top_down(Align::LEFT),
                    |ui| {
                        for (tab, icon, label, badge) in categories {
                            if crate::theme::nav_item_button(
                                ui,
                                p,
                                icon,
                                label,
                                self.settings_tab == tab,
                                badge,
                                144.0,
                            )
                            .clicked()
                            {
                                self.settings_tab = tab;
                            }
                        }
                    },
                );
                ui.add_space(XS);
                ui.vertical(|ui| self.render_settings_category(ctx, ui, p));
            });
        } else {
            icon_segmented_tabs(ui, p, &mut self.settings_tab, &categories);
            ui.add_space(MD);
            self.render_settings_category(ctx, ui, p);
        }
    }

    fn render_settings_category(&mut self, ctx: &egui::Context, ui: &mut egui::Ui, p: Palette) {
        match self.settings_tab {
            SettingsTab::General => self.render_settings_general(ctx, ui, p),
            SettingsTab::Security => self.render_settings_security(ui, p),
            SettingsTab::Keyboard => self.render_settings_keyboard(ui, p),
            SettingsTab::Network => self.render_settings_network(ctx, ui, p),
            SettingsTab::About => self.render_settings_about(ctx, ui, p),
        }
    }

    fn render_settings_general(&mut self, ctx: &egui::Context, ui: &mut egui::Ui, p: Palette) {
        surface_card(p).show(ui, |ui| {
            card_header(
                ui,
                p,
                Icon::Monitor,
                text!(self.config.language, Appearance),
                None,
            );
            ui.add_space(SM);
            let previous = self.config.language;
            if settings_row(ui, p, text!(previous, Language), None, |ui| {
                segmented_tabs(
                    ui,
                    p,
                    &mut self.config.language,
                    &[
                        (Language::Chinese, "简体中文"),
                        (Language::English, "English"),
                    ],
                )
            }) {
                if self.config.try_save(&self.data_dir).is_ok() {
                    if let Some(tray) = &self.tray {
                        set_tray_language(tray, self.config.language);
                    }
                    self.notice = None;
                    self.connection_form.error = None;
                    ctx.request_repaint();
                } else {
                    self.config.language = previous;
                    self.show_error(text!(previous, SaveFailed));
                }
            }
            ui.add_space(XS);
            hairline_divider(ui, p.hairline);
            ui.add_space(XS);
            settings_row(ui, p, text!(self.config.language, Theme), None, |ui| {
                let mut mode = self.config.appearance();
                if segmented_tabs(
                    ui,
                    p,
                    &mut mode,
                    &[
                        (ThemeMode::System, text!(self.config.language, FollowSystem)),
                        (ThemeMode::Light, text!(self.config.language, Light)),
                        (ThemeMode::Dark, text!(self.config.language, Dark)),
                    ],
                ) {
                    self.config.set_appearance(mode);
                    apply_appearance(ctx, mode);
                    self.persist_config();
                }
            });
        });
        ui.add_space(6.0);

        surface_card(p).show(ui, |ui| {
            card_header(
                ui,
                p,
                Icon::Sliders,
                text!(self.config.language, StartupAndSystem),
                None,
            );
            ui.add_space(SM);

            let mut dirty = false;
            if toggle_row(
                ui,
                p,
                text!(self.config.language, StartAtLogin),
                Some(text!(self.config.language, StartAtLoginInfo)),
                &mut self.config.autostart_enabled,
            ) {
                match set_autostart(self.config.autostart_enabled) {
                    Ok(()) => {
                        dirty = true;
                    }
                    Err(_) => {
                        self.config.autostart_enabled = autostart_is_enabled();
                        self.show_error(text!(self.config.language, AutostartFailed));
                    }
                }
            }

            ui.add_space(XS);
            hairline_divider(ui, p.hairline);
            ui.add_space(XS);

            if toggle_row(
                ui,
                p,
                text!(self.config.language, PreventSleep),
                Some(text!(self.config.language, PreventSleepInfo)),
                &mut self.config.prevent_sleep,
            ) {
                let _ = set_prevent_sleep(self.config.prevent_sleep);
                dirty = true;
            }

            ui.add_space(XS);
            hairline_divider(ui, p.hairline);
            ui.add_space(XS);

            if toggle_row(
                ui,
                p,
                text!(self.config.language, CloseToTray),
                Some(text!(self.config.language, CloseToTrayInfo)),
                &mut self.config.close_to_tray,
            ) {
                dirty = true;
            }

            if dirty {
                self.persist_config();
            }
        });

        ui.add_space(12.0);

        surface_card(p).show(ui, |ui| {
            card_header(
                ui,
                p,
                Icon::Monitor,
                text!(self.config.language, RemotePreferences),
                None,
            );
            ui.add_space(12.0);
            let mut dirty = false;

            if toggle_row(
                ui,
                p,
                text!(self.config.language, ClipboardSync),
                Some(text!(self.config.language, ClipboardSyncInfo)),
                &mut self.config.auto_clipboard,
            ) {
                dirty = true;
            }

            ui.add_space(XS);
            hairline_divider(ui, p.hairline);
            ui.add_space(XS);

            if toggle_row(
                ui,
                p,
                text!(self.config.language, ShareAudioByDefault),
                None,
                &mut self.config.share_audio_default,
            ) {
                dirty = true;
            }

            if dirty {
                self.sync_host_prefs();
                self.persist_config();
            }
        });

        ui.add_space(12.0);

        surface_card(p).show(ui, |ui| {
            card_header(
                ui,
                p,
                Icon::Folder,
                text!(self.config.language, ReceivedFilesFolder),
                Some(text!(self.config.language, ReceivedFilesFolderInfo)),
            );
            ui.add_space(12.0);

            let effective_dir = self
                .config
                .file_receive_dir
                .clone()
                .unwrap_or_else(default_receive_dir);
            let is_custom = self.config.file_receive_dir.is_some();

            inset_plate(p).show(ui, |ui| {
                ui.set_width((ui.available_width()).max(120.0));
                ui.horizontal_wrapped(|ui| {
                    draw_icon(ui, Icon::Folder, 14.0, p.accent_text);
                    ui.label(
                        RichText::new(effective_dir.display().to_string())
                            .monospace()
                            .size(12.0)
                            .color(p.text_primary),
                    );
                });
            });
            ui.add_space(10.0);
            ui.horizontal_wrapped(|ui| {
                if icon_pill_button(
                    ui,
                    p,
                    Icon::Folder,
                    text!(self.config.language, ChooseFolder),
                    true,
                )
                .clicked()
                {
                    match pick_receive_folder(&effective_dir) {
                        Ok(Some(chosen)) => {
                            self.config.file_receive_dir = Some(chosen.clone());
                            self.file_receive_dir_tx.send_replace(chosen);
                            self.persist_config();
                        }
                        Ok(None) => {}
                        Err(_) => {
                            self.show_error(text!(self.config.language, FolderPickerFailed));
                        }
                    }
                }
                if icon_pill_button(
                    ui,
                    p,
                    Icon::ExternalLink,
                    text!(self.config.language, OpenFolder),
                    false,
                )
                .clicked()
                {
                    let _ = std::fs::create_dir_all(&effective_dir);
                    if open_folder(&effective_dir).is_err() {
                        self.show_error(text!(self.config.language, OpenReceiveFolderFailed));
                    }
                }
                if is_custom
                    && icon_pill_button(
                        ui,
                        p,
                        Icon::Refresh,
                        text!(self.config.language, RestoreDefault),
                        false,
                    )
                    .clicked()
                {
                    let def = default_receive_dir();
                    self.config.file_receive_dir = None;
                    self.file_receive_dir_tx.send_replace(def);
                    self.persist_config();
                }
            });
        });
    }

    fn render_settings_security(&mut self, ui: &mut egui::Ui, p: Palette) {
        let language = self.config.language;
        surface_card(p).show(ui, |ui| {
            card_header(
                ui,
                p,
                Icon::Shield,
                text!(language, RemoteAccessSecurity),
                Some(text!(language, RemoteAccessSecurityInfo)),
            );
            ui.add_space(SM);

            let mut dirty = false;

            if toggle_row(
                ui,
                p,
                text!(language, AllowRemoteSupport),
                Some(text!(language, AllowRemoteSupportInfo)),
                &mut self.config.allow_remote_assist,
            ) {
                self.sync_security_policy_to_invites();
                if !self.config.allow_remote_assist {
                    self.stop_host_now(text!(Language::Chinese, RemoteSupportDisabled));
                }
                dirty = true;
            }

            ui.add_space(12.0);
            hairline_divider(ui, p.hairline);
            ui.add_space(12.0);

            settings_row(
                ui,
                p,
                text!(language, ConnectionApproval),
                Some(language.auth_description(self.config.connect_auth_mode)),
                |ui| {
                    let mut mode = self.config.connect_auth_mode;
                    egui::ComboBox::from_id_salt("sec_connect_auth_mode_combo")
                        .width(178.0)
                        .selected_text(language.auth_mode(mode))
                        .show_ui(ui, |ui| {
                            for opt in ConnectAuthMode::ALL {
                                if ui
                                    .selectable_value(&mut mode, opt, language.auth_mode(opt))
                                    .clicked()
                                    && mode != self.config.connect_auth_mode
                                {
                                    self.config.connect_auth_mode = mode;
                                    self.sync_security_policy_to_invites();
                                    dirty = true;
                                }
                            }
                        });
                },
            );

            if self.config.connect_auth_mode.uses_code() {
                ui.add_space(12.0);
                hairline_divider(ui, p.hairline);
                ui.add_space(12.0);

                settings_row(
                    ui,
                    p,
                    text!(language, AcceptedCodes),
                    Some(text!(language, AcceptedCodesInfo)),
                    |ui| {
                        let mut kind = self.config.code_verification_kind;
                        egui::ComboBox::from_id_salt("sec_code_kind_combo")
                            .width(178.0)
                            .selected_text(language.code_kind(kind))
                            .show_ui(ui, |ui| {
                                for opt in CodeVerificationKind::ALL {
                                    if ui
                                        .selectable_value(&mut kind, opt, language.code_kind(opt))
                                        .clicked()
                                        && kind != self.config.code_verification_kind
                                    {
                                        self.config.code_verification_kind = kind;
                                        self.sync_security_policy_to_invites();
                                        dirty = true;
                                    }
                                }
                            });
                    },
                );

                if self.config.code_verification_kind.allows_custom() {
                    ui.add_space(12.0);
                    inset_plate(p).show(ui, |ui| {
                        ui.set_width((ui.available_width()).max(120.0));
                        ui.horizontal(|ui| {
                            draw_icon(ui, Icon::Lock, 13.0, p.text_secondary);
                            ui.label(
                                RichText::new(text!(language, CustomCodeManagement))
                                    .size(12.5)
                                    .color(p.text_secondary),
                            );
                        });
                        ui.add_space(8.0);
                        self.render_custom_code_block(ui, p, "sec_custom_code_input", false);
                    });
                }
            }

            ui.add_space(12.0);
            hairline_divider(ui, p.hairline);
            ui.add_space(12.0);

            if toggle_row(
                ui,
                p,
                text!(language, AllowFileTransfers),
                Some(text!(language, AllowFileTransfersInfo)),
                &mut self.config.allow_file_transfer,
            ) {
                self.sync_host_prefs();
                dirty = true;
            }

            if dirty {
                self.persist_config();
            }
        });
    }

    fn render_settings_keyboard(&mut self, ui: &mut egui::Ui, p: Palette) {
        let language = self.config.language;
        surface_card(p).show(ui, |ui| {
            card_header(
                ui,
                p,
                Icon::Keyboard,
                text!(language, RemoteShortcuts),
                Some(text!(language, RemoteShortcutsInfo)),
            );
            ui.add_space(12.0);

            let mut dirty = false;
            if toggle_row(
                ui,
                p,
                text!(language, EnableRemoteShortcuts),
                Some(text!(language, EnableRemoteShortcutsInfo)),
                &mut self.config.enable_remote_hotkeys,
            ) {
                dirty = true;
            }

            ui.add_space(XS);
            hairline_divider(ui, p.hairline);
            ui.add_space(XS);

            if toggle_row(
                ui,
                p,
                text!(language, ForwardSystemShortcuts),
                Some(text!(language, ForwardSystemShortcutsInfo)),
                &mut self.config.pass_system_shortcuts,
            ) {
                self.input_tracker.pass_system_shortcuts = self.config.pass_system_shortcuts;
                dirty = true;
            }

            ui.add_space(12.0);
            inset_plate(p).show(ui, |ui| {
                ui.set_width((ui.available_width()).max(120.0));
                for (idx, (keys, desc)) in [
                    ("F11", text!(language, ToggleFullscreen)),
                    ("Ctrl + Alt + V", text!(language, ToggleWatchMode)),
                    ("Ctrl + Alt + M", text!(language, NextRemoteDisplay)),
                    ("Ctrl + Alt + D", text!(language, DisconnectCurrent)),
                    ("Esc", text!(language, ReleaseInputFocus)),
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
                                .rounding(Rounding::same(RADIUS))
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
                self.persist_config();
            }
        });

        ui.add_space(12.0);

        surface_card(p).show(ui, |ui| {
            settings_row(
                ui,
                p,
                text!(language, MacKeyMapping),
                Some(language.mac_keys_description(self.config.mac_key_mapping)),
                |ui| {
                    let mut map = self.config.mac_key_mapping;
                    egui::ComboBox::from_id_salt("kb_mac_mapping_combo")
                        .width(ui.available_width().clamp(180.0, 260.0))
                        .selected_text(language.mac_keys(map))
                        .show_ui(ui, |ui| {
                            for opt in MacKeyMapping::ALL {
                                if ui
                                    .selectable_value(&mut map, opt, language.mac_keys(opt))
                                    .clicked()
                                    && map != self.config.mac_key_mapping
                                {
                                    self.config.mac_key_mapping = map;
                                    self.input_tracker.mac_key_mapping = map;
                                    self.persist_config();
                                }
                            }
                        });
                },
            );
        });
    }

    fn render_settings_network(&mut self, ctx: &egui::Context, ui: &mut egui::Ui, p: Palette) {
        let language = self.config.language;
        let old_mode = self.config.proxy_mode;
        let testing_service = self.service_check_pending();
        surface_card(p).show(ui, |ui| {
            ui.set_width(ui.available_width());
            card_header(ui, p, Icon::Network, text!(language, ProxySettings), None);
            ui.add_space(SM);
            settings_row(ui, p, text!(language, ProxyMode), None, |ui| {
                ui.add_enabled_ui(!testing_service, |ui| {
                    egui::ComboBox::from_id_salt("settings_proxy_mode")
                        .width(164.0)
                        .selected_text(language.proxy_mode(self.config.proxy_mode))
                        .show_ui(ui, |ui| {
                            for mode in [ProxyMode::Direct, ProxyMode::System] {
                                ui.selectable_value(
                                    &mut self.config.proxy_mode,
                                    mode,
                                    language.proxy_mode(mode),
                                );
                            }
                        });
                });
            });
        });
        if old_mode != self.config.proxy_mode {
            self.persist_config();
            if !rmtdesk_net::proxy::is_loopback_server(&self.config.server_addr) {
                self.reconnect_signaling(ctx);
            }
        }
        ui.add_space(SM);
        self.render_service_setup(ctx, ui, p);
    }

    fn render_settings_about(&mut self, ctx: &egui::Context, ui: &mut egui::Ui, p: Palette) {
        let language = self.config.language;
        let current_state = self
            .update_state
            .lock()
            .map(|s| s.clone())
            .unwrap_or(UpdateState::Idle);
        let mut install_update: Option<(PathBuf, ReleaseInstaller)> = None;

        surface_card(p).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 14.0;
                brand_badge(ui, p, 48.0);
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 3.0;
                    ui.label(
                        RichText::new("RMTDesk")
                            .size(20.0)
                            .strong()
                            .color(p.text_primary),
                    );
                    ui.label(
                        RichText::new(text!(language, ProductDescription))
                            .size(12.5)
                            .color(p.text_secondary),
                    );
                });
            });
            ui.add_space(12.0);
            hairline_divider(ui, p.hairline);
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(format!(
                        "{}{}",
                        text!(language, CurrentVersionPrefix),
                        env!("CARGO_PKG_VERSION")
                    ))
                    .size(13.0)
                    .strong()
                    .color(p.text_primary),
                );
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let busy = matches!(
                        current_state,
                        UpdateState::Checking | UpdateState::Downloading { .. }
                    );
                    ui.add_enabled_ui(!busy, |ui| {
                        if icon_pill_button(
                            ui,
                            p,
                            Icon::Refresh,
                            text!(language, CheckUpdates),
                            true,
                        )
                        .clicked()
                        {
                            spawn_check_update(
                                Arc::clone(&self.update_state),
                                ctx.clone(),
                                self.config.proxy_mode == ProxyMode::System,
                            );
                        }
                    });
                });
            });

            match current_state {
                UpdateState::Idle => {}
                UpdateState::Checking => {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(
                            RichText::new(text!(language, CheckingUpdates))
                                .size(13.0)
                                .color(p.text_secondary),
                        );
                    });
                }
                UpdateState::UpToDate { latest } => {
                    status_pill(
                        ui,
                        p.success,
                        &text!(language, UpToDate, env!("CARGO_PKG_VERSION"), latest),
                        p.success_soft_bg,
                        p.success_text,
                    );
                }
                UpdateState::Available(info) => {
                    ui.label(
                        RichText::new(text!(
                            language,
                            NewVersion,
                            info.version,
                            env!("CARGO_PKG_VERSION")
                        ))
                        .size(14.5)
                        .strong()
                        .color(p.accent_text),
                    );
                    if !info.notes.is_empty() {
                        ui.add_space(8.0);
                        inset_plate(p).show(ui, |ui| {
                            egui::ScrollArea::vertical()
                                .max_height(160.0)
                                .id_salt("release_notes")
                                .show(ui, |ui| {
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(&info.notes)
                                                .size(12.0)
                                                .color(p.text_secondary),
                                        )
                                        .wrap(),
                                    );
                                });
                        });
                    }
                    ui.add_space(12.0);
                    ui.horizontal_wrapped(|ui| {
                        if info.installer.is_some()
                            && primary_button(
                                ui,
                                p,
                                Some(Icon::Download),
                                text!(language, DownloadUpdate),
                                Vec2::new(146.0, 36.0),
                            )
                            .clicked()
                        {
                            spawn_download_update(
                                info.clone(),
                                Arc::clone(&self.update_state),
                                ctx.clone(),
                                self.config.proxy_mode == ProxyMode::System,
                            );
                        }
                        if icon_pill_button(
                            ui,
                            p,
                            Icon::ExternalLink,
                            text!(language, OpenInBrowser),
                            false,
                        )
                        .clicked()
                        {
                            let _ = open_url(&info.html_url);
                        }
                    });
                }
                UpdateState::Downloading {
                    info,
                    downloaded,
                    total,
                } => {
                    let dl_mb = downloaded as f64 / (1024.0 * 1024.0);
                    if total == 0 {
                        ui.label(
                            RichText::new(text!(
                                language,
                                DownloadingUpdateUnknown,
                                info.version,
                                dl_mb
                            ))
                            .size(13.0)
                            .color(p.text_primary),
                        );
                        ui.add_space(8.0);
                        ui.add(
                            egui::ProgressBar::new(0.0)
                                .animate(true)
                                .desired_height(8.0)
                                .fill(p.accent),
                        );
                    } else {
                        let frac = (downloaded as f32 / total as f32).clamp(0.0, 1.0);
                        ui.label(
                            RichText::new(text!(
                                language,
                                DownloadingUpdate,
                                info.version,
                                dl_mb,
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
                }
                UpdateState::ReadyToInstall { info, msi_path } => {
                    status_pill(
                        ui,
                        p.success,
                        &text!(language, UpdateReady, info.version),
                        p.success_soft_bg,
                        p.success_text,
                    );
                    ui.add_space(12.0);
                    if primary_button(
                        ui,
                        p,
                        Some(Icon::Check),
                        text!(language, InstallAndRestart),
                        Vec2::new(172.0, 38.0),
                    )
                    .clicked()
                    {
                        install_update = info.installer.map(|installer| (msi_path, installer));
                    }
                }
                UpdateState::Error(err) => {
                    ui.label(
                        RichText::new(err.message(language))
                            .size(13.0)
                            .color(p.danger_text),
                    );
                }
            }
            ui.add_space(8.0);
            hairline_divider(ui, p.hairline);
            ui.add_space(8.0);
            ui.horizontal_wrapped(|ui| {
                if icon_pill_button(
                    ui,
                    p,
                    Icon::ExternalLink,
                    text!(language, GitHubRepository),
                    false,
                )
                .clicked()
                {
                    let _ = open_url(GITHUB_REPO_URL);
                }
                if icon_pill_button(
                    ui,
                    p,
                    Icon::ExternalLink,
                    text!(language, ReleaseHistory),
                    false,
                )
                .clicked()
                {
                    let _ = open_url(GITHUB_RELEASES_PAGE);
                }
            });
        });

        if let Some((msi_path, installer)) = install_update {
            if !matches!(installer.verify(&msi_path), Ok(true)) {
                if let Ok(mut state) = self.update_state.lock() {
                    *state = UpdateState::Error(UpdateError::InstallerIntegrity);
                }
            } else if launch_msi_installer(&msi_path).is_ok() {
                self.request_full_exit(ctx);
            } else {
                self.show_error(text!(language, InstallerLaunchFailed));
            }
        }
    }
}
