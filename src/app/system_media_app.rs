//! System transport commands use the same playback state as the UI, without
//! borrowing its keyboard focus or replacing the currently selected source.
use super::*;
use crate::platform::system_media::{
    Command, Error as SystemMediaError, Snapshot, Status, SystemMedia, TrackMetadata,
};
use sha2::{Digest, Sha256};

#[cfg(test)]
mod tests;

#[derive(PartialEq, Eq)]
enum Navigation {
    Next,
    Previous,
    SeekPastEnd,
}

#[derive(Default)]
pub(super) struct State {
    service: Option<SystemMedia>,
    /// The service on its way: the session bus may take its time to answer.
    connecting: Option<Receiver<Result<SystemMedia, SystemMediaError>>>,
    attempted: bool,
    hwnd: Option<isize>,
    window_dirty: bool,
}

impl State {
    pub(super) fn detach(&mut self) {
        self.connecting = None;
        self.service = None;
    }
    pub(super) fn window_recreated(&mut self) {
        self.window_dirty = true;
    }
    pub(super) fn position_changed(&mut self) {
        if let Some(service) = &mut self.service {
            service.position_changed();
        }
    }
}

/// Linux registers on the session bus, away from the window's thread: a hung
/// desktop must not hold the window up. The other systems want that thread.
fn connect(
    hwnd: Option<isize>,
    repaint: RepaintTarget,
) -> Receiver<Result<SystemMedia, SystemMediaError>> {
    let (sender, receiver) = mpsc::sync_channel(1);
    #[cfg(target_os = "linux")]
    let _ = thread::Builder::new()
        .name("vk-mpris-connect".into())
        .spawn(move || {
            // Not wanted any more (the application exits): dropped here.
            let _ = sender.send(SystemMedia::new(hwnd, repaint.clone()));
            repaint.request_repaint();
        });
    #[cfg(not(target_os = "linux"))]
    let _ = sender.send(SystemMedia::new(hwnd, repaint));
    receiver
}

fn native_hwnd(frame: &eframe::Frame) -> Option<isize> {
    #[cfg(target_os = "windows")]
    {
        use raw_window_handle::{HasWindowHandle, RawWindowHandle};
        match frame.window_handle().ok()?.as_raw() {
            RawWindowHandle::Win32(handle) => Some(handle.hwnd.get()),
            _ => None,
        }
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = frame;
        None
    }
}

impl MusicApp {
    pub(super) fn poll_system_media(&mut self, ctx: &egui::Context, frame: Option<&eframe::Frame>) {
        if self.demo
            || (self.system_media.service.is_none()
                && ctx.input(|input| input.viewport().close_requested()))
        {
            return;
        }
        let hwnd = frame.and_then(native_hwnd);
        #[cfg(target_os = "windows")]
        if hwnd.is_none() {
            return;
        }
        let state = &mut self.system_media;
        let changed = cfg!(target_os = "windows") && state.hwnd != hwnd;
        if !state.attempted || state.window_dirty || changed {
            if let Some(service) = &mut state.service {
                if let Err(error) = service.rebind_window(hwnd) {
                    eprintln!("VK Fast system media controls: {error}");
                    state.service = None;
                }
            } else if state.connecting.is_none() {
                state.connecting = Some(connect(hwnd, self.repaint_target.with_context(ctx)));
            }
            state.attempted = true;
            state.hwnd = hwnd;
            state.window_dirty = false;
        }
        if let Some(connecting) = &state.connecting {
            match connecting.try_recv() {
                Ok(Ok(service)) => {
                    state.service = Some(service);
                    state.connecting = None;
                }
                Ok(Err(error)) => {
                    eprintln!("VK Fast system media controls: {error}");
                    state.connecting = None;
                }
                Err(TryRecvError::Empty) => {}
                Err(TryRecvError::Disconnected) => state.connecting = None,
            }
        }
        let commands = self
            .system_media
            .service
            .as_mut()
            .map(SystemMedia::drain_commands)
            .unwrap_or_default();
        for command in commands {
            self.handle_system_media_command(ctx, command);
        }
    }

    pub(super) fn publish_system_media(&mut self) {
        if self.system_media.service.is_none() {
            return;
        }
        let snapshot = self.system_media_snapshot();
        if let Some(service) = &mut self.system_media.service
            && let Err(error) = service.publish(&snapshot)
        {
            eprintln!("VK Fast system media controls: {error}");
            self.system_media.detach();
        }
    }

