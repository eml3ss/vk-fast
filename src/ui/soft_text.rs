//! Text that changes its size and its rows smoothly. Its words are drawn once,
//! large, into a picture of their own, without fitting the letters to pixels,
//! and each is drawn smaller from there, at any size and place. Each pixel gets the mean
//! of what it covers (`eframe`'s shader), so the letters keep their weight and
//! shape on the way; laid out again at each size they would jump, and the
//! letters of the font's atlas, stretched, blur and get thicker and thinner.
use eframe::egui::{
    self, Color32, ColorImage, Pos2, Rect, TextFormat, TextureHandle, TextureOptions, Vec2,
    emath::GuiRounding as _, pos2, vec2,
};
use std::{ops::Range, sync::Arc};

/// The picture is so many times larger than the text on the screen, if its
/// letters do not get higher than `MOST` pixels by that.
const LARGER: f32 = 3.0;
const MOST: f32 = 72.0;
/// Clear around the letters, in pixels of the screen: what the pixels at the
/// edges of a letter cover beyond it.
const CLEAR: f32 = 2.0;

/// No part of the picture is wider, if it can be cut.
const WIDEST: usize = 1024;

/// The words of one text. Where they stand is up to its rows ([`Places`]): a
/// text wrapped anew keeps its picture.
pub struct Picture {
    texture: TextureHandle,
    words: Vec<Word>,
    /// Where each letter is written along the text, all of it in one row.
    along: Vec<f32>,
    /// The pixels per point it was drawn for.
    pixels: f32,
}

/// Letters with no space between them.
struct Word {
    letters: Range<usize>,
    /// Its part of the texture.
    uv: Rect,
    /// From where its first letter is written to the corner of its picture.
    corner: Vec2,
    size: Vec2,
}

/// Where the letters of a wrapped text are written, from its top left.
pub struct Places {
    pub at: Vec<Pos2>,
    row: Vec<usize>,
    pub height: f32,
    /// From one row to the next.
    stride: f32,
    #[cfg(test)]
    text: Arc<egui::Galley>,
}

impl Places {
    /// Whether `text` breaks into the same rows.
    pub fn same_rows(&self, text: &egui::Galley) -> bool {
        let rows = text.rows.iter().enumerate();
        rows.flat_map(|(row, placed)| placed.glyphs.iter().map(move |_| row))
            .eq(self.row.iter().copied())
    }
}

