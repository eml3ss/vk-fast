//! Visible artwork uses small, persistent thumbnails and bounded background
//! jobs. Disk reads, image decoding and HTTP never run in the UI thread.

use std::{
    collections::HashMap,
    io::{Cursor, Read},
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, SyncSender, TrySendError},
    },
    thread::{self, JoinHandle},
    time::Duration,
};

use eframe::egui::{self, Color32, ColorImage, Response, Sense, TextureHandle, TextureOptions};
use image::{ImageFormat, ImageReader, Limits, imageops::FilterType};
use reqwest::{Url, blocking::Client, redirect::Policy};

use crate::{
    cover_cache::DiskCache,
    icons::{self, Icon},
    repaint_target::RepaintTarget,
    theme,
};

const WORKERS: usize = 3;
/// Threads that only look on disk: a stored cover never waits behind a
/// download, so what was seen before shows at once on the next start.
const DISK_WORKERS: usize = 2;
const MAX_PENDING: usize = 48;
const MAX_TEXTURES: usize = 128;
const MAX_HIGH_RES_TEXTURES: usize = 2;
const MAX_ENTRIES: usize = 256;
const MAX_BODY: u64 = 3 * 1024 * 1024;
const MAX_HIGH_RES_BODY: u64 = 8 * 1024 * 1024;
const MAX_DECODE: u64 = 32 * 1024 * 1024;
const MAX_DIMENSION: u32 = 4096;
const TEXTURE_SIZE: u32 = 256;
/// The edge of a small picture painted to fill a rect (a card's header);
/// such textures stay ordinary ones, not counted as high resolution.
const FILL_TEXTURE_SIZE: u32 = 512;
const HIGH_RES_TEXTURE_SIZE: u32 = 2048;
const CACHE_SIZES: [u32; 6] = [96, 160, 256, 512, 1024, HIGH_RES_TEXTURE_SIZE];
use crate::cover_cache::KEEP_ASPECT;

#[derive(Clone, Hash, PartialEq, Eq)]
struct Key {
    url: String,
    edge: u32,
}

struct Job {
    key: Key,
    context: RepaintTarget,
    /// Only to have the picture on disk (`preload`): no texture, no reply.
    preload: bool,
}

struct Reply {
    key: Key,
    image: Option<ColorImage>,
    color: Option<Color32>,
    /// A smaller kept copy standing in for a picture the network did not
    /// give: shown, and asked for again after `FAILED_RETRY`.
    stand_in: bool,
    /// VK's own stand-in for a track without a cover (`cover_lookup`).
    vk_stand_in: bool,
}

enum State {
    Pending,
    /// The texture lives on the GPU; its pixels stay in memory only for the
    /// one cover an effect reads (see `ready_image`).
    Ready(TextureHandle, Option<Color32>, Option<Arc<ColorImage>>),
    /// Asked again after `FAILED_RETRY`: a network failure must not keep the
    /// large fullscreen cover a stretched thumbnail until the next start.
    Failed(std::time::Instant),
}

const FAILED_RETRY: std::time::Duration = std::time::Duration::from_secs(30);

struct Entry {
    state: State,
    touched: u64,
}

pub struct CoverCache {
    entries: HashMap<Key, Entry>,
    disk: Arc<DiskCache>,
    jobs: Option<SyncSender<Job>>,
    replies: Receiver<Reply>,
    canceled: Arc<AtomicBool>,
    workers: Vec<JoinHandle<()>>,
    pending: usize,
    clock: u64,
    repaint_target: RepaintTarget,
    /// The one cover whose pixels are kept in memory for `ready_image`.
    kept: Option<Key>,
    /// Covers showing a smaller stand-in, since when; `None` while the
    /// network is being asked again (the stand-in stays on screen).
    stand_ins: HashMap<Key, Option<std::time::Instant>>,
    /// What the fullscreen cover last showed, logged when it changes.
    fullscreen_status: Option<(u64, String)>,
    /// The blurred edges that widen a banner narrower than its header.
    banner_edges: BannerEdges,
}

/// One banner's blurred edge strips, made on a worker thread from the file
/// the banner itself left on disk.
#[derive(Default)]
struct BannerEdges {
    url: String,
    state: EdgesState,
}

#[derive(Default)]
enum EdgesState {
    #[default]
    Idle,
    Pending(Receiver<Option<[ColorImage; 2]>>),
    Ready([TextureHandle; 2]),
    /// Not on disk yet (the sharp copy may still be being stored): asked
    /// again a moment later.
    Missing(f64),
}

/// The wide shape a banner narrower than its header is brought towards by
/// cutting its top and bottom.
const BANNER_ASPECT: f32 = 3.0;
/// How much such a banner may be enlarged for it.
const MAX_BANNER_ZOOM: f32 = 1.5;
/// The share of the banner's width each edge strip is taken from.
const EDGE_SHARE: f32 = 0.08;
/// The edge strips' size once shrunk: few rows, so they show patches of
/// colour (sky, ground) rather than stretched details.
const EDGE_SIZE: [u32; 2] = [24, 12];
/// How far out from the picture an edge strip reaches; beyond it, its far
/// column (each row's average) goes on to the header's side.
const EDGE_REACH: f32 = 320.0;

impl CoverCache {
    /// The artwork files on disk, shared with the download workers.
    pub(crate) fn disk(&self) -> Arc<DiskCache> {
        self.disk.clone()
    }

    pub fn new() -> Self {
        let (sender, receiver) = mpsc::sync_channel::<Job>(MAX_PENDING);
        let (reply_sender, replies) = mpsc::sync_channel::<Reply>(MAX_PENDING);
        let receiver = Arc::new(Mutex::new(receiver));
        let canceled = Arc::new(AtomicBool::new(false));
        // Synthetic app/UI tests must never read the user's files or contact
        // arbitrary artwork URLs supplied by fixtures.
        let enabled = !cfg!(test);
        let client = Arc::new(OnceLock::new());
        // Tests never index or clear the user's artwork directory.
        let disk = Arc::new(if enabled {
            DiskCache::new()
        } else {
            DiskCache::at(None, 0)
        });
        let mut workers = Vec::new();
        if enabled {
            // Every request is looked up on disk first; only misses queue for
            // the network.
            let (network_sender, network) = mpsc::sync_channel::<Job>(MAX_PENDING);
            let network = Arc::new(Mutex::new(network));
            for index in 0..DISK_WORKERS {
                let receiver = receiver.clone();
                let network = network_sender.clone();
                let replies = reply_sender.clone();
                let canceled = canceled.clone();
                let disk = disk.clone();
                if let Ok(worker) = thread::Builder::new()
                    .name(format!("vk-cover-disk-{index}"))
                    .spawn(move || disk_worker(receiver, network, replies, canceled, disk))
                {
                    workers.push(worker);
                }
            }
            drop(network_sender);
            for index in 0..WORKERS {
                let receiver = network.clone();
                let replies = reply_sender.clone();
                let canceled = canceled.clone();
                let client = client.clone();
                let disk = disk.clone();
                if let Ok(worker) = thread::Builder::new()
                    .name(format!("vk-cover-{index}"))
                    .spawn(move || worker(receiver, replies, canceled, client, disk))
                {
                    workers.push(worker);
                }
            }
        }
        Self {
            entries: HashMap::new(),
            disk,
            jobs: if workers.is_empty() {
                None
            } else {
                Some(sender)
            },
            replies,
            canceled,
            workers,
            pending: 0,
            clock: 0,
            repaint_target: RepaintTarget::default(),
            kept: None,
            stand_ins: HashMap::new(),
            fullscreen_status: None,
            banner_edges: BannerEdges::default(),
        }
    }

    fn receive(&mut self, context: &egui::Context) {
        while let Ok(reply) = self.replies.try_recv() {
            self.pending = self.pending.saturating_sub(1);
            if reply.vk_stand_in {
                crate::cover_lookup::mark_placeholder(&reply.key.url);
            }
            let retried = self.stand_ins.get(&reply.key) == Some(&None);
            if !retried
                && !self
                    .entries
                    .get(&reply.key)
                    .is_some_and(|entry| matches!(entry.state, State::Pending))
            {
                continue;
            }
            // Asked again and still only a stand-in (or nothing): keep the
            // one on screen and try later.
            if retried && (reply.stand_in || reply.image.is_none()) {
                self.stand_ins
                    .insert(reply.key, Some(std::time::Instant::now()));
                continue;
            }
            if reply.stand_in {
                self.stand_ins
                    .insert(reply.key.clone(), Some(std::time::Instant::now()));
            } else {
                self.stand_ins.remove(&reply.key);
            }
            let state = if let Some(image) = reply.image {
                // `KEEP_ASPECT` is a flag bit, not part of the size: counted
                // in, every picture painted to fill a rect was "high
                // resolution", and a third card on screen evicted the first,
                // which loaded again at once — the cards kept blinking.
                if high_resolution(&reply.key)
                    && self
                        .entries
                        .iter()
                        .filter(|(key, entry)| {
                            high_resolution(key) && matches!(entry.state, State::Ready(..))
                        })
                        .count()
                        >= MAX_HIGH_RES_TEXTURES
                {
                    self.evict_oldest(true, true);
                }
                if self
                    .entries
                    .values()
                    .filter(|entry| matches!(entry.state, State::Ready(..)))
                    .count()
                    >= MAX_TEXTURES
                {
                    self.evict_oldest(true, false);
                }
                let image = Arc::new(image);
                let texture =
                    context.load_texture("vk-album-cover", image.clone(), TextureOptions::LINEAR);
                // Uploaded: the pixels go unless an effect reads this cover.
                let kept = (self.kept.as_ref() == Some(&reply.key)).then_some(image);
                State::Ready(texture, reply.color, kept)
            } else {
                State::Failed(std::time::Instant::now())
            };
            if let Some(entry) = self.entries.get_mut(&reply.key) {
                entry.state = state;
            }
        }
    }

    /// After the previous native renderer has retired, re-upload the covers
    /// whose pixels are kept; the others are dropped and load again from the
    /// disk cache when next shown. Pending requests remain untouched.
    pub fn rebind_context(&mut self, context: &egui::Context) {
        self.repaint_target.set_context(context);
        self.entries.retain(|_, entry| match &mut entry.state {
            State::Ready(texture, _, Some(image)) => {
                *texture =
                    context.load_texture("vk-album-cover", image.clone(), TextureOptions::LINEAR);
                true
            }
            State::Ready(_, _, None) => false,
            State::Pending | State::Failed(_) => true,
        });
        self.receive(context);
    }

    fn evict_oldest(&mut self, textures_only: bool, high_resolution_only: bool) -> bool {
        let oldest = self
            .entries
            .iter()
            .filter(|(key, entry)| {
                (!high_resolution_only || high_resolution(key))
                    && match entry.state {
                        State::Pending => false,
                        State::Ready(..) => true,
                        State::Failed(_) => !textures_only,
                    }
            })
            .min_by_key(|(_, entry)| entry.touched)
            .map(|(key, _)| key.clone());
        if let Some(key) = oldest {
            self.entries.remove(&key);
            self.stand_ins.remove(&key);
            true
        } else {
            false
        }
    }

