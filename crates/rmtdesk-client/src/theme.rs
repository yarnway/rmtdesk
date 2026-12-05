use eframe::egui::{
    self, Align, Color32, FontData, FontDefinitions, FontFamily, Frame, Layout, Margin, Pos2, Rect,
    Response, RichText, Rounding, Sense, Shadow, Stroke, TextEdit, TextStyle, Ui, Vec2,
};

use crate::config::ThemeMode;
use crate::icons::{paint_brand_mark, paint_icon, Icon};

mod glass;
pub(crate) use glass::GlassBackdrop;
#[cfg(windows)]
mod native;
#[cfg(windows)]
pub(crate) use native::NativeCaption;

// egui measures logical points, which the native window scales to the monitor DPI.
pub const XS: f32 = 4.0;
pub const SM: f32 = 8.0;
pub const MD: f32 = 12.0;
pub const LG: f32 = 16.0;
pub const CONTROL: f32 = 28.0;
pub const FIELD: f32 = 32.0;
pub const ROW: f32 = 36.0;
pub const TOOLBAR: f32 = 40.0;
pub const STATUS: f32 = 24.0;
pub const ICON: f32 = 16.0;
pub const RADIUS: f32 = 8.0;
pub const PANEL_RADIUS: f32 = 12.0;
pub const SMALL_TEXT: f32 = 12.0;
pub const BODY_TEXT: f32 = 13.0;
pub const SECTION_TEXT: f32 = 14.0;
pub const TITLE_TEXT: f32 = 19.0;

pub const VIDEO_CANVAS: Color32 = Color32::from_rgb(10, 11, 14);

/// Colors shared by the application chrome, controls and session overlays.
#[derive(Debug, Clone, Copy)]
pub struct Palette {
    pub dark: bool,
    pub canvas: Color32,
    glow_primary: Color32,
    glow_secondary: Color32,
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
    pub hover_bg: Color32,
    pub switch_off: Color32,
    pub on_accent: Color32,
    pub danger_fill: Color32,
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
    pub viewer_text_muted: Color32,
}

impl Palette {
    pub fn for_mode(dark: bool) -> Self {
        if dark {
            Self {
                dark: true,
                canvas: rgb(0x15161B),
                glow_primary: rgb(0x31374E),
                glow_secondary: rgb(0x22393D),
                rail_bg: rgb(0x1C1D25),
                rail_border: rgb(0x404354),
                card_bg: rgb(0x292C39),
                card_border: rgb(0x54586A),
                card_elevated: rgb(0x323544),
                plate_bg: rgb(0x1C202B),
                plate_border: rgb(0x454B5D),
                input_bg: rgb(0x181A23),
                input_border: rgb(0x676C80),
                input_hover: rgb(0x9299AD),
                input_focus: rgb(0xB3ADFF),
                hover_bg: rgb(0x343747),
                switch_off: rgb(0x666B7F),
                on_accent: rgb(0xFFFFFF),
                danger_fill: rgb(0xA82D3E),
                accent: rgb(0x5749C0),
                accent_hover: rgb(0x6253CC),
                accent_pressed: rgb(0x4A3DA8),
                accent_soft_bg: rgb(0x3A3658),
                accent_text: rgb(0xD2CCFF),
                success: rgb(0x4ADE80),
                success_soft_bg: rgb(0x193025),
                success_text: rgb(0x86E0A6),
                danger: rgb(0xF87171),
                danger_soft_bg: rgb(0x382227),
                danger_text: rgb(0xFFABAB),
                warning: rgb(0xFBBF24),
                warning_soft_bg: rgb(0x342C1D),
                warning_text: rgb(0xF3CC78),
                text_primary: rgb(0xF0F0F5),
                text_secondary: rgb(0xCDD0DC),
                text_muted: rgb(0xADB1C2),
                hairline: rgb(0x424657),
                track_bg: rgb(0x20232E),
                btn_secondary_bg: rgb(0x2D303D),
                btn_secondary_border: rgb(0x515465),
                viewer_overlay_bg: rgb(0x272A36),
                viewer_overlay_border: rgb(0x5D6076),
                viewer_text_muted: rgb(0xADB1C2),
            }
        } else {
            Self {
                dark: false,
                canvas: rgb(0xEFF1F7),
                glow_primary: rgb(0xDCE3F8),
                glow_secondary: rgb(0xE0EFED),
                rail_bg: rgb(0xF3F4F9),
                rail_border: rgb(0xD2D5E2),
                card_bg: rgb(0xFFFFFF),
                card_border: rgb(0xCDD2E3),
                card_elevated: rgb(0xF4F5FB),
                plate_bg: rgb(0xEDEFF8),
                plate_border: rgb(0xCDD3E4),
                input_bg: rgb(0xFDFDFF),
                input_border: rgb(0x828BA4),
                input_hover: rgb(0x555F7D),
                input_focus: rgb(0x5144C9),
                hover_bg: rgb(0xE7EAF5),
                switch_off: rgb(0x646D85),
                on_accent: rgb(0xFFFFFF),
                danger_fill: rgb(0xB32134),
                accent: rgb(0x5143C2),
                accent_hover: rgb(0x493CB0),
                accent_pressed: rgb(0x3F3596),
                accent_soft_bg: rgb(0xE7E5FA),
                accent_text: rgb(0x4336AA),
                success: rgb(0x168444),
                success_soft_bg: rgb(0xE3F2E8),
                success_text: rgb(0x146237),
                danger: rgb(0xBD2835),
                danger_soft_bg: rgb(0xFBECEF),
                danger_text: rgb(0x982332),
                warning: rgb(0x9B590B),
                warning_soft_bg: rgb(0xFBF0D9),
                warning_text: rgb(0x794807),
                text_primary: rgb(0x232635),
                text_secondary: rgb(0x42495E),
                text_muted: rgb(0x586278),
                hairline: rgb(0xD6D9E7),
                track_bg: rgb(0xECEEF6),
                btn_secondary_bg: rgb(0xF7F7FC),
                btn_secondary_border: rgb(0xBDC4DB),
                viewer_overlay_bg: rgb(0xF8F9FE),
                viewer_overlay_border: rgb(0xC4CAE0),
                viewer_text_muted: rgb(0x586278),
            }
        }
    }
}

