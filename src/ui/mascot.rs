//! A click on the logo in "About": a guest jumps out of it into the middle of
//! the window, and back on the next click or Escape.
use eframe::egui::{self, Color32, Context, Id, Pos2, Rect, Sense, Vec2};

use crate::ui::fitted;

const PICTURE: &[u8] = include_bytes!("../../assets/mascot.webp");
const KEY: &str = "vk-fast-mascot";
/// Seconds until it stands still, and for its way back.
const SETTLED: f32 = 1.5;
const LEAVING: f32 = 0.22;

#[derive(Clone, Copy)]
struct Visit {
    /// The size of its picture, kept while the window is resized.
    pixels: u32,
    /// The last pass it was drawn in: left with the page, it is gone.
    pass: u64,
    came: Option<f64>,
    leaves: Option<f64>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Pose {
    center: Pos2,
    side: f32,
    angle: f32,
    opacity: f32,
}

fn visit_id() -> Id {
    Id::new("mascot-visit")
}

fn source() -> Option<image::RgbaImage> {
    let picture = image::load_from_memory_with_format(PICTURE, image::ImageFormat::WebP);
    picture.ok().map(image::DynamicImage::into_rgba8)
}

fn full_side(window: Rect) -> f32 {
    (window.size().min_elem() * 0.6).min(420.0)
}

/// The logo with its guest.
pub fn logo(ui: &mut egui::Ui, size: f32) {
    let logo = crate::ui::app_icon::show(ui, size).interact(Sense::click());
    let ctx = ui.ctx();
    if logo.clicked() {
        let side = full_side(ctx.viewport_rect()) * ctx.pixels_per_point();
        let visit = Visit {
            pixels: side.round() as u32,
            pass: ctx.cumulative_pass_nr(),
            came: None,
            leaves: None,
        };
        ctx.data_mut(|data| data.insert_temp(visit_id(), visit));
    }
    show(ctx, logo.rect);
}

/// Sends it away at once, with its picture.
pub fn forget(ctx: &Context) {
    ctx.data_mut(|data| data.remove::<Visit>(visit_id()));
    fitted::forget(ctx, KEY);
}

fn show(ctx: &Context, logo: Rect) {
    let Some(mut visit) = ctx.data(|data| data.get_temp::<Visit>(visit_id())) else {
        return;
    };
    let pass = ctx.cumulative_pass_nr();
    let now = ctx.input(|input| input.time);
    let gone = visit
        .leaves
        .is_some_and(|leaves| (now - leaves) as f32 >= LEAVING);
    if gone || pass > visit.pass + 1 {
        forget(ctx);
        return;
    }
    visit.pass = pass;
    if let Some(texture) = fitted::texture(ctx, KEY, visit.pixels, source) {
        let window = ctx.viewport_rect();
        let came = *visit.came.get_or_insert(now);
        let stayed = (visit.leaves.unwrap_or(now) - came) as f32;
        let mut pose = arriving(logo, window, stayed);
        if let Some(leaves) = visit.leaves {
            pose = leaving(pose, logo, (now - leaves) as f32 / LEAVING);
        }
        let clicked = egui::Area::new(Id::new("mascot"))
            .order(egui::Order::Foreground)
            .fixed_pos(window.min)
            .constrain(false)
            .fade_in(false)
            .interactable(visit.leaves.is_none())
            .show(ctx, |ui| {
                let response = ui.allocate_rect(window, Sense::click());
                let mut rect = Rect::from_center_size(pose.center, Vec2::splat(pose.side));
                if visit.leaves.is_none() && stayed >= SETTLED {
                    // Still, it lies on whole pixels and is sharp.
                    let pixel = ctx.pixels_per_point();
                    let corner = (rect.min.to_vec2() * pixel).round() / pixel;
                    rect = Rect::from_min_size(corner.to_pos2(), rect.size());
                }
                egui::Image::from_texture((texture.id(), rect.size()))
                    .rotate(pose.angle, Vec2::splat(0.5))
                    .tint(Color32::WHITE.gamma_multiply(pose.opacity))
                    .paint_at(ui, rect);
                response.clicked()
            })
            .inner;
        if visit.leaves.is_none() {
            let escape =
                ctx.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::Escape));
            if clicked || escape {
                visit.leaves = Some(now);
            }
        }
        if visit.leaves.is_some() || stayed < SETTLED {
            ctx.request_repaint();
        }
    }
    ctx.data_mut(|data| data.insert_temp(visit_id(), visit));
}

/// Out of the logo with a bounce, swinging ever less.
fn arriving(logo: Rect, window: Rect, time: f32) -> Pose {
    let full = full_side(window);
    if time >= SETTLED {
        return Pose {
            center: window.center(),
            side: full,
            angle: 0.0,
            opacity: 1.0,
        };
    }
    let way = 1.0 - (1.0 - (time / 0.35).min(1.0)).powi(3);
    let grown = 1.0 - (-9.0 * time).exp() * (13.0 * time).cos();
    Pose {
        center: logo.center().lerp(window.center(), way),
        side: egui::lerp(logo.width()..=full, grown),
        angle: 0.3 * (-4.0 * time).exp() * (12.0 * time).sin(),
        opacity: (time / 0.08).min(1.0),
    }
}

/// Back into the logo from wherever it was.
fn leaving(from: Pose, logo: Rect, part: f32) -> Pose {
    let part = part.clamp(0.0, 1.0);
    let way = part * part;
    Pose {
        center: from.center.lerp(logo.center(), way),
        side: egui::lerp(from.side..=logo.width(), way),
        angle: egui::lerp(from.angle..=-0.4, way),
        opacity: from.opacity * (1.0 - way * way),
    }
}

#[cfg(test)]
mod tests;