    fn request(&mut self, context: &egui::Context, key: Key) {
        if self.entries.get(&key).is_some_and(
            |entry| matches!(entry.state, State::Failed(at) if at.elapsed() >= FAILED_RETRY),
        ) {
            self.entries.remove(&key);
        }
        // A smaller copy stood in for this picture: ask the network again
        // after a while. It stays on screen until the answer comes.
        if self.pending < MAX_PENDING
            && self
                .stand_ins
                .get(&key)
                .is_some_and(|since| since.is_some_and(|at| at.elapsed() >= FAILED_RETRY))
            && let Some(jobs) = &self.jobs
            && jobs
                .try_send(Job {
                    key: key.clone(),
                    context: self.repaint_target.with_context(context),
                    preload: false,
                })
                .is_ok()
        {
            self.pending += 1;
            self.stand_ins.insert(key, None);
            return;
        }
        if self.entries.contains_key(&key) || self.pending >= MAX_PENDING {
            return;
        }
        if self.entries.len() >= MAX_ENTRIES && !self.evict_oldest(false, false) {
            return;
        }
        let valid = key.url.len() <= 16_384
            && Url::parse(&key.url)
                .is_ok_and(|url| valid_url(&url) || crate::local_music::cover_allowed(&url));
        let state = if valid {
            match &self.jobs {
                Some(jobs) => match jobs.try_send(Job {
                    key: key.clone(),
                    context: self.repaint_target.with_context(context),
                    preload: false,
                }) {
                    Ok(()) => {
                        self.pending += 1;
                        State::Pending
                    }
                    Err(TrySendError::Full(_)) => return,
                    Err(TrySendError::Disconnected(_)) => State::Failed(std::time::Instant::now()),
                },
                None => State::Failed(std::time::Instant::now()),
            }
        } else {
            State::Failed(std::time::Instant::now())
        };
        self.entries.insert(
            key,
            Entry {
                state,
                touched: self.clock,
            },
        );
    }

    /// Allocates a hover-only square: the surrounding track row keeps its click
    /// behavior. Missing, pending and failed covers share a quiet placeholder.
    /// Fetch a picture at the fullscreen size onto the disk ahead of time
    /// (the playing track's cover), so fullscreen lyrics show it sharp at
    /// once instead of a stretched thumbnail while it loads. Nothing goes to
    /// the GPU or memory; a copy already on disk asks nothing.
    pub fn preload(&mut self, context: &egui::Context, url: &str) {
        let key = Key {
            url: url.to_owned(),
            edge: HIGH_RES_TEXTURE_SIZE,
        };
        let valid = url.len() <= 16_384 && Url::parse(url).is_ok_and(|url| valid_url(&url));
        if !valid || self.entries.contains_key(&key) {
            return;
        }
        if let Some(jobs) = &self.jobs {
            // A full queue skips it: the cover then loads when fullscreen
            // opens, as it did before.
            let _ = jobs.try_send(Job {
                key,
                context: self.repaint_target.with_context(context),
                preload: true,
            });
        }
    }

    pub fn show(&mut self, ui: &mut egui::Ui, url: Option<&str>, size: f32) -> Response {
        self.show_rounded(ui, url, size, 6)
    }

    pub fn show_rounded(
        &mut self,
        ui: &mut egui::Ui,
        url: Option<&str>,
        size: f32,
        radius: u8,
    ) -> Response {
        self.show_with_resolution(ui, url, size, radius, texture_edge(size), None)
    }

    /// Fullscreen artwork is sized in physical pixels, with its own disk and
    /// memory entries. A resident thumbnail remains visible while it loads.
    pub fn show_high_resolution(
        &mut self,
        ui: &mut egui::Ui,
        url: Option<&str>,
        fallback: Option<&str>,
        size: f32,
        radius: u8,
    ) -> Response {
        let edge = if size * ui.ctx().pixels_per_point() > 512.0 {
            HIGH_RES_TEXTURE_SIZE
        } else {
            1024
        };
        let response = self.show_with_resolution(ui, url, size, radius, edge, fallback);
        self.log_high_resolution(url, edge, size * ui.ctx().pixels_per_point());
        response
    }

    /// Writes to the log what the large cover shows whenever that changes:
    /// loading, ready (and at how many pixels), a smaller stand-in, failed.
    /// The address never goes to the log; a hash tells covers apart.
    fn log_high_resolution(&mut self, url: Option<&str>, edge: u32, wanted: f32) {
        use std::hash::{Hash, Hasher};
        let Some(url) = url.filter(|url| !url.is_empty()) else {
            return;
        };
        let key = Key {
            url: url.to_owned(),
            edge,
        };
        let status = match self.entries.get(&key).map(|entry| &entry.state) {
            Some(State::Ready(texture, ..)) => {
                let [width, height] = texture.size();
                match self.stand_ins.get(&key) {
                    Some(Some(_)) => format!("smaller stand-in px={width}x{height}, retrying soon"),
                    Some(None) => format!("smaller stand-in px={width}x{height}, asking again"),
                    None => format!("ready px={width}x{height}"),
                }
            }
            Some(State::Pending) => "loading".to_owned(),
            Some(State::Failed(_)) => "failed, retrying later".to_owned(),
            None => "waiting for a free loader".to_owned(),
        };
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        url.hash(&mut hasher);
        let cover = hasher.finish();
        if self
            .fullscreen_status
            .as_ref()
            .is_some_and(|(last, text)| *last == cover && *text == status)
        {
            return;
        }
        let new_cover = self
            .fullscreen_status
            .as_ref()
            .is_none_or(|(last, _)| *last != cover);
        crate::diagnostics::event(
            "cover",
            &format!(
                "large view{} {status} (wanted {:.0} px)",
                if new_cover { " (another cover):" } else { ":" },
                wanted
            ),
        );
        self.fullscreen_status = Some((cover, status));
    }

    fn show_with_resolution(
        &mut self,
        ui: &mut egui::Ui,
        url: Option<&str>,
        size: f32,
        radius: u8,
        edge: u32,
        fallback: Option<&str>,
    ) -> Response {
        self.receive(ui.ctx());
        self.clock = self.clock.wrapping_add(1);
        let size = size.clamp(1.0, 512.0);
        let (rect, response) = ui.allocate_exact_size(egui::vec2(size, size), Sense::hover());
        let visible = ui.is_rect_visible(rect);
        if !visible && !near_view(ui, rect) {
            return response;
        }
        if let Some(url) = url.filter(|url| !url.is_empty()) {
            let key = Key {
                url: url.to_owned(),
                edge,
            };
            self.request(ui.ctx(), key.clone());
            if !visible {
                // Loading ahead of a scroll: nothing to paint yet.
                return response;
            }
            let key = if edge > TEXTURE_SIZE
                && !self
                    .entries
                    .get(&key)
                    .is_some_and(|entry| matches!(entry.state, State::Ready(..)))
            {
                self.entries
                    .iter()
                    .filter(|(candidate, entry)| {
                        (candidate.url == url || Some(candidate.url.as_str()) == fallback)
                            && candidate.edge < edge
                            && matches!(entry.state, State::Ready(..))
                    })
                    .max_by_key(|(candidate, _)| candidate.edge)
                    .map_or(key, |(candidate, _)| candidate.clone())
            } else {
                key
            };
            if let Some(entry) = self.entries.get_mut(&key) {
                entry.touched = self.clock;
                if let State::Ready(texture, _, _) = &entry.state {
                    egui::Image::from_texture(texture)
                        .corner_radius(radius)
                        .show_loading_spinner(false)
                        .paint_at(ui, rect);
                    return response;
                }
            }
        }
        ui.painter().rect_filled(rect, radius, theme::selected());
        icons::paint(
            ui.painter(),
            rect.shrink(size * 0.27),
            Icon::Headphones,
            theme::muted(),
        );
        response
    }

    /// Paint the sharpest square copy already loaded of any of `urls` at
    /// `rect`, asking for nothing; the headphones stand in without one.
    /// The cover flying between the player and fullscreen lyrics uses it.
    pub fn paint_loaded(&mut self, ui: &egui::Ui, urls: &[&str], rect: egui::Rect, radius: f32) {
        self.receive(ui.ctx());
        self.clock = self.clock.wrapping_add(1);
        let clock = self.clock;
        let texture = self
            .entries
            .iter_mut()
            .filter(|(candidate, entry)| {
                candidate.edge & KEEP_ASPECT == 0
                    && urls.contains(&candidate.url.as_str())
                    && matches!(entry.state, State::Ready(..))
            })
            .max_by_key(|(candidate, _)| candidate.edge)
            .and_then(|(_, entry)| {
                entry.touched = clock;
                match &entry.state {
                    State::Ready(texture, ..) => Some(texture.clone()),
                    _ => None,
                }
            });
        match texture {
            Some(texture) => {
                egui::Image::from_texture(&texture)
                    .corner_radius(radius)
                    .show_loading_spinner(false)
                    .paint_at(ui, rect);
            }
            None => {
                ui.painter().rect_filled(rect, radius, theme::selected());
                icons::paint(
                    ui.painter(),
                    rect.shrink(rect.width() * 0.27),
                    Icon::Headphones,
                    theme::muted(),
                );
            }
        }
    }

    /// Paint an image in its own proportions so it covers `rect`, cropped
    /// around its center. A smaller resident copy is
    /// shown while the sharp one loads. Returns false until any copy is ready.
    pub fn paint_fill(&mut self, ui: &egui::Ui, url: &str, rect: egui::Rect, radius: u8) -> bool {
        self.paint_fill_colored(ui, url, rect, radius).is_some()
    }

    /// `paint_fill`, and once painted, the picture's representative color
    /// (the same one `header_color` gives a square cover).
    pub fn paint_fill_colored(
        &mut self,
        ui: &egui::Ui,
        url: &str,
        rect: egui::Rect,
        radius: u8,
    ) -> Option<Option<Color32>> {
        self.paint_fill_colored_crop(ui, url, rect, radius, 0.0)
    }

    /// Like `paint_fill_colored`, trimming `top_crop` from the top of square
    /// covers (`height <= width`) while keeping full horizontal width so
    /// vertical-rib patterns stay at their native scale.
    pub fn paint_fill_colored_crop(
        &mut self,
        ui: &egui::Ui,
        url: &str,
        rect: egui::Rect,
        radius: u8,
        top_crop: f32,
    ) -> Option<Option<Color32>> {
        let (texture, color) = self.fill_texture(ui, url, rect)?;
        let image = texture.size_vec2();
        if image.x <= 0.0 || image.y <= 0.0 || !ui.is_rect_visible(rect) {
            return None;
        }
        egui::Image::from_texture(&texture)
            .uv(fill_uv(image, rect, top_crop))
            .corner_radius(radius)
            .show_loading_spinner(false)
            .paint_at(ui, rect);
        Some(color)
    }