const fn rgb(value: u32) -> Color32 {
    Color32::from_rgb((value >> 16) as u8, (value >> 8) as u8, value as u8)
}

pub fn apply_appearance(ctx: &egui::Context, mode: ThemeMode) {
    ctx.set_theme(mode);
    ctx.send_viewport_cmd(egui::ViewportCommand::SetTheme(match mode {
        ThemeMode::System => egui::SystemTheme::SystemDefault,
        ThemeMode::Light => egui::SystemTheme::Light,
        ThemeMode::Dark => egui::SystemTheme::Dark,
    }));
}

fn translucent(color: Color32, alpha: u8) -> Color32 {
    // egui_glow blends into an sRGB framebuffer with linear conversion disabled.
    color.gamma_multiply(f32::from(alpha) / 255.0)
}

/// Navigation glass shares the same lighting underneath as the content panels.
pub fn shell_glass(p: Palette) -> Frame {
    Frame::none().fill(translucent(p.rail_bg, if p.dark { 197 } else { 179 }))
}

/// Over the video canvas the chrome needs a stable, legible background.
pub fn session_chrome(p: Palette) -> Frame {
    Frame::none().fill(p.rail_bg)
}

/// Install both styles once so egui can react to native system theme changes.
pub fn install_themes(ctx: &egui::Context) {
    for mode in [egui::Theme::Dark, egui::Theme::Light] {
        let dark = mode == egui::Theme::Dark;
        let p = Palette::for_mode(dark);
        let mut style = (*ctx.style_of(mode)).clone();
        style.spacing.item_spacing = Vec2::new(SM, XS);
        style.spacing.button_padding = Vec2::new(SM, XS);
        style.spacing.interact_size.y = CONTROL;
        style.spacing.combo_height = 240.0;
        style.spacing.scroll = egui::style::ScrollStyle {
            bar_width: 7.0,
            handle_min_length: CONTROL,
            ..egui::style::ScrollStyle::thin()
        };
        style.animation_time = 0.14;
        for (text_style, size, family) in [
            (TextStyle::Small, SMALL_TEXT, FontFamily::Proportional),
            (TextStyle::Body, BODY_TEXT, FontFamily::Proportional),
            (TextStyle::Button, BODY_TEXT, FontFamily::Proportional),
            (TextStyle::Heading, TITLE_TEXT, FontFamily::Proportional),
            (TextStyle::Monospace, BODY_TEXT, FontFamily::Monospace),
        ] {
            style
                .text_styles
                .insert(text_style, egui::FontId::new(size, family));
        }

        let mut visuals = if dark {
            egui::Visuals::dark()
        } else {
            egui::Visuals::light()
        };
        visuals.panel_fill = p.canvas;
        visuals.window_fill = p.card_bg;
        visuals.extreme_bg_color = p.input_bg;
        visuals.faint_bg_color = p.card_elevated;
        visuals.override_text_color = None;
        visuals.hyperlink_color = p.accent_text;
        visuals.warn_fg_color = p.warning_text;
        visuals.error_fg_color = p.danger_text;
        visuals.selection.bg_fill = p.accent_soft_bg;
        visuals.selection.stroke = Stroke::new(1.0_f32, p.accent_text);
        visuals.window_rounding = Rounding::same(PANEL_RADIUS);
        visuals.window_stroke = Stroke::new(1.0_f32, p.card_border);
        let shadow = Shadow {
            offset: Vec2::new(0.0, XS),
            blur: LG,
            spread: 0.0,
            color: Color32::from_black_alpha(if dark { 100 } else { 42 }),
        };
        visuals.window_shadow = shadow;
        visuals.popup_shadow = shadow;
        for (widget, bg, border, fg) in [
            (
                &mut visuals.widgets.noninteractive,
                p.card_bg,
                p.hairline,
                p.text_primary,
            ),
            (
                &mut visuals.widgets.inactive,
                p.btn_secondary_bg,
                p.btn_secondary_border,
                p.text_secondary,
            ),
            (
                &mut visuals.widgets.hovered,
                p.hover_bg,
                p.input_hover,
                p.text_primary,
            ),
            (
                &mut visuals.widgets.active,
                p.accent_soft_bg,
                p.input_focus,
                p.accent_text,
            ),
            (
                &mut visuals.widgets.open,
                p.hover_bg,
                p.input_focus,
                p.text_primary,
            ),
        ] {
            widget.rounding = Rounding::same(RADIUS);
            widget.expansion = 0.0;
            widget.bg_fill = bg;
            widget.weak_bg_fill = bg;
            widget.bg_stroke = Stroke::new(1.0_f32, border);
            widget.fg_stroke = Stroke::new(1.0_f32, fg);
        }
        style.visuals = visuals;
        ctx.set_style_of(mode, style);
    }
}

