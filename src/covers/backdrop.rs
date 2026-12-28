//! The fullscreen player's animated backdrop: the cover, heavily blurred, as
//! a few large layers that slowly drift and turn over one another. Blurring
//! runs on a worker thread; the UI adds the layers up on a coarse grid and
//! draws it stretched wide.
//!
//! The adding up is done in fractions and rounded once, by the screen. Drawn
//! one over another, each layer was rounded to whole levels of brightness,
//! and in the dark, where a level spans dozens of pixels and is easy to see,
//! the errors showed as rings.
use std::{
    sync::{
        Arc,
        mpsc::{self, Receiver, TryRecvError},
    },
    thread,
    time::Duration,
};

use eframe::egui::{self, Color32, ColorImage, Rect, TextureHandle, TextureOptions};

use super::{cover_art, cover_cache::DiskCache};

/// The side the cover is blurred at: tiny, as only patches of its colours
/// remain.
const SIDE: u32 = 32;
/// The side its colours are kept at: the tiny image smoothly enlarged, or its
/// own pixels would show as squares.
const COLORS_SIDE: usize = 256;
/// The longer side of the grid the layers are added up on.
const GRID: f32 = 160.0;
/// How long a new cover takes to show through the previous one.
const FADE_SECONDS: f64 = 1.2;
/// How much of the cover's brightness is left, so that the lines stay easy
/// to read on any cover: this many levels of 255 for its brightest.
const BRIGHTNESS: f32 = 105.0;
/// Under a cover's first backdrop until it is there: not the theme's own
/// background, or its colour would flash as fullscreen lyrics open.
const WAITING: Color32 = Color32::from_gray(18);
/// A cover just downloaded is on disk a moment later: it is looked for again
/// soon the first few times, then now and then.
const QUICK_RETRIES: u8 = 8;
const QUICK_RETRY: f64 = 0.15;
const RETRY: f64 = 5.0;
/// The animation's frame pace.
const FRAME: Duration = Duration::from_millis(33);

/// Each layer: size relative to the screen's diagonal, how far its centre
/// circles from the middle, the circling and turning speeds (radians a
/// second), the starting angle, and its opacity.
const LAYERS: [(f32, f32, f32, f32, f32, f32); 4] = [
    (1.45, 0.00, 0.00, 0.11, 0.0, 1.0),
    (1.00, 0.30, 0.16, -0.19, 1.7, 0.85),
    (0.85, 0.36, -0.13, 0.24, 3.9, 0.8),
    (0.70, 0.40, 0.10, -0.30, 5.3, 0.75),
];

/// Colours in rows, each channel from 0 to 1: a blurred cover's,
/// `COLORS_SIDE` a side, or its layers added up on the grid.
type Colors = Vec<[f32; 3]>;

struct Layer {
    url: String,
    colors: Colors,
    shown_at: f64,
    /// How opaque it was then: a fade cut short goes on from there.
    from: f32,
}

impl Layer {
    fn fade(&self, now: f64) -> f32 {
        let part = ((now - self.shown_at) / FADE_SECONDS).clamp(0.0, 1.0) as f32;
        self.from + (1.0 - self.from) * part
    }
}

/// The layers added up: the darkest level of each channel, which is under
/// everything, and what is over it.
struct Picture {
    floor: Color32,
    /// From nothing to `span` levels over the floor.
    over: TextureHandle,
    span: Color32,
    fades: [Option<f32>; 2],
    /// Each cover's layers added up, and where they stood then.
    grids: [Option<Colors>; 2],
    placed: Placed,
    placed_at: f64,
}

/// Where the layers stand, and whose they are.
#[derive(Clone, Copy, PartialEq)]
struct Placed {
    size: egui::Vec2,
    clock: f64,
    /// When each cover was shown.
    covers: [Option<f64>; 2],
}

struct Request {
    url: String,
    reply: Receiver<Option<Colors>>,
    /// Asked for by `prepare`, which finds no file until the cover comes.
    ahead: bool,
}

/// A cover `prepare` has not found on disk yet.
struct Missing {
    url: String,
    tries: u8,
    at: f64,
}

#[derive(Default)]
pub struct Backdrop {
    current: Option<Layer>,
    previous: Option<Layer>,
    request: Option<Request>,
    failed: Option<String>,
    missing: Option<Missing>,
    picture: Option<Picture>,
    /// Animation time: it advances only while music plays.
    clock: f64,
    last_frame: Option<f64>,
}