    /// A wide banner over `rect`. One at least as wide as `rect` fills it
    /// like `paint_fill`. A narrower one (VK's app API sends artist pictures
    /// only 2:1) fills the rect's height in the middle, enlarged at most
    /// `MAX_BANNER_ZOOM` towards a wider shape, never stretched; its own
    /// edges, mirrored and blurred, stretch out to the rect's sides, the way
    /// iOS widens a wallpaper, and the picture's sides melt into them.
    /// Returns false until any copy is ready.
    pub fn paint_banner(&mut self, ui: &egui::Ui, url: &str, rect: egui::Rect, radius: u8) -> bool {
        let Some((texture, _)) = self.fill_texture(ui, url, rect) else {
            return false;
        };
        let image = texture.size_vec2();
        if image.x <= 0.0 || image.y <= 0.0 || !ui.is_rect_visible(rect) {
            return false;
        }
        // Enlarged a little and cut at the top and bottom, so the picture
        // reads as a wide banner rather than a block: towards `BANNER_ASPECT`,
        // but never by more than `MAX_BANNER_ZOOM` (sharpness).
        let zoom = (BANNER_ASPECT * image.y / image.x).clamp(1.0, MAX_BANNER_ZOOM);
        let width = image.x * rect.height() / image.y * zoom;
        let span = 1.0 / zoom;
        // A little above the middle: faces sit in the upper half.
        let top = (1.0 - span) * 0.4;
        let (v_top, v_bottom) = (top, top + span);
        let now = ui.input(|input| input.time);
        let edges = (width < rect.width())
            .then(|| self.edge_textures(ui.ctx(), url, now))
            .flatten();
        let Some([left, right]) = edges else {
            egui::Image::from_texture(&texture)
                .uv(fill_uv(image, rect, 0.0))
                .corner_radius(radius)
                .show_loading_spinner(false)
                .paint_at(ui, rect);
            return true;
        };
        let picture = egui::Rect::from_center_size(rect.center(), egui::vec2(width, rect.height()));
        // The strips reach under the picture's melting sides.
        let melt = (width * 0.22).clamp(32.0, 180.0);
        let reach = EDGE_REACH.min(width);
        let side = |ui: &egui::Ui,
                    texture: &TextureHandle,
                    area: egui::Rect,
                    uv: egui::Rect,
                    rounded: [bool; 2]| {
            if area.width() <= 0.0 {
                return;
            }
            let [left, right] = rounded.map(|on| if on { radius } else { 0 });
            egui::Image::from_texture(texture)
                .uv(uv)
                .corner_radius(egui::CornerRadius {
                    nw: left,
                    sw: left,
                    ne: right,
                    se: right,
                })
                .show_loading_spinner(false)
                .paint_at(ui, area);
        };
        let full = egui::Rect::from_min_max(egui::pos2(0.0, v_top), egui::pos2(1.0, v_bottom));
        let column =
            |u: f32| egui::Rect::from_min_max(egui::pos2(u, v_top), egui::pos2(u, v_bottom));
        let texel = 0.5 / EDGE_SIZE[0] as f32;
        let span = |from: f32, to: f32| egui::Rect::from_x_y_ranges(from..=to, rect.y_range());
        let left_start = (picture.left() - reach).max(rect.left());
        side(
            ui,
            &left,
            span(rect.left(), left_start),
            column(texel),
            [true, false],
        );
        side(
            ui,
            &left,
            span(left_start, picture.left() + melt),
            full,
            [left_start <= rect.left(), false],
        );
        let right_end = (picture.right() + reach).min(rect.right());
        side(
            ui,
            &right,
            span(picture.right() - melt, right_end),
            full,
            [false, right_end >= rect.right()],
        );
        side(
            ui,
            &right,
            span(right_end, rect.right()),
            column(1.0 - texel),
            [false, true],
        );
        // The picture in columns: its sides fade in along an S-curve (a
        // straight ramp shows where it starts and ends), its middle opaque.
        let steps = 12;
        let curve = |t: f32| t * t * t * (t * (t * 6.0 - 15.0) + 10.0);
        let mut columns: Vec<(f32, u8)> = (0..=steps)
            .map(|step| {
                let t = step as f32 / steps as f32;
                (melt * t, (curve(t) * 255.0).round() as u8)
            })
            .collect();
        columns.extend(
            columns
                .clone()
                .into_iter()
                .rev()
                .map(|(x, alpha)| (width - x, alpha)),
        );
        let mut mesh = egui::Mesh::with_texture(texture.id());
        for &(x, alpha) in &columns {
            for (y, v) in [(picture.top(), v_top), (picture.bottom(), v_bottom)] {
                mesh.vertices.push(egui::epaint::Vertex {
                    pos: egui::pos2(picture.left() + x, y),
                    uv: egui::pos2(x / width, v),
                    color: Color32::from_white_alpha(alpha),
                });
            }
        }
        for column in 0..columns.len() as u32 - 1 {
            let top = column * 2;
            mesh.add_triangle(top, top + 2, top + 3);
            mesh.add_triangle(top, top + 3, top + 1);
        }
        ui.painter()
            .with_clip_rect(rect)
            .add(egui::Shape::mesh(mesh));
        true
    }

    /// The blurred edge strips of `url`'s banner, once made; starts making
    /// them.
    fn edge_textures(
        &mut self,
        context: &egui::Context,
        url: &str,
        now: f64,
    ) -> Option<[TextureHandle; 2]> {
        if self.banner_edges.url != url {
            self.banner_edges = BannerEdges {
                url: url.to_owned(),
                state: EdgesState::Idle,
            };
        }
        let start = match &self.banner_edges.state {
            EdgesState::Ready(textures) => return Some(textures.clone()),
            EdgesState::Pending(receiver) => match receiver.try_recv() {
                Ok(Some([left, right])) => {
                    let load =
                        |name, image| context.load_texture(name, image, TextureOptions::LINEAR);
                    let textures = [
                        load("vk-fast-banner-left", left),
                        load("vk-fast-banner-right", right),
                    ];
                    self.banner_edges.state = EdgesState::Ready(textures.clone());
                    return Some(textures);
                }
                Ok(None) | Err(mpsc::TryRecvError::Disconnected) => {
                    self.banner_edges.state = EdgesState::Missing(now);
                    false
                }
                Err(mpsc::TryRecvError::Empty) => false,
            },
            EdgesState::Missing(since) => now - since >= 1.0,
            EdgesState::Idle => true,
        };
        if start {
            let (sender, receiver) = mpsc::sync_channel(1);
            let disk = self.disk.clone();
            let url = url.to_owned();
            let repaint = context.clone();
            let spawned = thread::Builder::new()
                .name("vk-banner-edges".into())
                .spawn(move || {
                    let _ = sender.send(stored(&disk, &url).and_then(|bytes| banner_edges(&bytes)));
                    repaint.request_repaint();
                });
            self.banner_edges.state = match spawned {
                Ok(_) => EdgesState::Pending(receiver),
                Err(_) => EdgesState::Missing(now),
            };
        }
        if matches!(self.banner_edges.state, EdgesState::Missing(_)) {
            context.request_repaint_after(Duration::from_secs(1));
        }
        None
    }

    /// The best loaded copy of `url` kept in its proportions for `rect`,
    /// asking for a sharper one when needed.
    fn fill_texture(
        &mut self,
        ui: &egui::Ui,
        url: &str,
        rect: egui::Rect,
    ) -> Option<(TextureHandle, Option<Color32>)> {
        if url.is_empty() || !rect.is_positive() || !near_view(ui, rect) {
            return None;
        }
        self.receive(ui.ctx());
        self.clock = self.clock.wrapping_add(1);
        let pixels = rect.width().max(rect.height()) * ui.ctx().pixels_per_point();
        let edge = if pixels > 1024.0 && rect.height() >= 180.0 {
            HIGH_RES_TEXTURE_SIZE
        } else if pixels > FILL_TEXTURE_SIZE as f32 {
            1024
        } else {
            FILL_TEXTURE_SIZE
        };
        let key = Key {
            url: url.to_owned(),
            edge: edge | KEEP_ASPECT,
        };
        self.request(ui.ctx(), key.clone());
        let clock = self.clock;
        let (texture, color) = self
            .entries
            .iter_mut()
            .filter(|(candidate, entry)| {
                candidate.url == url
                    && candidate.edge & KEEP_ASPECT != 0
                    && matches!(entry.state, State::Ready(..))
            })
            .max_by_key(|(candidate, _)| candidate.edge)
            .and_then(|(_, entry)| {
                entry.touched = clock;
                match &entry.state {
                    State::Ready(texture, color, _) => Some((texture.clone(), *color)),
                    _ => None,
                }
            })?;
        Some((texture, color))
    }

    /// Uses the same thumbnail job as artwork rendering. Its representative
    /// color is already computed by the worker, including on a disk-cache hit.
    pub fn header_color(
        &mut self,
        context: &egui::Context,
        url: Option<&str>,
        size: f32,
    ) -> Option<Color32> {
        self.receive(context);
        self.clock = self.clock.wrapping_add(1);
        let url = url.filter(|url| !url.is_empty())?;
        let key = Key {
            url: url.to_owned(),
            edge: texture_edge(size),
        };
        self.request(context, key.clone());
        let entry = self.entries.get_mut(&key)?;
        entry.touched = self.clock;
        match &entry.state {
            State::Ready(_, color, _) => *color,
            _ => None,
        }
    }

    /// The decoded cover behind `header_color`, for effects drawn from it.
    pub fn ready_image(
        &mut self,
        context: &egui::Context,
        url: Option<&str>,
        size: f32,
    ) -> Option<Arc<ColorImage>> {
        self.receive(context);
        self.clock = self.clock.wrapping_add(1);
        let url = url.filter(|url| !url.is_empty())?;
        let key = Key {
            url: url.to_owned(),
            edge: texture_edge(size),
        };
        if self.kept.as_ref() != Some(&key) {
            // Only one cover keeps its pixels: the previous one lets go.
            if let Some(previous) = self.kept.replace(key.clone())
                && let Some(entry) = self.entries.get_mut(&previous)
                && let State::Ready(_, _, image) = &mut entry.state
            {
                *image = None;
            }
            // Already shown without its pixels: load it again to keep them.
            if self
                .entries
                .get(&key)
                .is_some_and(|entry| matches!(entry.state, State::Ready(_, _, None)))
            {
                self.entries.remove(&key);
            }
        }
        self.request(context, key.clone());
        let entry = self.entries.get_mut(&key)?;
        entry.touched = self.clock;
        match &entry.state {
            State::Ready(_, _, image) => image.clone(),
            _ => None,
        }
    }

    #[cfg(test)]
    pub(crate) fn seed_image_for_test(
        &mut self,
        context: &egui::Context,
        url: &str,
        size: f32,
        image: ColorImage,
    ) {
        let color = representative_color(&image);
        let image = Arc::new(image);
        let texture =
            context.load_texture("synthetic-cover", image.clone(), TextureOptions::LINEAR);
        self.entries.insert(
            Key {
                url: url.to_owned(),
                edge: texture_edge(size),
            },
            Entry {
                state: State::Ready(texture, color, Some(image)),
                touched: self.clock,
            },
        );
    }
}

/// Paints an account button without doing any file or network work. The caller
/// supplies a cached square texture, translated tooltip and click action.
/// Close enough to the view to load ahead of a scroll: within one and a half
/// screens above or below. A section further down (friends' cards on Home)
/// then shows its pictures as it comes into view, not a moment after, and
/// they are read from disk at startup like the ones on screen.
fn fill_uv(image: egui::Vec2, rect: egui::Rect, top_crop: f32) -> egui::Rect {
    if top_crop > 0.0 && image.y <= image.x {
        // Trim the baked-in header of VK's square «Для вас» (-21) cover while
        // keeping the full horizontal width (0..1) so vertical ribs stay the
        // exact same width as the neighboring tall cards.
        let top = top_crop.clamp(0.0, 0.5);
        return egui::Rect::from_min_max(egui::pos2(0.0, top), egui::pos2(1.0, 1.0));
    }
    // The share of the image that keeps the rect's proportions.
    let scale = (rect.width() / image.x).max(rect.height() / image.y);
    let span = egui::vec2(
        (rect.width() / (image.x * scale)).min(1.0),
        (rect.height() / (image.y * scale)).min(1.0),
    );
    let center = egui::vec2(0.5, 0.5);
    let min = egui::pos2(
        (center.x - span.x / 2.0).clamp(0.0, 1.0 - span.x),
        (center.y - span.y / 2.0).clamp(0.0, 1.0 - span.y),
    );
    egui::Rect::from_min_size(min, span)
}

