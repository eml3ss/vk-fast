//! The circle in which a newly chosen theme spreads over the window from the
//! card that was clicked. The window is captured once in the old theme;
//! then the new theme is put in place, and the capture is drawn over it
//! with a round hole that grows from the click until it uncovers the whole
//! window. Nothing is drawn, and the capture is let go, once it is over.

use std::time::{Duration, Instant};

use eframe::egui::{
    self, Color32, ColorImage, Context, Id, LayerId, Mesh, Order, Pos2, Rect, TextureHandle,
    TextureOptions, pos2, vec2,
};

use crate::ui::theme::Theme;

/// How long the circle takes to cover the window.
#[cfg(test)]
const DURATION: f32 = crate::ui::animations::Kind::Theme.default_seconds();
/// How long to wait for the capture before changing the theme at once.
const CAPTURE_WAIT: Duration = Duration::from_millis(300);
/// Points around the circle.
const SEGMENTS: usize = 128;
/// Width of the circle's soft edge, in points.
const EDGE: f32 = 1.5;

/// The marker the capture command carries, to know its answer.
struct Capture;

#[derive(Default)]
pub struct Reveal {
    state: State,
}

#[derive(Default)]
enum State {
    #[default]
    Idle,
    /// The window in the old theme is being captured.
    Capturing {
        theme: Theme,
        center: Pos2,
        asked: Instant,
    },
    Playing {
        old: TextureHandle,
        center: Pos2,
        screen: Rect,
        started: f64,
    },
}

impl Reveal {
    /// Spread `theme` over the window from `center`: the theme is handed back
    /// by [`Reveal::poll`] once the old look is captured.
    pub fn start(&mut self, ctx: &Context, theme: Theme, center: Pos2) {
        // A circle still growing ends; the capture shows the window as it is.
        self.state = State::Capturing {
            theme,
            center,
            asked: Instant::now(),
        };
        ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(egui::UserData::new(
            Capture,
        )));
        ctx.request_repaint();
    }

    /// At the start of a frame: the theme to put in place now, if the
    /// capture came (or took too long).
    pub fn poll(&mut self, ctx: &Context) -> Option<Theme> {
        let State::Capturing {
            theme,
            center,
            asked,
        } = self.state
        else {
            return None;
        };
        let image = ctx.input(|input| {
            input.events.iter().find_map(|event| match event {
                egui::Event::Screenshot {
                    user_data, image, ..
                } if user_data
                    .data
                    .as_ref()
                    .is_some_and(|data| data.is::<Capture>()) =>
                {
                    Some(image.clone())
                }
                _ => None,
            })
        });
        match image {
            Some(image) => {
                let old = ctx.load_texture(
                    "theme-reveal",
                    ColorImage::clone(&image),
                    TextureOptions::LINEAR,
                );
                self.state = State::Playing {
                    old,
                    center,
                    screen: ctx.viewport_rect(),
                    started: ctx.input(|input| input.time),
                };
                ctx.request_repaint();
                Some(theme)
            }
            None if asked.elapsed() >= CAPTURE_WAIT => {
                self.state = State::Idle;
                Some(theme)
            }
            None => {
                ctx.request_repaint_after(Duration::from_millis(16));
                None
            }
        }
    }

    /// At the end of a frame: the old look over everything, but for the
    /// circle.
    pub fn paint(&mut self, ctx: &Context) {
        let State::Playing {
            old,
            center,
            screen,
            started,
        } = &self.state
        else {
            return;
        };
        let progress = crate::ui::animations::progress(
            crate::ui::animations::Kind::Theme,
            (ctx.input(|input| input.time) - started) as f32,
        )
        .max(0.0);
        // A window resized meanwhile no longer matches its capture.
        if progress >= 1.0 || ctx.viewport_rect() != *screen {
            self.state = State::Idle;
            return;
        }
        let radius = ease(progress) * (reach(*screen, *center) + EDGE);
        ctx.layer_painter(LayerId::new(Order::Debug, Id::new("theme-reveal")))
            .add(veil(old.id(), *screen, *center, radius));
        ctx.request_repaint();
    }

    #[cfg(test)]
    pub fn busy(&self) -> bool {
        !matches!(self.state, State::Idle)
    }
}