/// How a text is drawn: `origin` is its top left, a whole pixel, when it
/// stands still.
pub struct Look {
    pub origin: Pos2,
    /// How much larger it is than it was laid out.
    pub zoom: f32,
    /// It grows `largest` times at `level` 1, from its left edge and its
    /// middle. At 0 and 1 its rows stand on whole pixels.
    pub level: f32,
    pub largest: f32,
    /// How much lower all of it is, which may be less than a pixel.
    pub drift: f32,
    pub color: Color32,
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
        let larger = (MOST / (format.font_id.size * pixels)).clamp(largest, LARGER.max(largest));
        let mut format = format.clone();
        format.font_id.size *= larger;
        format.color = Color32::WHITE;
        // All of them first: this is what draws their letters in the atlas.
        let (large, atlas) = ctx.fonts_mut(|fonts| {
            let large: Vec<_> = texts
                .iter()
                .map(|text| {
                    let mut job = egui::text::LayoutJob::single_section(
                        text.text().to_owned(),
                        format.clone(),
                    );
                    job.wrap.max_width = f32::INFINITY;
                    fonts.layout_job(job)
                })
                .collect();
            (large, fonts.image())
        });
        large
            .iter()
            .map(|large| Self::new(ctx, large, &atlas, larger))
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
        large: &egui::Galley,
        atlas: &ColorImage,
        larger: f32,
    ) -> Option<Self> {
        let pixels = ctx.pixels_per_point();
        let clear = (CLEAR * larger).ceil() as i32;
        let mut along = Vec::new();
        let mut parts: Vec<Part> = Vec::new();
        let mut before = 0.0;
        for row in &large.rows {
            let mut open = false;
            for letter in &row.glyphs {
                let index = along.len();
                let pen = before + letter.pos.x;
                along.push(pen / larger);
                let picture = letter.uv_rect;
                if letter.chr.is_whitespace() {
                    open = false;
                    continue;
                }
                let start = parts.last().map_or(0.0, |part| part.pen);
                if !open || (pen - start) * pixels > (WIDEST / 2) as f32 {
                    parts.push(Part {
                        pen,
                        letters: index..index,
                        pictures: Vec::new(),
                        bounds: None,
                    });
                    open = true;
                }
                let part = parts.last_mut()?;
                part.letters.end = index + 1;
                if picture.size == Vec2::ZERO {
                    continue;
                }
                let corner = row
                    .visuals
                    .mesh
                    .vertices
                    .get(letter.first_vertex as usize)?;
                // From the word's first letter, and from the line the letters
                // are written on.
                let x = ((before + corner.pos.x - part.pen) * pixels).round() as i32;
                let y = (picture.offset.y * pixels).round() as i32;
                let [left, top] = picture.min.map(usize::from);
                let [right, bottom] = picture.max.map(usize::from);
                let end = [x + (right - left) as i32, y + (bottom - top) as i32];
                let [x0, y0, x1, y1] = part.bounds.unwrap_or([x, y, end[0], end[1]]);
                part.bounds = Some([x0.min(x), y0.min(y), x1.max(end[0]), y1.max(end[1])]);
                part.pictures.push((x, y, [left, top], [right, bottom]));
            }
            before += row.size.x + 1.0;
        }
        // One after another, in as many rows as that takes.
        let mut places = Vec::with_capacity(parts.len());
        let (mut width, mut height) = (0, 0);
        let (mut x, mut tallest) = (0, 0);
        for part in &parts {
            let Some([left, top, right, bottom]) = part.bounds else {
                places.push(None);
                continue;
            };
            let size =
                [right - left + 2 * clear, bottom - top + 2 * clear].map(|side| side as usize);
            if x > 0 && x + size[0] > WIDEST {
                height += tallest;
                (x, tallest) = (0, 0);
            }
            places.push(Some(([x, height], size)));
            x += size[0];
            tallest = tallest.max(size[1]);
            width = width.max(x);
        }
        height += tallest;
        let most = ctx.input(|input| input.max_texture_side);
        if width == 0 || width > most || height > most {
            return None;
        }
        let mut image = ColorImage::filled([width, height], Color32::TRANSPARENT);
        let side = vec2(width as f32, height as f32);
        let points = 1.0 / (pixels * larger);
        let mut words = Vec::with_capacity(parts.len());
        for (part, place) in parts.into_iter().zip(places) {
            let (Some([left, top, ..]), Some(([over, above], size))) = (part.bounds, place) else {
                continue;
            };
            let (left, top) = (left - clear, top - clear);
            for (x, y, from, to) in part.pictures {
                for (down, line) in (from[1]..to[1]).enumerate() {
                    for (right, column) in (from[0]..to[0]).enumerate() {
                        let at = (
                            over + (x - left) as usize + right,
                            above + (y - top) as usize + down,
                        );
                        let under = image[at];
                        image[at] = covered(atlas[(column, line)], under);
                    }
                }
            }
            let place = Rect::from_min_size(
                pos2(over as f32, above as f32),
                vec2(size[0] as f32, size[1] as f32),
            );
            words.push(Word {
                letters: part.letters,
                uv: Rect::from_min_max(
                    (place.min.to_vec2() / side).to_pos2(),
                    (place.max.to_vec2() / side).to_pos2(),
                ),
                corner: vec2(left as f32, top as f32) * points,
                size: place.size() * points,
            });
        }
        Some(Self {
            texture: ctx.load_texture("soft-text", image, TextureOptions::LINEAR_REPEAT),
            words,
            along,
            pixels,
        })
    }

    /// Where `text`, the same one wrapped, has its letters. `None` if it is
    /// not the same.
    pub fn places(&self, text: &Arc<egui::Galley>) -> Option<Places> {
        let mut at = Vec::with_capacity(self.along.len());
        let mut row = Vec::with_capacity(self.along.len());
        for (index, placed) in text.rows.iter().enumerate() {
            let first = at.len();
            for letter in &placed.glyphs {
                let along = self.along.get(at.len())? - self.along[first];
                at.push(pos2(along, placed.pos.y + letter.pos.y));
                row.push(index);
            }
        }
        (at.len() == self.along.len()).then(|| Places {
            at,
            row,
            height: text.size().y,
            stride: text.size().y / text.rows.len().max(1) as f32,
            #[cfg(test)]
            text: text.clone(),
        })
    }

    /// Draws the text in its `places`, each letter `shift` away from its own
    /// (`flow::Rewrap`).
    pub fn paint(
        &self,
        painter: &egui::Painter,
        places: &Places,
        look: &Look,
        shift: impl Fn(usize) -> Vec2,
    ) {
        let pixels = painter.pixels_per_point();
        let scale = egui::lerp(1.0..=look.largest, look.level) * look.zoom;
        let middle = places.height * 0.5 * look.zoom;
        let mut mesh = egui::Mesh::with_texture(self.texture.id());
        for word in &self.words {
            // One that is longer than a row stands in several.
            let mut first = word.letters.start;
            while first < word.letters.end {
                let row = places.row[first];
                let next = (first..word.letters.end)
                    .find(|letter| places.row[*letter] != row)
                    .unwrap_or(word.letters.end);
                let along = |letter: usize| self.along[letter] - self.along[word.letters.start];
                let left = if first == word.letters.start {
                    word.corner.x
                } else {
                    along(first)
                };
                let right = if next == word.letters.end {
                    word.corner.x + word.size.x
                } else {
                    along(next)
                };
                let part = |x: f32| {
                    let share = (x - word.corner.x) / word.size.x;
                    egui::lerp(word.uv.left()..=word.uv.right(), share)
                };
                let place = places.at[first];
                let away = shift(first);
                let usual = (place.y * look.zoom).round_to_pixels(pixels);
                let grown = (middle + (place.y * look.zoom - middle) * look.largest)
                    .round_to_pixels(pixels);
                let baseline = egui::lerp(usual..=grown, look.level) + look.drift;
                let corner = vec2(left - along(first), word.corner.y);
                let quad = Rect::from_min_size(
                    look.origin + vec2(place.x * scale, baseline) + (away + corner) * scale,
                    vec2(right - left, word.size.y) * scale,
                );
                // Fainter between two rows, where it crosses the others.
                let between = (away.y / places.stride.max(1.0) * std::f32::consts::PI).sin();
                let color = look.color.gamma_multiply(1.0 - 0.6 * between * between);
                // The mark by which the shader takes the mean. The texture
                // repeats: a shader that knows no mark finds the same picture.
                let uv = Rect::from_min_max(
                    pos2(part(left) + 2.0, word.uv.top()),
                    pos2(part(right) + 2.0, word.uv.bottom()),
                );
                mesh.add_rect_with_uv(quad, uv, color);
                first = next;
            }
        }
        painter.add(egui::Shape::mesh(mesh));
        // Tests find the lines on the screen by their words.
        #[cfg(test)]
        {
            let mut words =
                egui::epaint::TextShape::new(look.origin, places.text.clone(), look.color)
                    .with_override_text_color(look.color);
            let centre = look.origin + vec2(0.0, middle);
            let corner = look.origin.y - centre.y;
            let grown = scale / look.zoom;
            words.transform(egui::emath::TSTransform::from_scaling(scale));
            words.pos = pos2(look.origin.x, centre.y + corner * grown + look.drift);
            painter.add(words);
        }
    }
}

