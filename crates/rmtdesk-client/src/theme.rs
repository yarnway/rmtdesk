use eframe::egui::{
    self, Align, Color32, FontData, FontDefinitions, FontFamily, Frame, Layout, Margin, Pos2, Rect,
    Response, RichText, Rounding, Sense, Shadow, Stroke, TextEdit, TextStyle, Ui, Vec2,
};

use crate::icons::{draw_icon, paint_brand_mark, paint_icon, Icon};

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
    pub accent_pressed: Color32,
    pub accent_soft_bg: Color32,
    pub accent_text: Color32,
    pub success: Color32,
    pub success_soft_bg: Color32,
    pub success_text: Color32,
    pub danger: Color32,
    pub danger_soft_bg: Color32,
    pub danger_text: Color32,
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
    pub viewer_overlay_bg: Color32,
    pub viewer_overlay_border: Color32,
    pub viewer_hairline: Color32,
    pub viewer_text_muted: Color32,
}

impl Palette {
    pub fn for_mode(dark: bool) -> Self {
        let viewer_overlay_bg = Color32::from_rgba_unmultiplied(15, 20, 30, 242);
        let viewer_overlay_border = Color32::from_rgb(42, 54, 78);
        let viewer_hairline = Color32::from_rgba_unmultiplied(148, 168, 204, 38);
        let viewer_text_muted = Color32::from_rgb(156, 174, 194);
        if dark {
            Self {
                dark: true,
                canvas: Color32::from_rgb(14, 20, 32),
                rail_bg: Color32::from_rgb(17, 25, 40),
                rail_border: Color32::from_rgb(28, 35, 50),
                card_bg: Color32::from_rgb(23, 33, 51),
                card_border: Color32::from_rgb(44, 60, 84),
                card_elevated: Color32::from_rgb(26, 33, 47),
                plate_bg: Color32::from_rgb(18, 27, 43),
                plate_border: Color32::from_rgb(40, 55, 77),
                input_bg: Color32::from_rgb(13, 17, 26),
                input_border: Color32::from_rgb(39, 50, 72),
                input_hover: Color32::from_rgb(60, 78, 112),
                input_focus: Color32::from_rgb(59, 130, 246),
                accent: Color32::from_rgb(52, 91, 211),
                accent_hover: Color32::from_rgb(58, 97, 219),
                accent_pressed: Color32::from_rgb(44, 78, 186),
                accent_soft_bg: Color32::from_rgba_unmultiplied(59, 130, 246, 34),
                accent_text: Color32::from_rgb(147, 197, 253),
                success: Color32::from_rgb(34, 197, 94),
                success_soft_bg: Color32::from_rgba_unmultiplied(34, 197, 94, 30),
                success_text: Color32::from_rgb(134, 239, 172),
                danger: Color32::from_rgb(225, 45, 66),
                danger_soft_bg: Color32::from_rgba_unmultiplied(225, 45, 66, 30),
                danger_text: Color32::from_rgb(254, 202, 202),
                warning: Color32::from_rgb(245, 158, 11),
                warning_soft_bg: Color32::from_rgba_unmultiplied(245, 158, 11, 32),
                warning_text: Color32::from_rgb(252, 211, 77),
                text_primary: Color32::from_rgb(243, 245, 249),
                text_secondary: Color32::from_rgb(176, 188, 208),
                text_muted: Color32::from_rgb(146, 164, 190),
                hairline: Color32::from_rgba_unmultiplied(148, 168, 204, 28),
                track_bg: Color32::from_rgb(14, 18, 28),
                btn_secondary_bg: Color32::from_rgb(28, 36, 51),
                btn_secondary_border: Color32::from_rgb(46, 58, 82),
                viewer_overlay_bg,
                viewer_overlay_border,
                viewer_hairline,
                viewer_text_muted,
            }
        } else {
            Self {
                dark: false,
                canvas: Color32::from_rgb(239, 244, 251),
                rail_bg: Color32::WHITE,
                rail_border: Color32::from_rgb(229, 234, 242),
                card_bg: Color32::WHITE,
                card_border: Color32::from_rgb(216, 226, 240),
                card_elevated: Color32::from_rgb(248, 250, 253),
                plate_bg: Color32::from_rgb(240, 246, 255),
                plate_border: Color32::from_rgb(218, 229, 247),
                input_bg: Color32::from_rgb(248, 250, 253),
                input_border: Color32::from_rgb(208, 217, 230),
                input_hover: Color32::from_rgb(152, 168, 192),
                input_focus: Color32::from_rgb(37, 99, 235),
                accent: Color32::from_rgb(38, 80, 197),
                accent_hover: Color32::from_rgb(44, 88, 208),
                accent_pressed: Color32::from_rgb(30, 64, 175),
                accent_soft_bg: Color32::from_rgba_unmultiplied(37, 99, 235, 22),
                accent_text: Color32::from_rgb(29, 78, 216),
                success: Color32::from_rgb(22, 163, 74),
                success_soft_bg: Color32::from_rgba_unmultiplied(22, 163, 74, 22),
                success_text: Color32::from_rgb(21, 128, 61),
                danger: Color32::from_rgb(220, 38, 38),
                danger_soft_bg: Color32::from_rgba_unmultiplied(220, 38, 38, 22),
                danger_text: Color32::from_rgb(153, 27, 27),
                warning: Color32::from_rgb(217, 119, 6),
                warning_soft_bg: Color32::from_rgba_unmultiplied(217, 119, 6, 22),
                warning_text: Color32::from_rgb(180, 83, 9),
                text_primary: Color32::from_rgb(15, 23, 42),
                text_secondary: Color32::from_rgb(58, 72, 94),
                text_muted: Color32::from_rgb(78, 97, 125),
                hairline: Color32::from_rgba_unmultiplied(15, 23, 42, 20),
                track_bg: Color32::from_rgb(236, 240, 247),
                btn_secondary_bg: Color32::from_rgb(244, 247, 252),
                btn_secondary_border: Color32::from_rgb(212, 221, 234),
                viewer_overlay_bg,
                viewer_overlay_border,
                viewer_hairline,
                viewer_text_muted,
            }
        }
    }
}