impl Backdrop {
    /// Draws the backdrop of `url`'s cover over `rect`, once its blurred copy
    /// is ready; until then the caller's own background shows. `image` is the
    /// decoded cover, when the cover cache has it. Another cover's backdrop
    /// fades in over the last one, or without `fade` takes its place at once.
    pub fn paint(
        &mut self,
        ui: &egui::Ui,
        rect: Rect,
        url: Option<&str>,
        image: Option<Arc<ColorImage>>,
        playing: bool,
        fade: bool,
    ) {
        let ctx = ui.ctx();
        let now = ui.input(|input| input.time);
        if playing && let Some(last) = self.last_frame {
            self.clock += (now - last).clamp(0.0, 0.1);
        }
        self.last_frame = Some(now);
        self.poll(now, fade);
        if let Some(url) = url
            && self.wants(url)
            && let Some(image) = image
        {
            self.request(ctx, url, false, move || blurred(&image));
        }
        if self.current.is_none() {
            return;
        }
        let painter = ui.painter().with_clip_rect(rect);
        self.follow(ctx, rect.size(), now);
        if let Some(picture) = &self.picture {
            // The floor is whole levels, so only the second is rounded.
            let mut floor = egui::Mesh::default();
            floor.add_colored_rect(rect, picture.floor);
            painter.add(floor);
            painter.add(grid_mesh(&picture.over, rect, picture.span));
        }
        let fading = self
            .current
            .as_ref()
            .is_some_and(|layer| layer.fade(now) < 1.0);
        if !fading {
            self.previous = None;
        }
        // A fade changes the whole picture, and in steps it would ripple:
        // it takes every frame there is. The drifting is slow enough.
        if fading {
            ctx.request_repaint();
        } else if playing {
            ctx.request_repaint_after(FRAME);
        }
    }

    /// Makes `url`'s backdrop before fullscreen lyrics open, from the file its
    /// cover leaves on disk, so that they open with it. Call while no
    /// backdrop is painted: the last one gives way to it at once.
    pub fn prepare(&mut self, ctx: &egui::Context, disk: &Arc<DiskCache>, url: &str) {
        let now = ctx.input(|input| input.time);
        self.poll(now, false);
        if disk.root().is_none() || !self.wants(url) {
            return;
        }
        if let Some(missing) = self.missing.as_ref().filter(|missing| missing.url == url) {
            let quick = missing.tries <= QUICK_RETRIES;
            let left = missing.at + if quick { QUICK_RETRY } else { RETRY } - now;
            if left > 0.0 {
                // The rare tries wait for a frame drawn for something else.
                if quick {
                    ctx.request_repaint_after(Duration::from_secs_f64(left));
                }
                return;
            }
        }
        let (disk, file) = (disk.clone(), url.to_owned());
        self.request(ctx, url, true, move || {
            blurred(&cover_art::backdrop_image(&disk, &file)?)
        });
    }

    /// Whether `url`'s backdrop is still to be asked for.
    fn wants(&self, url: &str) -> bool {
        self.current.as_ref().is_none_or(|layer| layer.url != url)
            && self
                .request
                .as_ref()
                .is_none_or(|request| request.url != url)
            && self.failed.as_deref() != Some(url)
    }

    fn request(
        &mut self,
        ctx: &egui::Context,
        url: &str,
        ahead: bool,
        make: impl FnOnce() -> Option<Colors> + Send + 'static,
    ) {
        let (sender, reply) = mpsc::sync_channel(1);
        let repaint = ctx.clone();
        let spawned = thread::Builder::new()
            .name("vk-backdrop-blur".into())
            .spawn(move || {
                let _ = sender.send(make());
                repaint.request_repaint();
            });
        if spawned.is_ok() {
            self.request = Some(Request {
                url: url.to_owned(),
                reply,
                ahead,
            });
        }
    }

    /// What to fill the window with under the backdrop of `url`'s cover, if
    /// it is to have one.
    pub fn ground(&self, url: Option<&str>) -> Option<Color32> {
        url.filter(|url| !url.is_empty() && self.failed.as_deref() != Some(*url))
            .map(|_| WAITING)
    }

