//! Visible artwork uses small, persistent thumbnails and bounded background
//! jobs. Disk reads, image decoding and HTTP never run in the UI thread.

use std::{
    collections::HashMap,
    io::{Cursor, Read},
    sync::{
        Arc, Condvar, Mutex, MutexGuard, OnceLock, PoisonError,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc::{self, Receiver, SyncSender},
    },
    thread::{self, JoinHandle},
    time::Duration,
};

use eframe::egui::{self, Color32, ColorImage, Response, Sense, TextureHandle, TextureOptions};
use image::{ImageFormat, ImageReader, Limits, imageops::FilterType};
use reqwest::{Url, blocking::Client, redirect::Policy};

use crate::{
    covers::cover_cache::DiskCache,
    covers::glass,
    ui::icons::{self, Icon},
    ui::repaint_target::RepaintTarget,
    ui::theme,
};

const WORKERS: usize = 3;
/// Threads that only look on disk: a stored cover never waits behind a
/// download, so what was seen before shows at once on the next start.
const DISK_WORKERS: usize = 2;
const MAX_PENDING: usize = 48;
/// Covers loading ahead of a scroll stop here, so the ones on screen always
/// find room beside them.
const MAX_PENDING_AHEAD: usize = MAX_PENDING / 2;
/// A waiting job nobody asked for in this many drawn frames may give way.
const FORGOTTEN_FRAMES: u64 = 4;
/// Every so many jobs, one that must not be lost (`Asked::keep`) goes first,
/// however many newer covers keep coming.
const KEPT_TURN: u32 = 4;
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
use crate::covers::cover_cache::KEEP_ASPECT;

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
    /// Asked again for a cover showing a smaller stand-in, since then.
    stand_in_since: Option<std::time::Instant>,
    asked: Arc<Asked>,
}

/// When a cover was last asked for, shared by its entry and its jobs. Counted
/// in drawn frames, never in time: every cover on screen is asked for in each
/// frame drawn, and while nothing is drawn nothing grows old.
#[derive(Default)]
struct Asked {
    /// The frame, and in the lowest bit whether the cover was on screen in
    /// it rather than loading ahead of a scroll: greater goes first.
    rank: AtomicU64,
    /// Fetched for later (`preload`), when nobody asks for it on screen:
    /// it never gives way.
    keep: AtomicBool,
}

impl Asked {
    fn new(frame: u64, visible: bool) -> Arc<Self> {
        let asked = Self::default();
        asked.renew(frame, visible);
        Arc::new(asked)
    }

    fn renew(&self, frame: u64, visible: bool) {
        self.rank
            .fetch_max((frame << 1) | u64::from(visible), Ordering::Relaxed);
    }

    fn rank(&self) -> u64 {
        self.rank.load(Ordering::Relaxed)
    }

    fn kept(&self) -> bool {
        self.keep.load(Ordering::Relaxed)
    }

    fn forgotten(&self, frame: u64) -> bool {
        !self.kept() && frame.saturating_sub(self.rank() >> 1) >= FORGOTTEN_FRAMES
    }
}

/// What a waiting job needs next.
#[derive(Clone, Copy)]
enum Stage {
    Disk,
    Network,
}

/// Jobs waiting for a loader thread: the covers asked for last go first, so
/// after a fast scroll the rows on screen do not wait behind the ones that
/// flew by.
#[derive(Default)]
struct Queue {
    waiting: Mutex<Waiting>,
    /// Wakes the threads of a stage.
    ready: [Condvar; 2],
}

#[derive(Default)]
struct Waiting {
    jobs: [Vec<Job>; 2],
    turns: [u32; 2],
    closed: bool,
}

impl Waiting {
    fn next(&mut self, stage: Stage) -> Option<Job> {
        let jobs = &mut self.jobs[stage as usize];
        if jobs.is_empty() {
            return None;
        }
        let turn = &mut self.turns[stage as usize];
        *turn = (*turn + 1) % KEPT_TURN;
        let kept = (*turn == 0)
            .then(|| jobs.iter().position(|job| job.asked.kept()))
            .flatten();
        // Of equals, the one that came first: a page fills from its top.
        let index = kept.or_else(|| {
            jobs.iter()
                .enumerate()
                .rev()
                .max_by_key(|(_, job)| job.asked.rank())
                .map(|(index, _)| index)
        })?;
        Some(jobs.remove(index))
    }
}

impl Queue {
    fn lock(&self) -> MutexGuard<'_, Waiting> {
        self.waiting.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn push(&self, stage: Stage, job: Job) {
        self.lock().jobs[stage as usize].push(job);
        self.ready[stage as usize].notify_one();
    }

    /// Sleeps until there is a job; `None` once the app is closing.
    fn take(&self, stage: Stage) -> Option<Job> {
        let mut waiting = self.lock();
        loop {
            if waiting.closed {
                return None;
            }
            if let Some(job) = waiting.next(stage) {
                return Some(job);
            }
            waiting = self.ready[stage as usize]
                .wait(waiting)
                .unwrap_or_else(PoisonError::into_inner);
        }
    }

    #[cfg(test)]
    fn try_take(&self, stage: Stage) -> Option<Job> {
        self.lock().next(stage)
    }

    /// Takes out the job asked for the longest ago, if it is forgotten.
    fn give_way(&self, frame: u64) -> Option<Job> {
        self.lock()
            .jobs
            .iter_mut()
            .filter_map(|jobs| {
                let (index, rank) = jobs
                    .iter()
                    .enumerate()
                    .filter(|(_, job)| job.asked.forgotten(frame))
                    .map(|(index, job)| (index, job.asked.rank()))
                    .min_by_key(|(_, rank)| *rank)?;
                Some((rank, index, jobs))
            })
            .min_by_key(|(rank, ..)| *rank)
            .map(|(_, index, jobs)| jobs.remove(index))
    }

    fn preloads(&self) -> usize {
        let waiting = self.lock();
        waiting
            .jobs
            .iter()
            .flatten()
            .filter(|job| job.preload)
            .count()
    }

    fn close(&self) {
        self.lock().closed = true;
        for ready in &self.ready {
            ready.notify_all();
        }
    }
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
    asked: Arc<Asked>,
}

pub struct CoverCache {
    entries: HashMap<Key, Entry>,
    disk: Arc<DiskCache>,
    jobs: Option<Arc<Queue>>,
    replies: Receiver<Reply>,
    canceled: Arc<AtomicBool>,
    workers: Vec<JoinHandle<()>>,
    pending: usize,
    clock: u64,
    /// Frames drawn that asked for covers (`Asked`), and the window's own
    /// number of the last one.
    frame: u64,
    drawn: Option<u64>,
    repaint_target: RepaintTarget,
    /// The one cover whose pixels are kept in memory for `ready_image`.
    kept: Option<Key>,
    /// Covers showing a smaller stand-in, since when; `None` while the
    /// network is being asked again (the stand-in stays on screen).
    stand_ins: HashMap<Key, Option<std::time::Instant>>,
    /// What the fullscreen cover last showed, logged when it changes.
    fullscreen_status: Option<(u64, String)>,
    /// The blurred picture behind an artist's header.
    blurred: Blurred,
    /// The mini player's frosted glass, and the copy being made for it.
    glass: glass::Glass,
    glass_source: Blurred,
    /// The open release's or playlist's cover as last shown (`header_url`).
    header: Option<((i64, i64), String)>,
}

