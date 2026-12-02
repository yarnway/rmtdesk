use eframe::egui::{
    self, Align, Color32, FontData, FontDefinitions, FontFamily, Frame, Layout, Margin, Rect,
    Response, RichText, Rounding, Sense, Shadow, Stroke, TextEdit, TextStyle, Ui, Vec2,
};

/// Unified design tokens: Midnight Slate & Cobalt (Dark) / Porcelain Cloud & Sapphire (Light).
#[derive(Debug, Clone, Copy)]
pub struct Palette {
    pub dark: bool,
    pub canvas: Color32,
    pub rail_bg: Color32,
    pub rail_border: Color32,
    pub card_bg: Color32,
    pub card_border: Color32,
    pub card_elevated: Color32,
    pub plate_bg: Color32,
    pub plate_border: Color32,
    pub input_bg: Color32,
    pub input_border: Color32,
    pub input_hover: Color32,
    pub input_focus: Color32,
    pub accent: Color32,
    pub accent_hover: Color32,
    pub accent_soft_bg: Color32,
    pub accent_text: Color32,
    pub success: Color32,
    pub success_soft_bg: Color32,
    pub success_text: Color32,
    pub danger: Color32,
    pub warning: Color32,
    pub warning_soft_bg: Color32,
    pub warning_text: Color32,
    pub text_primary: Color32,
    pub text_secondary: Color32,
    pub text_muted: Color32,
    pub hairline: Color32,
    pub track_bg: Color32,
    pub btn_secondary_bg: Color32,
    pub btn_secondary_border: Color32,
}

impl Palette {
    pub fn for_mode(dark: bool) -> Self {
        if dark {
            Self {
                dark: true,
                canvas: Color32::from_rgb(11, 14, 20),
                rail_bg: Color32::from_rgb(16, 20, 29),
                rail_border: Color32::from_rgb(28, 35, 50),
                card_bg: Color32::from_rgb(21, 27, 38),
                card_border: Color32::from_rgb(35, 44, 63),
                card_elevated: Color32::from_rgb(26, 33, 47),
                plate_bg: Color32::from_rgb(15, 20, 31),
                plate_border: Color32::from_rgb(34, 45, 67),
                input_bg: Color32::from_rgb(13, 17, 26),
                input_border: Color32::from_rgb(39, 50, 72),
                input_hover: Color32::from_rgb(60, 78, 112),
                input_focus: Color32::from_rgb(59, 130, 246),
                accent: Color32::from_rgb(59, 130, 246),
                accent_hover: Color32::from_rgb(96, 165, 250),
                accent_soft_bg: Color32::from_rgba_unmultiplied(59, 130, 246, 34),
                accent_text: Color32::from_rgb(147, 197, 253),
                success: Color32::from_rgb(34, 197, 94),
                success_soft_bg: Color32::from_rgba_unmultiplied(34, 197, 94, 30),
                success_text: Color32::from_rgb(134, 239, 172),
                danger: Color32::from_rgb(225, 45, 66),
                warning: Color32::from_rgb(245, 158, 11),
                warning_soft_bg: Color32::from_rgba_unmultiplied(245, 158, 11, 32),
                warning_text: Color32::from_rgb(252, 211, 77),
                text_primary: Color32::from_rgb(243, 245, 249),
                text_secondary: Color32::from_rgb(176, 188, 208),
                text_muted: Color32::from_rgb(112, 126, 152),
                hairline: Color32::from_rgba_unmultiplied(148, 168, 204, 28),
                track_bg: Color32::from_rgb(14, 18, 28),
                btn_secondary_bg: Color32::from_rgb(28, 36, 51),
                btn_secondary_border: Color32::from_rgb(46, 58, 82),
            }
        } else {
            Self {
                dark: false,
                canvas: Color32::from_rgb(244, 246, 250),
                rail_bg: Color32::WHITE,
                rail_border: Color32::from_rgb(229, 234, 242),
                card_bg: Color32::WHITE,
                card_border: Color32::from_rgb(226, 232, 241),
                card_elevated: Color32::from_rgb(248, 250, 253),
                plate_bg: Color32::from_rgb(244, 248, 255),
                plate_border: Color32::from_rgb(218, 229, 247),
                input_bg: Color32::from_rgb(248, 250, 253),
                input_border: Color32::from_rgb(208, 217, 230),
                input_hover: Color32::from_rgb(152, 168, 192),
                input_focus: Color32::from_rgb(37, 99, 235),
                accent: Color32::from_rgb(37, 99, 235),
                accent_hover: Color32::from_rgb(59, 130, 246),
                accent_soft_bg: Color32::from_rgba_unmultiplied(37, 99, 235, 22),
                accent_text: Color32::from_rgb(29, 78, 216),
                success: Color32::from_rgb(22, 163, 74),
                success_soft_bg: Color32::from_rgba_unmultiplied(22, 163, 74, 22),
                success_text: Color32::from_rgb(21, 128, 61),
                danger: Color32::from_rgb(220, 38, 38),
                warning: Color32::from_rgb(217, 119, 6),
                warning_soft_bg: Color32::from_rgba_unmultiplied(217, 119, 6, 22),
                warning_text: Color32::from_rgb(180, 83, 9),
                text_primary: Color32::from_rgb(15, 23, 42),
                text_secondary: Color32::from_rgb(58, 72, 94),
                text_muted: Color32::from_rgb(106, 120, 144),
                hairline: Color32::from_rgba_unmultiplied(15, 23, 42, 20),
                track_bg: Color32::from_rgb(236, 240, 247),
                btn_secondary_bg: Color32::from_rgb(244, 247, 252),
                btn_secondary_border: Color32::from_rgb(212, 221, 234),
            }
        }
    }
}

