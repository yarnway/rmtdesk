use eframe::egui::{self, epaint::Vertex, pos2, vec2, Color32, LayerId, Mesh, Pos2, Rect, Shape};

use super::{lerp_color, Palette};

/// The workspace lighting is a static mesh. Resize and theme changes invalidate it.
#[derive(Default)]
pub(crate) struct GlassBackdrop {
    cached: Option<BackdropMesh>,
}

struct BackdropMesh {
    rect: Rect,
    dark: bool,
    mesh: Mesh,
}

impl GlassBackdrop {
    pub fn paint(&mut self, ctx: &egui::Context, palette: Palette) {
        let rect = ctx.screen_rect();
        if self
            .cached
            .as_ref()
            .is_none_or(|cache| cache.rect != rect || cache.dark != palette.dark)
        {
            self.cached = Some(BackdropMesh {
                rect,
                dark: palette.dark,
                mesh: mesh(rect, palette),
            });
        }
        if let Some(cache) = &self.cached {
            ctx.layer_painter(LayerId::background())
                .add(Shape::Mesh(cache.mesh.clone()));
        }
    }
}

fn mesh(rect: Rect, palette: Palette) -> Mesh {
    const STEPS: u32 = 12;
    let mut mesh = Mesh::default();
    for y in 0..=STEPS {
        for x in 0..=STEPS {
            let u = x as f32 / STEPS as f32;
            let v = y as f32 / STEPS as f32;
            mesh.vertices.push(Vertex {
                pos: rect.min + vec2(u * rect.width(), v * rect.height()),
                uv: egui::epaint::WHITE_UV,
                color: lighting(palette, u, v),
            });
            if x < STEPS && y < STEPS {
                let i = y * (STEPS + 1) + x;
                let below = i + STEPS + 1;
                mesh.add_triangle(i, i + 1, below);
                mesh.add_triangle(i + 1, below + 1, below);
            }
        }
    }
    mesh
}

fn lighting(palette: Palette, x: f32, y: f32) -> Color32 {
    let position = pos2(x, y);
    let light = |center: Pos2, radius: f32| {
        let fade = (1.0 - position.distance(center) / radius).max(0.0);
        fade * fade * (3.0 - 2.0 * fade)
    };
    let primary = light(pos2(0.28, 0.05), 0.72);
    let secondary = light(pos2(0.94, 0.87), 0.68);
    lerp_color(
        lerp_color(palette.canvas, palette.glow_primary, primary),
        palette.glow_secondary,
        secondary,
    )
}