/// Loads system UI fonts with CJK and monospace fallbacks.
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

    if let Ok(bytes) = std::fs::read(r"C:\Windows\Fonts\segoeui.ttf") {
        fonts
            .font_data
            .insert("system_ui".to_owned(), FontData::from_owned(bytes));
        fonts
            .families
            .entry(FontFamily::Proportional)
            .or_default()
            .insert(0, "system_ui".to_owned());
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
    paint_brand_mark(ui.painter(), rect, p.accent, p.success_text);
}

/// Glass panels sit above the workspace lighting.
pub fn surface_card(p: Palette) -> Frame {
    Frame::none()
        .fill(translucent(p.card_bg, if p.dark { 178 } else { 193 }))
        .stroke(Stroke::new(1.0_f32, translucent(p.card_border, 171)))
        .rounding(Rounding::same(PANEL_RADIUS))
        .inner_margin(Margin::same(MD))
        .shadow(Shadow {
            offset: Vec2::new(0.0, XS),
            blur: MD,
            spread: 0.0,
            color: Color32::from_black_alpha(if p.dark { 31 } else { 17 }),
        })
}

pub fn inset_plate(p: Palette) -> Frame {
    Frame::none()
        .fill(translucent(p.plate_bg, if p.dark { 182 } else { 152 }))
        .stroke(Stroke::new(1.0_f32, translucent(p.plate_border, 144)))
        .rounding(Rounding::same(RADIUS))
        .inner_margin(Margin::symmetric(SM, XS))
}