/// Applies the unified Midnight Slate & Cobalt / Porcelain Cloud & Sapphire theme.
pub fn apply_theme(ctx: &egui::Context, dark: bool) {
    let p = Palette::for_mode(dark);
    let mut style = (*ctx.style()).clone();

    style.spacing.item_spacing = Vec2::new(8.0, 8.0);
    style.spacing.button_padding = Vec2::new(12.0, 6.0);
    style.spacing.combo_height = 240.0;
    style.spacing.scroll = egui::style::ScrollStyle {
        bar_width: 6.0,
        handle_min_length: 28.0,
        ..egui::style::ScrollStyle::thin()
    };

    let mut visuals = if dark {
        egui::Visuals::dark()
    } else {
        egui::Visuals::light()
    };

    visuals.panel_fill = p.canvas;
    visuals.window_fill = p.card_bg;
    visuals.extreme_bg_color = p.input_bg;
    visuals.faint_bg_color = p.card_elevated;
    visuals.override_text_color = Some(p.text_primary);
    visuals.selection.bg_fill = p.accent;
    visuals.selection.stroke = Stroke::new(1.0_f32, Color32::WHITE);

    visuals.window_rounding = Rounding::same(14.0);
    visuals.window_stroke = Stroke::new(1.0_f32, p.card_border);
    visuals.window_shadow = Shadow {
        offset: Vec2::new(0.0, 10.0),
        blur: 28.0,
        spread: 0.0,
        color: Color32::from_black_alpha(if dark { 115 } else { 26 }),
    };
    visuals.popup_shadow = Shadow {
        offset: Vec2::new(0.0, 6.0),
        blur: 18.0,
        spread: 0.0,
        color: Color32::from_black_alpha(if dark { 100 } else { 22 }),
    };

    visuals.widgets.noninteractive.bg_fill = p.card_bg;
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, p.hairline);
    visuals.widgets.noninteractive.rounding = Rounding::same(9.0);

    visuals.widgets.inactive.bg_fill = p.btn_secondary_bg;
    visuals.widgets.inactive.weak_bg_fill = p.btn_secondary_bg;
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, p.btn_secondary_border);
    visuals.widgets.inactive.rounding = Rounding::same(9.0);
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, p.text_secondary);

    visuals.widgets.hovered.bg_fill = if dark {
        Color32::from_rgb(36, 46, 66)
    } else {
        Color32::from_rgb(232, 239, 249)
    };
    visuals.widgets.hovered.weak_bg_fill = visuals.widgets.hovered.bg_fill;
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, p.input_hover);
    visuals.widgets.hovered.rounding = Rounding::same(9.0);
    visuals.widgets.hovered.fg_stroke = Stroke::new(1.2_f32, p.text_primary);

    visuals.widgets.active.bg_fill = p.accent;
    visuals.widgets.active.weak_bg_fill = p.accent;
    visuals.widgets.active.bg_stroke = Stroke::new(1.2_f32, p.accent_hover);
    visuals.widgets.active.rounding = Rounding::same(9.0);
    visuals.widgets.active.fg_stroke = Stroke::new(1.5_f32, Color32::WHITE);

    visuals.widgets.open.bg_fill = p.card_elevated;
    visuals.widgets.open.bg_stroke = Stroke::new(1.2_f32, p.input_focus);
    visuals.widgets.open.rounding = Rounding::same(9.0);

    style.visuals = visuals;
    ctx.set_style(style);
}

