use super::session_ui::{session_heading, session_modal};
use super::*;
use crate::theme::{
    focus_ring, segmented_tabs, BODY_TEXT, CONTROL, FIELD, ICON, MD, RADIUS, ROW, SM, SMALL_TEXT,
    XS,
};

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum DeviceOrder {
    #[default]
    Recent,
    Alias,
    Id,
}

impl DeviceOrder {
    fn label(self, language: Language) -> &'static str {
        match self {
            Self::Recent => text!(language, DeviceByRecent),
            Self::Alias => text!(language, DeviceByAlias),
            Self::Id => text!(language, DeviceById),
        }
    }
}

enum DeviceAction {
    Connect,
    Rename,
    Pin,
    Delete,
}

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
            ui.add_space(XS);
        }
        if self.config.recent_devices.len() > 1 {
            ui.allocate_ui_with_layout(
                Vec2::new(ui.available_width(), ROW),
                Layout::right_to_left(Align::Center),
                |ui| {
                    egui::ComboBox::from_id_salt("device_order")
                        .selected_text(self.device_order.label(language))
                        .width(98.0)
                        .show_ui(ui, |ui| {
                            for order in [DeviceOrder::Recent, DeviceOrder::Alias, DeviceOrder::Id]
                            {
                                ui.selectable_value(
                                    &mut self.device_order,
                                    order,
                                    order.label(language),
                                );
                            }
                        })
                        .response
                        .on_hover_text(text!(language, DeviceOrder));
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        segmented_tabs(
                            ui,
                            p,
                            &mut self.favorites_only,
                            &[
                                (false, text!(language, AllDevices)),
                                (true, text!(language, Favorites)),
                            ],
                        );
                    });
                },
            );
            ui.add_space(XS);
        } else {
            self.favorites_only = false;
        }

        let mut pending = None;
        let mut shown = false;
        surface_card(p)
            .inner_margin(Margin::same(XS))
            .show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                for (pinned, title) in [
                    (true, text!(language, Favorites)),
                    (false, text!(language, RecentConnections)),
                ] {
                    if self.favorites_only && !pinned {
                        continue;
                    }
                    let mut devices: Vec<_> = self
                        .config
                        .recent_devices
                        .iter()
                        .filter(|device| device.pinned == pinned)
                        .collect();
                    if devices.is_empty() {
                        continue;
                    }
                    match self.device_order {
                        DeviceOrder::Recent => devices
                            .sort_by_key(|device| std::cmp::Reverse(device.last_connected_unix)),
                        DeviceOrder::Alias => devices.sort_by_cached_key(|device| {
                            if device.alias.trim().is_empty() {
                                device.device_id.clone()
                            } else {
                                device.alias.to_lowercase()
                            }
                        }),
                        DeviceOrder::Id => devices.sort_by_key(|device| &device.device_id),
                    }
                    if shown {
                        ui.add_space(XS);
                    }
                    ui.horizontal(|ui| {
                        ui.add_space(SM);
                        ui.label(RichText::new(title).small().strong().color(p.text_muted));
                    });
                    for device in devices {
                        hairline_divider(ui, p.hairline);
                        if let Some(action) = device_row(ui, p, language, device) {
                            pending = Some((device.clone(), action));
                        }
                    }
                    shown = true;
                }
                if !shown {
                    let (icon, title, detail) = if self.config.recent_devices.is_empty() {
                        (
                            Icon::Devices,
                            text!(language, EmptyDevices),
                            Some(text!(language, EmptyDevicesHelp)),
                        )
                    } else {
                        (Icon::Star, text!(language, NoFavorites), None)
                    };
                    Frame::none().inner_margin(Margin::same(MD)).show(ui, |ui| {
                        card_header(ui, p, icon, title, detail);
                    });
                }
            });

        if let Some((device, action)) = pending {
            match action {
                DeviceAction::Connect => self.open_device(&device),
                DeviceAction::Rename => {
                    self.editing_device = Some(DeviceAliasEdit {
                        device_id: device.device_id,
                        name: device.alias,
                        focus: true,
                    });
                }
                DeviceAction::Pin => {
                    if let Some(saved) = self
                        .config
                        .recent_devices
                        .iter_mut()
                        .find(|saved| saved.device_id == device.device_id)
                    {
                        saved.pinned = !saved.pinned;
                        self.config.sort_recent_devices();
                        self.persist_config();
                    }
                }
                DeviceAction::Delete => self.remove_recent_device_with_undo(&device.device_id),
            }
        }
    }

    fn open_device(&mut self, device: &SavedDevice) {
        self.select_recent_device(device);
        self.nav_tab = NavTab::Remote;
    }

    pub(super) fn render_sidebar_devices(&mut self, ui: &mut egui::Ui, p: Palette) {
        let language = self.config.language;
        let mut pending = None;
        for (pinned, title, icon) in [
            (true, text!(language, Favorites), Icon::Star),
            (false, text!(language, RecentConnections), Icon::Monitor),
        ] {
            let mut devices = self
                .config
                .recent_devices
                .iter()
                .filter(|d| d.pinned == pinned)
                .take(2)
                .peekable();
            if devices.peek().is_none() || ui.available_height() < 112.0 {
                continue;
            }
            ui.add_space(SM);
            ui.horizontal(|ui| {
                ui.add_space(SM);
                ui.label(RichText::new(title).small().strong().color(p.text_muted));
            });
            for device in devices {
                if ui.available_height() < 82.0 {
                    break;
                }
                let id = grouped_id(device);
                let title = if device.alias.trim().is_empty() {
                    id.as_str()
                } else {
                    &device.alias
                };
                let width = ui.available_width();
                let selected = DeviceId::parse_flexible(&self.connection_form.id)
                    .ok()
                    .is_some_and(|current| {
                        DeviceId::parse_flexible(&device.device_id).ok() == Some(current)
                    })
                    && self.nav_tab == NavTab::Remote;
                let response =
                    device_name_button(ui, p, icon, title, Vec2::new(width, CONTROL), selected);
                if response.on_hover_text(format!("{title} · {id}")).clicked() {
                    pending = Some(device.clone());
                }
            }
        }
        if let Some(device) = pending {
            self.open_device(&device);
        }
    }

    pub(super) fn render_device_alias_editor(&mut self, ctx: &egui::Context, p: Palette) {
        let Some(mut editor) = self.editing_device.take() else {
            return;
        };
        let language = self.config.language;
        let mut save = false;
        let mut cancel = ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape));
        session_modal(ctx, "saved_device_alias", p, |ui| {
            session_heading(ui, p, Icon::Edit, text!(language, RenameDevice), None);
            ui.add_space(XS);
            let (input, _) = styled_input_with_action(
                ui,
                p,
                StyledInput {
                    id: "saved_device_name",
                    value: &mut editor.name,
                    hint: text!(language, DeviceAlias),
                    password: false,
                    monospace: false,
                    font_size: BODY_TEXT,
                    height: FIELD,
                },
                None,
            );
            if std::mem::take(&mut editor.focus) {
                input.request_focus();
            }
            if input.changed() {
                clamp_chars(&mut editor.name, 40);
            }
            save |= input.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            ui.add_space(XS);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                save |=
                    primary_button(ui, p, None, text!(language, Save), Vec2::new(64.0, CONTROL))
                        .clicked();
                cancel |= secondary_button(ui, p, text!(language, Cancel), CONTROL).clicked();
            });
        });
        if cancel {
            return;
        }
        if save {
            if let Some(device) = self
                .config
                .recent_devices
                .iter_mut()
                .find(|dev| dev.device_id == editor.device_id)
            {
                device.alias = editor.name.trim().to_owned();
                self.persist_config();
            }
        } else {
            self.editing_device = Some(editor);
        }
    }
}