pub fn viewer_overlay_frame(p: Palette) -> Frame {
    Frame::none()
        .fill(translucent(p.viewer_overlay_bg, 252))
        .stroke(Stroke::new(1.0_f32, p.viewer_overlay_border))
        .rounding(Rounding::same(PANEL_RADIUS))
        .inner_margin(Margin::same(MD))
        .shadow(Shadow {
            offset: Vec2::new(0.0, XS),
            blur: LG,
            spread: 0.0,
            color: Color32::from_black_alpha(if p.dark { 103 } else { 46 }),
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
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(CONTROL), Sense::click());
    let hovered = resp.hovered();
    if hovered {
        ui.painter()
            .rect_filled(rect, Rounding::same(RADIUS), p.track_bg);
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
    focus_ring(ui, &resp, rect, RADIUS, p);
    resp.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), a11y_label)
    });
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(a11y_label)
}

pub fn card_header(ui: &mut Ui, p: Palette, icon: Icon, title: &str, subtitle: Option<&str>) {
    ui.horizontal(|ui| {
        crate::icons::draw_icon(ui, icon, ICON, p.accent_text);
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 1.0;
            ui.label(
                RichText::new(title)
                    .size(SECTION_TEXT)
                    .strong()
                    .color(p.text_primary),
            );
            if let Some(sub) = subtitle {
                ui.label(RichText::new(sub).size(SMALL_TEXT).color(p.text_muted));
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
    let desired = Vec2::new(width, ROW);
    let (rect, resp) = ui.allocate_exact_size(desired, Sense::click());
    let hovered = resp.hovered();

    let fill = if selected {
        translucent(p.accent_soft_bg, 224)
    } else if hovered {
        translucent(p.hover_bg, 200)
    } else {
        Color32::TRANSPARENT
    };

    ui.painter().rect_filled(rect, Rounding::same(RADIUS), fill);
    if selected {
        // The accent edge remains distinct when a selected row is hovered.
        let bar = Rect::from_min_size(
            Pos2::new(rect.left() + 2.0, rect.center().y - 7.0),
            Vec2::new(2.0, 14.0),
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

    let text_start = rect.left() + 40.0;
    let text_end = rect.right() - if badge_dot { 24.0 } else { SM };
    let galley = egui::WidgetText::from(RichText::new(label).size(BODY_TEXT).color(fg))
        .into_galley(
            ui,
            Some(egui::TextWrapMode::Truncate),
            (text_end - text_start).max(0.0),
            egui::FontSelection::Default,
        );
    ui.painter().galley(
        Pos2::new(text_start, rect.center().y - galley.size().y / 2.0),
        galley,
        fg,
    );

    if badge_dot {
        ui.painter().circle_filled(
            Pos2::new(rect.right() - 14.0, rect.center().y),
            4.0,
            p.accent,
        );
    }

    focus_ring(ui, &resp, rect, RADIUS, p);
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
        .layout_no_wrap(label.to_string(), font, p.on_accent);
    let icon_w = if icon.is_some() { 20.0 } else { 0.0 };
    let content_w = icon_w + galley.size().x;
    let final_w = size.x.max(content_w + LG);
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(final_w, size.y), Sense::click());

    let fill = if resp.is_pointer_button_down_on() {
        p.accent_pressed
    } else if resp.hovered() {
        p.accent_hover
    } else {
        p.accent
    };
    ui.painter().rect_filled(rect, Rounding::same(RADIUS), fill);
    let start_x = rect.center().x - content_w * 0.5;
    if let Some(ic) = icon {
        let ir =
            Rect::from_center_size(Pos2::new(start_x + 7.5, rect.center().y), Vec2::splat(15.0));
        paint_icon(ui.painter(), ir, ic, p.on_accent);
    }
    ui.painter().galley(
        Pos2::new(start_x + icon_w, rect.center().y - galley.size().y * 0.5),
        galley,
        p.on_accent,
    );

    focus_ring(ui, &resp, rect, RADIUS, p);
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
            .rounding(Rounding::same(RADIUS))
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
    let w = ICON + text_gap + galley.size().x + 2.0 * SM;
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w.max(CONTROL), CONTROL), Sense::click());
    let hovered = resp.hovered();

    let fill = if resp.is_pointer_button_down_on() {
        p.accent_soft_bg
    } else if hovered {
        p.hover_bg
    } else if accent_tinted {
        p.accent_soft_bg
    } else if label.is_empty() {
        Color32::TRANSPARENT
    } else {
        translucent(p.btn_secondary_bg, 127)
    };
    let stroke = if accent_tinted || label.is_empty() {
        Stroke::NONE
    } else {
        Stroke::new(1.0_f32, translucent(p.btn_secondary_border, 144))
    };

    ui.painter().rect_filled(rect, Rounding::same(RADIUS), fill);
    if stroke != Stroke::NONE {
        ui.painter()
            .rect_stroke(rect, Rounding::same(RADIUS), stroke);
    }

    let ir = Rect::from_center_size(
        Pos2::new(rect.left() + SM + ICON / 2.0, rect.center().y),
        Vec2::splat(ICON),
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
                rect.left() + SM + ICON + text_gap,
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

    focus_ring(ui, &resp, rect, RADIUS, p);
    resp.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), label)
    });
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// Refined crimson danger button.
pub fn danger_button(ui: &mut Ui, p: Palette, label: &str, min_height: f32) -> Response {
    ui.add(
        egui::Button::new(RichText::new(label).size(12.5).strong().color(p.on_accent))
            .fill(p.danger_fill)
            .stroke(Stroke::NONE)
            .rounding(Rounding::same(RADIUS))
            .min_size(Vec2::new(0.0, min_height)),
    )
}