/// Loads crisp system CJK UI fonts paired with geometric monospace digits for Device IDs & telemetry.
pub fn install_fonts(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();

    let cjk_candidates: &[&str] = &[
        r"C:\Windows\Fonts\msyh.ttc",
        r"C:\Windows\Fonts\msyh.ttf",
        r"C:\Windows\Fonts\simhei.ttf",
        r"C:\Windows\Fonts\simsun.ttc",
        "/System/Library/Fonts/PingFang.ttc",
        "/System/Library/Fonts/STHeiti Light.ttc",
    ];
    for path in cjk_candidates {
        if let Ok(bytes) = std::fs::read(path) {
            fonts
                .font_data
                .insert("system_cjk".to_owned(), FontData::from_owned(bytes));
            fonts
                .families
                .entry(FontFamily::Proportional)
                .or_default()
                .insert(0, "system_cjk".to_owned());
            fonts
                .families
                .entry(FontFamily::Monospace)
                .or_default()
                .push("system_cjk".to_owned());
            break;
        }
    }

    let mono_candidates: &[&str] = &[
        r"C:\Windows\Fonts\CascadiaMono.ttf",
        r"C:\Windows\Fonts\consola.ttf",
        "/System/Library/Fonts/SFNSMono.ttf",
        "/System/Library/Fonts/Menlo.ttc",
    ];
    for path in mono_candidates {
        if let Ok(bytes) = std::fs::read(path) {
            fonts
                .font_data
                .insert("system_mono".to_owned(), FontData::from_owned(bytes));
            fonts
                .families
                .entry(FontFamily::Monospace)
                .or_default()
                .insert(0, "system_mono".to_owned());
            break;
        }
    }

    ctx.set_fonts(fonts);
}

/// Unified elevated surface card used harmoniously across all tabs.
pub fn surface_card(p: Palette) -> Frame {
    Frame::none()
        .fill(p.card_bg)
        .stroke(Stroke::new(1.0_f32, p.card_border))
        .rounding(Rounding::same(14.0))
        .inner_margin(Margin::same(22.0))
        .shadow(Shadow {
            offset: Vec2::new(0.0, 3.0),
            blur: 14.0,
            spread: 0.0,
            color: Color32::from_black_alpha(if p.dark { 46 } else { 12 }),
        })
}

/// Soft recessed plate for key identity / code / summary blocks inside a surface card.
pub fn inset_plate(p: Palette) -> Frame {
    Frame::none()
        .fill(p.plate_bg)
        .stroke(Stroke::new(1.0_f32, p.plate_border))
        .rounding(Rounding::same(12.0))
        .inner_margin(Margin::symmetric(16.0, 14.0))
}

/// Subtle 1px horizontal divider.
pub fn hairline_divider(ui: &mut Ui, color: Color32) {
    let w = ui.available_width().max(1.0);
    let (rect, _) = ui.allocate_exact_size(Vec2::new(w, 1.0), Sense::hover());
    ui.painter().line_segment(
        [rect.left_center(), rect.right_center()],
        Stroke::new(1.0_f32, color),
    );
}

/// High-craft primary Cobalt / Sapphire CTA button.
pub fn primary_button(ui: &mut Ui, p: Palette, label: &str, size: Vec2) -> Response {
    ui.add(
        egui::Button::new(
            RichText::new(label)
                .size(if size.y >= 42.0 { 15.0 } else { 13.0 })
                .strong()
                .color(Color32::WHITE),
        )
        .fill(p.accent)
        .stroke(Stroke::new(1.0_f32, p.accent_hover))
        .rounding(Rounding::same(10.0))
        .min_size(size),
    )
}

/// Clean secondary outlined button.
pub fn secondary_button(ui: &mut Ui, p: Palette, label: &str, min_height: f32) -> Response {
    ui.add(
        egui::Button::new(RichText::new(label).size(12.5).color(p.text_primary))
            .fill(p.btn_secondary_bg)
            .stroke(Stroke::new(1.0_f32, p.btn_secondary_border))
            .rounding(Rounding::same(8.0))
            .min_size(Vec2::new(0.0, min_height)),
    )
}