/// Slow at both ends: the circle starts gently, speeds up and settles.
fn ease(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    if t < 0.5 {
        4.0 * t * t * t
    } else {
        1.0 - (-2.0 * t + 2.0).powi(3) / 2.0
    }
}

/// How far the circle must grow from `center` to cover `screen`.
fn reach(screen: Rect, center: Pos2) -> f32 {
    [
        screen.left_top(),
        screen.right_top(),
        screen.left_bottom(),
        screen.right_bottom(),
    ]
    .into_iter()
    .map(|corner| corner.distance(center))
    .fold(0.0, f32::max)
}

/// `texture` over `screen` with a round hole of `radius` at `center`: rings
/// from the hole's soft edge out past the corners, each point showing the
/// capture at its own place.
fn veil(texture: egui::TextureId, screen: Rect, center: Pos2, radius: f32) -> Mesh {
    let mut mesh = Mesh::with_texture(texture);
    let far = reach(screen, center) + EDGE + 4.0;
    let uv = |point: Pos2| {
        pos2(
            (point.x - screen.min.x) / screen.width().max(1.0),
            (point.y - screen.min.y) / screen.height().max(1.0),
        )
    };
    let rings = [
        (radius.max(0.0), Color32::TRANSPARENT),
        ((radius + EDGE).min(far), Color32::WHITE),
        (far, Color32::WHITE),
    ];
    for index in 0..SEGMENTS {
        let angle = index as f32 / SEGMENTS as f32 * std::f32::consts::TAU;
        let direction = vec2(angle.cos(), angle.sin());
        for (distance, color) in rings {
            let point = center + direction * distance;
            mesh.vertices.push(egui::epaint::Vertex {
                pos: point,
                uv: uv(point),
                color,
            });
        }
    }
    let ring = rings.len() as u32;
    for index in 0..SEGMENTS as u32 {
        let next = (index + 1) % SEGMENTS as u32;
        for step in 0..ring - 1 {
            let (a, b) = (index * ring + step, next * ring + step);
            mesh.add_triangle(a, b, b + 1);
            mesh.add_triangle(a, b + 1, a + 1);
        }
    }
    mesh
}

#[cfg(test)]
mod tests {
    use super::*;

    fn end(ctx: &Context) -> egui::FullOutput {
        let mut output = ctx.end_pass();
        output.textures_delta.clear();
        output
    }

    fn covers(mesh: &Mesh, point: Pos2) -> Option<Color32> {
        mesh.indices.as_chunks::<3>().0.iter().find_map(|triangle| {
            let [a, b, c] = [0, 1, 2].map(|i| mesh.vertices[triangle[i] as usize]);
            let area = |p: Pos2, q: Pos2, r: Pos2| (q - p).x * (r - p).y - (q - p).y * (r - p).x;
            let whole = area(a.pos, b.pos, c.pos);
            if whole.abs() < 1e-6 {
                return None;
            }
            let (u, v, w) = (
                area(point, b.pos, c.pos) / whole,
                area(a.pos, point, c.pos) / whole,
                area(a.pos, b.pos, point) / whole,
            );
            (u >= -1e-4 && v >= -1e-4 && w >= -1e-4).then(|| {
                let channel = |i: usize| {
                    (f32::from(a.color.to_array()[i]) * u
                        + f32::from(b.color.to_array()[i]) * v
                        + f32::from(c.color.to_array()[i]) * w)
                        .round() as u8
                };
                Color32::from_rgba_premultiplied(channel(0), channel(1), channel(2), channel(3))
            })
        })
    }

