//! iOS: the mini player as Apple Music has it, a capsule of glass over the
//! tab bar drawn by UIKit (`eframe::show_mini_player`), so the page shows
//! through it and under it. This module feeds it the playing track, loads
//! its cover's bytes off the UI thread and turns its taps into the player's
//! own actions. A tap on it raises the full player (`ios_now_playing`).
use super::ios_now_playing;
use super::*;

use std::{cell::RefCell, sync::mpsc};

/// How often a cover not yet on disk is looked for again, and how long.
const COVER_RETRY: Duration = Duration::from_secs(1);
const COVER_TRIES: u32 = 30;

#[derive(Default)]
struct Cover {
    /// The cover shown or being loaded.
    url: Option<String>,
    bytes: Option<std::sync::Arc<Vec<u8>>>,
    /// Changes with every new picture (or none), for the native view.
    key: u64,
    pending: Option<mpsc::Receiver<Option<Vec<u8>>>>,
    retry_at: Option<Instant>,
    tries: u32,
}

thread_local! {
    static COVER: RefCell<Cover> = RefCell::default();
    static TAPS: RefCell<Vec<eframe::MiniPlayerAction>> = const { RefCell::new(Vec::new()) };
}

impl MusicApp {
    /// Updates the native mini player and runs the taps it got since the
    /// last frame. Call after the tab bar is synced.
    pub(super) fn sync_ios_player(&mut self, ctx: &egui::Context, frame: &eframe::Frame) {
        use raw_window_handle::HasWindowHandle as _;
        let hidden = self.lyrics.fullscreen || ios_now_playing::shown(ctx);
        let track = self.playing.clone();
        let url = track
            .as_ref()
            .and_then(crate::ui::lyrics_ui::fullscreen_cover);
        if !hidden && let Some(url) = &url {
            self.covers.preload(ctx, url);
        }
        let disk = self.covers.disk();
        let (cover, cover_key) = COVER.with_borrow_mut(|cover| {
            cover.follow(ctx, url, &disk);
            (cover.bytes.clone(), cover.key)
        });
        let language = self.language;
        let (title, subtitle) = match &track {
            Some(track) => (track.title.clone(), track.artist.clone()),
            None => (
                language
                    .text("Не воспроизводится", "Not Playing")
                    .to_owned(),
                String::new(),
            ),
        };
        let covered = match frame.window_handle() {
            Ok(handle) => {
                let waker = ctx.clone();
                eframe::show_mini_player(
                    &handle.as_raw(),
                    eframe::MiniPlayer {
                        title: &title,
                        subtitle: &subtitle,
                        playing: self.shows_pause(),
                        can_next: track.is_some() && self.next_available(),
                        cover_key,
                        cover: cover.as_deref().map(Vec::as_slice),
                        hidden,
                        dark: !theme::is_light(),
                    },
                    move |action| {
                        TAPS.with_borrow_mut(|taps| taps.push(action));
                        waker.request_repaint();
                    },
                )
            }
            Err(_) => 0.0,
        };
        if covered > 0.0 {
            crate::ui::ios_tabs::set_covered(covered / ctx.zoom_factor());
        }
        for action in TAPS.take() {
            crate::diagnostics::event(
                "ui",
                match action {
                    eframe::MiniPlayerAction::PlayPause => "mini player: play/pause",
                    eframe::MiniPlayerAction::Next => "mini player: next",
                    eframe::MiniPlayerAction::Open => "mini player: open",
                },
            );
            match action {
                eframe::MiniPlayerAction::PlayPause => self.toggle_playback(ctx),
                eframe::MiniPlayerAction::Next => self.next_track(ctx),
                eframe::MiniPlayerAction::Open if self.playing.is_some() => {
                    ios_now_playing::open();
                    ctx.request_repaint();
                }
                eframe::MiniPlayerAction::Open => {}
            }
        }
    }
}

impl Cover {
    /// Loads `url`'s picture from the disk cache (where the cover cache puts
    /// it) or, for a cover of this computer, from its file, on a worker
    /// thread; a picture not there yet is looked for again for a while.
    fn follow(
        &mut self,
        ctx: &egui::Context,
        url: Option<String>,
        disk: &std::sync::Arc<crate::covers::cover_cache::DiskCache>,
    ) {
        if url != self.url {
            self.url = url;
            self.bytes = None;
            self.pending = None;
            self.retry_at = None;
            self.tries = 0;
            self.key = self.key.wrapping_add(1);
        }
        if let Some(pending) = &self.pending {
            match pending.try_recv() {
                Ok(Some(bytes)) => {
                    self.pending = None;
                    self.bytes = Some(std::sync::Arc::new(bytes));
                    self.key = self.key.wrapping_add(1);
                }
                Ok(None) | Err(mpsc::TryRecvError::Disconnected) => {
                    self.pending = None;
                    if self.tries < COVER_TRIES {
                        self.retry_at = Some(Instant::now() + COVER_RETRY);
                        ctx.request_repaint_after(COVER_RETRY);
                    }
                }
                Err(mpsc::TryRecvError::Empty) => {}
            }
            return;
        }
        let Some(url) = self.url.clone() else {
            return;
        };
        if self.bytes.is_some() || self.retry_at.is_some_and(|at| Instant::now() < at) {
            if let Some(at) = self.retry_at {
                ctx.request_repaint_after(at.saturating_duration_since(Instant::now()));
            }
            return;
        }
        if self.tries >= COVER_TRIES {
            return;
        }
        self.tries += 1;
        self.retry_at = None;
        let (sender, receiver) = mpsc::channel();
        let disk = disk.clone();
        let waker = ctx.clone();
        let spawned = std::thread::Builder::new()
            .name("mini-player-cover".into())
            .spawn(move || {
                let local = reqwest::Url::parse(&url)
                    .is_ok_and(|parsed| crate::audio::local_music::cover_allowed(&parsed));
                let bytes = if local {
                    crate::covers::cover_art::original(&disk, &url).ok()
                } else {
                    crate::covers::cover_art::stored(&disk, &url)
                };
                let _ = sender.send(bytes);
                waker.request_repaint();
            });
        if spawned.is_ok() {
            self.pending = Some(receiver);
        }
    }
}

/// The playing track's cover as loaded for the mini player, for the
/// header of its action sheet.
pub(super) fn playing_cover() -> Option<std::sync::Arc<Vec<u8>>> {
    COVER.with_borrow(|cover| cover.bytes.clone())
}