    fn system_media_track(&self) -> Option<&Track> {
        self.playing.as_ref().or_else(|| {
            self.selected.and_then(|key| {
                self.play_queue
                    .iter()
                    .flatten()
                    .chain(&self.library.tracks)
                    .chain(&self.recent)
                    .find(|track| track.key() == key)
            })
        })
    }

    pub(super) fn system_media_snapshot(&self) -> Snapshot {
        let playback = self.playback_snapshot();
        let track = self.system_media_track();
        let position = if playback.position.is_finite() {
            playback.position.max(0.0)
        } else {
            0.0
        };
        let status = match playback.state {
            PlaybackState::Playing => Status::Playing,
            PlaybackState::Paused => Status::Paused,
            PlaybackState::Loading if track.is_some() => Status::Playing,
            _ => Status::Stopped,
        };
        Snapshot {
            track: track.map(|track| {
                let account = self
                    .session
                    .as_ref()
                    .map_or(0, |session| session.profile.id);
                let hash =
                    Sha256::digest(format!("{account}:{}:{}", track.owner_id, track.id).as_bytes());
                let id = format!("/org/vkfast/track/t{:x}", hash);
                let artist = if track.artists.is_empty() {
                    track.artist.clone()
                } else {
                    track
                        .artists
                        .iter()
                        .map(|artist| artist.name.as_str())
                        .collect::<Vec<_>>()
                        .join(", ")
                };
                TrackMetadata {
                    id,
                    title: track.display_title().into_owned(),
                    artist,
                    album: self.player_album(track),
                    cover_url: crate::covers::cover_lookup::cover(track)
                        .as_deref()
                        .and_then(crate::audio::local_music::controls_cover),
                    duration: (track.duration > 0)
                        .then(|| Duration::from_secs(u64::from(track.duration))),
                }
            }),
            status,
            position: Duration::from_secs_f64(track.map_or(0.0, |track| {
                bounded_track_position(position, track.duration).min(f64::from(u32::MAX))
            })),
            volume: f64::from(playback.volume),
            shuffle: self.play_order.shuffle(),
            repeat: self.play_order.repeat(),
        }
    }

    pub(super) fn handle_system_media_command(&mut self, ctx: &egui::Context, command: Command) {
        match command {
            Command::Raise => self.show_application(ctx),
            Command::Quit => self.request_quit(ctx),
            Command::SetVolume(volume) => {
                if volume.is_finite() {
                    let previous = self.playback_snapshot().volume;
                    let volume = volume.clamp(0.0, 1.0) as f32;
                    if previous != volume {
                        self.set_volume(volume);
                    }
                }
            }
            _ if !self.playback_ready() => return,
            Command::Play => {
                if !matches!(
                    self.playback_snapshot().state,
                    PlaybackState::Playing | PlaybackState::Loading
                ) {
                    self.toggle_playback(ctx);
                }
            }
            Command::Pause => self.system_media_pause(),
            Command::Toggle => {
                if matches!(
                    self.playback_snapshot().state,
                    PlaybackState::Playing | PlaybackState::Loading
                ) {
                    self.system_media_pause();
                } else {
                    self.toggle_playback(ctx);
                }
            }
            Command::SetShuffle(shuffle) => {
                if self.play_order.shuffle() != shuffle {
                    crate::diagnostics::event("system_media", "shuffle_requested");
                    self.toggle_shuffle();
                }
            }
            Command::SetRepeat(repeat) => {
                if self.play_order.repeat() != repeat {
                    crate::diagnostics::event("system_media", "repeat_requested");
                    self.play_order.set_repeat(repeat);
                    self.save_playback_modes();
                }
            }
            Command::Stop => self.system_media_stop(),
            Command::Next => self.system_media_adjacent(ctx, Navigation::Next),
            Command::Previous => {
                crate::diagnostics::event("system_media", "previous_requested");
                self.system_media_adjacent(ctx, Navigation::Previous);
            }
            Command::SeekBy(seconds) => {
                if seconds.is_finite() {
                    let snapshot = self.playback_snapshot();
                    let target = snapshot.position + seconds;
                    if target.is_finite() {
                        if let Some(track) = self.system_media_track()
                            && track.duration > 0
                            && target > f64::from(track.duration)
                        {
                            self.system_media_adjacent(ctx, Navigation::SeekPastEnd);
                        } else {
                            self.system_media_seek(target.max(0.0));
                        }
                    }
                }
            }
            Command::SetPosition { position, track_id } => {
                let snapshot = self.system_media_snapshot();
                if let Some(track) = snapshot.track
                    && track_id.as_ref().is_none_or(|id| *id == track.id)
                    && track.duration.is_none_or(|duration| position <= duration)
                {
                    self.system_media_seek(position.as_secs_f64());
                }
            }
        }
        ctx.request_repaint();
    }