    /// Brings the picture up to date: the layers move `FRAME` by `FRAME`,
    /// however often the window is drawn, and the fades go on every time.
    fn follow(&mut self, ctx: &egui::Context, size: egui::Vec2, now: f64) {
        let covers = [&self.previous, &self.current].map(Option::as_ref);
        let fades = covers.map(|cover| Some(cover?.fade(now)));
        let placed = Placed {
            size,
            clock: self.clock,
            covers: covers.map(|cover| Some(cover?.shown_at)),
        };
        let last = self.picture.take();
        let stands = last.as_ref().is_some_and(|last| {
            let early = now - last.placed_at < FRAME.as_secs_f64() * 0.9;
            let clock = if early {
                last.placed.clock
            } else {
                placed.clock
            };
            last.placed == Placed { clock, ..placed }
        });
        let (over, grids, placed, placed_at) = match last {
            Some(last) if stands && last.fades == fades => {
                self.picture = Some(last);
                return;
            }
            Some(last) if stands => (Some(last.over), last.grids, last.placed, last.placed_at),
            last => {
                let clock = self.clock as f32;
                let grids = covers.map(|cover| Some(add_up(&cover?.colors, clock, size)));
                (last.map(|last| last.over), grids, placed, now)
            }
        };
        let (colors, alpha) = faded(&grids, fades);
        let (floor, image, span) = split(&colors, alpha, grid(size));
        let over = match over {
            Some(mut over) => {
                over.set(image, TextureOptions::LINEAR);
                over
            }
            None => ctx.load_texture("vk-fast-backdrop", image, TextureOptions::LINEAR),
        };
        self.picture = Some(Picture {
            floor,
            over,
            span,
            fades,
            grids,
            placed,
            placed_at,
        });
    }

    /// What is on screen, as one cover for the next to fade in over: with
    /// only the last cover kept, still half clear, the window would flash
    /// through it.
    fn frozen(&mut self, now: f64) -> Option<Layer> {
        let previous = self.previous.take();
        let current = self.current.take()?;
        let Some(previous) = previous.filter(|_| current.fade(now) < 1.0) else {
            return Some(current);
        };
        let fades = [&previous, &current].map(|cover| Some(cover.fade(now)));
        let (colors, from) = faded(&[Some(previous.colors), Some(current.colors)], fades);
        Some(Layer {
            url: current.url,
            // As opaque as they are together, not dimmed by it as well.
            colors: colors
                .into_iter()
                .map(|color| color.map(|channel| channel / from.max(f32::EPSILON)))
                .collect(),
            shown_at: now,
            from,
        })
    }

    /// The cover whose backdrop is there with nothing showing through it.
    #[cfg(test)]
    pub fn opaque(&self, now: f64) -> Option<&str> {
        let layer = self.current.as_ref()?;
        (layer.fade(now) == 1.0).then_some(layer.url.as_str())
    }

    /// The cover whose blurred copy is shown or being made.
    #[cfg(test)]
    pub fn cover(&self) -> Option<&str> {
        self.current
            .as_ref()
            .map(|layer| layer.url.as_str())
            .or_else(|| self.request.as_ref().map(|request| request.url.as_str()))
    }

    fn poll(&mut self, now: f64, fade: bool) {
        let Some(request) = &self.request else {
            return;
        };
        let image = match request.reply.try_recv() {
            Ok(image) => image,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => None,
        };
        let (url, ahead) = (request.url.clone(), request.ahead);
        self.request = None;
        let Some(colors) = image else {
            if ahead {
                let last = self.missing.take().filter(|missing| missing.url == url);
                let tries = last.map_or(0, |missing| missing.tries).saturating_add(1);
                self.missing = Some(Missing {
                    url,
                    tries,
                    at: now,
                });
            } else {
                self.failed = Some(url);
            }
            return;
        };
        self.missing = None;
        self.previous = self.frozen(now).filter(|_| fade);
        self.current = Some(Layer {
            url,
            colors,
            shown_at: now,
            from: if fade { 0.0 } else { 1.0 },
        });
    }
}

