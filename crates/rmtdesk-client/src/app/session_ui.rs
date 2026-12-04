use eframe::egui::{
    self, Align, Align2, Color32, Frame, Layout, Margin, RichText, Sense, Stroke, Vec2,
};

use crate::icons::{draw_icon, Icon};
use crate::theme::{card_header, secondary_button, surface_card, Palette};

pub(super) fn session_card(p: Palette) -> Frame {
    surface_card(p).inner_margin(Margin::symmetric(18.0, 14.0))
}

pub(super) fn session_modal(
    ctx: &egui::Context,
    id: &'static str,
    p: Palette,
    content: impl FnOnce(&mut egui::Ui),
) {
    let screen = ctx.screen_rect();
    egui::Area::new(egui::Id::new((id, "scrim")))
        .fixed_pos(screen.min)
        .movable(false)
        .constrain(false)
        .order(egui::Order::Foreground)
        .show(ctx, |ui| {
            ui.allocate_rect(screen, Sense::click());
            ui.painter().rect_filled(
                screen,
                0.0,
                Color32::from_black_alpha(if p.dark { 155 } else { 104 }),
            );
        });
    egui::Area::new(egui::Id::new(id))
        .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
        .movable(false)
        .order(egui::Order::Foreground)
        .show(ctx, |ui| {
            session_card(p).show(ui, |ui| {
                ui.set_width((screen.width() - 60.0).min(406.0));
                content(ui);
            });
        });
}

pub(super) fn session_heading(
    ui: &mut egui::Ui,
    p: Palette,
    icon: Icon,
    title: &str,
    detail: Option<&str>,
) {
    card_header(ui, p, icon, title, detail);
}

pub(super) fn pending_connection_row(
    ui: &mut egui::Ui,
    p: Palette,
    height: f32,
    status: &str,
    cancel: &str,
) -> bool {
    ui.allocate_ui_with_layout(
        Vec2::new(ui.available_width(), height),
        Layout::right_to_left(Align::Center),
        |ui| {
            let cancel = secondary_button(ui, p, cancel, height).clicked();
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                ui.add(egui::Spinner::new().size(14.0).color(p.accent_text));
                ui.add(
                    egui::Label::new(RichText::new(status).size(13.0).color(p.text_secondary))
                        .truncate(),
                );
            });
            cancel
        },
    )
    .inner
}

pub(super) fn session_section_label(ui: &mut egui::Ui, p: Palette, label: &str) {
    ui.label(
        RichText::new(label)
            .size(12.0)
            .strong()
            .color(p.text_secondary),
    );
}

pub(super) fn connection_error(ui: &mut egui::Ui, p: Palette, detail: &str) -> egui::Response {
    Frame::none()
        .fill(p.danger_soft_bg)
        .stroke(Stroke::new(1.0_f32, p.danger.gamma_multiply(0.65)))
        .rounding(8.0)
        .inner_margin(Margin::symmetric(10.0, 8.0))
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.horizontal_top(|ui| {
                draw_icon(ui, Icon::Info, 15.0, p.danger_text);
                ui.add(
                    egui::Label::new(RichText::new(detail).size(12.0).color(p.danger_text)).wrap(),
                );
            });
        })
        .response
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pending_connection_keeps_the_height_of_the_connect_button() {
        let ctx = egui::Context::default();
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                Vec2::new(460.0, 800.0),
            )),
            ..Default::default()
        };
        let _ = ctx.run(input, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let start = ui.next_widget_position().y;
                let idle_height = 38.0;
                let cancelled = pending_connection_row(
                    ui,
                    Palette::for_mode(true),
                    idle_height,
                    "Waiting for approval",
                    "Cancel",
                );
                let height = ui.next_widget_position().y - start - ui.spacing().item_spacing.y;
                assert_eq!(height, idle_height);
                assert!(!cancelled);
            });
        });
    }
}
