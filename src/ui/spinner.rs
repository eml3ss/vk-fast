//! The ring every loading place shows: an arc with round ends that stretches,
//! runs ahead of itself and pulls its tail in, while all of it turns.
use eframe::egui::{self, Color32, Rect, Response, Sense, Stroke, Ui, emath::easing};
use std::f64::consts::TAU;

use crate::ui::icons;

/// One size and one grey everywhere; only where it takes the place of an icon
/// on a button does it have the icon's ([`Spinner::paint_at`]).
pub const SIZE: f32 = 16.0;
/// One stretch and one pull take this long, in seconds.
const CYCLE: f64 = 1.4;
/// And one even turn of the whole ring under them.
const TURN: f64 = 2.2;
/// The arc at its shortest, and how much further its head runs, in radians.
const SHORT: f64 = 0.5;
const REACH: f64 = 4.5;
/// The part of a cycle each end moves for: the head first, the tail last.
const PART: f64 = 0.65;

#[must_use = "add it to a ui"]
#[derive(Default)]
pub struct Spinner {
    color: Option<Color32>,
}

impl Spinner {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn color(mut self, color: Color32) -> Self {
        self.color = Some(color);
        self
    }

    pub fn paint_at(&self, ui: &Ui, rect: Rect) {
        if !ui.is_rect_visible(rect) {
            return;
        }
        ui.ctx().request_repaint();
        let color = self.color.unwrap_or_else(crate::ui::theme::muted);
        let size = rect.width().min(rect.height());
        let width = (size * 0.11).clamp(1.6, 3.0);
        let radius = (size - width) * 0.5 - 0.5;
        if radius <= 0.0 {
            return;
        }
        let (tail, length) = arc(shown_for(ui));
        let steps = (length / 0.12).ceil();
        let points: Vec<_> = (0..=steps as usize)
            .map(|step| {
                let angle = tail + length * step as f64 / steps;
                rect.center() + radius * egui::Vec2::angled(angle as f32)
            })
            .collect();
        ui.painter()
            .add(egui::Shape::mesh(icons::capped_stroke_mesh(
                &points,
                Stroke::new(width, color),
                ui.ctx().pixels_per_point(),
            )));
    }
}

/// How long a page may be read before its title tells it, in seconds, and how
/// long the sign takes to come up.
const PATIENCE: f64 = 0.5;
const FADE: f32 = 0.15;

/// How visible the sign of a page being read, for the first time or again, is:
/// a quick answer is not told at all, so nothing blinks beside the title.
pub fn late(ui: &Ui, salt: &'static str, busy: bool) -> f32 {
    let id = egui::Id::new(("spinner-late", salt));
    let now = ui.input(|input| input.time);
    let waited = ui.data_mut(|data| {
        if !busy {
            data.remove::<f64>(id);
            return 0.0;
        }
        let since = data.get_temp_mut_or(id, now);
        // A window made anew counts its time from zero again.
        *since = since.min(now);
        now - *since
    });
    let due = busy && waited >= PATIENCE;
    if busy && !due {
        let left = std::time::Duration::from_secs_f64(PATIENCE - waited);
        ui.ctx().request_repaint_after(left);
    }
    ui.ctx().animate_bool_with_time(id, due, FADE)
}

/// That sign: a small one after the title, or in place of the number there.
/// `at` is its left side on the middle of that line of text, set in `font`. It
/// stands level with the small letters it follows, not with the capital.
pub fn beside_title(ui: &Ui, at: egui::Pos2, font: egui::FontId, shown: f32) {
    if shown > 0.0 {
        let letter = ui
            .painter()
            .layout_no_wrap("x".to_owned(), font, Color32::PLACEHOLDER);
        let lower = letter.mesh_bounds.center().y - letter.size().y * 0.5;
        let place =
            Rect::from_center_size(at + egui::vec2(SIZE * 0.5, lower), egui::Vec2::splat(SIZE));
        let color = crate::ui::theme::muted().gamma_multiply(shown);
        Spinner::new().color(color).paint_at(ui, place);
    }
}