/// The cover shrunk, blurred and made a little more vivid.
fn blurred(cover: &ColorImage) -> Option<Colors> {
    let [width, height] = cover.size;
    let rgba: Vec<u8> = cover
        .pixels
        .iter()
        .flat_map(|pixel| pixel.to_srgba_unmultiplied())
        .collect();
    let source = image::RgbaImage::from_raw(width as u32, height as u32, rgba)?;
    let small = image::imageops::resize(&source, SIDE, SIDE, image::imageops::FilterType::Triangle);
    // Fractions of one from here on (`image` keeps floats within it): whole
    // levels would come out as steps once enlarged.
    let small = image::Rgba32FImage::from_fn(SIDE, SIDE, |x, y| {
        image::Rgba(
            small
                .get_pixel(x, y)
                .0
                .map(|channel| f32::from(channel) / 255.0),
        )
    });
    // Light enough that each layer keeps distinct patches of colour: those
    // are what show the layers drifting and turning.
    let mut soft = image::imageops::blur(&small, 1.6);
    for pixel in soft.pixels_mut() {
        let [r, g, b, a] = pixel.0;
        let grey = (r + g + b) / 3.0;
        let vivid = |channel: f32| (grey + (channel - grey) * 1.4).clamp(0.0, 1.0);
        pixel.0 = [vivid(r), vivid(g), vivid(b), a];
    }
    let large = image::imageops::resize(
        &soft,
        COLORS_SIDE as u32,
        COLORS_SIDE as u32,
        image::imageops::FilterType::Gaussian,
    );
    let colors = large.pixels().map(|pixel| {
        let [r, g, b, _] = pixel.0;
        [r, g, b]
    });
    Some(colors.collect())
}

/// How many points the layers are added up at, across and down.
fn grid(size: egui::Vec2) -> [usize; 2] {
    let step = size.max_elem().max(1.0) / GRID;
    [size.x, size.y].map(|side| (side / step).round().max(2.0) as usize)
}

/// A cover's layers at animation time `time`, one over another: the colour at
/// each point of the grid, whose outer points are on the edges.
fn add_up(colors: &[[f32; 3]], time: f32, size: egui::Vec2) -> Colors {
    let grid = grid(size);
    let diagonal = size.length().max(1.0);
    let layers = LAYERS.map(|(scale, orbit, circling, turning, phase, opacity)| {
        let angle = phase + time * circling;
        let center = egui::vec2(angle.cos(), angle.sin()) * orbit * diagonal * 0.5;
        let (sin, cos) = (phase + time * turning).sin_cos();
        (center, sin, cos, diagonal * scale * 0.5, opacity)
    });
    let step = egui::vec2(size.x / (grid[0] - 1) as f32, size.y / (grid[1] - 1) as f32);
    let mut sums = Vec::with_capacity(grid[0] * grid[1]);
    for row in 0..grid[1] {
        for column in 0..grid[0] {
            let point = egui::vec2(column as f32, row as f32) * step - size * 0.5;
            let mut sum = [0.0_f32; 3];
            for (index, (center, sin, cos, half, opacity)) in layers.into_iter().enumerate() {
                let away = (point - center) / half;
                let place = egui::vec2(away.x * cos + away.y * sin, away.y * cos - away.x * sin);
                // The bottom layer is opaque so nothing behind shows
                // through; its edges stay off screen.
                let alpha = if index == 0 {
                    1.0
                } else {
                    opacity * softness(place.length())
                };
                if alpha > 0.0 {
                    mix(&mut sum, color_at(colors, place), alpha);
                }
            }
            sums.push(sum);
        }
    }
    sums
}

/// The covers one over another by how far each has faded in, and how opaque
/// they are together; the colours are dimmed by that already.
fn faded(covers: &[Option<Colors>; 2], fades: [Option<f32>; 2]) -> (Colors, f32) {
    let mut together: Option<(Colors, f32)> = None;
    for (colors, fade) in covers.iter().zip(fades) {
        let (Some(colors), Some(fade)) = (colors, fade) else {
            continue;
        };
        if let Some((sums, alpha)) = &mut together {
            for (sum, color) in sums.iter_mut().zip(colors) {
                mix(sum, *color, fade);
            }
            *alpha += (1.0 - *alpha) * fade;
        } else {
            let dimmed = colors
                .iter()
                .map(|color| color.map(|channel| channel * fade));
            together = Some((dimmed.collect(), fade));
        }
    }
    together.unwrap_or_default()
}