    #[test]
    fn the_old_look_covers_all_but_the_circle_and_shows_each_point_in_place() {
        let screen = Rect::from_min_size(Pos2::ZERO, vec2(800.0, 500.0));
        let center = pos2(600.0, 120.0);
        let mesh = veil(egui::TextureId::default(), screen, center, 100.0);
        // Inside the circle the new theme shows; outside, the old one.
        assert!(covers(&mesh, center + vec2(50.0, 0.0)).is_none_or(|c| c.a() == 0));
        for corner in [
            screen.left_top(),
            screen.right_top(),
            screen.left_bottom(),
            screen.right_bottom(),
        ] {
            let inward = corner + (screen.center() - corner).normalized() * 0.5;
            assert_eq!(
                covers(&mesh, inward).map(|c| c.a()),
                Some(255),
                "{inward:?}"
            );
        }
        // Every point shows the capture at the same place on the screen.
        for vertex in &mesh.vertices {
            let expected = pos2(vertex.pos.x / 800.0, vertex.pos.y / 500.0);
            assert!((vertex.uv - expected).length() < 1e-4);
        }
    }

    #[test]
    fn the_circle_grows_gently_and_ends_past_the_farthest_corner() {
        let screen = Rect::from_min_size(Pos2::ZERO, vec2(800.0, 500.0));
        let center = pos2(600.0, 120.0);
        assert_eq!(ease(0.0), 0.0);
        assert!(ease(0.1) < 0.01);
        assert!((ease(0.5) - 0.5).abs() < 1e-6);
        assert_eq!(ease(1.0), 1.0);
        let full = ease(1.0) * (reach(screen, center) + EDGE);
        let mesh = veil(egui::TextureId::default(), screen, center, full);
        for corner in [screen.left_top(), screen.left_bottom()] {
            assert!(covers(&mesh, corner).is_none_or(|c| c.a() == 0));
        }
    }

    #[test]
    fn the_theme_waits_for_the_capture_and_then_the_circle_plays_to_its_end() {
        let ctx = Context::default();
        let mut reveal = Reveal::default();
        let frame = |ctx: &Context, time: f64, events: Vec<egui::Event>| {
            ctx.begin_pass(egui::RawInput {
                time: Some(time),
                events,
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(400.0, 300.0))),
                ..Default::default()
            });
        };
        frame(&ctx, 0.0, Vec::new());
        reveal.start(&ctx, Theme::default(), pos2(100.0, 100.0));
        let output = end(&ctx);
        assert!(output.viewport_output.values().any(|viewport| {
            viewport
                .commands
                .iter()
                .any(|command| matches!(command, egui::ViewportCommand::Screenshot(_)))
        }));
        // Another capture (the screenshot build's) is not this one.
        frame(
            &ctx,
            0.016,
            vec![egui::Event::Screenshot {
                viewport_id: egui::ViewportId::ROOT,
                user_data: egui::UserData::default(),
                image: std::sync::Arc::new(ColorImage::filled([4, 3], Color32::RED)),
            }],
        );
        assert!(reveal.poll(&ctx).is_none());
        end(&ctx);
        frame(
            &ctx,
            0.032,
            vec![egui::Event::Screenshot {
                viewport_id: egui::ViewportId::ROOT,
                user_data: egui::UserData::new(Capture),
                image: std::sync::Arc::new(ColorImage::filled([4, 3], Color32::RED)),
            }],
        );
        assert_eq!(reveal.poll(&ctx), Some(Theme::default()));
        reveal.paint(&ctx);
        assert!(reveal.busy());
        end(&ctx);
        frame(&ctx, 0.032 + f64::from(DURATION) + 0.01, Vec::new());
        reveal.paint(&ctx);
        assert!(!reveal.busy());
        end(&ctx);
    }

    #[test]
    fn without_a_capture_the_theme_changes_anyway() {
        let ctx = Context::default();
        let mut reveal = Reveal::default();
        ctx.begin_pass(egui::RawInput::default());
        reveal.start(&ctx, Theme::default(), Pos2::ZERO);
        if let State::Capturing { asked, .. } = &mut reveal.state {
            *asked -= CAPTURE_WAIT;
        }
        assert_eq!(reveal.poll(&ctx), Some(Theme::default()));
        assert!(!reveal.busy());
        end(&ctx);
    }
}