/// The same sign where there is no title to stand beside: where the contents
/// will be.
pub fn alone(ui: &mut Ui) {
    let (place, _) = ui.allocate_exact_size(egui::Vec2::splat(SIZE), Sense::hover());
    let waited = shown_for(ui);
    let shown = ((waited - PATIENCE) as f32 / FADE).clamp(0.0, 1.0);
    if shown > 0.0 {
        let color = crate::ui::theme::muted().gamma_multiply(shown);
        Spinner::new().color(color).paint_at(ui, place);
    } else {
        let left = std::time::Duration::from_secs_f64((PATIENCE - waited).max(0.0));
        ui.ctx().request_repaint_after(left);
    }
}

impl egui::Widget for Spinner {
    fn ui(self, ui: &mut Ui) -> Response {
        let (rect, response) = ui.allocate_exact_size(egui::Vec2::splat(SIZE), Sense::hover());
        response.widget_info(|| egui::WidgetInfo::new(egui::WidgetType::ProgressIndicator));
        self.paint_at(ui, rect);
        response
    }
}

/// How long the spinner of `ui` has been there, in seconds: each one starts
/// from the beginning. One that was not drawn in the last frame is new.
fn shown_for(ui: &Ui) -> f64 {
    let id = ui.id().with("spinner");
    let now = ui.input(|input| input.time);
    let frame = ui.ctx().cumulative_frame_nr();
    ui.ctx().data_mut(|data| {
        let (since, drawn) = data.get_temp_mut_or(id, (now, frame));
        if *drawn + 1 < frame {
            *since = now;
        }
        *drawn = frame;
        now - *since
    })
}

/// Where the arc starts and how long it is after `time` seconds, in radians.
/// It sets off from the top.
fn arc(time: f64) -> (f64, f64) {
    let cycles = time / CYCLE;
    let phase = cycles.rem_euclid(1.0);
    let ease = |part: f64| f64::from(easing::cubic_in_out(part.clamp(0.0, 1.0) as f32));
    let head = ease(phase / PART);
    let tail = ease((phase - (1.0 - PART)) / PART);
    // Each cycle starts where the last one brought the tail.
    let start = time / TURN * TAU + (cycles.floor() + tail) * REACH - TAU / 4.0;
    (start.rem_euclid(TAU), SHORT + (head - tail) * REACH)
}

/// The middle and the radius of the ring, if `shape` is one.
#[cfg(test)]
pub(crate) fn painted_ring(shape: &egui::Shape) -> Option<(egui::Pos2, f32)> {
    let egui::Shape::Mesh(mesh) = shape else {
        return None;
    };
    // Four vertices across the stroke at every point, then its two ends.
    let across = mesh.vertices.len().checked_sub(54)?;
    let points: Vec<egui::Pos2> = mesh.vertices[..across]
        .as_chunks::<4>()
        .0
        .iter()
        .map(|side| side[0].pos + (side[3].pos - side[0].pos) * 0.5)
        .collect();
    let (a, b, c) = (*points.first()?, points[points.len() / 2], *points.last()?);
    let d = 2.0 * (a.x * (b.y - c.y) + b.x * (c.y - a.y) + c.x * (a.y - b.y));
    let square = |p: egui::Pos2| p.x * p.x + p.y * p.y;
    let middle = egui::pos2(
        (square(a) * (b.y - c.y) + square(b) * (c.y - a.y) + square(c) * (a.y - b.y)) / d,
        (square(a) * (c.x - b.x) + square(b) * (a.x - c.x) + square(c) * (b.x - a.x)) / d,
    );
    let radius = (a - middle).length();
    let round = |point: &egui::Pos2| ((*point - middle).length() - radius).abs() < 0.1;
    (points.len() > 4 && points.iter().all(round)).then_some((middle, radius))
}