fn grouped_id(device: &SavedDevice) -> String {
    DeviceId::parse_flexible(&device.device_id)
        .map(DeviceId::to_grouped)
        .unwrap_or_else(|_| device.device_id.clone())
}

fn device_menu(
    ui: &mut egui::Ui,
    language: Language,
    pinned: bool,
    action: &mut Option<DeviceAction>,
) {
    let pin = if pinned {
        text!(language, Unpin)
    } else {
        text!(language, Pin)
    };
    for (label, event) in [
        (text!(language, Connect), DeviceAction::Connect),
        (text!(language, RenameDevice), DeviceAction::Rename),
        (pin, DeviceAction::Pin),
        (text!(language, Delete), DeviceAction::Delete),
    ] {
        if ui.button(label).clicked() {
            *action = Some(event);
            ui.close_menu();
        }
    }
}

fn device_row(
    ui: &mut egui::Ui,
    p: Palette,
    language: Language,
    device: &SavedDevice,
) -> Option<DeviceAction> {
    let id = grouped_id(device);
    let title = if device.alias.trim().is_empty() {
        id.as_str()
    } else {
        &device.alias
    };
    let mut action = None;
    ui.push_id(&device.device_id, |ui| {
        ui.allocate_ui_with_layout(
            Vec2::new(ui.available_width(), ROW),
            Layout::right_to_left(Align::Center),
            |ui| {
                ui.add_space(XS);
                let icon_rect = Vec2::splat(CONTROL);
                let more = ui
                    .allocate_ui_with_layout(
                        icon_rect,
                        Layout::left_to_right(Align::Center),
                        |ui| {
                            let response = icon_pill_button(ui, p, Icon::More, "", false)
                                .on_hover_text(text!(language, MoreActions));
                            response.widget_info(|| {
                                egui::WidgetInfo::labeled(
                                    egui::WidgetType::Button,
                                    ui.is_enabled(),
                                    text!(language, MoreActions),
                                )
                            });
                            response
                        },
                    )
                    .inner;
                egui::popup_below_widget(
                    ui,
                    more.id,
                    &more,
                    egui::PopupCloseBehavior::CloseOnClickOutside,
                    |ui| {
                        ui.set_min_width(140.0);
                        device_menu(ui, language, device.pinned, &mut action);
                        if action.is_some() {
                            ui.memory_mut(|m| m.close_popup());
                        }
                    },
                );
                if more.clicked() {
                    ui.memory_mut(|m| m.toggle_popup(more.id));
                }
                let connect = icon_pill_button(ui, p, Icon::ArrowRight, "", false)
                    .on_hover_text(text!(language, ConnectDeviceHint));
                connect.widget_info(|| {
                    egui::WidgetInfo::labeled(
                        egui::WidgetType::Button,
                        ui.is_enabled(),
                        text!(language, Connect),
                    )
                });
                if connect.clicked() {
                    action = Some(DeviceAction::Connect);
                }

                let space = ui.available_width();
                if space >= 580.0 {
                    ui.allocate_ui_with_layout(
                        Vec2::new(86.0, ROW),
                        Layout::left_to_right(Align::Center),
                        |ui| {
                            ui.label(
                                RichText::new(text!(language, StatusUnknownShort))
                                    .size(SMALL_TEXT)
                                    .color(p.text_muted),
                            )
                            .on_hover_text(text!(language, HostUnknown));
                        },
                    );
                }
                ui.allocate_ui_with_layout(
                    Vec2::new(62.0, ROW),
                    Layout::left_to_right(Align::Center),
                    |ui| {
                        ui.add(
                            egui::Label::new(
                                RichText::new(device.os.label())
                                    .size(SMALL_TEXT)
                                    .color(p.text_muted),
                            )
                            .truncate(),
                        );
                    },
                );
                if space >= 350.0 && title != id {
                    ui.allocate_ui_with_layout(
                        Vec2::new(104.0, ROW),
                        Layout::left_to_right(Align::Center),
                        |ui| {
                            ui.label(
                                RichText::new(&id)
                                    .monospace()
                                    .size(SMALL_TEXT)
                                    .color(p.text_secondary),
                            );
                        },
                    );
                }

                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    let ico = if device.pinned {
                        Icon::StarFilled
                    } else {
                        Icon::Monitor
                    };
                    let width = ui.available_width();
                    let row_title = if space >= 350.0 || title == id {
                        title.to_owned()
                    } else {
                        format!("{title} · {id}")
                    };
                    let row =
                        device_name_button(ui, p, ico, &row_title, Vec2::new(width, ROW), false)
                            .on_hover_text(format!(
                                "{title} · {id}
{}",
                                text!(language, HostUnknown)
                            ));
                    let keyboard = row.has_focus()
                        && ui.input(|i| {
                            i.key_pressed(egui::Key::Enter) || i.key_pressed(egui::Key::Space)
                        });
                    if row.double_clicked() || keyboard {
                        action = Some(DeviceAction::Connect);
                    }
                    row.context_menu(|ui| device_menu(ui, language, device.pinned, &mut action));
                });
            },
        );
    });
    action
}