/// Applies the unified Midnight Slate & Cobalt / Porcelain Cloud & Sapphire theme.
pub fn apply_theme(ctx: &egui::Context, dark: bool) {
    let p = Palette::for_mode(dark);
    let mode = if dark {
        egui::Theme::Dark
    } else {
        egui::Theme::Light
    };
    let mut style = (*ctx.style_of(mode)).clone();

    style.spacing.item_spacing = Vec2::new(8.0, 6.0);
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
    ctx.set_style_of(mode, style);
    ctx.set_theme(mode);
}

/// Loads crisp system CJK UI fonts paired with geometric monospace digits.
pub fn install_fonts(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();

    let cjk_candidates: &[&str] = &[
        r"C:\Windows\Fonts\msyh.ttc",
        r"C:\Windows\Fonts\msyh.ttf",
        r"C:\Windows\Fonts\simhei.ttf",
        r"C:\Windows\Fonts\simsun.ttc",
        "/System/Library/Fonts/PingFang.ttc",
        "/System/Library/Fonts/STHeiti Light.ttc",
        "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
        "/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc",
        "/usr/share/fonts/truetype/wqy/wqy-microhei.ttc",
        "/usr/share/fonts/wenquanyi/wqy-microhei/wqy-microhei.ttc",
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
        "/usr/share/fonts/truetype/dejavu/DejaVuSansMono.ttf",
        "/usr/share/fonts/TTF/DejaVuSansMono.ttf",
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

/// Renders the bespoke vector RMTDesk brand mark squircle.
pub fn brand_badge(ui: &mut Ui, p: Palette, size: f32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(size), Sense::hover());
    paint_brand_mark(
        ui.painter(),
        rect,
        p.accent,
        Color32::from_rgb(134, 239, 172),
    );
}

/// Unified elevated surface card.
pub fn surface_card(p: Palette) -> Frame {
    Frame::none()
        .fill(p.card_bg)
        .stroke(Stroke::new(1.0_f32, p.card_border))
        .rounding(Rounding::same(12.0))
        .inner_margin(Margin::same(16.0))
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
        .inner_margin(Margin::symmetric(12.0, 9.0))
}

/// Elevated dark-glass overlay frame for viewer HUDs, toasts, and popovers.
pub fn viewer_overlay_frame(p: Palette) -> Frame {
    Frame::none()
        .fill(p.viewer_overlay_bg)
        .stroke(Stroke::new(1.0_f32, p.viewer_overlay_border))
        .rounding(Rounding::same(14.0))
        .inner_margin(Margin::symmetric(14.0, 11.0))
        .shadow(Shadow {
            offset: Vec2::new(0.0, 6.0),
            blur: 18.0,
            spread: 0.0,
            color: Color32::from_black_alpha(120),
        })
}

pub fn focus_ring(ui: &Ui, resp: &Response, rect: Rect, rounding: f32, p: Palette) {
    if resp.has_focus() {
        ui.painter().rect_stroke(
            rect.expand(2.0),
            Rounding::same(rounding + 2.0),
            Stroke::new(2.0_f32, p.input_focus),
        );
    }
}

pub fn icon_close_button(ui: &mut Ui, p: Palette, a11y_label: &str) -> Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(24.0), Sense::click());
    let hovered = resp.hovered();
    if hovered {
        ui.painter().rect_filled(rect, Rounding::same(6.0), p.track_bg);
    }
    paint_icon(
        ui.painter(),
        Rect::from_center_size(rect.center(), Vec2::splat(12.0)),
        Icon::Close,
        if hovered {
            p.text_primary
        } else {
            p.text_secondary
        },
    );
    focus_ring(ui, &resp, rect, 6.0, p);
    resp.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), a11y_label)
    });
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