/// A word before it has its place in the texture.
struct Part {
    /// Where its first letter is written along the text, in the large size.
    pen: f32,
    letters: Range<usize>,
    /// Each letter's corner, and from where to where it is in the atlas.
    pictures: Vec<(i32, i32, [usize; 2], [usize; 2])>,
    bounds: Option<[i32; 4]>,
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
    fn a_word_longer_than_a_row_is_cut_between_its_letters() {
        let ctx = egui::Context::default();
        crate::ui::theme::install(&ctx);
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            let format = crate::ui::theme::soft_text(18.0, 1.0);
            let lay_out = |width| {
                let mut job = egui::text::LayoutJob::single_section(
                    "onelongwordwithoutanyspaces".to_owned(),
                    format.clone(),
                );
                job.wrap.max_width = width;
                ui.painter().layout_job(job)
            };
            let (wide, narrow) = (lay_out(900.0), lay_out(90.0));
            let pictures = Picture::all(ui.ctx(), std::slice::from_ref(&wide), &format, 1.06);
            let picture = pictures[0].as_ref().unwrap();
            let places = picture.places(&narrow).unwrap();
            assert!(narrow.rows.len() > 1 && !places.same_rows(&wide));
            let look = Look {
                origin: pos2(0.0, 0.0),
                zoom: 1.0,
                level: 0.0,
                largest: 1.06,
                drift: 0.0,
                color: Color32::WHITE,
            };
            picture.paint(ui.painter(), &places, &look, |_| Vec2::ZERO);
            let other = lay_out(900.0);
            assert!(picture.places(&other).is_some());
            let another = ui.painter().layout_no_wrap(
                "another".to_owned(),
                egui::FontId::proportional(18.0),
                Color32::WHITE,
            );
            assert!(picture.places(&another).is_none());
            ui.data_mut(|data| data.insert_temp(egui::Id::new("rows"), narrow.rows.len()));
        });
        output.textures_delta.clear();
        let rows: usize = ctx
            .data(|data| data.get_temp(egui::Id::new("rows")))
            .unwrap();
        let mesh = output
            .shapes
            .iter()
            .find_map(|clipped| match &clipped.shape {
                egui::Shape::Mesh(mesh) => Some(mesh),
                _ => None,
            })
            .unwrap();
        assert_eq!(mesh.vertices.len(), rows * 4);
        for part in mesh.vertices.chunks(4) {
            assert!(
                part.iter().all(|at| at.pos.x < 90.0 + 4.0),
                "within the width"
            );
        }
    }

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
                    let pictures =
                        Picture::all(ui.ctx(), std::slice::from_ref(&text), &format, 1.06);
                    let picture = pictures[0].as_ref().unwrap();
                    assert!(picture.fits(pixels) && !picture.fits(3.0));
                    let places = picture.places(&text).unwrap();
                    assert!(places.same_rows(&text));
                    for level in [0.0, 0.5, 1.0] {
                        let look = Look {
                            origin: pos2(8.0, 16.0),
                            zoom: 1.0,
                            level,
                            largest: 1.06,
                            drift: 0.0,
                            color: Color32::WHITE,
                        };
                        picture.paint(ui.painter(), &places, &look, |_| Vec2::ZERO);
                        let scale = 1.0 + 0.06 * level;
                        let corners = picture.words.iter().map(|word| word.corner.y * scale);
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
                    assert_eq!(mesh.vertices.len(), 16, "a picture for each word");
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
