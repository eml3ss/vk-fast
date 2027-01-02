//! Text that changes its size smoothly. Its rows are drawn once, large, into a
//! picture of their own, without fitting the letters to pixels, and the
//! picture is drawn smaller, at any size and place. Each pixel gets the mean
//! of what it covers (`eframe`'s shader), so the letters keep their weight and
//! shape on the way; laid out again at each size they would jump, and the
//! letters of the font's atlas, stretched, blur and get thicker and thinner.
use eframe::egui::{
    self, Color32, ColorImage, Pos2, Rect, TextFormat, TextureHandle, TextureOptions, Vec2,
    emath::GuiRounding as _, pos2, vec2,
};
use std::sync::Arc;

/// The picture is so many times larger than the text on the screen, if its
/// letters do not get higher than `MOST` pixels by that.
const LARGER: f32 = 3.0;
const MOST: f32 = 72.0;
/// Clear around the letters, in pixels of the screen: what the pixels at the
/// edges of a letter cover beyond it.
const CLEAR: f32 = 2.0;

pub struct Picture {
    texture: TextureHandle,
    rows: Vec<Row>,
    /// The height of the text, whose middle stays where it is.
    height: f32,
    /// The pixels per point it was drawn for.
    pixels: f32,
    #[cfg(test)]
    text: Arc<egui::Galley>,
}

struct Row {
    /// Its part of the texture.
    uv: Rect,
    /// From where its first letter is written to the corner of its picture.
    corner: Vec2,
    size: Vec2,
    /// Under the top of the text, on a whole pixel.
    baseline: f32,
}

impl Picture {
    /// Draws each of `texts`, laid out in `format`. `largest` is how much they
    /// will grow.
    pub fn all(
        ctx: &egui::Context,
        texts: &[Arc<egui::Galley>],
        format: &TextFormat,
        largest: f32,
    ) -> Vec<Option<Self>> {
        let pixels = ctx.pixels_per_point();
        let larger = (MOST / (format.font_id.size * pixels)).clamp(largest, LARGER);
        let mut format = format.clone();
        format.font_id.size *= larger;
        format.color = Color32::WHITE;
        // All of them first: this is what draws their letters in the atlas.
        let (large, atlas) = ctx.fonts_mut(|fonts| {
            let large: Vec<_> = texts
                .iter()
                .map(|text| {
                    let rows: Vec<_> = text.rows.iter().map(|row| row.text()).collect();
                    let mut job =
                        egui::text::LayoutJob::single_section(rows.join("\n"), format.clone());
                    job.wrap.max_width = f32::INFINITY;
                    fonts.layout_job(job)
                })
                .collect();
            (large, fonts.image())
        });
        texts
            .iter()
            .zip(large)
            .map(|(text, large)| Self::new(ctx, text, &large, &atlas, larger))
            .collect()
    }

    /// Whether it was drawn for a screen of so many pixels per point.
    pub fn fits(&self, pixels: f32) -> bool {
        self.pixels == pixels
    }

    #[cfg(test)]
    pub fn texture_id(&self) -> egui::TextureId {
        self.texture.id()
    }