fn near_view(ui: &egui::Ui, rect: egui::Rect) -> bool {
    let clip = ui.clip_rect();
    ui.is_visible()
        && clip
            .expand2(egui::vec2(0.0, clip.height() * 1.5))
            .intersects(rect)
}

pub(crate) fn avatar_button(
    ui: &mut egui::Ui,
    texture: Option<&TextureHandle>,
    initials: &str,
    size: f32,
) -> Response {
    let size = size.clamp(16.0, 128.0);
    let (rect, response) = ui.allocate_exact_size(egui::vec2(size, size), Sense::click());
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), "Account")
    });
    if !ui.is_rect_visible(rect) {
        return response;
    }

    let visuals = ui.style().interact(&response);
    let fill = if response.is_pointer_button_down_on() {
        theme::selected()
    } else {
        visuals.bg_fill
    };
    ui.painter().circle_filled(rect.center(), size * 0.5, fill);
    if let Some(texture) = texture {
        // Decoded images are square; a half-width corner radius produces a
        // circular texture mask rather than an overlay hiding square corners.
        egui::Image::from_texture(texture)
            .corner_radius((size * 0.5).ceil() as u8)
            .show_loading_spinner(false)
            .paint_at(ui, rect);
    } else {
        let initials: String = initials
            .chars()
            .filter(|character| !character.is_control() && !character.is_whitespace())
            .flat_map(char::to_uppercase)
            .take(2)
            .collect();
        if initials.is_empty() {
            paint_account_outline(ui.painter(), rect, visuals.fg_stroke.color);
        } else {
            ui.painter().text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                initials,
                egui::FontId::new(size * 0.36, theme::semibold()),
                visuals.fg_stroke.color,
            );
        }
    }
    let stroke = if response.has_focus() {
        egui::Stroke::new(2.0, theme::accent())
    } else if response.hovered() {
        egui::Stroke::new(1.5, theme::accent())
    } else {
        visuals.bg_stroke
    };
    ui.painter()
        .circle_stroke(rect.center(), (size - stroke.width) * 0.5, stroke);
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

fn paint_account_outline(painter: &egui::Painter, rect: egui::Rect, color: egui::Color32) {
    icons::paint(
        painter,
        rect.shrink(rect.width() * 0.16),
        Icon::Account,
        color,
    );
}

impl Drop for CoverCache {
    fn drop(&mut self) {
        self.canceled.store(true, Ordering::Release);
        self.jobs = None;
        // Active downloads have an eight-second timeout. Detaching avoids
        // blocking window close; cancellation prevents queued work from running.
        self.workers.clear();
    }
}

fn disk_worker(
    jobs: Arc<Mutex<Receiver<Job>>>,
    network: SyncSender<Job>,
    replies: SyncSender<Reply>,
    canceled: Arc<AtomicBool>,
    disk: Arc<DiskCache>,
) {
    loop {
        if canceled.load(Ordering::Acquire) {
            break;
        }
        let job = match jobs.lock() {
            Ok(receiver) => match receiver.recv() {
                Ok(job) => job,
                Err(_) => break,
            },
            Err(_) => break,
        };
        let Some(image) = load_cached(&disk, &job.key.url, job.key.edge) else {
            if network.send(job).is_err() {
                break;
            }
            continue;
        };
        if job.preload {
            continue;
        }
        let color = representative_color(&image);
        let vk_stand_in = crate::downloads::vk_placeholder_image(&image);
        if job.key.edge & KEEP_ASPECT == 0 && job.key.edge >= 1024 {
            crate::diagnostics::event(
                "cover",
                &format!(
                    "{} from disk px={}x{}",
                    kind(job.key.edge),
                    image.size[0],
                    image.size[1]
                ),
            );
        }
        if canceled.load(Ordering::Acquire)
            || replies
                .send(Reply {
                    key: job.key,
                    image: Some(image),
                    color,
                    stand_in: false,
                    vk_stand_in,
                })
                .is_err()
        {
            break;
        }
        job.context.request_repaint();
    }
}

fn worker(
    jobs: Arc<Mutex<Receiver<Job>>>,
    replies: SyncSender<Reply>,
    canceled: Arc<AtomicBool>,
    client: Arc<OnceLock<Option<Client>>>,
    disk: Arc<DiskCache>,
) {
    loop {
        if canceled.load(Ordering::Acquire) {
            break;
        }
        let job = match jobs.lock() {
            Ok(receiver) => match receiver.recv() {
                Ok(job) => job,
                Err(_) => break,
            },
            Err(_) => break,
        };
        if canceled.load(Ordering::Acquire) {
            break;
        }
        let started = std::time::Instant::now();
        let loaded = if let Some(local) = local_cover(&job.key.url, job.key.edge) {
            local
        } else {
            load_cover_traced(&disk, &job.key.url, job.key.edge, || {
                let client = client
                    .get_or_init(|| http_client().ok())
                    .as_ref()
                    .ok_or("no HTTP client")?;
                fetch_traced(
                    client,
                    // A found cover is fetched at about the size it is shown;
                    // the cache still keys it by its own address.
                    &crate::cover_lookup::sized(&job.key.url, job.key.edge),
                    job.key.edge,
                )
            })
        };
        let ms = started.elapsed().as_millis();
        let what = kind(job.key.edge);
        if job.preload {
            // On disk now (or not, if the network failed): nothing to show.
            crate::diagnostics::event(
                "cover",
                &format!(
                    "{what} preloaded for fullscreen: {} ms={ms}",
                    if loaded.is_ok() { "ok" } else { "failed" }
                ),
            );
            continue;
        }
        let (image, stand_in) = match loaded {
            Ok((image, how)) => {
                let [width, height] = image.size;
                let line = match &how {
                    Loaded::Disk => format!("{what} from disk px={width}x{height}"),
                    Loaded::Network { status, bytes } => format!(
                        "{what} network status={status} kib={:.1} px={width}x{height} ms={ms}",
                        *bytes as f64 / 1024.0
                    ),
                    Loaded::StandIn(why) => format!(
                        "{what} network failed ({why}) ms={ms}; showing a smaller kept copy px={width}x{height}"
                    ),
                };
                // Small thumbnails from disk are many and say little.
                if !matches!(how, Loaded::Disk) || job.key.edge >= 1024 {
                    crate::diagnostics::event("cover", &line);
                }
                (Some(image), matches!(how, Loaded::StandIn(_)))
            }
            Err(why) => {
                crate::diagnostics::event("cover", &format!("{what} failed ({why}) ms={ms}"));
                (None, false)
            }
        };
        let color = image.as_ref().and_then(representative_color);
        let vk_stand_in = image
            .as_ref()
            .is_some_and(crate::downloads::vk_placeholder_image);
        if canceled.load(Ordering::Acquire) {
            break;
        }
        if replies
            .send(Reply {
                key: job.key,
                image,
                color,
                stand_in,
                vk_stand_in,
            })
            .is_err()
        {
            break;
        }
        job.context.request_repaint();
    }
}

/// Samples at most 32×32 pixels. Nearby hues are grouped so photograph shading
/// does not lose to a few identical bright pixels; monochrome art stays neutral.
fn representative_color(image: &ColorImage) -> Option<Color32> {
    #[derive(Clone, Copy, Default)]
    struct Bin {
        weight: u32,
        red: u32,
        green: u32,
        blue: u32,
    }
    let [width, height] = image.size;
    if width == 0 || height == 0 || width.checked_mul(height)? > image.pixels.len() {
        return None;
    }
    let mut bins = [Bin::default(); 12];
    let mut visible = 0_u32;
    let mut colored = 0_u32;
    let mut luminance = 0_u64;
    let columns = width.min(32);
    let rows = height.min(32);
    for row in 0..rows {
        for column in 0..columns {
            let x = ((column * 2 + 1) * width / (columns * 2)).min(width - 1);
            let y = ((row * 2 + 1) * height / (rows * 2)).min(height - 1);
            let [red, green, blue, alpha] = image.pixels[y * width + x].to_srgba_unmultiplied();
            if alpha < 128 {
                continue;
            }
            let light = (u32::from(red) * 54 + u32::from(green) * 183 + u32::from(blue) * 19) / 256;
            visible += 1;
            luminance += u64::from(light);
            let high = red.max(green).max(blue);
            let low = red.min(green).min(blue);
            let chroma = high - low;
            if light < 12 || high < 48 || chroma < 24 {
                continue;
            }
            colored += 1;
            let delta = f32::from(chroma);
            let hue = if high == red {
                (f32::from(green) - f32::from(blue)) / delta
            } else if high == green {
                2.0 + (f32::from(blue) - f32::from(red)) / delta
            } else {
                4.0 + (f32::from(red) - f32::from(green)) / delta
            };
            let index = ((hue * 2.0).rem_euclid(12.0).floor() as usize).min(11);
            let weight = u32::from(chroma) + 32;
            let bin = &mut bins[index];
            bin.weight += weight;
            bin.red += u32::from(red) * weight;
            bin.green += u32::from(green) * weight;
            bin.blue += u32::from(blue) * weight;
        }
    }
    if visible == 0 {
        return None;
    }
    if colored < (visible / 50).max(1) {
        return Some(Color32::from_gray((luminance / u64::from(visible)) as u8));
    }
    let mut winner = Bin::default();
    for index in 0..bins.len() {
        let mut combined = Bin::default();
        for neighboring in [(index + 11) % 12, index, (index + 1) % 12] {
            let bin = bins[neighboring];
            combined.weight += bin.weight;
            combined.red += bin.red;
            combined.green += bin.green;
            combined.blue += bin.blue;
        }
        if combined.weight > winner.weight {
            winner = combined;
        }
    }
    Some(Color32::from_rgb(
        (winner.red / winner.weight) as u8,
        (winner.green / winner.weight) as u8,
        (winner.blue / winner.weight) as u8,
    ))
}

fn valid_url(url: &Url) -> bool {
    url.scheme() == "https"
        && url.username().is_empty()
        && url.password().is_none()
        && url.port_or_known_default() == Some(443)
        && url.host_str().is_some_and(|host| {
            host.contains('.')
                && host != "localhost"
                && ![".localhost", ".local", ".internal", ".lan"]
                    .iter()
                    .any(|suffix| host.ends_with(suffix))
                && host.parse::<std::net::IpAddr>().is_err()
        })
}

pub(crate) fn http_client() -> Result<Client, reqwest::Error> {
    Client::builder()
        .timeout(Duration::from_secs(8))
        .connect_timeout(Duration::from_secs(4))
        .redirect(Policy::custom(|attempt| {
            if attempt.previous().len() >= 3 || !valid_url(attempt.url()) {
                attempt.stop()
            } else {
                attempt.follow()
            }
        }))
        .user_agent(concat!("vk-fast/", env!("CARGO_PKG_VERSION")))
        .build()
}

/// Headless diagnostic reports only success; response bytes and URLs are never
/// printed. Uses the exact same bounded download and decoder as the UI.
pub(crate) fn check(value: &str) -> bool {
    http_client().is_ok_and(|client| fetch(&client, value).is_ok())
}

pub(crate) fn fetch(client: &Client, value: &str) -> Result<ColorImage, ()> {
    fetch_sized(client, value, TEXTURE_SIZE)
}

