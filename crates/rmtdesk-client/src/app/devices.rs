use super::*;

impl RmtDeskApp {
    pub(super) fn render_undo_removed_banner(&mut self, ui: &mut egui::Ui, p: Palette) -> bool {
        let language = self.config.language;
        let Some((_, ref dev, _)) = self.last_removed_device else {
            return false;
        };
        let grouped = DeviceId::parse_flexible(&dev.device_id)
            .map(DeviceId::to_grouped)
            .unwrap_or_else(|_| dev.device_id.clone());
        let mut undo_clicked = false;
        inset_plate(p).show(ui, |ui| {
            ui.set_width((ui.available_width()).max(120.0));
            ui.horizontal_wrapped(|ui| {
                draw_icon(ui, Icon::Info, 14.0, p.accent_text);
                ui.label(
                    RichText::new(format!("{} · {grouped}", text!(language, DeviceRemoved)))
                        .size(12.5)
                        .color(p.text_secondary),
                );
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if secondary_button(ui, p, text!(language, Undo), 26.0).clicked() {
                        undo_clicked = true;
                    }
                });
            });
        });
        if undo_clicked {
            self.undo_remove_device();
        }
        true
    }

    pub(super) fn render_devices_tab(&mut self, ui: &mut egui::Ui, p: Palette) {
        let language = self.config.language;
        if self.render_undo_removed_banner(ui, p) {
            ui.add_space(10.0);
        }
        if self.config.recent_devices.is_empty() {
            surface_card(p).show(ui, |ui| {
                ui.set_width((ui.available_width()).max(120.0));
                ui.vertical_centered(|ui| {
                    ui.add_space(24.0);
                    let (emblem, _) = ui.allocate_exact_size(Vec2::splat(64.0), Sense::hover());
                    ui.painter()
                        .circle_filled(emblem.center(), 30.0, p.accent_soft_bg);
                    ui.painter().circle_stroke(
                        emblem.center(),
                        30.0,
                        Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(59, 130, 246, 54)),
                    );
                    paint_icon(
                        ui.painter(),
                        emblem.shrink(18.0),
                        Icon::Devices,
                        p.accent_text,
                    );
                    ui.add_space(12.0);
                    ui.label(
                        RichText::new(text!(language, EmptyDevices))
                            .size(14.5)
                            .strong()
                            .color(p.text_primary),
                    );
                    ui.add_space(4.0);
                    ui.label(
                        RichText::new(text!(language, EmptyDevicesHelp))
                            .size(12.0)
                            .color(p.text_muted),
                    );
                    ui.add_space(22.0);
                });
            });
            return;
        }

        let mut remove_id: Option<String> = None;
        let mut fill_device: Option<SavedDevice> = None;
        let mut changed = false;
        let mut pin_toggled = false;

        let clear_action = (!self.device_search.is_empty())
            .then_some(InputAction::Labeled(Icon::Close, text!(language, Clear)));
        let (search_resp, clear_search) = styled_input_with_action(
            ui,
            p,
            StyledInput {
                id: "devices_search_input",
                value: &mut self.device_search,
                hint: text!(language, DeviceSearchHint),
                password: false,
                monospace: false,
                font_size: 13.5,
                height: 36.0,
            },
            clear_action,
        );
        if search_resp.changed() {
            clamp_chars(&mut self.device_search, 64);
        }
        if clear_search
            || (search_resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Escape)))
        {
            self.device_search.clear();
        }
        ui.add_space(8.0);

        let query = self.device_search.trim().to_ascii_lowercase();
        let query_digits: String = query.chars().filter(|c| c.is_ascii_digit()).collect();
        let mut shown_count = 0usize;

        for dev in &mut self.config.recent_devices {
            if !query.is_empty() {
                let alias_match = dev.alias.to_lowercase().contains(&query);
                let os_match = dev.os.label().to_ascii_lowercase().contains(&query);
                let id_digits: String = dev
                    .device_id
                    .chars()
                    .filter(|c| c.is_ascii_digit())
                    .collect();
                let id_match = (!query_digits.is_empty() && id_digits.contains(&query_digits))
                    || dev.device_id.to_ascii_lowercase().contains(&query);
                if !(alias_match || os_match || id_match) {
                    continue;
                }
            }
            shown_count += 1;
            surface_card(p)
                .inner_margin(Margin::symmetric(16.0, 12.0))
                .show(ui, |ui| {
                    let compact = ui.available_width() < 560.0;
                    let grouped = DeviceId::parse_flexible(&dev.device_id)
                        .map(DeviceId::to_grouped)
                        .unwrap_or_else(|_| dev.device_id.clone());
                    let os_name = dev.os.label();
                    let identity = |ui: &mut egui::Ui| {
                        ui.label(
                            RichText::new(&grouped)
                                .monospace()
                                .strong()
                                .size(15.0)
                                .color(p.text_primary),
                        );
                        status_pill(ui, p.accent, os_name, p.track_bg, p.text_muted);
                    };
                    if compact {
                        ui.horizontal(identity);
                    }
                    ui.horizontal(|ui| {
                        let pin_icon = if dev.pinned {
                            Icon::StarFilled
                        } else {
                            Icon::Star
                        };
                        if icon_pill_button(ui, p, pin_icon, "", dev.pinned)
                            .on_hover_text(if dev.pinned {
                                text!(language, Unpin)
                            } else {
                                text!(language, Pin)
                            })
                            .clicked()
                        {
                            dev.pinned = !dev.pinned;
                            pin_toggled = true;
                            changed = true;
                        }
                        let alias_resp = compact_input(
                            ui,
                            p,
                            ("dev_alias", &dev.device_id),
                            &mut dev.alias,
                            text!(language, DeviceAlias),
                            if compact { 126.0 } else { 148.0 },
                            false,
                        );
                        if alias_resp.changed() {
                            clamp_chars(&mut dev.alias, 40);
                        }
                        if alias_resp.lost_focus() {
                            changed = true;
                        }
                        if !compact {
                            identity(ui);
                        }

                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if secondary_button(ui, p, text!(language, Delete), 32.0).clicked() {
                                remove_id = Some(dev.device_id.clone());
                            }
                            if primary_button(
                                ui,
                                p,
                                Some(Icon::ArrowRight),
                                text!(language, Connect),
                                Vec2::new(78.0, 32.0),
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

        if shown_count == 0 {
            surface_card(p).show(ui, |ui| {
                ui.horizontal(|ui| {
                    draw_icon(ui, Icon::Search, 16.0, p.text_muted);
                    ui.label(
                        RichText::new(text!(language, NoMatchingDevices))
                            .size(13.0)
                            .color(p.text_muted),
                    );
                });
            });
        }

        if pin_toggled {
            self.config.sort_recent_devices();
        }
        if changed {
            self.persist_config();
        }
        if let Some(id) = remove_id {
            self.remove_recent_device_with_undo(&id);
        }
        if let Some(dev) = fill_device {
            self.select_recent_device(&dev);
            self.nav_tab = NavTab::Remote;
        }
    }
}