/// Status pill badge with glowing dot.
pub fn status_pill(ui: &mut Ui, dot: Color32, text: &str, bg: Color32, fg: Color32) {
    Frame::none()
        .fill(translucent(bg, 216))
        .rounding(Rounding::same(RADIUS))
        .inner_margin(Margin::symmetric(XS + 2.0, 2.0))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 5.0;
                let (rect, _) = ui.allocate_exact_size(Vec2::splat(6.0), Sense::hover());
                ui.painter().circle_filled(rect.center(), 2.5, dot);
                ui.label(RichText::new(text).color(fg).size(11.5).strong());
            });
        });
}

/// Subtle informational capability chip with vector icon (e.g. E2EE encrypted badge).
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
        let off_fill = p.switch_off;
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
        .rounding(Rounding::same(RADIUS))
        .inner_margin(Margin::symmetric(SM, 0.0))
        .show(ui, |ui| {
            ui.set_height(spec.height);
            ui.set_width((ui.available_width()).max(80.0));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if let Some(action) = trailing {
                    let (btn_icon, label, show_label) = match action {
                        InputAction::IconOnly(icon, label) => (icon, label, false),
                        InputAction::Labeled(icon, label) => (icon, label, true),
                    };
                    let btn_bg = Color32::TRANSPARENT;
                    let galley = show_label.then(|| {
                        ui.painter().layout_no_wrap(
                            label.to_owned(),
                            egui::FontId::proportional(11.5),
                            p.text_secondary,
                        )
                    });
                    let bh = (spec.height - XS).max(24.0);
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
                    ui.painter()
                        .rect_filled(brect, Rounding::same(RADIUS), bfill);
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
                    focus_ring(ui, &bresp, brect, RADIUS, p);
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
        .rounding(Rounding::same(RADIUS))
        .inner_margin(Margin::symmetric(10.0, 0.0))
        .show(ui, |ui| {
            ui.set_height(FIELD);
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                let inner_w = (width - 20.0).max(40.0);
                let r = ui.add_sized(
                    Vec2::new(inner_w, CONTROL),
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
        .fill(translucent(p.track_bg, 183))
        .stroke(Stroke::new(1.0_f32, translucent(p.card_border, 129)))
        .rounding(Rounding::same(RADIUS))
        .inner_margin(Margin::same(3.0))
        .show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = Vec2::new(3.0, 3.0);
                for &(val, icon, label, dot) in items {
                    let sel = *current == val;
                    let fg = if sel { p.accent_text } else { p.text_secondary };
                    let font = egui::FontId::proportional(12.0);
                    let galley = ui.painter().layout_no_wrap(label.to_string(), font, fg);
                    let dot_w = if dot { 10.0 } else { 0.0 };
                    let bw = ICON + XS + galley.size().x + dot_w + 2.0 * inset;
                    let (rect, resp) =
                        ui.allocate_exact_size(Vec2::new(bw, CONTROL), Sense::click());
                    let fill = if sel {
                        p.accent_soft_bg
                    } else if resp.hovered() {
                        p.hover_bg
                    } else {
                        Color32::TRANSPARENT
                    };
                    ui.painter().rect_filled(rect, Rounding::same(RADIUS), fill);
                    let ir = Rect::from_center_size(
                        Pos2::new(rect.left() + inset + ICON / 2.0, rect.center().y),
                        Vec2::splat(ICON),
                    );
                    paint_icon(ui.painter(), ir, icon, fg);
                    ui.painter().galley(
                        Pos2::new(
                            rect.left() + inset + ICON + XS,
                            rect.center().y - galley.size().y * 0.5,
                        ),
                        galley,
                        fg,
                    );
                    if dot {
                        ui.painter().circle_filled(
                            Pos2::new(rect.right() - 8.0, rect.center().y),
                            3.2,
                            p.accent_text,
                        );
                    }
                    focus_ring(ui, &resp, rect, RADIUS, p);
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
        .fill(translucent(p.track_bg, 183))
        .stroke(Stroke::new(1.0_f32, translucent(p.card_border, 129)))
        .rounding(Rounding::same(RADIUS))
        .inner_margin(Margin::same(3.0))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 3.0;
                for &(val, label) in items {
                    let sel = *current == val;
                    let fill = if sel {
                        p.accent_soft_bg
                    } else {
                        Color32::TRANSPARENT
                    };
                    let fg = if sel { p.accent_text } else { p.text_secondary };
                    let btn = egui::Button::new(RichText::new(label).size(12.0).color(fg))
                        .fill(fill)
                        .stroke(Stroke::NONE)
                        .rounding(Rounding::same(RADIUS))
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

#[cfg(test)]
mod tests {
    use super::*;

    fn relative_luminance(color: Color32) -> f32 {
        let linear = |channel: u8| {
            let value = f32::from(channel) / 255.0;
            if value <= 0.04045 {
                value / 12.92
            } else {
                ((value + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * linear(color.r()) + 0.7152 * linear(color.g()) + 0.0722 * linear(color.b())
    }

    fn assert_readable(foreground: Color32, background: Color32) {
        let fg = relative_luminance(foreground);
        let bg = relative_luminance(background);
        assert!(
            (fg.max(bg) + 0.05) / (fg.min(bg) + 0.05) >= 4.5,
            "insufficient contrast for {foreground:?} on {background:?}"
        );
    }

    #[test]
    fn theme_text_pairs_meet_normal_text_contrast() {
        for dark in [false, true] {
            let p = Palette::for_mode(dark);
            for (foreground, background) in [
                (p.text_primary, p.canvas),
                (p.text_secondary, p.rail_bg),
                (p.text_muted, p.card_bg),
                (p.accent_text, p.accent_soft_bg),
                (p.success_text, p.success_soft_bg),
                (p.warning_text, p.warning_soft_bg),
                (p.danger_text, p.danger_soft_bg),
                (p.on_accent, p.accent),
                (p.on_accent, p.accent_hover),
                (p.on_accent, p.danger_fill),
            ] {
                assert_readable(foreground, background);
            }
        }
    }

    #[test]
    fn glass_text_remains_readable_over_the_workspace_lighting() {
        fn composite(foreground: Color32, background: Color32) -> Color32 {
            let behind = background.gamma_multiply(1.0 - f32::from(foreground.a()) / 255.0);
            Color32::from_rgb(
                foreground.r().saturating_add(behind.r()),
                foreground.g().saturating_add(behind.g()),
                foreground.b().saturating_add(behind.b()),
            )
        }

        for p in [Palette::for_mode(false), Palette::for_mode(true)] {
            for backdrop in [p.canvas, p.glow_primary, p.glow_secondary] {
                let panel = composite(surface_card(p).fill, backdrop);
                assert_readable(p.text_muted, panel);
                assert_readable(p.text_muted, composite(inset_plate(p).fill, panel));
                assert_readable(p.text_secondary, composite(shell_glass(p).fill, backdrop));
            }
            for backdrop in [Color32::BLACK, Color32::WHITE] {
                assert_readable(
                    p.viewer_text_muted,
                    composite(viewer_overlay_frame(p).fill, backdrop),
                );
            }
        }
    }
}