pub fn page_header(
    ui: &mut Ui,
    p: Palette,
    title: &str,
    subtitle: Option<&str>,
    notice: Option<(&str, bool)>,
) {
    let compact = ui.ctx().screen_rect().height() < 500.0;
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 3.0;
        ui.horizontal(|ui| {
            ui.label(
                RichText::new(title)
                    .size(if compact { 23.0 } else { 27.0 })
                    .strong()
                    .color(p.text_primary),
            );
            if let Some((message, is_error)) = notice {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let (bg, fg) = if is_error {
                        (p.danger_soft_bg, p.danger_text)
                    } else {
                        (p.track_bg, p.text_secondary)
                    };
                    Frame::none()
                        .fill(bg)
                        .rounding(Rounding::same(8.0))
                        .inner_margin(Margin::symmetric(8.0, 4.0))
                        .show(ui, |ui| {
                            ui.set_max_width(ui.available_width().min(340.0));
                            ui.horizontal(|ui| {
                                draw_icon(ui, Icon::Info, 12.0, fg);
                                ui.add(
                                    egui::Label::new(RichText::new(message).size(12.0).color(fg))
                                        .truncate(),
                                );
                            });
                        })
                        .response
                        .on_hover_text(message);
                });
            }
        });
        if let Some(subtitle) = subtitle {
            ui.label(RichText::new(subtitle).size(13.5).color(p.text_secondary));
        }
    });
    if !compact {
        ui.add_space(4.0);
    }
}

