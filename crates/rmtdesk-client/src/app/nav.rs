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
                        if icon_pill_button(ui, p, icon, label, self.nav_tab == tab).clicked() {
                            self.nav_tab = tab;
                        }
                    }
                });
            });
        egui::TopBottomPanel::bottom("compact_bottom_nav")
            .frame(frame)
            .show(ctx, |ui| {
                ui.horizontal(|ui| self.render_secondary_nav(ui, p, false));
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
                    if nav_item_button(ui, p, icon, label, self.nav_tab == tab, false, 168.0)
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
                        self.render_secondary_nav(ui, p, true);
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

    pub(super) fn render_main_header(&self, ui: &mut egui::Ui, p: Palette) {
        let language = self.config.language;
        let (title, subtitle) = match self.nav_tab {
            NavTab::Remote => (
                text!(language, RemoteAccess),
                Some(text!(language, HomeSubtitle)),
            ),
            NavTab::Devices => (
                text!(language, MyDevices),
                Some(text!(language, DeviceListSubtitle)),
            ),
            NavTab::Settings => (text!(language, Settings), None),
        };
        let notice = self
            .notice
            .as_ref()
            .filter(|notice| Instant::now() < notice.expires_at)
            .map(|notice| (peer_notice(language, &notice.message), notice.is_error));
        page_header(
            ui,
            p,
            title,
            subtitle,
            notice
                .as_ref()
                .map(|(message, error)| (message.as_ref(), *error)),
        );
    }

    pub(super) fn render_close_confirm_modal(&mut self, ctx: &egui::Context, p: Palette) {
        let language = self.config.language;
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
                ui.allocate_rect(ctx.screen_rect(), Sense::click());
            });

        egui::Window::new(text!(language, SessionInProgress))
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
            .order(egui::Order::Foreground)
            .show(ctx, |ui| {
                ui.set_min_width(330.0);
                if self.viewer.is_some() {
                    ui.label(
                        RichText::new(text!(language, SessionExitPrompt))
                            .size(13.5)
                            .color(p.text_primary),
                    );
                    ui.add_space(16.0);
                    ui.horizontal_wrapped(|ui| {
                        if self.config.close_to_tray
                            && primary_button(
                                ui,
                                p,
                                None,
                                text!(language, DisconnectAndHide),
                                Vec2::new(146.0, 34.0),
                            )
                            .clicked()
                        {
                            self.close_confirm_open = false;
                            self.disconnect_viewer_now(ctx, None);
                            let _ = window_set_visible(MAIN_WIN_TITLE, false);
                        }
                        if danger_button(ui, p, text!(language, DisconnectAndReturn), 34.0)
                            .clicked()
                        {
                            self.close_confirm_open = false;
                            self.disconnect_viewer_now(ctx, None);
                        }
                        if !self.config.close_to_tray
                            && danger_button(ui, p, text!(language, DisconnectAndQuit), 34.0)
                                .clicked()
                        {
                            self.request_full_exit(ctx);
                        }
                        if secondary_button(ui, p, text!(language, Cancel), 34.0).clicked() {
                            self.close_confirm_open = false;
                        }
                    });
                } else {
                    ui.label(
                        RichText::new(text!(language, HostSessionActive))
                            .size(13.5)
                            .color(p.text_primary),
                    );
                    ui.add_space(16.0);
                    ui.horizontal_wrapped(|ui| {
                        if danger_button(ui, p, text!(language, DisconnectAndQuit), 34.0)
                            .clicked()
                        {
                            self.request_full_exit(ctx);
                        }
                        if secondary_button(ui, p, text!(language, Cancel), 34.0).clicked() {
                            self.close_confirm_open = false;
                        }
                    });
                }
            });
    }
}