/// The middle of the sign every page has, if `shape` is it: told from the
/// arcs of icons by its size.
#[cfg(test)]
pub(crate) fn painted_sign(shape: &egui::Shape) -> Option<egui::Pos2> {
    let (middle, radius) = painted_ring(shape)?;
    let width = (SIZE * 0.11).clamp(1.6, 3.0);
    let own = (SIZE - width) * 0.5 - 0.5;
    ((radius - own).abs() < 0.3).then_some(middle)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_arc_breathes_and_never_jumps_or_turns_back() {
        const FRAME: f64 = 1.0 / 240.0;
        let (mut tail, mut length) = arc(0.0);
        let (mut shortest, mut longest) = (length, length);
        // Long after the start too, where a cycle ends and the next begins.
        for frame in 1..=(3.0 * CYCLE / FRAME) as usize {
            let (now, long) = arc(frame as f64 * FRAME);
            let step = (now - tail).rem_euclid(TAU);
            assert!(step > 0.0 && step < 0.15, "the tail at {frame}: {step}");
            let head = step + long - length;
            assert!(head > 0.0 && head < 0.15, "the head at {frame}: {head}");
            (tail, length) = (now, long);
            shortest = shortest.min(long);
            longest = longest.max(long);
        }
        assert!((shortest - SHORT).abs() < 0.01, "{shortest}");
        assert!(longest > 4.0 && longest < 5.0, "{longest}: it stays open");
    }

    #[test]
    fn it_starts_from_the_beginning_each_time_it_appears() {
        let ctx = egui::Context::default();
        let frame = |time: f64, shown: bool| {
            let input = egui::RawInput {
                time: Some(time),
                ..Default::default()
            };
            let mut output = ctx.run_ui(input, |ui| {
                if shown {
                    ui.add(Spinner::new());
                }
            });
            output.textures_delta.clear();
            output.shapes.into_iter().find_map(|shape| {
                painted_ring(&shape.shape)?;
                match shape.shape {
                    egui::Shape::Mesh(mesh) => Some(mesh.vertices.clone()),
                    _ => None,
                }
            })
        };
        let first = frame(10.3, true).expect("a ring");
        let later = frame(10.8, true).expect("a ring");
        assert!(later != first, "it moves");
        assert!(frame(11.0, false).is_none());
        assert!(frame(17.9, true).expect("a ring") == first);
    }

    #[test]
    fn beside_a_title_it_is_level_with_the_small_letters() {
        use crate::ui::theme;
        let ctx = egui::Context::default();
        theme::install(&ctx);
        for size in [15.0, 26.0] {
            let font = egui::FontId::new(size, theme::semibold());
            let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
                let text = egui::RichText::new("ая").font(font.clone());
                let title = ui.add(egui::Label::new(text).selectable(false));
                let after = title.rect.right_center() + egui::vec2(8.0, 0.0);
                beside_title(ui, after, font.clone(), 1.0);
            });
            output.textures_delta.clear();
            let shapes = || output.shapes.iter().map(|shape| &shape.shape);
            let letters = shapes()
                .find_map(|shape| match shape {
                    egui::Shape::Text(text) => {
                        Some(text.galley.mesh_bounds.translate(text.pos.to_vec2()))
                    }
                    _ => None,
                })
                .expect("the title");
            let (ring, _) = shapes().find_map(painted_ring).expect("a ring");
            let off = ring.y - letters.center().y;
            assert!(off.abs() <= 0.5, "{size}: {off}");
        }
    }

    #[test]
    fn it_stands_in_the_middle_of_its_place_and_fits_it() {
        let ctx = egui::Context::default();
        for size in [14.0, SIZE, 28.0] {
            let mut place = Rect::NOTHING;
            let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
                place = Rect::from_min_size(egui::pos2(20.0, 20.0), egui::Vec2::splat(size));
                Spinner::new().paint_at(ui, place);
            });
            output.textures_delta.clear();
            let (middle, radius) = output
                .shapes
                .iter()
                .find_map(|shape| painted_ring(&shape.shape))
                .expect("a ring");
            assert!((middle - place.center()).length() < 0.1);
            assert!(radius < size * 0.5 && radius > size * 0.35);
        }
    }
}
