use super::session_ui::{connection_error, session_heading, session_modal};
use super::*;
use crate::theme::{shell_glass, CONTROL, MD, SM, TITLE_TEXT, TOOLBAR, XS};

impl RmtDeskApp {
    pub(super) fn signaling_badge_info(
        &self,
        p: Palette,
    ) -> (Color32, &'static str, Color32, Color32) {
        let language = self.config.language;
        match self.signaling.status() {
            SignalingStatus::Online { .. } => (
                p.success,
                text!(language, Online),
                p.success_soft_bg,
                p.success_text,
            ),
            SignalingStatus::Connecting => (
                p.warning,
                text!(language, Connecting),
                p.warning_soft_bg,
                p.warning_text,
            ),
            SignalingStatus::Reconnecting(_) => (
                p.warning,
                text!(language, Reconnecting),
                p.warning_soft_bg,
                p.warning_text,
            ),
            SignalingStatus::Disconnected => (
                p.text_muted,
                text!(language, Offline),
                p.track_bg,
                p.text_muted,
            ),
        }
    }

    pub(super) fn has_pending_update(&self) -> bool {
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

    pub(super) fn handle_workspace_shortcuts(&mut self, ctx: &egui::Context) {
        if self.viewer.is_some()
            || self.close_confirm_open
            || self.pending_consent.is_some()
            || self.editing_device.is_some()
        {
            return;
        }
        if ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::K)) {
            self.nav_tab = NavTab::Remote;
            self.focus_quick_connect = true;
            self.connection_form.focus_code = false;
        }
    }

    pub(super) fn render_workspace_bar(&mut self, ctx: &egui::Context, p: Palette) {
        let language = self.config.language;
        let narrow = ctx.screen_rect().width() < 720.0;
        egui::TopBottomPanel::top("workspace_toolbar")
            .exact_height(TOOLBAR)
            .frame(shell_glass(p).inner_margin(Margin::symmetric(MD, 0.0)))
            .show(ctx, |ui| {
                if self.close_confirm_open
                    || self.pending_consent.is_some()
                    || self.editing_device.is_some()
                {
                    ui.disable();
                }
                let border = ui.max_rect();
                ui.painter().hline(
                    border.x_range(),
                    border.bottom() - 0.5,
                    Stroke::new(1.0_f32, p.rail_border),
                );
                ui.allocate_ui_with_layout(
                    Vec2::new(ui.available_width(), TOOLBAR),
                    Layout::left_to_right(Align::Center),
                    |ui| {
                        if !narrow {
                            let tip = text!(language, ToggleSidebar);
                            let response =
                                icon_pill_button(ui, p, Icon::Sidebar, "", self.rail_collapsed)
                                    .on_hover_text(tip);
                            response.widget_info(|| {
                                egui::WidgetInfo::labeled(
                                    egui::WidgetType::Button,
                                    ui.is_enabled(),
                                    tip,
                                )
                            });
                            if response.clicked() {
                                self.rail_collapsed = !self.rail_collapsed;
                            }
                            ui.add_space(XS);
                        }
                        ui.label(
                            RichText::new("RMTDesk")
                                .size(TITLE_TEXT)
                                .strong()
                                .color(p.text_primary),
                        );
                        let (dot, status, bg, fg) = self.signaling_badge_info(p);
                        status_pill(ui, dot, status, bg, fg);
                    },
                );
            });
    }

    fn workspace_tabs(&self) -> [(NavTab, Icon, &'static str); 3] {
        let language = self.config.language;
        [
            (NavTab::Remote, Icon::Remote, text!(language, RemoteAccess)),
            (NavTab::Devices, Icon::Devices, text!(language, MyDevices)),
            (NavTab::Settings, Icon::Settings, text!(language, Settings)),
        ]
    }

    pub(super) fn render_workspace_nav(&mut self, ctx: &egui::Context, p: Palette) {
        let inactive = self.viewer.is_some()
            || self.close_confirm_open
            || self.pending_consent.is_some()
            || self.editing_device.is_some();
        let tabs = self.workspace_tabs();
        let has_update = self.has_pending_update();
        let language = self.config.language;
        if ctx.screen_rect().width() < 720.0 {
            egui::TopBottomPanel::top("workspace_compact_nav")
                .frame(shell_glass(p).inner_margin(Margin::symmetric(MD, XS)))
                .show(ctx, |ui| {
                    let icon_only = ui.available_width() < 324.0;
                    ui.add_enabled_ui(!inactive, |ui| {
                        ui.horizontal_wrapped(|ui| {
                            for (tab, icon, label) in tabs {
                                let label = if tab == NavTab::Settings && has_update {
                                    text!(language, SettingsUpdate)
                                } else {
                                    label
                                };
                                let response = icon_pill_button(
                                    ui,
                                    p,
                                    icon,
                                    if icon_only { "" } else { label },
                                    self.nav_tab == tab,
                                );
                                if icon_only {
                                    response.widget_info(|| {
                                        egui::WidgetInfo::labeled(
                                            egui::WidgetType::Button,
                                            ui.is_enabled(),
                                            label,
                                        )
                                    });
                                }
                                if response.on_hover_text(label).clicked() {
                                    self.nav_tab = tab;
                                }
                            }
                        });
                    });
                });
            return;
        }

        let collapsed = self.rail_collapsed;
        let frame = shell_glass(p).inner_margin(Margin::symmetric(SM, SM));
        if collapsed {
            egui::SidePanel::left("workspace_rail_collapsed")
                .exact_width(52.0)
                .frame(frame)
        } else {
            egui::SidePanel::left("workspace_rail")
                .default_width(204.0)
                .width_range(188.0..=236.0)
                .resizable(true)
                .frame(frame)
        }
        .show(ctx, |ui| {
            if inactive {
                ui.disable();
            }
            ui.set_min_width(ui.available_width());
            let nav = |ui: &mut egui::Ui, tab, icon, label, selected| {
                if collapsed {
                    let response = icon_pill_button(ui, p, icon, "", selected).on_hover_text(label);
                    response.widget_info(|| {
                        egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), label)
                    });
                    if has_update && tab == NavTab::Settings {
                        ui.painter().circle_filled(
                            response.rect.right_top() + Vec2::new(-5.0, 5.0),
                            2.5,
                            p.accent_text,
                        );
                    }
                    response.clicked()
                } else {
                    nav_item_button(
                        ui,
                        p,
                        icon,
                        label,
                        selected,
                        has_update && tab == NavTab::Settings,
                        ui.available_width(),
                    )
                    .clicked()
                }
            };
            for (tab, icon, label) in tabs.into_iter().take(2) {
                if nav(ui, tab, icon, label, self.nav_tab == tab) {
                    self.nav_tab = tab;
                }
            }

            if !collapsed && !self.config.recent_devices.is_empty() && ui.available_height() > 140.0
            {
                ui.add_space(SM);
                hairline_divider(ui, p.hairline);
                self.render_sidebar_devices(ui, p);
            }

            ui.with_layout(Layout::bottom_up(Align::LEFT), |ui| {
                let (tab, icon, label) = tabs[2];
                if nav(ui, tab, icon, label, self.nav_tab == tab) {
                    self.nav_tab = tab;
                }
                hairline_divider(ui, p.hairline);
            });
        });
    }

    pub(super) fn render_main_header(&self, ui: &mut egui::Ui, p: Palette) {
        // The compact navigation already names the connection page. Keep the
        // connect button visible at the minimum supported window height.
        if self.nav_tab != NavTab::Remote || ui.ctx().screen_rect().height() >= 425.0 {
            let language = self.config.language;
            let title = match self.nav_tab {
                NavTab::Remote => text!(language, RemoteAccess),
                NavTab::Devices => text!(language, MyDevices),
                NavTab::Settings => text!(language, Settings),
            };
            ui.allocate_ui_with_layout(
                Vec2::new(ui.available_width(), CONTROL),
                Layout::left_to_right(Align::Center),
                |ui| {
                    ui.label(
                        RichText::new(title)
                            .size(TITLE_TEXT)
                            .strong()
                            .color(p.text_primary),
                    );
                },
            );
        }
        if let Some(notice) = self
            .notice
            .as_ref()
            .filter(|notice| Instant::now() < notice.expires_at)
        {
            let message = peer_notice(self.config.language, &notice.message);
            connection_error(ui, p, &message);
        }
        ui.add_space(XS);
    }

    pub(super) fn render_close_confirm_modal(&mut self, ctx: &egui::Context, p: Palette) {
        if !self.close_confirm_open {
            return;
        }
        if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) {
            self.close_confirm_open = false;
            return;
        }
        let language = self.config.language;
        let viewer = self.viewer.is_some();
        let detail = (!viewer).then(|| text!(language, HostSessionActive));
        let end_label = if viewer {
            text!(language, DisconnectAndReturn)
        } else {
            text!(language, DisconnectAndQuit)
        };

        session_modal(ctx, "session_close_confirm", p, |ui| {
            session_heading(
                ui,
                p,
                Icon::Remote,
                text!(language, SessionEndQuestion),
                detail,
            );
            ui.add_space(10.0);
            hairline_divider(ui, p.hairline);
            ui.add_space(4.0);
            ui.allocate_ui_with_layout(
                Vec2::new(ui.available_width(), 34.0),
                Layout::right_to_left(Align::Center),
                |ui| {
                    if danger_button(ui, p, end_label, 34.0).clicked() {
                        if viewer {
                            self.disconnect_viewer_now(ctx);
                        } else {
                            self.request_full_exit(ctx);
                        }
                    }
                    if secondary_button(ui, p, text!(language, SessionContinue), 34.0).clicked() {
                        self.close_confirm_open = false;
                    }
                },
            );
            if viewer {
                let hide = self.config.close_to_tray && self.tray.is_some();
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let label = if hide {
                        text!(language, DisconnectAndHide)
                    } else {
                        text!(language, DisconnectAndQuit)
                    };
                    if ui.link(RichText::new(label).size(12.0)).clicked() {
                        if hide {
                            self.disconnect_viewer_now(ctx);
                            let _ = window_set_visible(MAIN_WIN_TITLE, false);
                        } else {
                            self.request_full_exit(ctx);
                        }
                    }
                });
            }
        });
    }
}
