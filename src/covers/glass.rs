//! Frosted glass over the mini player's cover: its blurred copies.
use eframe::egui::{self, Color32, Rect, TextureHandle};

/// The copies glass is made of, from barely to heavily blurred: each one's
/// longer side in pixels, and its blur there. One heavy copy alone, coming
/// through a sharp picture, looks like a haze over it; through these the
/// picture itself grows softer and softer.
pub(super) const LEVELS: &[(u32, f32)] = &[(300, 2.5), (200, 5.0), (96, 6.0)];

/// How opaque copy `index` of `count` lies over the ones before it where the
/// glass is blurred by `amount`: they come in one after another.
pub(super) fn copy_opacity(amount: f32, index: usize, count: usize) -> f32 {
    (amount * count as f32 - index as f32).clamp(0.0, 1.0)
}

/// The blurred cover shown: it stays until the next one's copies are made.
#[derive(Default)]
pub(crate) struct Glass {
    url: String,
    /// One for each of `LEVELS`.
    pub(super) textures: Vec<TextureHandle>,
}

impl Glass {
    pub(super) fn shows(&self, url: &str) -> bool {
        !self.textures.is_empty() && self.url == url
    }

    pub(super) fn show(&mut self, url: &str, textures: Vec<TextureHandle>) {
        self.url = url.to_owned();
        self.textures = textures;
    }
}

/// The rows of `rect` within `span`, showing the same part of `uv`, each in
/// the colour of its height.
pub(crate) fn mesh(
    texture: egui::TextureId,
    rect: Rect,
    uv: Rect,
    span: egui::Rangef,
    color: impl Fn(f32) -> Color32,
) -> egui::Mesh {
    const STEPS: u32 = 72;
    let mut mesh = egui::Mesh::with_texture(texture);
    let top = span.min.clamp(rect.top(), rect.bottom());
    let bottom = span.max.clamp(top, rect.bottom());
    for step in 0..=STEPS {
        let y = egui::lerp(top..=bottom, step as f32 / STEPS as f32);
        let v = egui::remap(y, rect.y_range(), uv.y_range());
        for (x, u) in [(rect.left(), uv.left()), (rect.right(), uv.right())] {
            mesh.vertices.push(egui::epaint::Vertex {
                pos: egui::pos2(x, y),
                uv: egui::pos2(u, v),
                color: color(y),
            });
        }
        if step > 0 {
            let last = step * 2;
            mesh.add_triangle(last - 2, last - 1, last);
            mesh.add_triangle(last - 1, last, last + 1);
        }
    }
    mesh
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_blur_grows_through_every_copy_without_a_jump() {
        let count = LEVELS.len();
        let at = |amount: f32| -> Vec<f32> {
            (0..count)
                .map(|index| copy_opacity(amount, index, count))
                .collect()
        };
        assert_eq!(at(0.0), [0.0; 3]);
        assert_eq!(at(1.0), [1.0; 3]);
        for step in 0..=100 {
            let shown = at(step as f32 / 100.0);
            // A copy comes in only over one that already covers the picture.
            for pair in shown.windows(2) {
                assert!(pair[1] == 0.0 || pair[0] == 1.0, "{shown:?}");
            }
        }
        // Each copy is softer than the one before, seen at the same size.
        let blur = |(edge, sigma): (u32, f32)| sigma / edge as f32;
        assert!(LEVELS.windows(2).all(|pair| blur(pair[0]) < blur(pair[1])));
    }

    #[test]
    fn frosted_glass_shows_the_same_place_of_the_picture_within_its_span() {
        let rect = Rect::from_min_size(egui::pos2(10.0, 20.0), egui::vec2(300.0, 400.0));
        let uv = Rect::from_min_max(egui::pos2(0.125, 0.0), egui::pos2(0.875, 1.0));
        let span = egui::Rangef::new(180.0, 900.0);
        let mesh = mesh(egui::TextureId::default(), rect, uv, span, |y| {
            Color32::from_white_alpha(if y > 300.0 { 255 } else { 0 })
        });
        assert!(mesh.is_valid());
        for vertex in &mesh.vertices {
            assert!((180.0..=420.0).contains(&vertex.pos.y));
            let expected = egui::remap(vertex.pos.y, rect.y_range(), uv.y_range());
            assert!((vertex.uv.y - expected).abs() < 1e-5);
            assert_eq!(vertex.color.a() == 255, vertex.pos.y > 300.0);
        }
    }
}