/// A drifting layer's opacity `distance` from its middle, 1 being its round
/// edge: smoothly from opaque to clear, so no straight edge ever shows.
fn softness(distance: f32) -> f32 {
    let t = ((1.0 - distance) / 0.55).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn mix(under: &mut [f32; 3], over: [f32; 3], alpha: f32) {
    for (under, over) in under.iter_mut().zip(over) {
        *under += (over - *under) * alpha;
    }
}

/// The colour at `place`, from -1 to 1 across and down.
fn color_at(colors: &[[f32; 3]], place: egui::Vec2) -> [f32; 3] {
    let last = (COLORS_SIDE - 1) as f32;
    let along = |place: f32| {
        let at = ((place + 1.0) * 0.5 * last).clamp(0.0, last);
        let index = (at as usize).min(COLORS_SIDE - 2);
        (index, at - index as f32)
    };
    let ((x, right), (y, down)) = (along(place.x), along(place.y));
    let row = |y: usize| {
        let mut color = colors[y * COLORS_SIDE + x];
        mix(&mut color, colors[y * COLORS_SIDE + x + 1], right);
        color
    };
    let mut color = row(y);
    mix(&mut color, row(y + 1), down);
    color
}

/// `colors`, darkened, as `Picture`'s floor, what is over it, and its span.
/// The span is no wider than it has to be, so the texture's 255 steps are
/// far finer than a level.
fn split(colors: &[[f32; 3]], alpha: f32, grid: [usize; 2]) -> (Color32, ColorImage, Color32) {
    let mut floor = [f32::INFINITY; 3];
    let mut top = [0.0_f32; 3];
    for color in colors {
        for channel in 0..3 {
            floor[channel] = floor[channel].min(color[channel] * BRIGHTNESS);
            top[channel] = top[channel].max(color[channel] * BRIGHTNESS);
        }
    }
    let floor = floor.map(f32::floor);
    let span = [0, 1, 2].map(|channel| (top[channel] - floor[channel]).ceil().max(1.0));
    // No opacity of its own: it is added to the floor.
    let over = colors.iter().map(|color| {
        let [r, g, b] = [0, 1, 2].map(|channel| {
            ((color[channel] * BRIGHTNESS - floor[channel]) / span[channel] * 255.0).round() as u8
        });
        Color32::from_rgba_premultiplied(r, g, b, 0)
    });
    let color = |[r, g, b]: [f32; 3], alpha: f32| {
        let alpha = (alpha * 255.0).round() as u8;
        Color32::from_rgba_premultiplied(r as u8, g as u8, b as u8, alpha)
    };
    (
        color(floor, alpha),
        ColorImage::new(grid, over.collect()),
        color(span, 0.0),
    )
}

/// A grid's texture over `rect`, its outer points on the edges.
fn grid_mesh(texture: &TextureHandle, rect: Rect, tint: Color32) -> egui::Mesh {
    let inset = egui::Vec2::splat(0.5) / texture.size_vec2();
    let uv = Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0)).shrink2(inset);
    let mut mesh = egui::Mesh::with_texture(texture.id());
    mesh.add_rect_with_uv(rect, uv, tint);
    mesh
}

#[cfg(test)]
mod tests {
    use super::*;

    fn two_colored() -> Colors {
        let mut cover =
            ColorImage::new([256, 256], vec![Color32::from_rgb(20, 40, 200); 256 * 256]);
        for pixel in &mut cover.pixels[..256 * 128] {
            *pixel = Color32::from_rgb(220, 60, 20);
        }
        blurred(&cover).unwrap()
    }