/// Refined section header featuring a rounded tinted vector icon tile + title + optional subtitle.
pub fn card_header(ui: &mut Ui, p: Palette, icon: Icon, title: &str, subtitle: Option<&str>) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 10.0;
        let (tile_rect, _) = ui.allocate_exact_size(Vec2::splat(30.0), Sense::hover());
        ui.painter()
            .rect_filled(tile_rect, Rounding::same(9.0), p.accent_soft_bg);
        ui.painter().rect_stroke(
            tile_rect,
            Rounding::same(9.0),
            Stroke::new(1.0_f32, p.accent.gamma_multiply(0.38)),
        );
        paint_icon(ui.painter(), tile_rect.shrink(7.0), icon, p.accent_text);

        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 1.0;
            ui.label(
                RichText::new(title)
                    .size(15.5)
                    .strong()
                    .color(p.text_primary),
            );
            if let Some(sub) = subtitle {
                ui.label(RichText::new(sub).size(11.5).color(p.text_muted));
            }
        });
    });
}

/// Sleek left-rail navigation button with vector icon, 3px left accent bar when active, and optional badge dot.
pub fn nav_item_button(
    ui: &mut Ui,
    p: Palette,
    icon: Icon,
    label: &str,
    selected: bool,
    badge_dot: bool,
    width: f32,
) -> Response {
    let desired = Vec2::new(width, 40.0);
    let (rect, resp) = ui.allocate_exact_size(desired, Sense::click());
    let hovered = resp.hovered();

    let fill = if selected {
        p.accent_soft_bg
    } else if hovered {
        if p.dark {
            Color32::from_rgba_unmultiplied(255, 255, 255, 10)
        } else {
            Color32::from_rgba_unmultiplied(15, 23, 42, 10)
        }
    } else {
        Color32::TRANSPARENT
    };

    ui.painter().rect_filled(rect, Rounding::same(10.0), fill);
    if selected {
        // Crisp 3px vertical left indicator pill
        let bar = Rect::from_min_size(
            Pos2::new(rect.left() + 2.0, rect.center().y - 9.0),
            Vec2::new(3.0, 18.0),
        );
        ui.painter().rect_filled(bar, Rounding::same(2.0), p.accent);
    }

    let fg = if selected {
        p.accent_text
    } else if hovered {
        p.text_primary
    } else {
        p.text_secondary
    };

    let icon_rect = Rect::from_center_size(
        Pos2::new(rect.left() + 22.0, rect.center().y),
        Vec2::splat(16.0),
    );
    paint_icon(ui.painter(), icon_rect, icon, fg);

    let font = egui::FontId::proportional(13.5);
    ui.painter().text(
        Pos2::new(rect.left() + 40.0, rect.center().y),
        egui::Align2::LEFT_CENTER,
        label,
        font,
        fg,
    );

    if badge_dot {
        ui.painter().circle_filled(
            Pos2::new(rect.right() - 14.0, rect.center().y),
            4.0,
            p.accent,
        );
    }

    focus_ring(ui, &resp, rect, 10.0, p);
    resp.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), label)
    });
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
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