/// One picture's blurred copy, made on a worker thread from the file the
/// picture itself left on disk.
struct Blurred {
    url: String,
    state: BlurredState,
    /// The copies to make: each one's longer side in pixels, and its blur.
    levels: &'static [(u32, f32)],
    /// Tries that found no file yet.
    misses: u8,
}

#[derive(Default)]
enum BlurredState {
    #[default]
    Idle,
    Pending(Receiver<Option<Vec<ColorImage>>>),
    Ready(Vec<TextureHandle>),
    /// Not on disk yet (the picture may still be being stored): asked again
    /// a moment later.
    Missing(f64),
}

/// A picture just downloaded is on disk a moment later: asked again soon the
/// first few times, then once a second.
const BLURRED_QUICK_RETRIES: u8 = 8;

impl Blurred {
    fn new(levels: &'static [(u32, f32)]) -> Self {
        Self {
            url: String::new(),
            state: BlurredState::Idle,
            levels,
            misses: 0,
        }
    }

    fn retry_after(&self) -> f64 {
        if self.misses <= BLURRED_QUICK_RETRIES {
            0.08
        } else {
            1.0
        }
    }

    fn missed(&mut self, now: f64) {
        self.misses = self.misses.saturating_add(1);
        self.state = BlurredState::Missing(now);
    }

    /// The blurred copies of `url`'s picture, once made; starts making them.
    fn textures(
        &mut self,
        disk: &Arc<DiskCache>,
        context: &egui::Context,
        url: &str,
        now: f64,
    ) -> Option<Vec<TextureHandle>> {
        if self.url != url {
            *self = Self {
                url: url.to_owned(),
                ..Self::new(self.levels)
            };
        }
        let start = match &self.state {
            BlurredState::Ready(textures) => return Some(textures.clone()),
            BlurredState::Pending(receiver) => match receiver.try_recv() {
                Ok(Some(images)) => {
                    let textures: Vec<_> = images
                        .into_iter()
                        .map(|image| {
                            context.load_texture("vk-fast-blurred", image, TextureOptions::LINEAR)
                        })
                        .collect();
                    self.state = BlurredState::Ready(textures.clone());
                    return Some(textures);
                }
                Ok(None) | Err(mpsc::TryRecvError::Disconnected) => {
                    self.missed(now);
                    false
                }
                Err(mpsc::TryRecvError::Empty) => false,
            },
            BlurredState::Missing(since) => now - since >= self.retry_after(),
            BlurredState::Idle => true,
        };
        if start {
            let (sender, receiver) = mpsc::sync_channel(1);
            let disk = disk.clone();
            let url = url.to_owned();
            let levels = self.levels;
            let repaint = context.clone();
            let spawned = thread::Builder::new()
                .name("vk-blurred-picture".into())
                .spawn(move || {
                    let _ =
                        sender.send(stored(&disk, &url).and_then(|bytes| blurred(&bytes, levels)));
                    repaint.request_repaint();
                });
            match spawned {
                Ok(_) => self.state = BlurredState::Pending(receiver),
                Err(_) => self.missed(now),
            }
        }
        if matches!(self.state, BlurredState::Missing(_)) {
            context.request_repaint_after(Duration::from_secs_f64(self.retry_after()));
        }
        None
    }
}

/// The blurred copy's longer side, in pixels, and its blur.
const BLURRED_EDGE: u32 = 96;
const BLURRED_SIGMA: f32 = 6.0;
const HEADER_BLUR: &[(u32, f32)] = &[(BLURRED_EDGE, BLURRED_SIGMA)];
/// How opaque the blurred picture lies over its header's backing.
const BLURRED_ALPHA: u8 = 120;

impl CoverCache {
    /// The artwork files on disk, shared with the download workers.
    pub(crate) fn disk(&self) -> Arc<DiskCache> {
        self.disk.clone()
    }

    pub fn new() -> Self {
        let queue = Arc::new(Queue::default());
        let (reply_sender, replies) = mpsc::sync_channel::<Reply>(MAX_PENDING);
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
        // Whether both stages have a thread: else no job would ever end.
        let mut running = false;
        if enabled {
            // Every request is looked up on disk first; only misses queue for
            // the network.
            for index in 0..DISK_WORKERS {
                let queue = queue.clone();
                let replies = reply_sender.clone();
                let canceled = canceled.clone();
                let disk = disk.clone();
                if let Ok(worker) = thread::Builder::new()
                    .name(format!("vk-cover-disk-{index}"))
                    .spawn(move || disk_worker(&queue, replies, canceled, disk))
                {
                    workers.push(worker);
                }
            }
            let disk_workers = workers.len();
            for index in 0..WORKERS {
                let queue = queue.clone();
                let replies = reply_sender.clone();
                let canceled = canceled.clone();
                let client = client.clone();
                let disk = disk.clone();
                if let Ok(worker) = thread::Builder::new()
                    .name(format!("vk-cover-{index}"))
                    .spawn(move || worker(&queue, replies, canceled, client, disk))
                {
                    workers.push(worker);
                }
            }
            running = disk_workers > 0 && workers.len() > disk_workers;
            if !running {
                queue.close();
            }
        }
        Self {
            entries: HashMap::new(),
            disk,
            jobs: running.then_some(queue),
            replies,
            canceled,
            workers,
            pending: 0,
            clock: 0,
            frame: 0,
            drawn: None,
            repaint_target: RepaintTarget::default(),
            kept: None,
            stand_ins: HashMap::new(),
            fullscreen_status: None,
            blurred: Blurred::new(HEADER_BLUR),
            glass: glass::Glass::default(),
            glass_source: Blurred::new(glass::LEVELS),
            header: None,
        }
    }

