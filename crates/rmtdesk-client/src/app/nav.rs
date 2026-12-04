use super::session_ui::{connection_error, session_heading, session_modal};
use super::*;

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

    pub(super) fn render_compact_top_nav(&mut self, ctx: &egui::Context, p: Palette) {
        let frame = Frame::none()
            .fill(p.rail_bg)
            .stroke(Stroke::new(1.0_f32, p.rail_border))
            .inner_margin(Margin::symmetric(14.0, 5.0));
        egui::TopBottomPanel::top("compact_top_nav")
            .frame(frame)
            .show(ctx, |ui| {
                if self.close_confirm_open || self.pending_consent.is_some() {
                    ui.disable();
                }
                ui.horizontal_wrapped(|ui| {
                    self.render_nav_brand(ui, p, 16.0);
                    for (tab, icon, label) in [
                        (
                            NavTab::Remote,
                            Icon::Remote,
                            text!(self.config.language, RemoteAccess),
                        ),
                        (
                            NavTab::Devices,
                            Icon::Devices,
                            text!(self.config.language, MyDevices),
                        ),
                    ] {
                        if ui
                            .add_enabled_ui(self.viewer.is_none(), |ui| {
                                icon_pill_button(ui, p, icon, label, self.nav_tab == tab)
                            })
                            .inner
                            .clicked()
                        {
                            self.nav_tab = tab;
                        }
                    }
                });
            });
        egui::TopBottomPanel::bottom("compact_bottom_nav")
            .frame(frame)
            .show(ctx, |ui| {
                if self.close_confirm_open || self.pending_consent.is_some() {
                    ui.disable();
                }
                ui.add_enabled_ui(self.viewer.is_none(), |ui| {
                    ui.horizontal(|ui| self.render_secondary_nav(ui, p, false));
                });
            });
    }

    pub(super) fn render_nav_rail(&mut self, ctx: &egui::Context, p: Palette) {
        egui::SidePanel::left("nav_rail")
            .resizable(false)
            .exact_width(196.0)
            .frame(
                Frame::none()
                    .fill(p.rail_bg)
                    .stroke(Stroke::new(1.0_f32, p.rail_border))
                    .inner_margin(Margin::symmetric(14.0, 20.0)),
            )
            .show(ctx, |ui| {
                if self.close_confirm_open || self.pending_consent.is_some() {
                    ui.disable();
                }
                self.render_nav_brand(ui, p, 19.0);
                ui.add_space(18.0);
                for (tab, icon, label) in [
                    (
                        NavTab::Remote,
                        Icon::Remote,
                        text!(self.config.language, RemoteAccess),
                    ),
                    (
                        NavTab::Devices,
                        Icon::Devices,
                        text!(self.config.language, MyDevices),
                    ),
                ] {
                    if ui
                        .add_enabled_ui(self.viewer.is_none(), |ui| {
                            nav_item_button(ui, p, icon, label, self.nav_tab == tab, false, 168.0)
                        })
                        .inner
                        .clicked()
                    {
                        self.nav_tab = tab;
                    }
                }
                let bounds = ui.max_rect();
                let footer_height = 41.0 + ui.spacing().item_spacing.y;
                let footer = egui::Rect::from_min_max(
                    egui::pos2(bounds.left(), bounds.bottom() - footer_height),
                    bounds.right_bottom(),
                );
                ui.scope_builder(
                    egui::UiBuilder::new()
                        .max_rect(footer)
                        .layout(Layout::top_down(Align::LEFT)),
                    |ui| {
                        hairline_divider(ui, p.hairline);
                        ui.add_enabled_ui(self.viewer.is_none(), |ui| {
                            self.render_secondary_nav(ui, p, true);
                        });
                    },
                );
            });
    }

    pub(super) fn render_nav_brand(&self, ui: &mut egui::Ui, p: Palette, name_size: f32) {
        let (dot, status, pill_bg, pill_fg) = self.signaling_badge_info(p);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            ui.label(
                RichText::new("RMTDesk")
                    .size(name_size)
                    .strong()
                    .color(p.text_primary),
            );
            status_pill(ui, dot, status, pill_bg, pill_fg);
        });
    }

    pub(super) fn render_secondary_nav(&mut self, ui: &mut egui::Ui, p: Palette, rail: bool) {
        let selected = self.nav_tab == NavTab::Settings;
        let has_update = self.has_pending_update();
        let response = if rail {
            nav_item_button(
                ui,
                p,
                Icon::Settings,
                text!(self.config.language, Settings),
                selected,
                has_update,
                168.0,
            )
        } else {
            let label = if has_update {
                text!(self.config.language, SettingsUpdate)
            } else {
                text!(self.config.language, Settings)
            };
            icon_pill_button(ui, p, Icon::Settings, label, selected)
        };
        if response.clicked() {
            self.nav_tab = NavTab::Settings;
        }
    }

    pub(super) fn render_main_header(&mut self, ui: &mut egui::Ui, p: Palette) {
        let language = self.config.language;
        let title = match self.nav_tab {
            NavTab::Remote => text!(language, RemoteAccess),
            NavTab::Devices => text!(language, MyDevices),
            NavTab::Settings => text!(language, Settings),
        };
        let compact = ui.ctx().screen_rect().height() < 500.0;
        ui.allocate_ui_with_layout(
            Vec2::new(ui.available_width(), 32.0),
            Layout::right_to_left(Align::Center),
            |ui| {
                if self.nav_tab == NavTab::Remote {
                    self.render_service_button(ui, p);
                }
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    ui.label(
                        RichText::new(title)
                            .size(if compact { 22.0 } else { 26.0 })
                            .strong()
                            .color(p.text_primary),
                    );
                });
            },
        );
        if let Some(notice) = self
            .notice
            .as_ref()
            .filter(|notice| Instant::now() < notice.expires_at)
        {
            connection_error(ui, p, &peer_notice(language, &notice.message));
        }
        ui.add_space(if compact { 5.0 } else { 9.0 });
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