/// Subtle soft-tinted pill button for inline actions (Copy / Refresh / View / Edit).
pub fn soft_action_button(ui: &mut Ui, p: Palette, label: &str) -> Response {
    ui.add(
        egui::Button::new(RichText::new(label).size(12.0).color(p.accent_text))
            .fill(p.accent_soft_bg)
            .stroke(Stroke::NONE)
            .rounding(Rounding::same(8.0))
            .min_size(Vec2::new(0.0, 28.0)),
    )
}

/// Refined crimson danger button.
pub fn danger_button(ui: &mut Ui, p: Palette, label: &str, min_height: f32) -> Response {
    ui.add(
        egui::Button::new(RichText::new(label).size(12.5).strong().color(Color32::WHITE))
            .fill(p.danger)
            .stroke(Stroke::NONE)
            .rounding(Rounding::same(8.0))
            .min_size(Vec2::new(0.0, min_height)),
    )
}

/// Status pill badge with glowing dot.
pub fn status_pill(ui: &mut Ui, dot: Color32, text: &str, bg: Color32, fg: Color32) {
    Frame::none()
        .fill(bg)
        .rounding(Rounding::same(12.0))
        .inner_margin(Margin::symmetric(9.0, 3.0))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 5.0;
                ui.label(RichText::new("●").color(dot).size(8.5));
                ui.label(RichText::new(text).color(fg).size(11.5).strong());
            });
        });
}

/// Smooth animated capsule toggle switch.
pub fn toggle_switch(ui: &mut Ui, p: Palette, on: &mut bool) -> Response {
    let desired = Vec2::new(38.0, 21.0);
    let (rect, mut response) = ui.allocate_exact_size(desired, Sense::click());
    if response.clicked() {
        *on = !*on;
        response.mark_changed();
    }
    if ui.is_rect_visible(rect) {
        let how_on = ui.ctx().animate_bool_responsive(response.id, *on);
        let radius = rect.height() * 0.5;
        let off_fill = if p.dark {
            Color32::from_rgb(44, 54, 74)
        } else {
            Color32::from_rgb(203, 213, 225)
        };
        let fill = lerp_color(off_fill, p.accent, how_on);
        ui.painter().rect_filled(rect, Rounding::same(radius), fill);
        let knob_x = egui::lerp((rect.left() + radius)..=(rect.right() - radius), how_on);
        let center = egui::pos2(knob_x, rect.center().y);
        ui.painter()
            .circle_filled(center, radius - 2.5, Color32::WHITE);
    }
    response
}

/// Settings row pairing a crisp title/subtitle with a right-aligned capsule toggle switch.
pub fn toggle_row(
    ui: &mut Ui,
    p: Palette,
    title: &str,
    subtitle: Option<&str>,
    on: &mut bool,
) -> bool {
    let mut changed = false;
    ui.horizontal(|ui| {
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 2.0;
            ui.label(RichText::new(title).size(13.5).color(p.text_primary));
            if let Some(sub) = subtitle {
                ui.label(RichText::new(sub).size(11.5).color(p.text_muted));
            }
        });
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if toggle_switch(ui, p, on).changed() {
                changed = true;
            }
        });
    });
    changed
}

/// Tactile rounded input well with generous internal padding, focus highlight ring, and optional inline action.
pub struct StyledInput<'a> {
    pub id: &'static str,
    pub value: &'a mut String,
    pub hint: &'a str,
    pub password: bool,
    pub monospace: bool,
    pub font_size: f32,
    pub height: f32,
}