    #[test]
    fn covers_are_blurred_smoothly_and_the_layers_always_cover_the_screen() {
        let colors = two_colored();
        let side = COLORS_SIDE;
        assert_eq!(colors.len(), side * side);
        // The drifting layers fade to nothing at their edges, so they never
        // show.
        assert_eq!(
            (softness(0.0), softness(1.0), softness(1.4)),
            (1.0, 0.0, 0.0)
        );
        // The hard line between the halves is gone: the middle rows blend.
        let at = |y: usize| colors[y * side + side / 2];
        let (top, middle, bottom) = (at(side / 16), at(side / 2), at(side - side / 16));
        assert!(
            top[0] > middle[0] && middle[0] > bottom[0],
            "{top:?} {middle:?} {bottom:?}"
        );
        assert!(middle[2] > top[2] && middle[2] < bottom[2]);
        // Even there no pixel shows once stretched over the screen: the
        // slope never breaks from one to the next.
        for y in 1..side - 1 {
            for x in 0..side {
                let level = |y: usize| colors[y * side + x].map(|channel| channel * 255.0);
                let (above, here, below) = (level(y - 1), level(y), level(y + 1));
                for ((above, here), below) in above.iter().zip(here).zip(below) {
                    let bend = above + below - 2.0 * here;
                    assert!(bend.abs() <= 1.5, "{x},{y}: {bend}");
                }
            }
        }

        // The opaque bottom layer covers the whole screen whatever its turn.
        let rect = Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1920.0, 1080.0));
        let (scale, ..) = LAYERS[0];
        let half = rect.size().length() * scale * 0.5;
        // Its inscribed circle, around the unmoving centre, holds the screen.
        assert!(half >= rect.size().length() * 0.5);
        // Motion is visible within seconds: every layer turns at least a
        // fifth of a radian in 3 s, and the drifting ones move their centre
        // by over 4% of the screen's diagonal.
        for (scale, orbit, circling, turning, ..) in LAYERS {
            assert!(turning.abs() * 3.0 >= 0.3, "{scale}");
            if orbit > 0.0 {
                let travel = orbit * 0.5 * 2.0 * (circling.abs() * 3.0 * 0.5).sin();
                assert!(travel >= 0.04, "{scale}: {travel}");
            }
        }
    }

    #[test]
    fn the_layers_are_added_up_dark_and_lose_no_part_of_a_level() {
        // One colour stays that colour under any layers, only darker.
        let flat = vec![[1.0, 0.5, 0.1]; COLORS_SIDE * COLORS_SIDE];
        let size = egui::vec2(1920.0, 1080.0);
        let points = grid(size);
        assert_eq!(points, [160, 90]);
        assert_eq!(grid(egui::vec2(300.0, 600.0)), [80, 160]);
        let sums = add_up(&flat, 7.0, size);
        assert_eq!(sums.len(), 160 * 90);
        for sum in &sums {
            for (sum, expected) in sum.iter().zip([1.0, 0.5, 0.1]) {
                assert!((sum - expected).abs() < 0.001, "{sum} {expected}");
            }
        }
        // Half faded in it is half as bright and half clear.
        let other = add_up(&two_colored(), 20.0, size);
        let covers = [Some(sums), Some(other)];
        let (colors, alpha) = faded(&covers, [Some(0.5), None]);
        assert!((colors[0][0] - 0.5).abs() < 0.001 && alpha == 0.5);

        // The floor and what is over it hold every level to a small part of
        // it, whatever the covers.
        for fades in [
            [Some(1.0), None],
            [None, Some(0.6)],
            [Some(1.0), Some(0.6)],
            [Some(0.5), Some(0.6)],
        ] {
            let (colors, alpha) = faded(&covers, fades);
            let (floor, over, span) = split(&colors, alpha, points);
            assert_eq!(floor.a(), (alpha * 255.0).round() as u8);
            assert_eq!(span.a(), 0, "added, not laid over");
            for (color, over) in colors.iter().zip(&over.pixels) {
                assert_eq!(over.a(), 0);
                for channel in 0..3 {
                    let over = f32::from(over[channel]) / 255.0 * f32::from(span[channel]);
                    let shown = f32::from(floor[channel]) + over;
                    let off = (shown - color[channel] * BRIGHTNESS).abs();
                    assert!(off <= f32::from(span[channel]) / 500.0, "{shown} {color:?}");
                }
            }
        }
    }

    fn layer(color: [f32; 3], shown_at: f64) -> Layer {
        Layer {
            url: format!("{color:?}"),
            colors: vec![color; COLORS_SIDE * COLORS_SIDE],
            shown_at,
            from: 0.0,
        }
    }

    #[test]
    fn a_picture_is_kept_while_nothing_moves_and_a_fade_takes_every_frame() {
        let ctx = egui::Context::default();
        let mut backdrop = Backdrop {
            current: Some(layer([0.9, 0.5, 0.2], 0.0)),
            ..Default::default()
        };
        let size = egui::vec2(640.0, 360.0);
        let follow = |backdrop: &mut Backdrop, clock: f64, now: f64| {
            backdrop.clock = clock;
            backdrop.follow(&ctx, size, now);
            let textures = ctx.tex_manager();
            let mut delta = textures.write().take_delta();
            let changed = delta.set.len();
            delta.clear();
            changed
        };
        // The font's own texture may come with the first.
        assert!(follow(&mut backdrop, 1.0, 5.0) >= 1);
        assert_eq!(follow(&mut backdrop, 1.0, 6.0), 0, "paused");
        assert_eq!(follow(&mut backdrop, 1.1, 6.1), 1, "playing");
        let early = follow(&mut backdrop, 1.104, 6.104);
        assert_eq!(early, 0, "too soon for the next step");
        assert_eq!(follow(&mut backdrop, 1.14, 6.14), 1);

        backdrop.previous = backdrop.current.replace(layer([0.1, 0.1, 0.9], 7.0));
        assert_eq!(follow(&mut backdrop, 1.2, 7.0), 1);
        for step in 1..6 {
            let now = 7.0 + f64::from(step) * 0.004;
            assert_eq!(follow(&mut backdrop, 1.2, now), 1, "fading");
        }
    }

    #[test]
    fn a_cover_changed_halfway_through_a_fade_goes_on_from_what_is_shown() {
        let ctx = egui::Context::default();
        let size = egui::vec2(640.0, 360.0);
        let shown = |backdrop: &mut Backdrop, now: f64| {
            backdrop.follow(&ctx, size, now);
            ctx.tex_manager().write().take_delta().clear();
            let picture = backdrop.picture.as_ref().unwrap();
            let covers = [&backdrop.previous, &backdrop.current].map(Option::as_ref);
            let (colors, alpha) = faded(&picture.grids, covers.map(|cover| Some(cover?.fade(now))));
            (colors[40], alpha)
        };
        // Both over an opaque cover and over the window's own colour.
        for first in [Some(layer([0.9, 0.9, 0.9], 0.0)), None] {
            let opaque = first.is_some();
            let mut backdrop = Backdrop {
                previous: first,
                current: Some(layer([0.1, 0.2, 0.3], 5.0)),
                ..Default::default()
            };
            for (step, color) in [[0.0, 0.8, 0.1], [0.7, 0.0, 0.0], [0.2, 0.2, 0.9]]
                .into_iter()
                .enumerate()
            {
                let now = 5.3 + step as f64 * 0.3;
                let (before, clear) = shown(&mut backdrop, now);
                let receiver = {
                    let (sender, receiver) = mpsc::sync_channel(1);
                    sender.send(Some(layer(color, 0.0).colors)).unwrap();
                    receiver
                };
                backdrop.request = Some(Request {
                    url: format!("{step}"),
                    reply: receiver,
                    ahead: false,
                });
                backdrop.poll(now, true);
                let (after, still) = shown(&mut backdrop, now);
                for (before, after) in before.iter().zip(after) {
                    assert!((before - after).abs() < 0.001, "{before} {after}");
                }
                assert!((clear - still).abs() < 0.001 && (still == 1.0) == opaque);
            }
            let (last, alpha) = shown(&mut backdrop, 8.0);
            assert!((last[2] - 0.9).abs() < 0.001 && alpha == 1.0);
        }
    }

    #[test]
    fn a_new_cover_fades_in_over_the_previous_one_and_time_stops_on_pause() {
        let ctx = egui::Context::default();
        let mut backdrop = Backdrop::default();
        let image = Arc::new(ColorImage::new(
            [16, 16],
            vec![Color32::from_rgb(200, 30, 30); 256],
        ));
        let run = |backdrop: &mut Backdrop, time: f64, url: &str, playing: bool| {
            let mut output = ctx.run_ui(
                egui::RawInput {
                    time: Some(time),
                    ..Default::default()
                },
                |ui| {
                    let rect = ui.max_rect();
                    backdrop.paint(ui, rect, Some(url), Some(image.clone()), playing, true);
                },
            );
            output.textures_delta.clear();
            output
        };
        run(&mut backdrop, 0.0, "first", true);
        // The blur arrives from its worker.
        for step in 1..200 {
            if backdrop.current.is_some() {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
            run(&mut backdrop, f64::from(step) * 0.01, "first", true);
        }
        assert_eq!(backdrop.current.as_ref().unwrap().url, "first");
        let clock = backdrop.clock;
        run(&mut backdrop, 3.0, "first", false);
        run(&mut backdrop, 4.0, "first", false);
        assert_eq!(
            backdrop.clock, clock,
            "paused music keeps the backdrop still"
        );
        run(&mut backdrop, 5.0, "second", true);
        for step in 1..200 {
            if backdrop
                .current
                .as_ref()
                .is_some_and(|layer| layer.url == "second")
            {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
            run(&mut backdrop, 5.0 + f64::from(step) * 0.01, "second", true);
        }
        assert_eq!(
            backdrop.previous.as_ref().unwrap().url,
            "first",
            "fading out"
        );
        run(&mut backdrop, 20.0, "second", true);
        assert!(backdrop.previous.is_none(), "dropped once faded");
    }
}