fn device_name_button(
    ui: &mut egui::Ui,
    p: Palette,
    icon: Icon,
    name: &str,
    size: Vec2,
    selected: bool,
) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    let fg = if selected {
        p.accent_text
    } else {
        p.text_primary
    };
    if selected || response.hovered() || response.is_pointer_button_down_on() {
        ui.painter().rect_filled(
            rect,
            Rounding::same(RADIUS),
            if selected {
                p.accent_soft_bg
            } else {
                p.hover_bg
            },
        );
    }
    paint_icon(
        ui.painter(),
        egui::Rect::from_center_size(
            egui::pos2(rect.left() + SM + ICON / 2.0, rect.center().y),
            Vec2::splat(ICON),
        ),
        icon,
        if selected || icon == Icon::StarFilled {
            p.accent_text
        } else {
            p.text_muted
        },
    );
    let left = rect.left() + SM * 2.0 + ICON;
    let text = egui::WidgetText::from(RichText::new(name).size(BODY_TEXT).color(fg).strong());
    let galley = text.into_galley(
        ui,
        Some(egui::TextWrapMode::Truncate),
        (rect.right() - left - XS).max(0.0),
        egui::FontSelection::Default,
    );
    ui.painter().galley(
        egui::pos2(left, rect.center().y - galley.size().y * 0.5),
        galley,
        fg,
    );
    focus_ring(ui, &response, rect, RADIUS, p);
    response.widget_info(|| {
        egui::WidgetInfo::selected(egui::WidgetType::Button, ui.is_enabled(), selected, name)
    });
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}