    fn receive(&mut self, context: &egui::Context) {
        while let Ok(reply) = self.replies.try_recv() {
            self.pending = self.pending.saturating_sub(1);
            if reply.vk_stand_in {
                crate::covers::cover_lookup::mark_placeholder(&reply.key.url);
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
        // The new window counts its frames from the start.
        self.drawn = None;
        // Their textures went with the old window: blurred again when drawn.
        self.blurred = Blurred::new(HEADER_BLUR);
        self.glass = glass::Glass::default();
        self.glass_source = Blurred::new(glass::LEVELS);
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
                // Drawn in this frame or the last one, it would load again at
                // once.
                let shown = self.frame.saturating_sub(entry.asked.rank() >> 1) <= 1;
                (if high_resolution_only {
                    high_resolution(key)
                } else {
                    !shown
                }) && match entry.state {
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

    /// Whether one more cover may wait for the loaders. With no place left,
    /// the job asked for the longest ago gives way if its cover is on screen
    /// no more; should its row come back, the cover is asked for again.
    fn room(&mut self, visible: bool) -> bool {
        let limit = if visible {
            MAX_PENDING
        } else {
            MAX_PENDING_AHEAD
        };
        if self.pending < limit {
            return true;
        }
        let Some(job) = self
            .jobs
            .as_ref()
            .and_then(|jobs| jobs.give_way(self.frame))
        else {
            return false;
        };
        self.pending = self.pending.saturating_sub(1);
        if let Some(since) = job.stand_in_since {
            // Its stand-in is still there: the retry is due as before.
            if let Some(asking) = self.stand_ins.get_mut(&job.key) {
                asking.get_or_insert(since);
            }
        } else if self
            .entries
            .get(&job.key)
            .is_some_and(|entry| matches!(entry.state, State::Pending))
        {
            self.entries.remove(&job.key);
        }
        true
    }

    /// Asks for a cover drawn in this frame: `visible`, or only near the view
    /// and loading ahead of a scroll.
    fn request(&mut self, context: &egui::Context, key: Key, visible: bool) {
        let drawn = context.cumulative_frame_nr();
        if self.drawn != Some(drawn) {
            self.drawn = Some(drawn);
            self.frame += 1;
        }
        if self.entries.get(&key).is_some_and(
            |entry| matches!(entry.state, State::Failed(at) if at.elapsed() >= FAILED_RETRY),
        ) {
            self.entries.remove(&key);
        }
        let asked = match self.entries.get(&key) {
            Some(entry) => {
                entry.asked.renew(self.frame, visible);
                entry.asked.clone()
            }
            None => Asked::new(self.frame, visible),
        };
        // A smaller copy stood in for this picture: ask the network again
        // after a while. It stays on screen until the answer comes.
        if let Some(since) = self
            .stand_ins
            .get(&key)
            .copied()
            .flatten()
            .filter(|at| at.elapsed() >= FAILED_RETRY)
            && self.room(visible)
            && let Some(jobs) = &self.jobs
        {
            jobs.push(
                Stage::Disk,
                Job {
                    key: key.clone(),
                    context: self.repaint_target.with_context(context),
                    preload: false,
                    stand_in_since: Some(since),
                    asked,
                },
            );
            self.pending += 1;
            self.stand_ins.insert(key, None);
            return;
        }
        if self.entries.contains_key(&key) || !self.room(visible) {
            return;
        }
        if self.entries.len() >= MAX_ENTRIES && !self.evict_oldest(false, false) {
            return;
        }
        let valid = key.url.len() <= 16_384
            && Url::parse(&key.url)
                .is_ok_and(|url| valid_url(&url) || crate::audio::local_music::cover_allowed(&url));
        let state = match &self.jobs {
            Some(jobs) if valid => {
                jobs.push(
                    Stage::Disk,
                    Job {
                        key: key.clone(),
                        context: self.repaint_target.with_context(context),
                        preload: false,
                        stand_in_since: None,
                        asked: asked.clone(),
                    },
                );
                self.pending += 1;
                State::Pending
            }
            _ => State::Failed(std::time::Instant::now()),
        };
        self.entries.insert(
            key,
            Entry {
                state,
                touched: self.clock,
                asked,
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
        if !valid {
            return;
        }
        if let Some(entry) = self.entries.get(&key) {
            // Already on its way to the screen: that job is the preload now,
            // so it stays even if fullscreen closes meanwhile.
            entry.asked.keep.store(true, Ordering::Relaxed);
            return;
        }
        if let Some(jobs) = &self.jobs
            // Too many already (the network is gone): the cover then loads
            // when fullscreen opens, as it did before.
            && jobs.preloads() < MAX_PENDING
        {
            let asked = Asked::new(self.frame, true);
            asked.keep.store(true, Ordering::Relaxed);
            jobs.push(
                Stage::Disk,
                Job {
                    key,
                    context: self.repaint_target.with_context(context),
                    preload: true,
                    stand_in_since: None,
                    asked,
                },
            );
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
            self.request(ui.ctx(), key.clone(), visible);
            if !visible {
                // Loading ahead of a scroll: nothing to paint yet.
                return response;
            }
            let key = self.resident(&key, fallback).unwrap_or(key);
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

    fn ready(&self, key: &Key) -> bool {
        self.entries
            .get(key)
            .is_some_and(|entry| matches!(entry.state, State::Ready(..)))
    }

    /// What to show for `key`: itself once loaded, until then the largest
    /// smaller copy of it (or of `fallback`), such as a list's thumbnail.
    fn resident(&self, key: &Key, fallback: Option<&str>) -> Option<Key> {
        if self.ready(key) {
            return Some(key.clone());
        }
        self.entries
            .iter()
            .filter(|(candidate, entry)| {
                candidate.edge < key.edge
                    && (candidate.url == key.url || Some(candidate.url.as_str()) == fallback)
                    && matches!(entry.state, State::Ready(..))
            })
            .max_by_key(|(candidate, _)| candidate.edge)
            .map(|(candidate, _)| candidate.clone())
    }

    /// The address to show for the cover of `release` (owner and ID) in its
    /// page's header, `size` points large. The page's data brings an address
    /// of its own, another than the card's the page was opened from
    /// (`earlier`), and a refresh may bring yet another: the cover already
    /// shown stays until the new one is loaded.
    pub fn header_url(
        &mut self,
        context: &egui::Context,
        release: (i64, i64),
        url: Option<&str>,
        earlier: Option<&str>,
        size: f32,
    ) -> Option<String> {
        self.receive(context);
        self.clock = self.clock.wrapping_add(1);
        let url = url.filter(|url| !url.is_empty())?;
        let key = Key {
            url: url.to_owned(),
            edge: texture_edge(size),
        };
        self.request(context, key.clone(), true);
        let shown = self
            .header
            .as_ref()
            .filter(|(known, _)| *known == release)
            .map(|(_, url)| url.as_str());
        let loaded = |url: &str| {
            let key = Key {
                url: url.to_owned(),
                edge: key.edge,
            };
            self.resident(&key, None).is_some()
        };
        let settled = if self.ready(&key) {
            Some(url)
        } else {
            [shown, earlier, Some(url)]
                .into_iter()
                .flatten()
                .find(|url| loaded(url))
        }
        .map(str::to_owned);
        if let Some(settled) = &settled {
            self.header = Some((release, settled.clone()));
        }
        Some(settled.unwrap_or_else(|| url.to_owned()))
    }

    /// A person's or community's round picture; until it is loaded, a quiet
    /// circle with a person in it.
    pub fn show_avatar(&mut self, ui: &mut egui::Ui, url: Option<&str>, size: f32) -> Response {
        self.receive(ui.ctx());
        let url = url.filter(|url| !url.is_empty());
        if let Some(url) = url {
            let key = Key {
                url: url.to_owned(),
                edge: texture_edge(size),
            };
            let place = egui::Rect::from_min_size(ui.cursor().min, egui::Vec2::splat(size));
            if ui.is_rect_visible(place) {
                self.request(ui.ctx(), key.clone(), true);
            }
            if self.resident(&key, None).is_some() {
                return self.show_rounded(ui, Some(url), size, (size * 0.5) as u8);
            }
        }
        let (rect, response) = ui.allocate_exact_size(egui::Vec2::splat(size), Sense::hover());
        ui.painter()
            .circle_filled(rect.center(), size * 0.5, theme::surface());
        icons::paint(
            ui.painter(),
            rect.shrink(size * 0.22),
            Icon::Account,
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

    /// `url`'s picture, heavily blurred and dimmed, filling a header `rect`
    /// (cut to its proportions), once the blurred copy is made from the file
    /// the picture left on disk. Returns whether it was painted.
    pub fn paint_blurred(
        &mut self,
        ui: &egui::Ui,
        url: &str,
        rect: egui::Rect,
        radius: u8,
    ) -> bool {
        if url.is_empty() || !ui.is_rect_visible(rect) {
            return false;
        }
        let now = ui.input(|input| input.time);
        let Some(texture) = self
            .blurred
            .textures(&self.disk, ui.ctx(), url, now)
            .and_then(|textures| textures.into_iter().next())
        else {
            return false;
        };
        // Half see-through over the header's own backing: dimmer than the
        // picture in a dark theme, paler in a light one.
        egui::Image::from_texture(&texture)
            .uv(fill_uv(texture.size_vec2(), rect, 0.0))
            .tint(Color32::from_white_alpha(BLURRED_ALPHA))
            .corner_radius(radius)
            .show_loading_spinner(false)
            .paint_at(ui, rect);
        true
    }

    /// Turns the frosted glass (`paint_frosted`, `paint_reflection`) to
    /// `url`'s picture as soon as its blurred copies are made; until then
    /// the last one's stay. Returns whether it is `url`'s now.
    pub fn follow_glass(&mut self, ctx: &egui::Context, url: &str) -> bool {
        if self.glass.shows(url) {
            return true;
        }
        let now = ctx.input(|input| input.time);
        let Some(textures) = self.glass_source.textures(&self.disk, ctx, url, now) else {
            return false;
        };
        self.glass.show(url, textures);
        true
    }

    pub fn clear_glass(&mut self) {
        self.glass = glass::Glass::default();
    }

    /// Over the picture filling `rect`, its blurred copy in the same place,
    /// as if seen through frosted glass: `opacity` says how blurred each
    /// height is, from not at all (0) to fully (1).
    pub fn paint_frosted(&self, ui: &egui::Ui, rect: egui::Rect, opacity: impl Fn(f32) -> f32) {
        self.paint_glass(ui, rect, false, rect.y_range(), opacity);
    }

    /// The blurred picture of `rect` turned over below it for `depth`
    /// points: it goes on from the picture's lower edge without a break.
    pub fn paint_reflection(
        &self,
        ui: &egui::Ui,
        rect: egui::Rect,
        depth: f32,
        opacity: impl Fn(f32) -> f32,
    ) {
        let below = rect.translate(egui::vec2(0.0, rect.height()));
        let span = egui::Rangef::new(below.top(), below.top() + depth);
        self.paint_glass(ui, below, true, span, opacity);
    }

    fn paint_glass(
        &self,
        ui: &egui::Ui,
        rect: egui::Rect,
        turned: bool,
        span: egui::Rangef,
        opacity: impl Fn(f32) -> f32,
    ) {
        let textures = &self.glass.textures;
        // Turned over, it fades out at its softest: through the lighter
        // copies it would grow sharper on the way.
        let skipped = if turned {
            textures.len().saturating_sub(1)
        } else {
            0
        };
        let copies = &textures[skipped..];
        for (index, texture) in copies.iter().enumerate() {
            let mut uv = fill_uv(texture.size_vec2(), rect, 0.0);
            if turned {
                std::mem::swap(&mut uv.min.y, &mut uv.max.y);
            }
            let mesh = glass::mesh(texture.id(), rect, uv, span, |y| {
                let level = glass::copy_opacity(opacity(y), index, copies.len());
                Color32::from_white_alpha((255.0 * level).round() as u8)
            });
            ui.painter().add(egui::Shape::mesh(mesh));
        }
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
        self.request(ui.ctx(), key.clone(), ui.is_rect_visible(rect));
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
        self.request(context, key.clone(), true);
        // The colour of the copy shown meanwhile.
        let key = self.resident(&key, None).unwrap_or(key);
        let entry = self.entries.get_mut(&key)?;
        entry.touched = self.clock;
        match &entry.state {
            State::Ready(_, color, _) => *color,
            _ => None,
        }
    }

    /// Whether the cover behind `header_color` could not be loaded.
    pub fn failed(&self, url: &str, size: f32) -> bool {
        let key = Key {
            url: url.to_owned(),
            edge: texture_edge(size),
        };
        self.entries
            .get(&key)
            .is_some_and(|entry| matches!(entry.state, State::Failed(_)))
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
        self.request(context, key.clone(), true);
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
                asked: Arc::default(),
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
    let color = if response.has_focus() || response.hovered() {
        theme::accent()
    } else {
        visuals.bg_stroke.color
    };
    let stroke = egui::Stroke::new(2.0, color);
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
        if let Some(jobs) = self.jobs.take() {
            jobs.close();
        }
        // Active downloads have an eight-second timeout. Detaching avoids
        // blocking window close; cancellation prevents queued work from running.
        self.workers.clear();
    }
}

fn disk_worker(
    jobs: &Queue,
    replies: SyncSender<Reply>,
    canceled: Arc<AtomicBool>,
    disk: Arc<DiskCache>,
) {
    while let Some(job) = jobs.take(Stage::Disk) {
        let Some(image) = load_cached(&disk, &job.key.url, job.key.edge) else {
            jobs.push(Stage::Network, job);
            continue;
        };
        if job.preload {
            continue;
        }
        let color = representative_color(&image);
        let vk_stand_in = is_vk_stand_in(&image);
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
    jobs: &Queue,
    replies: SyncSender<Reply>,
    canceled: Arc<AtomicBool>,
    client: Arc<OnceLock<Option<Client>>>,
    disk: Arc<DiskCache>,
) {
    while let Some(job) = jobs.take(Stage::Network) {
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
                    &crate::covers::cover_lookup::sized(&job.key.url, job.key.edge),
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
        let vk_stand_in = image.as_ref().is_some_and(is_vk_stand_in);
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

/// VK's stand-in for a missing cover, decoded for the screen.
fn is_vk_stand_in(image: &ColorImage) -> bool {
    crate::audio::downloads::vk_placeholder_pixels(image.size, image.as_raw())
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
    if !crate::audio::local_music::cover_allowed(&url) {
        return None;
    }
    let limit = if edge > TEXTURE_SIZE {
        MAX_HIGH_RES_BODY
    } else {
        MAX_BODY
    };
    Some(
        crate::audio::local_music::read_cover(&url, limit)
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
        && crate::audio::local_music::cover_allowed(&url)
    {
        return crate::audio::local_music::read_cover(&url, MAX_HIGH_RES_BODY)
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

/// Copies of a picture shrunk and blurred as `levels` say. Call on a worker
/// thread.
fn blurred(bytes: &[u8], levels: &[(u32, f32)]) -> Option<Vec<ColorImage>> {
    let image = decode_sized(bytes, FILL_TEXTURE_SIZE | KEEP_ASPECT).ok()?;
    let [width, height] = image.size;
    let rgba: Vec<u8> = image
        .pixels
        .iter()
        .flat_map(|pixel| pixel.to_srgba_unmultiplied())
        .collect();
    let source = image::RgbaImage::from_raw(width as u32, height as u32, rgba)?;
    let copies = levels
        .iter()
        .map(|(edge, sigma)| soft_copy(&source, *edge, *sigma))
        .collect();
    Some(copies)
}

fn soft_copy(source: &image::RgbaImage, edge: u32, sigma: f32) -> ColorImage {
    let (width, height) = source.dimensions();
    let scale = edge as f32 / width.max(height) as f32;
    let columns = ((width as f32 * scale).round() as u32).max(1);
    let rows = ((height as f32 * scale).round() as u32).max(1);
    let small = image::imageops::resize(source, columns, rows, FilterType::Triangle);
    // Blurred with its border pixels repeated around it: blurring the bare
    // image darkened its rim, as if black lay beyond it.
    let pad = (sigma * 3.0).ceil() as u32;
    let padded = image::RgbaImage::from_fn(columns + 2 * pad, rows + 2 * pad, |x, y| {
        let x = x.saturating_sub(pad).min(columns - 1);
        let y = y.saturating_sub(pad).min(rows - 1);
        *small.get_pixel(x, y)
    });
    let soft = image::imageops::blur(&padded, sigma);
    let soft = image::imageops::crop_imm(&soft, pad, pad, columns, rows).to_image();
    let pixels = soft
        .pixels()
        .map(|pixel| Color32::from_rgb(pixel[0], pixel[1], pixel[2]))
        .collect();
    ColorImage::new([columns as usize, rows as usize], pixels)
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

/// The picture `CoverCache::ready_image` gives fullscreen lyrics, from disk
/// alone. Call on a worker thread.
pub(crate) fn backdrop_image(disk: &DiskCache, url: &str) -> Option<ColorImage> {
    load_cached(disk, url, texture_edge(512.0))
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

    /// The test's own job list in place of the loaders.
    fn own_queue(cache: &mut CoverCache) -> Arc<Queue> {
        let queue = Arc::new(Queue::default());
        cache.jobs = Some(queue.clone());
        queue
    }

    fn cover_key(name: &str, edge: u32) -> Key {
        Key {
            url: format!("https://images.example.test/{name}.jpg"),
            edge,
        }
    }

    /// One drawn frame asking for these covers, on screen or only near it.
    fn draw(context: &egui::Context, cache: &mut CoverCache, covers: &[(&Key, bool)]) {
        let mut output = context.run_ui(egui::RawInput::default(), |ui| {
            cache.receive(ui.ctx());
            for (key, visible) in covers {
                cache.request(ui.ctx(), (*key).clone(), *visible);
            }
        });
        output.textures_delta.clear();
    }

    /// The names of the waiting covers, in the order the loaders take them.
    fn order(queue: &Queue) -> Vec<String> {
        std::iter::from_fn(|| queue.try_take(Stage::Disk))
            .map(|job| {
                let (_, name) = job.key.url.rsplit_once('/').unwrap();
                name.trim_end_matches(".jpg").to_owned()
            })
            .collect()
    }

    #[test]
    fn covers_on_screen_load_before_the_ones_ahead_and_the_ones_scrolled_past() {
        let context = egui::Context::default();
        let mut cache = CoverCache::new();
        let queue = own_queue(&mut cache);
        let [past, gone, ahead, top, below, back] =
            ["past", "gone", "ahead", "top", "below", "back"].map(|name| cover_key(name, 96));
        draw(
            &context,
            &mut cache,
            &[(&past, true), (&gone, true), (&back, true)],
        );
        // The scroll went on; one of the first rows is still on screen.
        draw(
            &context,
            &mut cache,
            &[
                (&ahead, false),
                (&top, true),
                (&below, true),
                (&back, true),
                (&top, false),
            ],
        );
        assert_eq!(cache.pending, 6, "asked for once each");
        assert_eq!(
            order(&queue),
            ["back", "top", "below", "ahead", "past", "gone"]
        );
        // The same order among the ones that missed the disk.
        let (old, new) = (Asked::new(1, true), Asked::new(2, false));
        for (name, asked) in [("old", &old), ("new", &new)] {
            queue.push(
                Stage::Network,
                Job {
                    key: cover_key(name, 96),
                    context: RepaintTarget::default(),
                    preload: false,
                    stand_in_since: None,
                    asked: asked.clone(),
                },
            );
        }
        // The old one's row is back before its turn came.
        old.renew(3, true);
        let first = queue.try_take(Stage::Network).unwrap();
        assert!(first.key == cover_key("old", 96));
    }

    #[test]
    fn a_forgotten_cover_gives_way_and_loads_when_its_row_comes_back() {
        let context = egui::Context::default();
        let mut cache = CoverCache::new();
        let queue = own_queue(&mut cache);
        let old: Vec<Key> = (0..MAX_PENDING)
            .map(|index| cover_key(&format!("old-{index}"), 96))
            .collect();
        let all: Vec<_> = old.iter().map(|key| (key, true)).collect();
        draw(&context, &mut cache, &all);
        assert_eq!(cache.pending, MAX_PENDING);
        // Only the first cover's picture stays, larger, in a header, and the
        // second one's row. Asked for in the same frame however often,
        // nothing grows old: only drawn frames count.
        let header = cover_key("old-0", 256);
        let new = cover_key("new", 96);
        let screen = [(&old[1], true), (&header, true), (&new, true)];
        for _ in 0..100 {
            for (key, visible) in screen {
                cache.request(&context, key.clone(), visible);
            }
        }
        for _ in 1..FORGOTTEN_FRAMES {
            draw(&context, &mut cache, &screen);
            assert!(!cache.entries.contains_key(&new), "no place yet");
            assert_eq!(cache.pending, MAX_PENDING);
        }
        draw(&context, &mut cache, &screen);
        assert!(cache.entries.contains_key(&header) && cache.entries.contains_key(&new));
        assert_eq!(cache.pending, MAX_PENDING, "one out, one in");
        // The longest forgotten ones went, not the one still on screen, nor
        // another size of a picture that is.
        assert!(cache.entries.contains_key(&old[1]));
        assert!(!cache.entries.contains_key(&old[0]) && !cache.entries.contains_key(&old[2]));
        assert_eq!(cache.entries.len(), MAX_PENDING);
        // Its row comes back: asked for again, first in line.
        draw(&context, &mut cache, &[(&old[2], true)]);
        assert!(matches!(
            cache.entries.get(&old[2]).map(|entry| &entry.state),
            Some(State::Pending)
        ));
        assert_eq!(cache.pending, MAX_PENDING);
        let waiting = order(&queue);
        assert_eq!(waiting[0], "old-2");
        assert_eq!(waiting.len(), MAX_PENDING, "every place has its job");
    }

    #[test]
    fn covers_drawn_in_every_frame_are_never_dropped() {
        let context = egui::Context::default();
        let mut cache = CoverCache::new();
        let queue = own_queue(&mut cache);
        let keys: Vec<Key> = (0..MAX_PENDING + 5)
            .map(|index| cover_key(&format!("row-{index}"), 96))
            .collect();
        let screen: Vec<_> = keys.iter().map(|key| (key, true)).collect();
        for _ in 0..FORGOTTEN_FRAMES * 3 {
            draw(&context, &mut cache, &screen);
        }
        assert!(
            keys[..MAX_PENDING]
                .iter()
                .all(|key| cache.entries.contains_key(key))
        );
        assert_eq!(cache.pending, MAX_PENDING);
        // The window is recreated: its frames are counted anew.
        let reopened = egui::Context::default();
        cache.rebind_context(&reopened);
        for _ in 0..FORGOTTEN_FRAMES * 3 {
            draw(&reopened, &mut cache, &screen);
        }
        assert_eq!(order(&queue).len(), MAX_PENDING);
        assert_eq!(cache.entries.len(), MAX_PENDING);
    }

    #[test]
    fn covers_loading_ahead_leave_room_for_the_ones_on_screen() {
        let context = egui::Context::default();
        let mut cache = CoverCache::new();
        let queue = own_queue(&mut cache);
        let ahead: Vec<Key> = (0..MAX_PENDING)
            .map(|index| cover_key(&format!("ahead-{index}"), 96))
            .collect();
        let shown = cover_key("shown", 96);
        let mut covers: Vec<_> = ahead.iter().map(|key| (key, false)).collect();
        covers.push((&shown, true));
        draw(&context, &mut cache, &covers);
        assert_eq!(cache.pending, MAX_PENDING_AHEAD + 1);
        assert_eq!(order(&queue)[0], "shown");
    }

    #[test]
    fn a_preload_is_neither_dropped_nor_kept_waiting_by_newer_covers() {
        let context = egui::Context::default();
        let mut cache = CoverCache::new();
        let queue = own_queue(&mut cache);
        cache.preload(&context, &cover_key("next", 0).url);
        // This one's large cover is already loading for fullscreen lyrics,
        // which close at once.
        let playing = cover_key("playing", HIGH_RES_TEXTURE_SIZE);
        draw(&context, &mut cache, &[(&playing, true)]);
        cache.preload(&context, &playing.url);
        let rows: Vec<Key> = (0..MAX_PENDING * 4)
            .map(|index| cover_key(&format!("row-{index}"), 96))
            .collect();
        for (index, _) in rows.iter().enumerate() {
            let last = index.saturating_sub(20);
            let screen: Vec<_> = rows[last..=index].iter().map(|key| (key, true)).collect();
            draw(&context, &mut cache, &screen);
        }
        assert!(cache.pending <= MAX_PENDING);
        assert!(cache.entries.contains_key(&playing));
        // Newer rows keep coming before every job taken.
        let mut taken = Vec::new();
        for index in 0..KEPT_TURN * 2 {
            queue.push(
                Stage::Disk,
                Job {
                    key: cover_key(&format!("newer-{index}"), 96),
                    context: RepaintTarget::default(),
                    preload: false,
                    stand_in_since: None,
                    asked: Asked::new(1_000_000 + u64::from(index), true),
                },
            );
            taken.push(queue.try_take(Stage::Disk).unwrap());
        }
        let loaded = |name: &str| {
            let url = cover_key(name, 0).url;
            taken.iter().any(|job| job.key.url == url)
        };
        assert!(loaded("next") && loaded("playing"));
        assert!(taken.iter().any(|job| job.preload));
    }

    #[test]
    fn a_dropped_retry_of_a_stand_in_is_asked_for_again_later() {
        let context = egui::Context::default();
        let mut cache = CoverCache::new();
        let queue = own_queue(&mut cache);
        let (answer, replies) = mpsc::sync_channel(4);
        cache.replies = replies;
        let large = cover_key("large", HIGH_RES_TEXTURE_SIZE);
        draw(&context, &mut cache, &[(&large, true)]);
        assert_eq!(order(&queue), ["large"]);
        answer
            .send(Reply {
                key: large.clone(),
                image: Some(ColorImage::filled([8, 8], Color32::RED)),
                color: None,
                stand_in: true,
                vk_stand_in: false,
            })
            .unwrap();
        cache.receive(&context);
        let long_ago = std::time::Instant::now() - FAILED_RETRY - Duration::from_secs(1);
        cache.stand_ins.insert(large.clone(), Some(long_ago));
        draw(&context, &mut cache, &[(&large, true)]);
        assert!(cache.stand_ins.get(&large) == Some(&None), "asked again");
        assert_eq!(cache.pending, 1);
        // Closed meanwhile, and a whole screen of covers asks for its place.
        let rows: Vec<Key> = (0..MAX_PENDING)
            .map(|index| cover_key(&format!("row-{index}"), 96))
            .collect();
        let screen: Vec<_> = rows.iter().map(|key| (key, true)).collect();
        for _ in 0..=FORGOTTEN_FRAMES {
            draw(&context, &mut cache, &screen);
        }
        assert_eq!(cache.pending, MAX_PENDING);
        assert!(rows.iter().all(|key| cache.entries.contains_key(key)));
        assert!(cache.ready(&large), "the stand-in is still there");
        assert!(cache.stand_ins.get(&large) == Some(&Some(long_ago)));
        assert_eq!(order(&queue).len(), MAX_PENDING);
        cache.pending = 0;
        draw(&context, &mut cache, &[(&large, true)]);
        assert_eq!(order(&queue), ["large"]);
    }

    #[test]
    fn idle_loaders_sleep_until_a_job_comes_and_stop_with_the_app() {
        let fixture = CacheFixture::new();
        let disk = Arc::new(fixture.disk());
        let stored = cover_key("stored", 96);
        disk.save(
            &stored.url,
            96,
            &jpeg(&ColorImage::filled([96, 96], Color32::RED)).unwrap(),
        )
        .unwrap();
        let context = egui::Context::default();
        let mut cache = CoverCache::new();
        let queue = own_queue(&mut cache);
        let (answer, replies) = mpsc::sync_channel(MAX_PENDING);
        cache.replies = replies;
        let (stopped, stops) = mpsc::channel();
        for _ in 0..DISK_WORKERS {
            let (queue, answer, disk) = (queue.clone(), answer.clone(), disk.clone());
            let (canceled, stopped) = (cache.canceled.clone(), stopped.clone());
            thread::spawn(move || {
                disk_worker(&queue, answer, canceled, disk);
                let _ = stopped.send(());
            });
        }
        let missing = cover_key("missing", 96);
        draw(&context, &mut cache, &[(&stored, true), (&missing, true)]);
        // Found on disk: answered. Not found: handed on to the network.
        let reply = cache.replies.recv_timeout(Duration::from_secs(60)).unwrap();
        assert!(reply.key == stored && reply.image.is_some());
        let job = queue.take(Stage::Network).unwrap();
        assert!(job.key == missing);
        assert!(stops.try_recv().is_err(), "waiting for more");
        drop(cache);
        for _ in 0..DISK_WORKERS {
            stops
                .recv_timeout(Duration::from_secs(60))
                .expect("a sleeping loader stops with the app");
        }
        assert!(queue.take(Stage::Network).is_none());
    }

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
        cache.request(&context, key.clone(), true);
        let failed_at = |cache: &CoverCache| match cache.entries[&key].state {
            State::Failed(at) => at,
            _ => panic!("failed"),
        };
        let first = failed_at(&cache);
        cache.request(&context, key.clone(), true);
        assert_eq!(failed_at(&cache), first, "not again at once");
        let long_ago = std::time::Instant::now() - FAILED_RETRY - Duration::from_secs(1);
        cache.entries.get_mut(&key).unwrap().state = State::Failed(long_ago);
        cache.request(&context, key.clone(), true);
        assert!(failed_at(&cache) > long_ago, "asked again");
    }

    #[test]
    fn a_preload_asks_for_the_fullscreen_size_without_a_texture() {
        let context = egui::Context::default();
        let mut cache = CoverCache::new();
        let asked = own_queue(&mut cache);
        cache.preload(&context, "https://images.example.test/cover.jpg");
        let job = asked.try_take(Stage::Disk).expect("sent to the loaders");
        assert!(job.preload);
        assert_eq!(job.key.edge, HIGH_RES_TEXTURE_SIZE);
        assert!(cache.entries.is_empty(), "no texture, nothing shown");
        assert_eq!(cache.pending, 0, "takes no place among shown covers");
        cache.preload(&context, "file:///private/cover.jpg");
        assert!(asked.try_take(Stage::Disk).is_none(), "only public HTTPS");
    }

    #[test]
    fn a_header_keeps_the_cover_it_shows_until_the_new_address_is_loaded() {
        let context = egui::Context::default();
        let mut cache = CoverCache::new();
        // This test's own queues in place of the loaders.
        own_queue(&mut cache);
        let (answer, replies) = mpsc::sync_channel(8);
        cache.replies = replies;
        let [card, page, refreshed, other] = ["card", "page", "refreshed", "other"]
            .map(|name| format!("https://images.example.test/{name}.jpg"));
        // Only a list's small thumbnail of the card's cover is loaded.
        let image = ColorImage::filled([8, 8], Color32::RED);
        cache.seed_image_for_test(&context, &card, 44.0, image.clone());
        let color = cache.header_color(&context, Some(&card), 44.0);
        assert!(color.is_some());
        let header = |cache: &mut CoverCache, release: i64, url: &str, earlier: Option<&str>| {
            cache
                .header_url(&context, (-7, release), Some(url), earlier, 180.0)
                .unwrap()
        };
        // Opened from the card, then the page's data brings its own address.
        assert_eq!(header(&mut cache, 1, &card, Some(&card)), card);
        assert_eq!(header(&mut cache, 1, &page, Some(&card)), card);
        // Its colour stays too, rather than turning into the theme's.
        assert_eq!(cache.header_color(&context, Some(&card), 180.0), color);
        answer
            .send(Reply {
                key: Key {
                    url: page.clone(),
                    edge: 256,
                },
                image: Some(image),
                color,
                stand_in: false,
                vk_stand_in: false,
            })
            .unwrap();
        assert_eq!(header(&mut cache, 1, &page, Some(&card)), page);
        // A refresh with yet another address keeps the page's own.
        assert_eq!(header(&mut cache, 1, &refreshed, Some(&card)), page);
        // Another release never shows this one's cover.
        assert_eq!(header(&mut cache, 2, &other, None), other);
    }

    #[test]
    fn an_avatar_waits_for_its_picture_as_a_person_not_as_headphones() {
        let context = egui::Context::default();
        let mut cache = CoverCache::new();
        let asked = own_queue(&mut cache);
        let url = "https://images.example.test/avatar.jpg";
        let shapes = |cache: &mut CoverCache, url| {
            let mut output = context.run_ui(egui::RawInput::default(), |ui| {
                cache.show_avatar(ui, url, 128.0);
            });
            output.textures_delta.clear();
            format!("{:?}", output.shapes)
        };
        shapes(&mut cache, None);
        let nobody = shapes(&mut cache, None);
        assert_eq!(shapes(&mut cache, Some(url)), nobody);
        assert!(
            asked.try_take(Stage::Disk).is_some(),
            "the picture is asked for"
        );
        let image = ColorImage::filled([8, 8], Color32::RED);
        cache.seed_image_for_test(&context, url, 128.0, image);
        assert_ne!(shapes(&mut cache, Some(url)), nobody);
    }

    #[test]
    fn a_smaller_stand_in_stays_on_screen_and_the_large_cover_is_asked_for_again() {
        let context = egui::Context::default();
        let mut cache = CoverCache::new();
        // This test's own queues in place of the loaders.
        let asked = own_queue(&mut cache);
        let (answer, replies) = mpsc::sync_channel(4);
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
        cache.request(&context, key.clone(), true);
        assert!(asked.try_take(Stage::Disk).is_some());
        // The network failed: a kept 512-pixel copy stands in.
        answer.send(reply(512, true)).unwrap();
        cache.receive(&context);
        assert_eq!(texture_edge(&cache), 512);
        cache.request(&context, key.clone(), true);
        assert!(asked.try_take(Stage::Disk).is_none(), "not again at once");
        // A while later it is asked for again, the stand-in still shown.
        let long_ago = std::time::Instant::now() - FAILED_RETRY - Duration::from_secs(1);
        cache.stand_ins.insert(key.clone(), Some(long_ago));
        cache.request(&context, key.clone(), true);
        assert!(asked.try_take(Stage::Disk).is_some(), "asked again");
        assert_eq!(texture_edge(&cache), 512);
        // Still failing: the stand-in stays, for another while.
        answer.send(reply(512, true)).unwrap();
        cache.receive(&context);
        assert_eq!(texture_edge(&cache), 512);
        assert!(matches!(cache.stand_ins.get(&key), Some(Some(at)) if *at > long_ago));
        // Then the large cover comes and replaces it for good.
        cache.stand_ins.insert(key.clone(), Some(long_ago));
        cache.request(&context, key.clone(), true);
        assert!(asked.try_take(Stage::Disk).is_some());
        answer.send(reply(2048, false)).unwrap();
        cache.receive(&context);
        assert_eq!(texture_edge(&cache), 2048);
        assert!(!cache.stand_ins.contains_key(&key));
        cache.request(&context, key.clone(), true);
        assert!(
            asked.try_take(Stage::Disk).is_none(),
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
                asked: Arc::default(),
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
                    asked: Arc::default(),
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
    fn a_backdrop_is_made_before_it_is_needed_and_stands_opaque_at_once() {
        use crate::covers::backdrop::Backdrop;
        let fixture = CacheFixture::new();
        let context = egui::Context::default();
        let disk = Arc::new(fixture.disk());
        let picture = jpeg(&ColorImage::filled([96, 96], Color32::RED)).unwrap();
        let urls = ["first", "second"]
            .map(|name| format!("https://images.example.test/{name}.jpg?signature=synthetic"));
        disk.save(&urls[0], 256, &picture).unwrap();
        let mut backdrop = Backdrop::default();
        let mut time = 0.0;
        let mut wait = |backdrop: &mut Backdrop, disk: &Arc<DiskCache>, url: &str| {
            for _ in 0..1000 {
                time += 0.1;
                let input = egui::RawInput {
                    time: Some(time),
                    ..Default::default()
                };
                context
                    .run_ui(input, |ui| backdrop.prepare(ui.ctx(), disk, url))
                    .textures_delta
                    .clear();
                if backdrop.opaque(time) == Some(url) {
                    return;
                }
                thread::sleep(Duration::from_millis(5));
            }
            panic!("the backdrop never came");
        };
        wait(&mut backdrop, &disk, &urls[0]);
        // The next track's cover comes to disk later, and is found there.
        let (late, name) = (disk.clone(), urls[1].clone());
        let saver = thread::spawn(move || {
            thread::sleep(Duration::from_millis(60));
            late.save(&name, 256, &picture).unwrap();
        });
        wait(&mut backdrop, &disk, &urls[1]);
        saver.join().unwrap();
    }

    #[test]
    fn the_glass_keeps_the_last_cover_until_the_next_one_s_blur_is_ready() {
        let fixture = CacheFixture::new();
        let context = egui::Context::default();
        let mut cache = CoverCache::new();
        cache.disk = Arc::new(fixture.disk());
        let picture = jpeg(&ColorImage::filled([96, 96], Color32::RED)).unwrap();
        let urls = ["first", "second"]
            .map(|name| format!("https://images.example.test/{name}.jpg?signature=synthetic"));
        cache.disk.save(&urls[0], 96, &picture).unwrap();
        let mut time = 0.0;
        let mut frame = |cache: &mut CoverCache, url: &str| {
            time += 0.1;
            let input = egui::RawInput {
                time: Some(time),
                ..Default::default()
            };
            let mut ready = false;
            context
                .run_ui(input, |ui| ready = cache.follow_glass(ui.ctx(), url))
                .textures_delta
                .clear();
            ready
        };
        let mut wait = |cache: &mut CoverCache, url: &str| {
            for _ in 0..1000 {
                if frame(cache, url) {
                    return;
                }
                thread::sleep(Duration::from_millis(5));
                assert!(url == urls[0] || cache.glass.shows(&urls[0]));
            }
            panic!("the blur never came");
        };
        wait(&mut cache, &urls[0]);
        assert_eq!(cache.glass.textures.len(), glass::LEVELS.len());
        // The next cover comes to disk later: no frame is left without a blur.
        let disk = cache.disk.clone();
        let (late, bytes) = (urls[1].clone(), picture.clone());
        let saver = thread::spawn(move || {
            thread::sleep(Duration::from_millis(60));
            disk.save(&late, 96, &bytes).unwrap();
        });
        wait(&mut cache, &urls[1]);
        saver.join().unwrap();
        assert!(cache.glass.shows(&urls[1]) && !cache.glass.shows(&urls[0]));
    }

    #[test]
    fn a_blurred_picture_keeps_its_proportions_and_has_no_dark_rim() {
        let picture = image::RgbaImage::from_pixel(1440, 720, image::Rgba([20, 40, 220, 255]));
        let mut bytes = Cursor::new(Vec::new());
        image::DynamicImage::ImageRgba8(picture)
            .write_to(&mut bytes, ImageFormat::Png)
            .unwrap();
        let soft = blurred(bytes.get_ref(), HEADER_BLUR).unwrap().remove(0);
        assert_eq!(
            soft.size,
            [BLURRED_EDGE as usize, BLURRED_EDGE as usize / 2]
        );
        let corner = soft.pixels[0];
        let middle = soft.pixels[soft.size[0] * soft.size[1] / 2 + soft.size[0] / 2];
        assert!(corner.b().abs_diff(middle.b()) <= 2);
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
                    asked: Arc::default(),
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
                    asked: Arc::default(),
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

    /// A large screen shows more covers than are kept: one drawn now never
    /// gives way to another, or both would load again on every frame.
    #[test]
    fn a_cover_on_screen_never_gives_way_to_another() {
        let ctx = egui::Context::default();
        let mut cache = CoverCache::new();
        let (sender, replies) = mpsc::sync_channel(MAX_TEXTURES + 10);
        cache.replies = replies;
        cache.frame = 50;
        for index in 0..MAX_TEXTURES + 10 {
            let key = Key {
                url: format!("https://images.example.test/shown-{index}.jpg"),
                edge: 96,
            };
            // The first ones were scrolled away long ago.
            let frame = if index < 4 { 1 } else { 50 };
            cache.entries.insert(
                key.clone(),
                Entry {
                    state: State::Pending,
                    touched: index as u64,
                    asked: Asked::new(frame, true),
                },
            );
            sender
                .send(Reply {
                    key,
                    image: Some(ColorImage::filled([2, 2], Color32::RED)),
                    color: None,
                    stand_in: false,
                    vk_stand_in: false,
                })
                .unwrap();
        }
        cache.receive(&ctx);
        for index in 0..MAX_TEXTURES + 10 {
            let kept = cache.entries.contains_key(&Key {
                url: format!("https://images.example.test/shown-{index}.jpg"),
                edge: 96,
            });
            assert_eq!(kept, index >= 4, "cover {index}");
        }
    }
}