    fn new(
        ctx: &egui::Context,
        text: &Arc<egui::Galley>,
        large: &egui::Galley,
        atlas: &ColorImage,
        larger: f32,
    ) -> Option<Self> {
        let pixels = ctx.pixels_per_point();
        let clear = (CLEAR * larger).ceil() as i32;
        // Each row on its own: they stand on whole pixels one by one.
        let mut parts = Vec::new();
        let (mut width, mut height) = (0, 0);
        for (row, usual) in large.rows.iter().zip(&text.rows) {
            let mut letters = Vec::new();
            let mut bounds: Option<[i32; 4]> = None;
            for letter in &row.glyphs {
                let picture = letter.uv_rect;
                if picture.size == Vec2::ZERO {
                    continue;
                }
                let corner = row
                    .visuals
                    .mesh
                    .vertices
                    .get(letter.first_vertex as usize)?;
                let x = ((row.pos.x + corner.pos.x) * pixels).round() as i32;
                let y = (picture.offset.y * pixels).round() as i32;
                let [left, top] = picture.min.map(usize::from);
                let [right, bottom] = picture.max.map(usize::from);
                let end = [x + (right - left) as i32, y + (bottom - top) as i32];
                bounds = Some(bounds.map_or([x, y, end[0], end[1]], |all| {
                    [
                        all[0].min(x),
                        all[1].min(y),
                        all[2].max(end[0]),
                        all[3].max(end[1]),
                    ]
                }));
                letters.push((x, y, [left, top], [right, bottom]));
            }
            let (Some([left, top, right, bottom]), Some(first)) = (bounds, usual.glyphs.first())
            else {
                continue;
            };
            let (left, top) = (left - clear, top - clear);
            let size = [
                (right + clear - left) as usize,
                (bottom + clear - top) as usize,
            ];
            let baseline = (usual.pos.y + first.pos.y).round_to_pixels(pixels);
            parts.push((letters, [left, top], size, baseline, height));
            width = width.max(size[0]);
            height += size[1];
        }
        let most = ctx.input(|input| input.max_texture_side);
        if width == 0 || width > most || height > most {
            return None;
        }
        let mut image = ColorImage::filled([width, height], Color32::TRANSPARENT);
        let mut rows = Vec::with_capacity(parts.len());
        let side = vec2(width as f32, height as f32);
        for (letters, [left, top], size, baseline, above) in parts {
            for (x, y, from, to) in letters {
                for (down, line) in (from[1]..to[1]).enumerate() {
                    for (over, column) in (from[0]..to[0]).enumerate() {
                        let at = (
                            (x - left) as usize + over,
                            above + (y - top) as usize + down,
                        );
                        let under = image[at];
                        image[at] = covered(atlas[(column, line)], under);
                    }
                }
            }
            let points = 1.0 / (pixels * larger);
            let place = Rect::from_min_size(
                pos2(0.0, above as f32),
                vec2(size[0] as f32, size[1] as f32),
            );
            rows.push(Row {
                uv: Rect::from_min_max(
                    (place.min.to_vec2() / side).to_pos2(),
                    (place.max.to_vec2() / side).to_pos2(),
                ),
                corner: vec2(left as f32, top as f32) * points,
                size: place.size() * points,
                baseline,
            });
        }
        Some(Self {
            texture: ctx.load_texture("soft-text", image, TextureOptions::LINEAR_REPEAT),
            rows,
            height: text.size().y,
            pixels,
            #[cfg(test)]
            text: text.clone(),
        })
    }

    /// Draws the text with its top left at `origin`, a whole pixel, when it
    /// has its usual size. It grows `largest` times at `level` 1, from its left
    /// edge and its middle; at 0 and 1 its rows stand on whole pixels. `drift`
    /// is how much lower all of it is, which may be less than a pixel.
    pub fn paint(
        &self,
        painter: &egui::Painter,
        origin: Pos2,
        (level, largest): (f32, f32),
        drift: f32,
        color: Color32,
    ) {
        let pixels = painter.pixels_per_point();
        let scale = egui::lerp(1.0..=largest, level);
        let middle = self.height * 0.5;
        let mut mesh = egui::Mesh::with_texture(self.texture.id());
        for row in &self.rows {
            let grown = (middle + (row.baseline - middle) * largest).round_to_pixels(pixels);
            let baseline = egui::lerp(row.baseline..=grown, level) + drift;
            let place = Rect::from_min_size(
                origin + vec2(0.0, baseline) + row.corner * scale,
                row.size * scale,
            );
            // The mark by which the shader takes the mean. The texture
            // repeats: a shader that knows no mark finds the same picture.
            mesh.add_rect_with_uv(place, row.uv.translate(vec2(2.0, 0.0)), color);
        }
        painter.add(egui::Shape::mesh(mesh));
        // Tests find the lines on the screen by their words.
        #[cfg(test)]
        {
            let mut words = egui::epaint::TextShape::new(origin, self.text.clone(), color)
                .with_override_text_color(color);
            let middle = origin + vec2(0.0, middle);
            words.transform(egui::emath::TSTransform::new(
                middle.to_vec2() * (1.0 - scale) + vec2(0.0, drift),
                scale,
            ));
            painter.add(words);
        }
    }
}