/// Renders a polished rounded input field with optional trailing inline button (returns `(edit_resp, action_clicked)`).
pub fn styled_input_with_action(
    ui: &mut Ui,
    p: Palette,
    spec: StyledInput<'_>,
    trailing_label: Option<&str>,
) -> (Response, bool) {
    let edit_id = ui.make_persistent_id(spec.id);
    let is_focused = ui.memory(|m| m.has_focus(edit_id));
    let border = if is_focused {
        p.input_focus
    } else {
        p.input_border
    };
    let stroke_width = if is_focused { 1.6_f32 } else { 1.0_f32 };
    let mut action_clicked = false;
    let mut edit_resp: Option<Response> = None;

    Frame::none()
        .fill(p.input_bg)
        .stroke(Stroke::new(stroke_width, border))
        .rounding(Rounding::same(10.0))
        .inner_margin(Margin::symmetric(12.0, 0.0))
        .show(ui, |ui| {
            ui.set_height(spec.height);
            ui.set_width((ui.available_width()).max(80.0));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if let Some(btn_txt) = trailing_label {
                    let btn_bg = if p.dark {
                        Color32::from_rgb(30, 39, 56)
                    } else {
                        Color32::from_rgb(233, 240, 250)
                    };
                    if ui
                        .add(
                            egui::Button::new(
                                RichText::new(btn_txt).size(11.5).color(p.text_secondary),
                            )
                            .fill(btn_bg)
                            .stroke(Stroke::NONE)
                            .rounding(Rounding::same(7.0))
                            .min_size(Vec2::new(42.0, (spec.height - 12.0).max(22.0))),
                        )
                        .clicked()
                    {
                        action_clicked = true;
                    }
                    ui.add_space(4.0);
                }

                let inner_w = ui.available_width().max(40.0);
                let mut te = TextEdit::singleline(spec.value)
                    .id(edit_id)
                    .frame(false)
                    .password(spec.password)
                    .text_color(p.text_primary)
                    .hint_text(RichText::new(spec.hint).size(13.0).color(p.text_muted))
                    .desired_width(inner_w)
                    .vertical_align(Align::Center);
                if spec.monospace {
                    te = te.font(egui::FontId::monospace(spec.font_size));
                } else {
                    te = te.font(egui::FontId::proportional(spec.font_size));
                }
                let r = ui.add_sized(Vec2::new(inner_w, spec.height - 4.0), te);
                edit_resp = Some(r);
            });
        });

    let resp = edit_resp.unwrap_or_else(|| ui.allocate_rect(Rect::NOTHING, Sense::hover()));
    (resp, action_clicked)
}

/// Compact styled input field for settings / inline rename.
pub fn compact_input(
    ui: &mut Ui,
    p: Palette,
    id: impl std::hash::Hash,
    value: &mut String,
    hint: &str,
    width: f32,
    password: bool,
) -> Response {
    let edit_id = ui.make_persistent_id(id);
    let is_focused = ui.memory(|m| m.has_focus(edit_id));
    let border = if is_focused {
        p.input_focus
    } else {
        p.input_border
    };
    let mut out: Option<Response> = None;
    Frame::none()
        .fill(p.input_bg)
        .stroke(Stroke::new(if is_focused { 1.5_f32 } else { 1.0_f32 }, border))
        .rounding(Rounding::same(8.0))
        .inner_margin(Margin::symmetric(10.0, 0.0))
        .show(ui, |ui| {
            ui.set_height(32.0);
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                let inner_w = (width - 20.0).max(40.0);
                let r = ui.add_sized(
                    Vec2::new(inner_w, 28.0),
                    TextEdit::singleline(value)
                        .id(edit_id)
                        .frame(false)
                        .password(password)
                        .font(TextStyle::Body)
                        .hint_text(RichText::new(hint).size(12.0).color(p.text_muted))
                        .vertical_align(Align::Center),
                );
                out = Some(r);
            });
        });
    out.unwrap_or_else(|| ui.allocate_rect(Rect::NOTHING, Sense::hover()))
}

/// Pill-style segmented selector track.
pub fn segmented_tabs<T: Copy + PartialEq>(
    ui: &mut Ui,
    p: Palette,
    current: &mut T,
    items: &[(T, &str)],
) -> bool {
    let mut changed = false;
    Frame::none()
        .fill(p.track_bg)
        .stroke(Stroke::new(1.0_f32, p.card_border))
        .rounding(Rounding::same(9.0))
        .inner_margin(Margin::same(3.0))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 3.0;
                for &(val, label) in items {
                    let sel = *current == val;
                    let fill = if sel { p.accent } else { Color32::TRANSPARENT };
                    let fg = if sel { Color32::WHITE } else { p.text_secondary };
                    let btn = egui::Button::new(RichText::new(label).size(12.0).color(fg))
                        .fill(fill)
                        .stroke(Stroke::NONE)
                        .rounding(Rounding::same(7.0))
                        .min_size(Vec2::new(0.0, 25.0));
                    if ui.add(btn).clicked() && !sel {
                        *current = val;
                        changed = true;
                    }
                }
            });
        });
    changed
}

fn lerp_color(a: Color32, b: Color32, t: f32) -> Color32 {
    let t = t.clamp(0.0, 1.0);
    let mix = |x: u8, y: u8| -> u8 { (x as f32 + (y as f32 - x as f32) * t).round() as u8 };
    Color32::from_rgba_unmultiplied(
        mix(a.r(), b.r()),
        mix(a.g(), b.g()),
        mix(a.b(), b.b()),
        mix(a.a(), b.a()),
    )
}