/// High-craft primary Cobalt / Sapphire CTA button with optional leading vector icon.
pub fn primary_button(
    ui: &mut Ui,
    p: Palette,
    icon: Option<Icon>,
    label: &str,
    size: Vec2,
) -> Response {
    let font_size = if size.y >= 42.0 { 15.0 } else { 13.0 };
    let font = egui::FontId::proportional(font_size);
    let galley = ui
        .painter()
        .layout_no_wrap(label.to_string(), font, Color32::WHITE);
    let icon_w = if icon.is_some() { 20.0 } else { 0.0 };
    let content_w = icon_w + galley.size().x;
    let final_w = size.x.max(content_w + 26.0);
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(final_w, size.y), Sense::click());

    let fill = if resp.is_pointer_button_down_on() {
        p.accent_pressed
    } else if resp.hovered() {
        p.accent_hover
    } else {
        p.accent
    };
    ui.painter().rect_filled(rect, Rounding::same(10.0), fill);
    ui.painter().rect_stroke(
        rect.shrink(0.5),
        Rounding::same(10.0),
        Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(255, 255, 255, 36)),
    );

    let start_x = rect.center().x - content_w * 0.5;
    if let Some(ic) = icon {
        let ir =
            Rect::from_center_size(Pos2::new(start_x + 7.5, rect.center().y), Vec2::splat(15.0));
        paint_icon(ui.painter(), ir, ic, Color32::WHITE);
    }
    ui.painter().galley(
        Pos2::new(start_x + icon_w, rect.center().y - galley.size().y * 0.5),
        galley,
        Color32::WHITE,
    );

    focus_ring(ui, &resp, rect, 10.0, p);
    resp.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), label)
    });
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// Clean secondary outlined button with optional leading vector icon.
pub fn secondary_button(ui: &mut Ui, p: Palette, label: &str, min_height: f32) -> Response {
    ui.add(
        egui::Button::new(RichText::new(label).size(12.5).color(p.text_primary))
            .fill(p.btn_secondary_bg)
            .stroke(Stroke::new(1.0_f32, p.btn_secondary_border))
            .rounding(Rounding::same(8.0))
            .min_size(Vec2::new(0.0, min_height)),
    )
}

/// Compact inline action pill with crisp vector icon + text (accent tinted or neutral secondary).
pub fn icon_pill_button(
    ui: &mut Ui,
    p: Palette,
    icon: Icon,
    label: &str,
    accent_tinted: bool,
) -> Response {
    let font = egui::FontId::proportional(12.0);
    let fg = if accent_tinted {
        p.accent_text
    } else {
        p.text_secondary
    };
    let galley = ui.painter().layout_no_wrap(label.to_string(), font, fg);
    let text_gap = if label.is_empty() { 0.0 } else { 5.0 };
    let w = 13.0 + text_gap + galley.size().x + 18.0;
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, 28.0), Sense::click());
    let hovered = resp.hovered();

    let (fill, stroke) = if accent_tinted {
        (
            if hovered {
                Color32::from_rgba_unmultiplied(p.accent.r(), p.accent.g(), p.accent.b(), 54)
            } else {
                p.accent_soft_bg
            },
            Stroke::NONE,
        )
    } else {
        (
            if hovered {
                if p.dark {
                    Color32::from_rgb(38, 48, 68)
                } else {
                    Color32::from_rgb(232, 239, 249)
                }
            } else {
                p.btn_secondary_bg
            },
            Stroke::new(1.0_f32, p.btn_secondary_border),
        )
    };

    ui.painter().rect_filled(rect, Rounding::same(8.0), fill);
    if stroke != Stroke::NONE {
        ui.painter().rect_stroke(rect, Rounding::same(8.0), stroke);
    }

    let ir = Rect::from_center_size(
        Pos2::new(rect.left() + 15.5, rect.center().y),
        Vec2::splat(13.0),
    );
    paint_icon(
        ui.painter(),
        ir,
        icon,
        if hovered && !accent_tinted {
            p.text_primary
        } else {
            fg
        },
    );
    if !label.is_empty() {
        ui.painter().galley(
            Pos2::new(
                rect.left() + 22.0 + text_gap,
                rect.center().y - galley.size().y * 0.5,
            ),
            galley,
            if hovered && !accent_tinted {
                p.text_primary
            } else {
                fg
            },
        );
    }

    focus_ring(ui, &resp, rect, 8.0, p);
    resp.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), label)
    });
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// Refined crimson danger button.
pub fn danger_button(ui: &mut Ui, p: Palette, label: &str, min_height: f32) -> Response {
    ui.add(
        egui::Button::new(
            RichText::new(label)
                .size(12.5)
                .strong()
                .color(Color32::WHITE),
        )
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

/// Subtle informational capability chip with vector icon (e.g. E2EE encrypted badge).
pub fn icon_badge(ui: &mut Ui, icon: Icon, text: &str, bg: Color32, fg: Color32) {
    Frame::none()
        .fill(bg)
        .rounding(Rounding::same(10.0))
        .inner_margin(Margin::symmetric(8.0, 3.0))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 5.0;
                let (ir, _) = ui.allocate_exact_size(Vec2::splat(11.5), Sense::hover());
                paint_icon(ui.painter(), ir, icon, fg);
                ui.label(RichText::new(text).color(fg).size(11.0));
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
        let center = Pos2::new(knob_x, rect.center().y);
        ui.painter()
            .circle_filled(center, radius - 2.5, Color32::WHITE);
        focus_ring(ui, &response, rect, radius, p);
    }
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// Settings row pairing a crisp title/subtitle with a right-aligned capsule toggle switch.
pub fn toggle_row(
    ui: &mut Ui,
    p: Palette,
    title: &str,
    subtitle: Option<&str>,
    on: &mut bool,
) -> bool {
    settings_row(ui, p, title, subtitle, |ui| {
        let response = toggle_switch(ui, p, on);
        response.widget_info(|| {
            egui::WidgetInfo::selected(egui::WidgetType::Checkbox, ui.is_enabled(), *on, title)
        });
        response.changed()
    })
}

pub fn settings_row<R>(
    ui: &mut Ui,
    p: Palette,
    title: &str,
    subtitle: Option<&str>,
    control: impl FnOnce(&mut Ui) -> R,
) -> R {
    ui.horizontal(|ui| {
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let result = control(ui);
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 2.0;
                    ui.add(
                        egui::Label::new(RichText::new(title).size(13.5).color(p.text_primary))
                            .wrap(),
                    );
                    if let Some(subtitle) = subtitle {
                        ui.add(
                            egui::Label::new(
                                RichText::new(subtitle).size(11.5).color(p.text_muted),
                            )
                            .wrap(),
                        );
                    }
                });
            });
            result
        })
        .inner
    })
    .inner
}