/// A texel of the font's atlas over `under`, with the coverage it was made
/// from: the atlas thickens the edges of letters.
fn covered(texel: Color32, under: Color32) -> Color32 {
    if texel.a() == 0 {
        return under;
    }
    let thick = f32::from(texel.a()) / 255.0;
    let coverage = 1.0 - (1.0 - thick).sqrt();
    let texel = texel.gamma_multiply(coverage / thick);
    under.blend(texel)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_letter_keeps_the_coverage_the_atlas_was_made_from() {
        for coverage in [0.1_f32, 0.25, 0.5, 0.75, 1.0] {
            let thick = 2.0 * coverage - coverage * coverage;
            let texel = Color32::from_white_alpha((thick * 255.0).round() as u8);
            let back = covered(texel, Color32::TRANSPARENT);
            assert!((f32::from(back.a()) / 255.0 - coverage).abs() < 0.01);
        }
        let under = Color32::from_white_alpha(90);
        assert_eq!(covered(Color32::TRANSPARENT, under), under);
    }

    #[test]
    fn rows_stand_on_whole_pixels_at_both_sizes_and_between_them_on_the_way() {
        for pixels in [1.0, 1.25, 1.5, 2.0] {
            let ctx = egui::Context::default();
            crate::ui::theme::install(&ctx);
            ctx.set_pixels_per_point(pixels);
            let mut painted = Vec::new();
            for _ in 0..2 {
                painted.clear();
                let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
                    let format = crate::ui::theme::soft_text(18.0, pixels);
                    let job = egui::text::LayoutJob::single_section(
                        "Two rows\nof text".to_owned(),
                        format.clone(),
                    );
                    let text = ui.painter().layout_job(job);
                    let pictures = Picture::all(ui.ctx(), &[text], &format, 1.06);
                    let picture = pictures[0].as_ref().unwrap();
                    assert!(picture.fits(pixels) && !picture.fits(3.0));
                    let origin = pos2(8.0, 16.0);
                    for level in [0.0, 0.5, 1.0] {
                        let scale = 1.0 + 0.06 * level;
                        picture.paint(ui.painter(), origin, (level, 1.06), 0.0, Color32::WHITE);
                        let corners = picture.rows.iter().map(|row| row.corner.y * scale);
                        painted.push((level, corners.collect::<Vec<_>>()));
                    }
                });
                output.textures_delta.clear();
                let meshes = output
                    .shapes
                    .iter()
                    .filter_map(|clipped| match &clipped.shape {
                        egui::Shape::Mesh(mesh) => Some(mesh),
                        _ => None,
                    });
                let mut seen = 0;
                for (mesh, (level, corners)) in meshes.zip(&painted) {
                    seen += 1;
                    assert_eq!(mesh.vertices.len(), 8, "a picture for each row");
                    for (row, corner) in mesh.vertices.chunks(4).zip(corners) {
                        // The mark for the shader.
                        assert!(row.iter().all(|corner| corner.uv.x >= 2.0));
                        let baseline = (row[0].pos.y - corner) * pixels;
                        if *level != 0.5 {
                            assert!((baseline - baseline.round()).abs() < 0.01, "{baseline}");
                        }
                    }
                }
                assert_eq!(seen, 3);
            }
        }
    }
}