    fn system_media_pause(&mut self) {
        if self.plays_elsewhere() {
            self.cancel_delayed_advance();
            self.pause_elsewhere(true);
            return;
        }
        if let Some(position) = self.playback_retry.give_up() {
            self.cancel_delayed_advance();
            self.resume_position = Some(position);
            return;
        }
        let snapshot = self.playback_snapshot();
        if !matches!(
            snapshot.state,
            PlaybackState::Playing | PlaybackState::Loading
        ) {
            return;
        }
        self.cancel_delayed_advance();
        self.seek_position = None;
        if self.playback_pending.is_some() {
            if let Some(cancel) = self.playback_cancel.take() {
                cancel.store(true, Ordering::Release);
            }
            self.playback_pending = None;
            self.pause_after_resolve = false;
            self.player.stop();
            self.resume_position = Some(snapshot.position);
            self.finished_handled = false;
        } else {
            self.player.pause();
        }
    }

    fn system_media_stop(&mut self) {
        if self.plays_elsewhere() {
            self.system_media_pause();
            return;
        }
        self.playback_retry.give_up();
        self.cancel_delayed_advance();
        if let Some(cancel) = self.playback_cancel.take() {
            cancel.store(true, Ordering::Release);
        }
        self.playback_pending = None;
        self.player.stop();
        self.playback_error = None;
        self.resume_position = None;
        self.seek_position = None;
        self.time_slots = None;
        self.finished_handled = true;
    }

    fn system_media_seek(&mut self, position: f64) {
        if !position.is_finite()
            || self
                .playing
                .as_ref()
                .is_none_or(|track| self.unplayable(track))
        {
            return;
        }
        self.cancel_delayed_advance();
        self.seek_position = None;
        self.finished_handled = false;
        self.commit_playback_seek(position);
    }

    fn system_media_adjacent(&mut self, ctx: &egui::Context, navigation: Navigation) {
        let next = navigation != Navigation::Previous;
        if self.step_elsewhere(next) {
            return;
        }
        let state = self.playback_snapshot().state;
        if navigation == Navigation::SeekPastEnd && self.restart_repeated_track(ctx) {
            return;
        }
        // Like the player buttons, a deliberate skip from pause starts the
        // new track. Keep the existing behaviour for seeks past the end.
        if matches!(state, PlaybackState::Playing | PlaybackState::Loading)
            || (state == PlaybackState::Paused && navigation != Navigation::SeekPastEnd)
        {
            if next {
                self.next_track(ctx);
            } else {
                self.previous_track(ctx);
            }
            return;
        }
        if !next && self.restart_track_after_three_seconds() {
            return;
        }
        if next {
            self.leave_repeat_one();
        }
        self.cancel_delayed_advance();
        self.synchronize_order();
        let current = self.playing.as_ref().map(Track::key).or(self.selected);
        let wrap = self.allow_queue_wrap();
        let target = match (current, next) {
            (Some(current), true) => self.play_order.advance_next(current, wrap, false),
            (Some(current), false) => self.step_back(current),
            (None, true) => self.play_order.start_queued(None),
            (None, false) => None,
        };
        let Some(track) = target.and_then(|key| {
            self.play_queue
                .iter()
                .flatten()
                .chain(&self.library.tracks)
                .chain(&self.recent)
                .chain(self.queued_tracks.get(&key))
                .chain(self.playing.iter())
                .find(|track| track.key() == key)
                .cloned()
        }) else {
            return;
        };
        self.system_media_stop();
        self.selected = Some(track.key());
        self.playing = Some(track);
        if matches!(state, PlaybackState::Paused) {
            self.resume_position = Some(0.0);
        }
    }
}