/// A local file's cover, which the scan already copied into the cache: it
/// is read straight from there, not kept a second time. `None` for any
/// other address.
fn local_cover(value: &str, edge: u32) -> Option<Result<(ColorImage, Loaded), String>> {
    let url = Url::parse(value).ok()?;
    if !crate::local_music::cover_allowed(&url) {
        return None;
    }
    let limit = if edge > TEXTURE_SIZE {
        MAX_HIGH_RES_BODY
    } else {
        MAX_BODY
    };
    Some(
        crate::local_music::read_cover(&url, limit)
            .ok_or_else(|| "local cover unreadable".to_owned())
            .and_then(|bytes| {
                decode_sized(&bytes, edge).map_err(|()| "not a picture it can read".to_owned())
            })
            .map(|image| (image, Loaded::Disk)),
    )
}

fn fetch_sized(client: &Client, value: &str, edge: u32) -> Result<ColorImage, ()> {
    fetch_traced(client, value, edge)
        .map(|(image, _)| image)
        .map_err(|_| ())
}

/// A cover from the network at `edge`, with how it came: the HTTP status
/// and size, or why it did not.
fn fetch_traced(client: &Client, value: &str, edge: u32) -> Result<(ColorImage, Loaded), String> {
    let limit = if edge > TEXTURE_SIZE {
        MAX_HIGH_RES_BODY
    } else {
        MAX_BODY
    };
    let (bytes, status) = download_traced(client, value, limit)?;
    let image = decode_sized(&bytes, edge).map_err(|()| "not a picture it can read".to_owned())?;
    Ok((
        image,
        Loaded::Network {
            status,
            bytes: bytes.len(),
        },
    ))
}

/// An image's bytes from a vetted HTTPS image host, at most `limit` long.
fn download(client: &Client, value: &str, limit: u64) -> Result<Vec<u8>, ()> {
    download_traced(client, value, limit)
        .map(|(bytes, _)| bytes)
        .map_err(|_| ())
}

/// The bytes and HTTP status, or why there are none (for the log: never
/// the address).
fn download_traced(client: &Client, value: &str, limit: u64) -> Result<(Vec<u8>, u16), String> {
    if value.len() > 16_384 {
        return Err("address too long".into());
    }
    let url = Url::parse(value).map_err(|_| "bad address".to_owned())?;
    if !valid_url(&url) {
        return Err("address not allowed".into());
    }
    let response = client.get(url).send().map_err(|error| {
        if error.is_timeout() {
            "timed out".to_owned()
        } else if error.is_connect() {
            "could not connect".to_owned()
        } else {
            "network error".to_owned()
        }
    })?;
    let status = response.status().as_u16();
    if !response.status().is_success() {
        return Err(format!("status={status}"));
    }
    if response
        .content_length()
        .is_some_and(|length| length > limit)
    {
        return Err("too large".into());
    }
    let mut bytes = Vec::new();
    response
        .take(limit + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| "connection dropped".to_owned())?;
    if bytes.len() as u64 > limit {
        return Err("too large".into());
    }
    Ok((bytes, status))
}

/// How a cover came, for the log.
enum Loaded {
    Disk,
    Network {
        status: u16,
        bytes: usize,
    },
    /// The network did not give it (why), so a smaller kept copy shows.
    StandIn(String),
}

/// What a cover request is for, by its size: list thumbnails, larger
/// covers, the fullscreen cover, or a picture painted to fill a card.
fn kind(edge: u32) -> &'static str {
    if edge & KEEP_ASPECT != 0 {
        "fill"
    } else if edge <= TEXTURE_SIZE {
        "thumbnail"
    } else if edge < HIGH_RES_TEXTURE_SIZE {
        "large"
    } else {
        "fullscreen"
    }
}

/// The kind of a whole image file: its extension, or none if not an image
/// the app reads.
pub(crate) fn image_extension(bytes: &[u8]) -> Option<&'static str> {
    match image::guess_format(bytes).ok()? {
        ImageFormat::Png => Some("png"),
        ImageFormat::Jpeg => Some("jpg"),
        ImageFormat::WebP => Some("webp"),
        _ => None,
    }
}

/// The picture at `value` as VK serves it, for copying or saving: the
/// original file, or without the network the largest copy kept on disk.
/// Call on a worker thread.
pub(crate) fn original(disk: &DiskCache, value: &str) -> Result<Vec<u8>, ()> {
    // A cover of this computer's own (the local files' playlist cover or a
    // file's copied cover) is its file, never a download.
    if let Ok(url) = Url::parse(value)
        && crate::local_music::cover_allowed(&url)
    {
        return crate::local_music::read_cover(&url, MAX_HIGH_RES_BODY)
            .filter(|bytes| image_extension(bytes).is_some())
            .ok_or(());
    }
    if let Ok(bytes) = http_client()
        .map_err(|_| ())
        .and_then(|client| download(&client, value, MAX_HIGH_RES_BODY))
        && image_extension(&bytes).is_some()
    {
        return Ok(bytes);
    }
    stored(disk, value).ok_or(())
}

/// The largest copy of the picture at `value` kept on disk: the viewer
/// stores what it shows. Call on a worker thread.
pub(crate) fn stored(disk: &DiskCache, value: &str) -> Option<Vec<u8>> {
    [HIGH_RES_TEXTURE_SIZE | KEEP_ASPECT, KEEP_ASPECT | 1024]
        .into_iter()
        .chain(CACHE_SIZES.into_iter().rev())
        .find_map(|edge| {
            disk.load(value, edge)
                .ok()
                .filter(|bytes| image_extension(bytes).is_some())
        })
}

/// A whole image at its own size (bounded like any cover), for the clipboard.
pub(crate) fn decode_full(bytes: &[u8]) -> Result<ColorImage, ()> {
    decode_sized(bytes, HIGH_RES_TEXTURE_SIZE | KEEP_ASPECT)
}

/// A banner's left and right edge strips, each mirrored so the side that
/// meets the picture is the picture's own edge, shrunk to a few columns and
/// blurred. Call on a worker thread.
fn banner_edges(bytes: &[u8]) -> Option<[ColorImage; 2]> {
    let image = decode_sized(bytes, FILL_TEXTURE_SIZE | KEEP_ASPECT).ok()?;
    let [width, height] = image.size;
    let rgba: Vec<u8> = image
        .pixels
        .iter()
        .flat_map(|pixel| pixel.to_srgba_unmultiplied())
        .collect();
    let source = image::RgbaImage::from_raw(width as u32, height as u32, rgba)?;
    let strip = ((width as f32 * EDGE_SHARE).round() as u32).clamp(1, width as u32);
    let [columns, rows] = EDGE_SIZE;
    let edge = |x: u32, seam_right: bool| {
        let piece = image::imageops::crop_imm(&source, x, 0, strip, height as u32).to_image();
        let piece = image::imageops::flip_horizontal(&piece);
        let small = image::imageops::resize(&piece, columns, rows, FilterType::Triangle);
        // Blurred with its border pixels repeated around it: blurring the
        // bare image darkened its rim, as if black lay beyond it.
        let pad = 4;
        let padded = image::RgbaImage::from_fn(columns + 2 * pad, rows + 2 * pad, |x, y| {
            let x = x.saturating_sub(pad).min(columns - 1);
            let y = y.saturating_sub(pad).min(rows - 1);
            *small.get_pixel(x, y)
        });
        let soft = image::imageops::blur(&padded, 1.6);
        let soft = image::imageops::crop_imm(&soft, pad, pad, columns, rows).to_image();
        // Away from the picture each row thins out to its own average, so
        // far out there are no streaks, only the colours top to bottom.
        let mut pixels = Vec::with_capacity((columns * rows) as usize);
        for y in 0..rows {
            let mean = (0..columns).fold([0.0f32; 3], |sum, x| {
                let pixel = soft.get_pixel(x, y).0;
                [0, 1, 2].map(|c| sum[c] + f32::from(pixel[c]) / columns as f32)
            });
            for x in 0..columns {
                let from_seam = if seam_right { columns - 1 - x } else { x };
                let t = 1.0 - from_seam as f32 / (columns - 1) as f32;
                let keep = t * t * (3.0 - 2.0 * t);
                let pixel = soft.get_pixel(x, y).0;
                let [r, g, b] = [0, 1, 2]
                    .map(|c| (mean[c] + (f32::from(pixel[c]) - mean[c]) * keep).round() as u8);
                pixels.push(Color32::from_rgb(r, g, b));
            }
        }
        ColorImage::new([columns as usize, rows as usize], pixels)
    };
    Some([edge(0, true), edge(width as u32 - strip, false)])
}

pub(crate) fn decode(bytes: &[u8]) -> Result<ColorImage, ()> {
    decode_sized(bytes, TEXTURE_SIZE)
}

fn decode_sized(bytes: &[u8], edge: u32) -> Result<ColorImage, ()> {
    let limit = if edge > TEXTURE_SIZE {
        MAX_HIGH_RES_BODY
    } else {
        MAX_BODY
    };
    if bytes.len() as u64 > limit {
        return Err(());
    }
    let mut reader = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|_| ())?;
    if !matches!(
        reader.format(),
        Some(ImageFormat::Png | ImageFormat::Jpeg | ImageFormat::WebP)
    ) {
        return Err(());
    }
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_DIMENSION);
    limits.max_image_height = Some(MAX_DIMENSION);
    limits.max_alloc = Some(MAX_DECODE);
    reader.limits(limits);
    let image = reader.decode().map_err(|_| ())?;
    if image.width() == 0 || image.height() == 0 {
        return Err(());
    }
    let keep_aspect = edge & KEEP_ASPECT != 0;
    let edge = (edge & !KEEP_ASPECT).clamp(1, HIGH_RES_TEXTURE_SIZE);
    let filter = if edge > TEXTURE_SIZE {
        FilterType::Lanczos3
    } else {
        FilterType::Triangle
    };
    if keep_aspect {
        // Fit inside edge × edge, never enlarged.
        let image = if image.width().max(image.height()) > edge {
            image.resize(edge, edge, filter)
        } else {
            image
        }
        .into_rgba8();
        return Ok(ColorImage::from_rgba_unmultiplied(
            [image.width() as usize, image.height() as usize],
            image.as_raw(),
        ));
    }
    let size = image.width().min(image.height()).min(edge);
    let image = image.resize_to_fill(size, size, filter).into_rgba8();
    Ok(ColorImage::from_rgba_unmultiplied(
        [size as usize, size as usize],
        image.as_raw(),
    ))
}

/// Fullscreen covers and large artist banners: only a few 2048px textures
/// stay resident, while 512/1024px card headers stay in the ordinary pool
/// so wide-screen / HiDPI friend cards never evict each other.
fn high_resolution(key: &Key) -> bool {
    key.edge & !KEEP_ASPECT >= HIGH_RES_TEXTURE_SIZE
}

fn texture_edge(size: f32) -> u32 {
    if size <= 64.0 {
        96
    } else if size <= 132.0 {
        160
    } else {
        256
    }
}

/// The cover from disk alone, if it is there.
fn load_cached(disk: &DiskCache, url: &str, edge: u32) -> Option<ColorImage> {
    // A larger existing thumbnail satisfies a smaller view without HTTP.
    // Square thumbnails never stand in for a proportional image.
    let keep_aspect = edge & KEEP_ASPECT != 0;
    if keep_aspect && let Ok(bytes) = disk.load(url, edge) {
        if let Ok(image) = decode_sized(&bytes, edge) {
            return Some(image);
        }
        disk.remove(url, edge);
    }
    for candidate in CACHE_SIZES
        .into_iter()
        .filter(|candidate| !keep_aspect && *candidate >= edge)
    {
        if let Ok(bytes) = disk.load(url, candidate) {
            if let Ok(image) = decode_sized(&bytes, edge) {
                return Some(image);
            }
            disk.remove(url, candidate);
        }
    }
    None
}

