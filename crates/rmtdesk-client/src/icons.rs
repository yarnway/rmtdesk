use std::f32::consts::PI;

use eframe::egui::{self, Color32, Painter, Pos2, Rect, Rounding, Sense, Stroke, Ui, Vec2};

/// Crisp geometric vector icons drawn natively via `egui::Painter` (Lucide / SF-Symbols aesthetic).
/// Scales cleanly across all Windows/macOS DPI factors with zero font-emoji inconsistencies.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Icon {
    Remote,
    Devices,
    Settings,
    Sliders,
    Shield,
    Keyboard,
    Network,
    Info,
    Copy,
    Refresh,
    Eye,
    EyeOff,
    Edit,
    Key,
    Monitor,
    Mouse,
    Lock,
    Check,
    Close,
    Download,
    ExternalLink,
    VolumeOn,
    VolumeOff,
    Star,
    StarFilled,
    Fullscreen,
    ArrowRight,
    Folder,
    Sidebar,
    More,
}

/// Allocates a square slot and paints a crisp anti-aliased vector icon.
pub fn draw_icon(ui: &mut Ui, icon: Icon, size: f32, color: Color32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(size), Sense::hover());
    paint_icon(ui.painter(), rect, icon, color);
}

/// Paints a bespoke RMTDesk vector brand mark (layered remote monitor + live link arc).
pub fn paint_brand_mark(painter: &Painter, rect: Rect, bg: Color32, accent_light: Color32) {
    let r = rect.width() * 0.26;
    painter.rect_filled(rect, Rounding::same(r), bg);
    // Subtle top sheen border
    painter.rect_stroke(
        rect.shrink(0.5),
        Rounding::same(r),
        Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(255, 255, 255, 42)),
    );

    let s = rect.width();
    let cx = rect.center().x;
    let cy = rect.center().y;
    let sw = (s * 0.08).max(1.4);
    let fg = Stroke::new(sw, Color32::WHITE);

    // Outer display bezel
    let mon = Rect::from_center_size(Pos2::new(cx, cy - s * 0.06), Vec2::new(s * 0.56, s * 0.39));
    painter.rect_stroke(mon, Rounding::same(s * 0.08), fg);

    // Stand bar
    painter.line_segment(
        [
            Pos2::new(cx - s * 0.14, cy + s * 0.24),
            Pos2::new(cx + s * 0.14, cy + s * 0.24),
        ],
        fg,
    );
    painter.line_segment(
        [Pos2::new(cx, cy + s * 0.14), Pos2::new(cx, cy + s * 0.24)],
        fg,
    );

    // Inner live remote pulse dot + chevron inside screen
    let dot_r = (s * 0.055).max(1.5);
    painter.circle_filled(Pos2::new(cx - s * 0.11, cy - s * 0.06), dot_r, accent_light);
    let chev_x = cx + s * 0.04;
    let chev_y = cy - s * 0.06;
    let d = s * 0.075;
    painter.line_segment(
        [Pos2::new(chev_x, chev_y - d), Pos2::new(chev_x + d, chev_y)],
        Stroke::new((sw * 0.9).max(1.2), Color32::WHITE),
    );
    painter.line_segment(
        [Pos2::new(chev_x + d, chev_y), Pos2::new(chev_x, chev_y + d)],
        Stroke::new((sw * 0.9).max(1.2), Color32::WHITE),
    );
}