/// Tactile rounded input well with generous internal padding, focus ring, and optional trailing icon action.
pub struct StyledInput<'a> {
    pub id: &'static str,
    pub value: &'a mut String,
    pub hint: &'a str,
    pub password: bool,
    pub monospace: bool,
    pub font_size: f32,
    pub height: f32,
}

pub enum InputAction<'a> {
    IconOnly(Icon, &'a str),
    Labeled(Icon, &'a str),
}

pub fn styled_input_with_action(
    ui: &mut Ui,
    p: Palette,
    spec: StyledInput<'_>,
    trailing: Option<InputAction<'_>>,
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
                if let Some(action) = trailing {
                    let (btn_icon, label, show_label) = match action {
                        InputAction::IconOnly(icon, label) => (icon, label, false),
                        InputAction::Labeled(icon, label) => (icon, label, true),
                    };
                    let btn_bg = if p.dark {
                        Color32::from_rgb(30, 39, 56)
                    } else {
                        Color32::from_rgb(233, 240, 250)
                    };
                    let galley = show_label.then(|| {
                        ui.painter().layout_no_wrap(
                            label.to_owned(),
                            egui::FontId::proportional(11.5),
                            p.text_secondary,
                        )
                    });
                    let bh = (spec.height - 10.0).max(26.0);
                    let bw = galley.as_ref().map_or(32.0, |text| text.size().x + 31.0);
                    let (brect, bresp) = ui.allocate_exact_size(Vec2::new(bw, bh), Sense::click());
                    let bfill = if bresp.hovered() {
                        p.accent_soft_bg
                    } else {
                        btn_bg
                    };
                    let bfg = if bresp.hovered() {
                        p.accent_text
                    } else {
                        p.text_secondary
                    };
                    ui.painter().rect_filled(brect, Rounding::same(7.0), bfill);
                    let ir = Rect::from_center_size(
                        Pos2::new(
                            if show_label {
                                brect.left() + 13.0
                            } else {
                                brect.center().x
                            },
                            brect.center().y,
                        ),
                        Vec2::splat(if show_label { 12.0 } else { 15.0 }),
                    );
                    paint_icon(ui.painter(), ir, btn_icon, bfg);
                    if let Some(galley) = galley {
                        ui.painter().galley(
                            Pos2::new(
                                brect.left() + 23.0,
                                brect.center().y - galley.size().y * 0.5,
                            ),
                            galley,
                            bfg,
                        );
                    }
                    bresp.widget_info(|| {
                        egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), label)
                    });
                    let bresp = bresp.on_hover_cursor(egui::CursorIcon::PointingHand);
                    action_clicked = if show_label {
                        bresp.clicked()
                    } else {
                        bresp.on_hover_text(label).clicked()
                    };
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
        .stroke(Stroke::new(
            if is_focused { 1.5_f32 } else { 1.0_f32 },
            border,
        ))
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

/// Pill-style segmented selector track with crisp vector icons and optional notification dot.
pub fn icon_segmented_tabs<T: Copy + PartialEq>(
    ui: &mut Ui,
    p: Palette,
    current: &mut T,
    items: &[(T, Icon, &str, bool)],
) -> bool {
    let mut changed = false;
    let inset = if items.len() > 2 && ui.available_width() < 450.0 {
        5.0
    } else {
        9.0
    };
    Frame::none()
        .fill(p.track_bg)
        .stroke(Stroke::new(1.0_f32, p.card_border))
        .rounding(Rounding::same(10.0))
        .inner_margin(Margin::same(3.0))
        .show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = Vec2::new(3.0, 3.0);
                for &(val, icon, label, dot) in items {
                    let sel = *current == val;
                    let fg = if sel {
                        Color32::WHITE
                    } else {
                        p.text_secondary
                    };
                    let font = egui::FontId::proportional(12.0);
                    let galley = ui.painter().layout_no_wrap(label.to_string(), font, fg);
                    let dot_w = if dot { 10.0 } else { 0.0 };
                    let bw = 13.0 + 5.0 + galley.size().x + dot_w + 2.0 * inset;
                    let (rect, resp) = ui.allocate_exact_size(Vec2::new(bw, 27.0), Sense::click());
                    let fill = if sel {
                        p.accent
                    } else if resp.hovered() {
                        if p.dark {
                            Color32::from_rgba_unmultiplied(255, 255, 255, 10)
                        } else {
                            Color32::from_rgba_unmultiplied(15, 23, 42, 10)
                        }
                    } else {
                        Color32::TRANSPARENT
                    };
                    ui.painter().rect_filled(rect, Rounding::same(7.0), fill);
                    let ir = Rect::from_center_size(
                        Pos2::new(rect.left() + inset + 6.5, rect.center().y),
                        Vec2::splat(13.0),
                    );
                    paint_icon(ui.painter(), ir, icon, fg);
                    ui.painter().galley(
                        Pos2::new(
                            rect.left() + inset + 18.0,
                            rect.center().y - galley.size().y * 0.5,
                        ),
                        galley,
                        fg,
                    );
                    if dot {
                        ui.painter().circle_filled(
                            Pos2::new(rect.right() - 8.0, rect.center().y),
                            3.2,
                            if sel { Color32::WHITE } else { p.accent },
                        );
                    }
                    focus_ring(ui, &resp, rect, 7.0, p);
                    resp.widget_info(|| {
                        egui::WidgetInfo::selected(
                            egui::WidgetType::SelectableLabel,
                            ui.is_enabled(),
                            sel,
                            label,
                        )
                    });
                    if resp
                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                        .clicked()
                        && !sel
                    {
                        *current = val;
                        changed = true;
                    }
                }
            });
        });
    changed
}

/// Simple text-only segmented track (e.g., Dark / Light theme switch).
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
                    let fg = if sel {
                        Color32::WHITE
                    } else {
                        p.text_secondary
                    };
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