#[cfg(test)]
fn load_cover(
    disk: &DiskCache,
    url: &str,
    edge: u32,
    fetcher: impl FnOnce() -> Result<ColorImage, ()>,
) -> Result<ColorImage, ()> {
    load_cover_traced(disk, url, edge, || {
        fetcher()
            .map(|image| {
                (
                    image,
                    Loaded::Network {
                        status: 200,
                        bytes: 0,
                    },
                )
            })
            .map_err(|()| "failed".to_owned())
    })
    .map(|(image, _)| image)
    .map_err(|_| ())
}

fn load_cover_traced(
    disk: &DiskCache,
    url: &str,
    edge: u32,
    fetcher: impl FnOnce() -> Result<(ColorImage, Loaded), String>,
) -> Result<(ColorImage, Loaded), String> {
    if let Some(image) = load_cached(disk, url, edge) {
        return Ok((image, Loaded::Disk));
    }
    let keep_aspect = edge & KEEP_ASPECT != 0;
    match fetcher() {
        Ok((image, how)) => {
            if let Ok(bytes) = jpeg(&image) {
                let _ = disk.save(url, edge, &bytes);
            }
            Ok((image, how))
        }
        Err(why) => {
            // A cached small cover remains useful when a bigger view is opened
            // offline or a CDN temporarily rejects its signed URL.
            for candidate in CACHE_SIZES
                .into_iter()
                .rev()
                .filter(|candidate| !keep_aspect && *candidate < edge)
            {
                if let Ok(bytes) = disk.load(url, candidate)
                    && let Ok(image) = decode_sized(&bytes, edge)
                {
                    return Ok((image, Loaded::StandIn(why)));
                }
            }
            Err(why)
        }
    }
}