pub fn paint_icon(painter: &Painter, rect: Rect, icon: Icon, color: Color32) {
    let s = rect.width().min(rect.height());
    let sw = (s * 0.105).clamp(1.25, 2.2);
    let stroke = Stroke::new(sw, color);
    let p = |nx: f32, ny: f32| {
        Pos2::new(
            rect.left() + nx * rect.width(),
            rect.top() + ny * rect.height(),
        )
    };

    match icon {
        Icon::Remote | Icon::Monitor => {
            let screen = Rect::from_min_max(p(0.10, 0.16), p(0.90, 0.68));
            painter.rect_stroke(screen, Rounding::same(s * 0.12), stroke);
            painter.line_segment([p(0.50, 0.68), p(0.50, 0.85)], stroke);
            painter.line_segment([p(0.30, 0.85), p(0.70, 0.85)], stroke);
            if icon == Icon::Remote {
                // Inner connection chevron
                painter.line_segment([p(0.38, 0.34), p(0.50, 0.42)], stroke);
                painter.line_segment([p(0.50, 0.42), p(0.38, 0.50)], stroke);
                painter.line_segment([p(0.54, 0.50), p(0.65, 0.50)], stroke);
            }
        }
        Icon::Devices => {
            // Back desktop monitor
            let back = Rect::from_min_max(p(0.10, 0.16), p(0.74, 0.60));
            painter.rect_stroke(back, Rounding::same(s * 0.10), stroke);
            painter.line_segment([p(0.28, 0.74), p(0.56, 0.74)], stroke);
            painter.line_segment([p(0.42, 0.60), p(0.42, 0.74)], stroke);
            // Front tablet/node overlay
            let front = Rect::from_min_max(p(0.56, 0.42), p(0.90, 0.86));
            painter.rect_stroke(front, Rounding::same(s * 0.10), stroke);
            painter.circle_filled(p(0.73, 0.76), (s * 0.045).max(1.0), color);
        }
        Icon::Settings => {
            let c = p(0.50, 0.50);
            let outer_r = s * 0.37;
            let inner_r = s * 0.15;
            painter.circle_stroke(c, outer_r * 0.78, stroke);
            painter.circle_stroke(c, inner_r, stroke);
            for i in 0..8 {
                let a = (i as f32) * (PI / 4.0);
                let (sin_a, cos_a) = a.sin_cos();
                let p0 = Pos2::new(c.x + cos_a * outer_r * 0.78, c.y + sin_a * outer_r * 0.78);
                let p1 = Pos2::new(
                    c.x + cos_a * (outer_r + sw * 0.55),
                    c.y + sin_a * (outer_r + sw * 0.55),
                );
                painter.line_segment([p0, p1], Stroke::new(sw * 1.15, color));
            }
        }
        Icon::Sliders => {
            for (y, kx) in [(0.26, 0.36), (0.50, 0.66), (0.74, 0.44)] {
                painter.line_segment([p(0.12, y), p(kx - 0.08, y)], stroke);
                painter.line_segment([p(kx + 0.08, y), p(0.88, y)], stroke);
                painter.circle_stroke(p(kx, y), s * 0.08, stroke);
            }
        }
        Icon::Shield => {
            let pts = vec![
                p(0.50, 0.10),
                p(0.84, 0.24),
                p(0.84, 0.50),
                p(0.74, 0.72),
                p(0.50, 0.90),
                p(0.26, 0.72),
                p(0.16, 0.50),
                p(0.16, 0.24),
            ];
            painter.add(egui::Shape::closed_line(pts, stroke));
            // Check inside shield
            painter.line_segment([p(0.36, 0.51), p(0.46, 0.61)], stroke);
            painter.line_segment([p(0.46, 0.61), p(0.66, 0.39)], stroke);
        }
        Icon::Keyboard => {
            let box_r = Rect::from_min_max(p(0.08, 0.24), p(0.92, 0.76));
            painter.rect_stroke(box_r, Rounding::same(s * 0.12), stroke);
            let dot = (s * 0.042).max(1.0);
            for x in [0.24, 0.41, 0.59, 0.76] {
                painter.circle_filled(p(x, 0.41), dot, color);
            }
            painter.line_segment([p(0.28, 0.61), p(0.72, 0.61)], stroke);
        }
        Icon::Network => {
            let c = p(0.50, 0.50);
            let r = s * 0.38;
            painter.circle_stroke(c, r, stroke);
            painter.line_segment([p(0.12, 0.50), p(0.88, 0.50)], stroke);
            painter.line_segment([p(0.50, 0.12), p(0.50, 0.88)], stroke);
            // Vertical ellipse arcs
            draw_ellipse_arc(painter, c, r * 0.50, r, stroke);
        }
        Icon::Info => {
            painter.circle_stroke(p(0.50, 0.50), s * 0.38, stroke);
            painter.circle_filled(p(0.50, 0.31), (s * 0.055).max(1.1), color);
            painter.line_segment([p(0.50, 0.46), p(0.50, 0.71)], stroke);
        }
        Icon::Copy => {
            let front = Rect::from_min_max(p(0.34, 0.34), p(0.86, 0.86));
            painter.rect_stroke(front, Rounding::same(s * 0.10), stroke);
            let pts = vec![
                p(0.66, 0.34),
                p(0.66, 0.16),
                p(0.16, 0.16),
                p(0.16, 0.66),
                p(0.34, 0.66),
            ];
            painter.add(egui::Shape::line(pts, stroke));
        }
        Icon::Refresh => {
            let c = p(0.50, 0.50);
            let r = s * 0.34;
            draw_arc(painter, c, r, -0.35 * PI, 1.35 * PI, stroke);
            // Arrow head
            let tip = Pos2::new(c.x + (-0.35 * PI).cos() * r, c.y + (-0.35 * PI).sin() * r);
            painter.line_segment([tip, Pos2::new(tip.x - s * 0.14, tip.y - s * 0.04)], stroke);
            painter.line_segment([tip, Pos2::new(tip.x - s * 0.01, tip.y + s * 0.15)], stroke);
        }
        Icon::Eye | Icon::EyeOff => {
            let c = p(0.50, 0.50);
            let pts_top = (0..=12)
                .map(|i| {
                    let t = i as f32 / 12.0;
                    let x = 0.10 + t * 0.80;
                    let y = 0.50 - (t * PI).sin() * 0.26;
                    p(x, y)
                })
                .collect();
            let pts_bot = (0..=12)
                .map(|i| {
                    let t = i as f32 / 12.0;
                    let x = 0.10 + t * 0.80;
                    let y = 0.50 + (t * PI).sin() * 0.26;
                    p(x, y)
                })
                .collect();
            painter.add(egui::Shape::line(pts_top, stroke));
            painter.add(egui::Shape::line(pts_bot, stroke));
            painter.circle_stroke(c, s * 0.13, stroke);
            if icon == Icon::EyeOff {
                painter.line_segment([p(0.16, 0.82), p(0.84, 0.18)], stroke);
            }
        }
        Icon::Edit => {
            let pts = vec![
                p(0.18, 0.82),
                p(0.24, 0.58),
                p(0.68, 0.14),
                p(0.86, 0.32),
                p(0.42, 0.76),
            ];
            painter.add(egui::Shape::closed_line(pts, stroke));
            painter.line_segment([p(0.58, 0.24), p(0.76, 0.42)], stroke);
        }
        Icon::Key => {
            painter.circle_stroke(p(0.32, 0.50), s * 0.18, stroke);
            painter.line_segment([p(0.50, 0.50), p(0.88, 0.50)], stroke);
            painter.line_segment([p(0.72, 0.50), p(0.72, 0.66)], stroke);
            painter.line_segment([p(0.86, 0.50), p(0.86, 0.64)], stroke);
        }
        Icon::Mouse => {
            let pts = vec![
                p(0.22, 0.14),
                p(0.22, 0.80),
                p(0.42, 0.62),
                p(0.56, 0.86),
                p(0.68, 0.80),
                p(0.54, 0.56),
                p(0.80, 0.56),
            ];
            painter.add(egui::Shape::closed_line(pts, stroke));
        }
        Icon::Lock => {
            let body = Rect::from_min_max(p(0.20, 0.46), p(0.80, 0.88));
            painter.rect_stroke(body, Rounding::same(s * 0.10), stroke);
            draw_arc(painter, p(0.50, 0.46), s * 0.18, PI, 2.0 * PI, stroke);
            painter.line_segment([p(0.32, 0.46), p(0.32, 0.36)], stroke);
            painter.line_segment([p(0.68, 0.46), p(0.68, 0.36)], stroke);
        }
        Icon::Check => {
            painter.line_segment([p(0.20, 0.52), p(0.42, 0.74)], stroke);
            painter.line_segment([p(0.42, 0.74), p(0.82, 0.28)], stroke);
        }
        Icon::Close => {
            painter.line_segment([p(0.24, 0.24), p(0.76, 0.76)], stroke);
            painter.line_segment([p(0.76, 0.24), p(0.24, 0.76)], stroke);
        }
        Icon::Download => {
            painter.line_segment([p(0.50, 0.16), p(0.50, 0.66)], stroke);
            painter.line_segment([p(0.32, 0.48), p(0.50, 0.66)], stroke);
            painter.line_segment([p(0.68, 0.48), p(0.50, 0.66)], stroke);
            painter.line_segment([p(0.18, 0.82), p(0.82, 0.82)], stroke);
        }
        Icon::ExternalLink => {
            let pts = vec![
                p(0.48, 0.22),
                p(0.18, 0.22),
                p(0.18, 0.82),
                p(0.78, 0.82),
                p(0.78, 0.52),
            ];
            painter.add(egui::Shape::line(pts, stroke));
            painter.line_segment([p(0.48, 0.52), p(0.84, 0.16)], stroke);
            painter.line_segment([p(0.62, 0.16), p(0.84, 0.16)], stroke);
            painter.line_segment([p(0.84, 0.16), p(0.84, 0.38)], stroke);
        }
        Icon::VolumeOn => {
            let spk = vec![
                p(0.14, 0.38),
                p(0.32, 0.38),
                p(0.52, 0.20),
                p(0.52, 0.80),
                p(0.32, 0.62),
                p(0.14, 0.62),
            ];
            painter.add(egui::Shape::closed_line(spk, stroke));
            draw_arc(
                painter,
                p(0.56, 0.50),
                s * 0.18,
                -0.35 * PI,
                0.35 * PI,
                stroke,
            );
            draw_arc(
                painter,
                p(0.56, 0.50),
                s * 0.30,
                -0.38 * PI,
                0.38 * PI,
                stroke,
            );
        }
        Icon::VolumeOff => {
            let spk = vec![
                p(0.14, 0.38),
                p(0.32, 0.38),
                p(0.52, 0.20),
                p(0.52, 0.80),
                p(0.32, 0.62),
                p(0.14, 0.62),
            ];
            painter.add(egui::Shape::closed_line(spk, stroke));
            painter.line_segment([p(0.64, 0.38), p(0.86, 0.62)], stroke);
            painter.line_segment([p(0.86, 0.38), p(0.64, 0.62)], stroke);
        }
        Icon::Star | Icon::StarFilled => {
            let center = p(0.50, 0.50);
            let pts: Vec<Pos2> = (0..10)
                .map(|i| {
                    let angle = -PI * 0.5 + (i as f32) * (PI / 5.0);
                    let r = if i % 2 == 0 { s * 0.42 } else { s * 0.18 };
                    Pos2::new(center.x + angle.cos() * r, center.y + angle.sin() * r)
                })
                .collect();
            if icon == Icon::StarFilled {
                for (i, &pt) in pts.iter().enumerate() {
                    let next = pts[(i + 1) % pts.len()];
                    painter.add(egui::Shape::convex_polygon(
                        vec![center, pt, next],
                        color,
                        Stroke::NONE,
                    ));
                }
            }
            painter.add(egui::Shape::closed_line(pts, stroke));
        }
        Icon::Fullscreen => {
            for (ax, ay, bx, by, cx, cy) in [
                (0.16, 0.34, 0.16, 0.16, 0.34, 0.16),
                (0.66, 0.16, 0.84, 0.16, 0.84, 0.34),
                (0.84, 0.66, 0.84, 0.84, 0.66, 0.84),
                (0.34, 0.84, 0.16, 0.84, 0.16, 0.66),
            ] {
                painter.add(egui::Shape::line(
                    vec![p(ax, ay), p(bx, by), p(cx, cy)],
                    stroke,
                ));
            }
        }
        Icon::ArrowRight => {
            painter.line_segment([p(0.20, 0.50), p(0.80, 0.50)], stroke);
            painter.line_segment([p(0.56, 0.26), p(0.80, 0.50)], stroke);
            painter.line_segment([p(0.56, 0.74), p(0.80, 0.50)], stroke);
        }
        Icon::Folder => {
            let pts = vec![
                p(0.12, 0.24),
                p(0.40, 0.24),
                p(0.49, 0.34),
                p(0.88, 0.34),
                p(0.88, 0.80),
                p(0.12, 0.80),
            ];
            painter.add(egui::Shape::closed_line(pts, stroke));
        }
        Icon::Sidebar => {
            let bounds = rect.shrink(s * 0.12);
            painter.rect_stroke(bounds, Rounding::same(s * 0.12), stroke);
            let x = bounds.left() + bounds.width() * 0.35;
            painter.line_segment(
                [Pos2::new(x, bounds.top()), Pos2::new(x, bounds.bottom())],
                stroke,
            );
        }
        Icon::More => {
            for offset in [-0.24, 0.0, 0.24] {
                painter.circle_filled(rect.center() + Vec2::new(offset * s, 0.0), s * 0.065, color);
            }
        }
    }
}

fn draw_arc(
    painter: &Painter,
    center: Pos2,
    radius: f32,
    start_rad: f32,
    end_rad: f32,
    stroke: Stroke,
) {
    let steps = 16usize;
    let pts: Vec<Pos2> = (0..=steps)
        .map(|i| {
            let t = i as f32 / steps as f32;
            let a = start_rad + (end_rad - start_rad) * t;
            Pos2::new(center.x + a.cos() * radius, center.y + a.sin() * radius)
        })
        .collect();
    painter.add(egui::Shape::line(pts, stroke));
}

fn draw_ellipse_arc(painter: &Painter, center: Pos2, rx: f32, ry: f32, stroke: Stroke) {
    let steps = 24usize;
    let pts: Vec<Pos2> = (0..=steps)
        .map(|i| {
            let a = (i as f32 / steps as f32) * 2.0 * PI;
            Pos2::new(center.x + a.cos() * rx, center.y + a.sin() * ry)
        })
        .collect();
    painter.add(egui::Shape::closed_line(pts, stroke));
}