fn jpeg(image: &ColorImage) -> Result<Vec<u8>, ()> {
    let [width, height] = image.size;
    if width == 0
        || height == 0
        || width > HIGH_RES_TEXTURE_SIZE as usize
        || height > HIGH_RES_TEXTURE_SIZE as usize
        || image.pixels.len() != width * height
    {
        return Err(());
    }
    let mut rgb = Vec::with_capacity(width * height * 3);
    for pixel in &image.pixels {
        let [r, g, b, alpha] = pixel.to_srgba_unmultiplied();
        let alpha = u32::from(alpha);
        for (channel, background) in [(r, 23_u32), (g, 27_u32), (b, 33_u32)] {
            rgb.push(((u32::from(channel) * alpha + background * (255 - alpha)) / 255) as u8);
        }
    }
    let mut bytes = Vec::new();
    let quality = if width > TEXTURE_SIZE as usize || height > TEXTURE_SIZE as usize {
        90
    } else {
        68
    };
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut bytes, quality)
        .encode(
            &rgb,
            width as u32,
            height as u32,
            image::ExtendedColorType::Rgb8,
        )
        .map_err(|_| ())?;
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn artwork_palette_recognizes_dominant_hues_and_ignores_bright_outliers() {
        for color in [
            Color32::from_rgb(220, 30, 30),
            Color32::from_rgb(30, 220, 30),
            Color32::from_rgb(0, 0, 255),
            Color32::from_rgb(255, 255, 0),
        ] {
            let mut pixels = vec![color; 32 * 32];
            for pixel in pixels.iter_mut().take(80) {
                *pixel = Color32::WHITE;
            }
            for pixel in pixels.iter_mut().skip(80).take(8) {
                *pixel = Color32::from_rgb(220, 30, 220);
            }
            let actual = representative_color(&ColorImage::new([32, 32], pixels)).unwrap();
            assert!(
                actual.r().abs_diff(color.r()) <= 3
                    && actual.g().abs_diff(color.g()) <= 3
                    && actual.b().abs_diff(color.b()) <= 3
            );
        }
    }

    #[test]
    fn monochrome_art_stays_neutral_and_transparent_images_have_no_color() {
        let mut image = ColorImage::new([32, 32], vec![Color32::from_gray(150); 32 * 32]);
        image.pixels[0] = Color32::from_rgb(240, 20, 20);
        let gray = representative_color(&image).unwrap();
        assert_eq!(gray.r(), gray.g());
        assert_eq!(gray.g(), gray.b());
        assert!((148..=150).contains(&gray.r()));
        assert_eq!(
            representative_color(&ColorImage::new([1, 1], vec![Color32::TRANSPARENT])),
            None
        );
        assert_eq!(
            representative_color(&ColorImage::new(
                [1, 1],
                vec![Color32::from_rgb(10, 90, 180)]
            )),
            Some(Color32::from_rgb(10, 90, 180))
        );
    }

    #[test]
    fn a_failed_cover_is_asked_for_again_only_after_a_while() {
        let context = egui::Context::default();
        let mut cache = CoverCache::new();
        // Not a valid cover address: no job, no network, just a failure.
        let key = Key {
            url: "ftp://images.example.test/cover.jpg".into(),
            edge: HIGH_RES_TEXTURE_SIZE,
        };
        cache.request(&context, key.clone());
        let failed_at = |cache: &CoverCache| match cache.entries[&key].state {
            State::Failed(at) => at,
            _ => panic!("failed"),
        };
        let first = failed_at(&cache);
        cache.request(&context, key.clone());
        assert_eq!(failed_at(&cache), first, "not again at once");
        let long_ago = std::time::Instant::now() - FAILED_RETRY - Duration::from_secs(1);
        cache.entries.get_mut(&key).unwrap().state = State::Failed(long_ago);
        cache.request(&context, key.clone());
        assert!(failed_at(&cache) > long_ago, "asked again");
    }

    #[test]
    fn a_preload_asks_for_the_fullscreen_size_without_a_texture() {
        let context = egui::Context::default();
        let mut cache = CoverCache::new();
        let (jobs, asked) = mpsc::sync_channel(4);
        cache.jobs = Some(jobs);
        cache.preload(&context, "https://images.example.test/cover.jpg");
        let job = asked.try_recv().expect("sent to the loaders");
        assert!(job.preload);
        assert_eq!(job.key.edge, HIGH_RES_TEXTURE_SIZE);
        assert!(cache.entries.is_empty(), "no texture, nothing shown");
        assert_eq!(cache.pending, 0, "takes no place among shown covers");
        cache.preload(&context, "file:///private/cover.jpg");
        assert!(asked.try_recv().is_err(), "only public HTTPS");
    }

    #[test]
    fn a_smaller_stand_in_stays_on_screen_and_the_large_cover_is_asked_for_again() {
        let context = egui::Context::default();
        let mut cache = CoverCache::new();
        // This test's own queues in place of the loaders.
        let (jobs, asked) = mpsc::sync_channel(4);
        let (answer, replies) = mpsc::sync_channel(4);
        cache.jobs = Some(jobs);
        cache.replies = replies;
        let key = Key {
            url: "https://images.example.test/large.jpg".into(),
            edge: HIGH_RES_TEXTURE_SIZE,
        };
        let texture_edge = |cache: &CoverCache| match &cache.entries[&key].state {
            State::Ready(texture, ..) => texture.size()[0],
            _ => panic!("shown"),
        };
        let reply = |size: usize, stand_in: bool| Reply {
            key: key.clone(),
            image: Some(ColorImage::filled([size, size], Color32::RED)),
            color: None,
            stand_in,
            vk_stand_in: false,
        };
        cache.request(&context, key.clone());
        assert!(asked.try_recv().is_ok());
        // The network failed: a kept 512-pixel copy stands in.
        answer.send(reply(512, true)).unwrap();
        cache.receive(&context);
        assert_eq!(texture_edge(&cache), 512);
        cache.request(&context, key.clone());
        assert!(asked.try_recv().is_err(), "not again at once");
        // A while later it is asked for again, the stand-in still shown.
        let long_ago = std::time::Instant::now() - FAILED_RETRY - Duration::from_secs(1);
        cache.stand_ins.insert(key.clone(), Some(long_ago));
        cache.request(&context, key.clone());
        assert!(asked.try_recv().is_ok(), "asked again");
        assert_eq!(texture_edge(&cache), 512);
        // Still failing: the stand-in stays, for another while.
        answer.send(reply(512, true)).unwrap();
        cache.receive(&context);
        assert_eq!(texture_edge(&cache), 512);
        assert!(matches!(cache.stand_ins.get(&key), Some(Some(at)) if *at > long_ago));
        // Then the large cover comes and replaces it for good.
        cache.stand_ins.insert(key.clone(), Some(long_ago));
        cache.request(&context, key.clone());
        assert!(asked.try_recv().is_ok());
        answer.send(reply(2048, false)).unwrap();
        cache.receive(&context);
        assert_eq!(texture_edge(&cache), 2048);
        assert!(!cache.stand_ins.contains_key(&key));
        cache.request(&context, key.clone());
        assert!(
            asked.try_recv().is_err(),
            "a real cover is not asked for again"
        );
    }

    #[test]
    fn header_color_reuses_the_same_ready_thumbnail_without_new_jobs() {
        let context = egui::Context::default();
        let mut cache = CoverCache::new();
        let url = "https://images.example.test/synthetic.jpg";
        let color = Color32::from_rgb(180, 50, 35);
        cache.seed_image_for_test(
            &context,
            url,
            180.0,
            ColorImage::new([32, 32], vec![color; 32 * 32]),
        );
        assert_eq!(cache.header_color(&context, Some(url), 180.0), Some(color));
        let mut output = context.run_ui(egui::RawInput::default(), |ui| {
            cache.show(ui, Some(url), 180.0);
        });
        output.textures_delta.clear();
        assert_eq!(cache.entries.len(), 1);
        assert_eq!(cache.pending, 0);
    }

    #[test]
    fn rebind_reuses_pixels_and_palette_and_receives_pending_covers_in_the_new_context() {
        let old_context = egui::Context::default();
        let new_context = egui::Context::default();
        let mut cache = CoverCache::new();
        let late_job = cache.repaint_target.with_context(&old_context);
        old_context.request_repaint();
        let notifications = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let observed = notifications.clone();
        new_context.set_request_repaint_callback(move |_| {
            observed.fetch_add(1, Ordering::Relaxed);
        });
        let url = "https://images.example.test/resident.jpg";
        let color = Color32::from_rgb(120, 60, 35);
        cache.seed_image_for_test(
            &old_context,
            url,
            180.0,
            ColorImage::filled([32, 32], color),
        );
        let resident = Key {
            url: url.into(),
            edge: texture_edge(180.0),
        };
        let (old_id, pixels) = match &cache.entries[&resident].state {
            State::Ready(texture, _, Some(pixels)) => (texture.id(), Arc::downgrade(pixels)),
            _ => unreachable!(),
        };
        // Mimic a reply completing while the old native renderer is retiring.
        let pending = Key {
            url: "https://images.example.test/pending.jpg".into(),
            edge: 96,
        };
        cache.entries.insert(
            pending.clone(),
            Entry {
                state: State::Pending,
                touched: 0,
            },
        );
        cache.pending = 1;
        let (sender, replies) = mpsc::sync_channel(1);
        cache.replies = replies;
        sender
            .send(Reply {
                key: pending.clone(),
                image: Some(ColorImage::filled([96, 96], Color32::BLUE)),
                color: Some(Color32::BLUE),
                stand_in: false,
                vk_stand_in: false,
            })
            .unwrap();
        cache.rebind_context(&new_context);
        late_job.request_repaint();
        assert_eq!(notifications.load(Ordering::Relaxed), 1);
        assert!(old_context.tex_manager().read().meta(old_id).is_none());
        let State::Ready(texture, palette, Some(rebound_pixels)) = &cache.entries[&resident].state
        else {
            panic!("Resident cover disappeared")
        };
        assert_eq!(*palette, Some(color));
        assert!(Arc::ptr_eq(&pixels.upgrade().unwrap(), rebound_pixels));
        assert!(
            new_context
                .tex_manager()
                .read()
                .meta(texture.id())
                .is_some()
        );
        // Arrived after the switch: uploaded, its pixels not kept.
        assert!(matches!(
            cache.entries[&pending].state,
            State::Ready(_, _, None)
        ));
        assert_eq!(cache.pending, 0);
        assert!(!cache.canceled.load(Ordering::Acquire));
        assert!(
            cache.jobs.is_none() && cache.workers.is_empty(),
            "No fetch/disk worker is needed to rebind ready pixels"
        );
        let mut uploaded = new_context.tex_manager().write().take_delta();
        assert!(uploaded.set.get(&texture.id()).is_some_and(|images| matches!(&images[0].image,egui::ImageData::Color(image) if Arc::ptr_eq(image,rebound_pixels))));
        uploaded.clear();
        old_context.tex_manager().write().take_delta().clear();
        drop(cache);
        new_context.tex_manager().write().take_delta().clear();
    }

    #[test]
    fn only_the_cover_an_effect_reads_keeps_its_pixels_in_memory() {
        let context = egui::Context::default();
        let mut cache = CoverCache::new();
        let (sender, replies) = mpsc::sync_channel(4);
        cache.replies = replies;
        let deliver = |cache: &mut CoverCache, url: &str, edge: u32| {
            let key = Key {
                url: url.into(),
                edge,
            };
            cache.entries.insert(
                key.clone(),
                Entry {
                    state: State::Pending,
                    touched: 0,
                },
            );
            cache.pending += 1;
            sender
                .send(Reply {
                    key: key.clone(),
                    image: Some(ColorImage::filled([8, 8], Color32::RED)),
                    color: Some(Color32::RED),
                    stand_in: false,
                    vk_stand_in: false,
                })
                .unwrap();
            cache.receive(&context);
            key
        };
        // A list cover is only a texture once uploaded.
        let listed = deliver(&mut cache, "https://images.example.test/list.jpg", 96);
        assert!(matches!(
            cache.entries[&listed].state,
            State::Ready(_, _, None)
        ));

        // The backdrop's cover keeps its pixels, and it alone.
        let first = "https://images.example.test/first.jpg";
        let edge = texture_edge(512.0);
        assert!(cache.ready_image(&context, Some(first), 512.0).is_none());
        cache.entries.remove(&Key {
            url: first.into(),
            edge,
        });
        cache.pending = 0;
        let first_key = deliver(&mut cache, first, edge);
        assert!(cache.ready_image(&context, Some(first), 512.0).is_some());
        let second = "https://images.example.test/second.jpg";
        let _ = cache.ready_image(&context, Some(second), 512.0);
        assert!(
            matches!(cache.entries[&first_key].state, State::Ready(_, _, None)),
            "the previous cover lets its pixels go"
        );

        // A new window drops covers without pixels; they load again later.
        let new_context = egui::Context::default();
        cache.rebind_context(&new_context);
        assert!(!cache.entries.contains_key(&listed));
        assert!(!cache.entries.contains_key(&first_key));
        context.tex_manager().write().take_delta().clear();
        new_context.tex_manager().write().take_delta().clear();
    }

    #[test]
    fn avatar_masks_the_texture_and_keeps_button_clicks() {
        fn circular_texture(shape: &egui::Shape, texture: egui::TextureId) -> bool {
            match shape {
                egui::Shape::Rect(rect) => {
                    rect.brush
                        .as_ref()
                        .is_some_and(|brush| brush.fill_texture_id == texture)
                        && rect.corner_radius == egui::CornerRadius::same(19)
                        && rect.rect.size() == egui::vec2(38.0, 38.0)
                }
                egui::Shape::Vec(shapes) => {
                    shapes.iter().any(|shape| circular_texture(shape, texture))
                }
                _ => false,
            }
        }
        let context = egui::Context::default();
        theme::install(&context);
        let texture = context.load_texture(
            "synthetic-avatar",
            ColorImage::filled([2, 2], egui::Color32::WHITE),
            TextureOptions::LINEAR,
        );
        let texture_id = texture.id();
        let mut target = egui::Pos2::ZERO;
        let mut clicked = false;
        for frame in 0..4 {
            let mut events = Vec::new();
            if frame >= 2 {
                events.push(egui::Event::PointerMoved(target));
                events.push(egui::Event::PointerButton {
                    pos: target,
                    button: egui::PointerButton::Primary,
                    pressed: frame == 2,
                    modifiers: egui::Modifiers::NONE,
                });
            }
            let mut output = context.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(200.0, 100.0),
                    )),
                    time: Some(f64::from(frame) * 0.1),
                    events,
                    ..Default::default()
                },
                |ui| {
                    let response = avatar_button(ui, Some(&texture), "AB", 38.0);
                    target = response.rect.center();
                    clicked |= response.clicked();
                },
            );
            output.textures_delta.clear();
            assert!(
                output
                    .shapes
                    .iter()
                    .any(|shape| circular_texture(&shape.shape, texture_id))
            );
        }
        assert!(clicked);
    }

    #[test]
    fn cover_requests_allow_only_public_https_without_credentials() {
        for value in [
            "http://example.com/a.jpg",
            "file:///tmp/a.jpg",
            "https://localhost/a.jpg",
            "https://127.0.0.1/a.jpg",
            "https://[::1]/a.jpg",
            "https://album.local/a.jpg",
            "https://user:secret@example.com/a.jpg",
            "https://example.com:8443/a.jpg",
        ] {
            assert!(
                !Url::parse(value).is_ok_and(|url| valid_url(&url)),
                "{value}"
            );
        }
        assert!(valid_url(
            &Url::parse("https://sun9-1.userapi.com/a.jpg?signature=synthetic").unwrap()
        ));
    }

    #[test]
    fn decodes_small_art_but_rejects_invalid_and_oversized_input() {
        let image = image::RgbaImage::from_pixel(2, 1, image::Rgba([20, 40, 80, 255]));
        let mut bytes = Cursor::new(Vec::new());
        image::DynamicImage::ImageRgba8(image)
            .write_to(&mut bytes, ImageFormat::Png)
            .unwrap();
        let decoded = decode(bytes.get_ref()).unwrap();
        assert_eq!(decoded.size, [1, 1]);
        assert_eq!(decoded.pixels[0], egui::Color32::from_rgb(20, 40, 80));
        assert!(decode(b"<html>not an image</html>").is_err());
        assert!(decode(&vec![0; MAX_BODY as usize + 1]).is_err());
        let oversized = image::RgbaImage::new(MAX_DIMENSION + 1, 1);
        let mut bytes = Cursor::new(Vec::new());
        image::DynamicImage::ImageRgba8(oversized)
            .write_to(&mut bytes, ImageFormat::Png)
            .unwrap();
        assert!(decode(bytes.get_ref()).is_err());
    }

    #[test]
    fn wide_banners_keep_their_proportions_and_fit_the_edge() {
        let banner = image::RgbaImage::from_pixel(3000, 800, image::Rgba([90, 90, 90, 255]));
        let mut bytes = Cursor::new(Vec::new());
        image::DynamicImage::ImageRgba8(banner)
            .write_to(&mut bytes, ImageFormat::Png)
            .unwrap();
        let wide = decode_sized(bytes.get_ref(), 1024 | KEEP_ASPECT).unwrap();
        assert_eq!(wide.size, [1024, 273]);
        let square = decode_sized(bytes.get_ref(), 1024).unwrap();
        assert_eq!(square.size, [800, 800], "covers stay square crops");
    }

    #[test]
    fn a_banners_edges_are_mirrored_so_they_continue_its_own_sides() {
        // Red at the very left of the picture, green at the very right,
        // blue everywhere else.
        let mut banner = image::RgbaImage::from_pixel(1440, 720, image::Rgba([20, 40, 220, 255]));
        for (x, _, pixel) in banner.enumerate_pixels_mut() {
            if x < 40 {
                *pixel = image::Rgba([230, 30, 30, 255]);
            } else if x >= 1400 {
                *pixel = image::Rgba([30, 230, 30, 255]);
            }
        }
        let mut bytes = Cursor::new(Vec::new());
        image::DynamicImage::ImageRgba8(banner)
            .write_to(&mut bytes, ImageFormat::Png)
            .unwrap();
        let [left, right] = banner_edges(bytes.get_ref()).unwrap();
        let size = [EDGE_SIZE[0] as usize, EDGE_SIZE[1] as usize];
        assert_eq!((left.size, right.size), (size, size));
        let at = |image: &ColorImage, x: usize| image.pixels[size[0] * (size[1] / 2) + x];
        let last = size[0] - 1;
        // The left strip meets the picture with its right side.
        assert!(at(&left, last).r() > at(&left, 0).r());
        assert!(at(&left, last).r() > at(&left, last).b());
        // The right strip meets the picture with its left side.
        assert!(at(&right, 0).g() > at(&right, last).g());
        assert!(at(&right, 0).g() > at(&right, 0).b());
        // No dark rim at the top or bottom.
        let top = right.pixels[size[0] / 2];
        let bottom = right.pixels[size[0] * (size[1] - 1) + size[0] / 2];
        let middle = at(&right, size[0] / 2);
        assert!(top.b().abs_diff(middle.b()) <= 2 && bottom.b().abs_diff(middle.b()) <= 2);
    }

    struct CacheFixture(std::path::PathBuf);

    impl CacheFixture {
        fn new() -> Self {
            let mut random = [0_u8; 12];
            getrandom::fill(&mut random).unwrap();
            let suffix: String = random.iter().map(|byte| format!("{byte:02x}")).collect();
            let path = std::env::temp_dir().join(format!("vk-fast-cover-loader-{suffix}"));
            std::fs::create_dir(&path).unwrap();
            Self(path)
        }

        fn disk(&self) -> DiskCache {
            DiskCache::at(Some(self.0.join("covers")), 128 * 1024 * 1024)
        }
    }

    impl Drop for CacheFixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn small_track_covers_use_96_pixels_and_compact_jpeg_files() {
        let source = image::RgbImage::from_fn(900, 700, |x, y| {
            image::Rgb([
                (x * 3 % 256) as u8,
                (y * 5 % 256) as u8,
                ((x + y) % 256) as u8,
            ])
        });
        let mut bytes = Cursor::new(Vec::new());
        image::DynamicImage::ImageRgb8(source)
            .write_to(&mut bytes, ImageFormat::Png)
            .unwrap();
        for (size, expected) in [(40.0, 96), (64.0, 96), (112.0, 160), (180.0, 256)] {
            let edge = texture_edge(size);
            assert_eq!(edge, expected);
            let image = decode_sized(bytes.get_ref(), edge).unwrap();
            assert_eq!(image.size, [edge as usize; 2]);
            let compressed = jpeg(&image).unwrap();
            assert_eq!(image::guess_format(&compressed).unwrap(), ImageFormat::Jpeg);
            assert!(compressed.len() < 32 * 1024);
            if edge == 96 {
                assert!(compressed.len() < 8 * 1024);
            }
        }
    }

    #[test]
    fn fullscreen_cover_fetches_original_instead_of_enlarging_a_cached_thumbnail() {
        let fixture = CacheFixture::new();
        let disk = fixture.disk();
        let url = "https://images.example.test/fullscreen.jpg";
        disk.save(
            url,
            256,
            &jpeg(&ColorImage::filled([256, 256], Color32::RED)).unwrap(),
        )
        .unwrap();
        let source = image::RgbImage::from_fn(2400, 2400, |x, y| {
            image::Rgb([(x / 6 % 256) as u8, (y / 6 % 256) as u8, 140])
        });
        let mut bytes = Cursor::new(Vec::new());
        image::DynamicImage::ImageRgb8(source)
            .write_to(&mut bytes, ImageFormat::Png)
            .unwrap();
        let mut fetched = false;
        let image = load_cover(&disk, url, 2048, || {
            fetched = true;
            decode_sized(bytes.get_ref(), 2048)
        })
        .unwrap();
        assert!(fetched);
        assert_eq!(image.size, [2048, 2048]);
        let restarted = fixture.disk();
        assert_eq!(
            load_cover(&restarted, url, 2048, || panic!(
                "high-resolution disk hit must avoid HTTP"
            ))
            .unwrap()
            .size,
            [2048, 2048]
        );
        assert_eq!(
            load_cover(&restarted, url, 512, || panic!(
                "larger cached art must satisfy this view"
            ))
            .unwrap()
            .size,
            [512, 512]
        );
        let offline = "https://images.example.test/offline-fullscreen.jpg";
        restarted
            .save(
                offline,
                512,
                &jpeg(&ColorImage::filled([512, 512], Color32::BLUE)).unwrap(),
            )
            .unwrap();
        assert_eq!(
            load_cover(&restarted, offline, 2048, || Err(()))
                .unwrap()
                .size,
            [512, 512]
        );
        assert!(restarted.load(offline, 2048).is_err());
    }

    #[test]
    fn full_resolution_art_keeps_a_resident_track_thumbnail_while_its_original_loads() {
        let context = egui::Context::default();
        let mut cache = CoverCache::new();
        let thumbnail = "https://images.example.test/track-small.jpg";
        cache.seed_image_for_test(
            &context,
            thumbnail,
            40.0,
            ColorImage::filled([96, 96], Color32::BLUE),
        );
        let mut output = context.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(600.0, 600.0),
                )),
                ..Default::default()
            },
            |ui| {
                cache.show_high_resolution(
                    ui,
                    Some("https://images.example.test/track-original.jpg"),
                    Some(thumbnail),
                    400.0,
                    14,
                );
            },
        );
        output.textures_delta.clear();
        assert!(
            output.shapes.iter().any(
                |shape| matches!(&shape.shape, egui::Shape::Rect(rect) if rect.brush.is_some())
            )
        );
        assert!(cache.entries.contains_key(&Key {
            url: "https://images.example.test/track-original.jpg".into(),
            edge: 1024
        }));
    }

    #[test]
    fn fullscreen_textures_have_a_separate_memory_limit_and_preserve_small_covers() {
        let ctx = egui::Context::default();
        let mut cache = CoverCache::new();
        let small = "https://images.example.test/small-resident.jpg";
        cache.seed_image_for_test(&ctx, small, 40.0, ColorImage::filled([2, 2], Color32::BLUE));
        let (sender, replies) = mpsc::sync_channel(MAX_PENDING);
        cache.replies = replies;
        let keys: Vec<_> = (0..MAX_HIGH_RES_TEXTURES + 2)
            .map(|index| Key {
                url: format!("https://images.example.test/large-{index}.jpg"),
                edge: HIGH_RES_TEXTURE_SIZE,
            })
            .collect();
        for (index, key) in keys.iter().enumerate() {
            cache.entries.insert(
                key.clone(),
                Entry {
                    state: State::Pending,
                    touched: index as u64,
                },
            );
            sender
                .send(Reply {
                    key: key.clone(),
                    image: Some(ColorImage::filled([2, 2], Color32::RED)),
                    color: None,
                    stand_in: false,
                    vk_stand_in: false,
                })
                .unwrap();
            cache.receive(&ctx);
            assert!(
                cache
                    .entries
                    .iter()
                    .filter(|(key, entry)| key.edge > TEXTURE_SIZE
                        && matches!(entry.state, State::Ready(..)))
                    .count()
                    <= MAX_HIGH_RES_TEXTURES
            );
        }
        assert!(!cache.entries.contains_key(&keys[0]));
        assert!(!cache.entries.contains_key(&keys[1]));
        assert!(keys[2..].iter().all(|key| cache.entries.contains_key(key)));
        assert!(cache.entries.contains_key(&Key {
            url: small.into(),
            edge: 96
        }));
    }

    #[test]
    fn covers_just_below_the_view_load_ahead_but_far_ones_wait() {
        let ctx = egui::Context::default();
        let mut cache = CoverCache::new();
        let near = "https://images.example.test/near.jpg";
        let far = "https://images.example.test/far.jpg";
        let picture = "https://images.example.test/picture.jpg";
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(400.0, 300.0),
                )),
                ..Default::default()
            },
            |ui| {
                // One screen below the view, and four.
                ui.allocate_exact_size(egui::vec2(10.0, 600.0), Sense::hover());
                cache.show(ui, Some(near), 48.0);
                let below =
                    egui::Rect::from_min_size(egui::pos2(0.0, 500.0), egui::vec2(200.0, 80.0));
                assert!(!cache.paint_fill(ui, picture, below, 12));
                ui.allocate_exact_size(egui::vec2(10.0, 900.0), Sense::hover());
                cache.show(ui, Some(far), 48.0);
            },
        );
        output.textures_delta.clear();
        let asked = |url: &str| cache.entries.keys().any(|key| key.url == url);
        assert!(asked(near) && asked(picture));
        assert!(!asked(far));
        // Nothing off screen is painted.
        assert!(
            !output
                .shapes
                .iter()
                .any(|shape| shape.shape.visual_bounding_rect().top() > 300.0)
        );
    }

    #[test]
    fn a_stored_cover_is_found_on_disk_without_the_network() {
        let fixture = CacheFixture::new();
        let disk = fixture.disk();
        let url = "https://images.example.test/card.jpg";
        let edge = 512 | KEEP_ASPECT;
        assert!(load_cached(&disk, url, edge).is_none());
        let image = ColorImage::filled([8, 4], Color32::RED);
        load_cover(&disk, url, edge, || Ok(image)).unwrap();
        // What the disk stage answers on the next start, network or not.
        let stored = load_cached(&disk, url, edge).unwrap();
        assert_eq!(stored.size, [8, 4]);
        // A proportional picture never stands in for a square cover.
        assert!(load_cached(&disk, url, 96).is_none());
    }

    #[test]
    fn card_pictures_painted_to_fill_stay_resident_side_by_side() {
        // Friends' cards: more filled pictures than the high resolution
        // limit, all on screen together, none evicts another.
        let ctx = egui::Context::default();
        let mut cache = CoverCache::new();
        let (sender, replies) = mpsc::sync_channel(MAX_PENDING);
        cache.replies = replies;
        let keys: Vec<_> = (0..MAX_HIGH_RES_TEXTURES + 4)
            .map(|index| Key {
                url: format!("https://images.example.test/card-{index}.jpg"),
                edge: if index % 2 == 0 {
                    FILL_TEXTURE_SIZE | KEEP_ASPECT
                } else {
                    1024 | KEEP_ASPECT
                },
            })
            .collect();
        for (index, key) in keys.iter().enumerate() {
            cache.entries.insert(
                key.clone(),
                Entry {
                    state: State::Pending,
                    touched: index as u64,
                },
            );
            sender
                .send(Reply {
                    key: key.clone(),
                    image: Some(ColorImage::filled([4, 2], Color32::RED)),
                    color: None,
                    stand_in: false,
                    vk_stand_in: false,
                })
                .unwrap();
            cache.receive(&ctx);
        }
        assert!(keys.iter().all(|key| matches!(
            cache.entries.get(key).map(|entry| &entry.state),
            Some(State::Ready(..))
        )));
        // A 2048px banner still counts as high resolution.
        assert!(high_resolution(&Key {
            url: String::new(),
            edge: HIGH_RES_TEXTURE_SIZE | KEEP_ASPECT,
        }));
    }

    #[test]
    fn restarting_art_cache_loads_the_thumbnail_without_any_network_request() {
        let fixture = CacheFixture::new();
        let url = "https://images.example.test/cover.jpg?signature=synthetic";
        let image = ColorImage::filled([96, 96], egui::Color32::from_rgb(32, 60, 90));
        let first = load_cover(&fixture.disk(), url, 96, || Ok(image)).unwrap();
        assert_eq!(first.size, [96, 96]);
        let second = load_cover(&fixture.disk(), url, 96, || {
            panic!("disk hit must not access HTTP")
        })
        .unwrap();
        assert_eq!(second.size, [96, 96]);
        let [r, g, b, _] = second.pixels[0].to_array();
        assert!((i16::from(r) - 32).abs() <= 4);
        assert!((i16::from(g) - 60).abs() <= 4);
        assert!((i16::from(b) - 90).abs() <= 4);
    }

    #[test]
    fn bigger_cached_art_satisfies_small_views_and_small_art_survives_offline() {
        let fixture = CacheFixture::new();
        let disk = fixture.disk();
        let large_url = "https://images.example.test/large.jpg";
        let small_url = "https://images.example.test/small.jpg";
        disk.save(
            large_url,
            256,
            &jpeg(&ColorImage::filled([256, 256], egui::Color32::RED)).unwrap(),
        )
        .unwrap();
        disk.save(
            small_url,
            96,
            &jpeg(&ColorImage::filled([96, 96], egui::Color32::BLUE)).unwrap(),
        )
        .unwrap();
        assert_eq!(
            load_cover(&disk, large_url, 96, || panic!(
                "larger cached art must avoid HTTP"
            ))
            .unwrap()
            .size,
            [96, 96]
        );
        assert_eq!(
            load_cover(&disk, small_url, 256, || Err(())).unwrap().size,
            [96, 96]
        );
        assert!(disk.load(small_url, 96).is_ok());
    }

    #[test]
    fn corrupted_thumbnail_is_replaced_after_a_successful_download() {
        let fixture = CacheFixture::new();
        let disk = fixture.disk();
        let url = "https://images.example.test/corrupted.jpg";
        disk.save(url, 96, b"not an image").unwrap();
        let image = load_cover(&disk, url, 96, || {
            Ok(ColorImage::filled([96, 96], egui::Color32::GREEN))
        })
        .unwrap();
        assert_eq!(image.size, [96, 96]);
        assert!(decode_sized(&disk.load(url, 96).unwrap(), 96).is_ok());
    }

    #[test]
    fn top_crop_on_square_cover_keeps_full_width_and_leaves_tall_covers_untouched() {
        let card = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(196.0, 238.0));
        let square = fill_uv(egui::vec2(594.0, 594.0), card, 0.34);
        assert_eq!(square.min.x, 0.0);
        assert_eq!(square.max.x, 1.0);
        assert!((square.min.y - 0.34).abs() < 1e-6);
        assert_eq!(square.max.y, 1.0);

        let tall = fill_uv(egui::vec2(792.0, 960.0), card, 0.34);
        assert_eq!(tall.min.y, 0.0);
        assert_eq!(tall.max.y, 1.0);
    }
}
