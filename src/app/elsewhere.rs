//! Playing on another of the user's devices: it is chosen in the list of
//! devices, and from then on what is played here sounds there. The queue, its
//! order and Shuffle stay this application's; the device gets a list ready to
//! play (`Command::Start`, `Command::Upcoming`) and finds the sound itself, in
//! its own account. What the player shows is what the device says of itself.
use super::*;
use crate::audio::{play_order::TrackKey, playback::Snapshot};
use std::collections::VecDeque;
use vk_fast_core::remote::{Command, LIST, List, Now, Peer, Track as RemoteTrack};

#[cfg(test)]
mod tests;

/// How long what was asked is shown as done before the device says so.
const HELD: Duration = Duration::from_secs(2);
/// How long the device may still speak of what it played before.
const START: Duration = Duration::from_secs(3);
/// A device out of reach for longer is given up: the music waits here.
const LOST: Duration = Duration::from_secs(20);
/// How often a dragged volume is told.
const VOLUME_PAUSE: Duration = Duration::from_millis(60);
/// With fewer tracks left there, the device is told of more.
const LOW: usize = 50;
/// The origin of a queue that came from another device: it has no page.
const ORIGIN: &str = "resume";

/// The device that plays, and what was asked of it but not answered yet.
pub(super) struct Elsewhere {
    pub(super) id: String,
    pub(super) name: String,
    /// What it said last, and when.
    now: Option<(Now, Instant)>,
    offline: Option<Instant>,
    /// The playing track goes there from this place, playing or paused.
    start: Option<(f64, bool)>,
    /// It went: what the device says of another track until then is old.
    expected: Option<(TrackKey, f64, bool, Instant)>,
    /// What plays there after the current track. None: a queue of its own,
    /// not known here.
    there: Option<VecDeque<TrackKey>>,
    /// The order `there` was compared with last.
    stamp: Option<(u64, Option<TrackKey>, bool)>,
    /// The repeat both sides have, and when it was changed here.
    repeat: (RepeatMode, Option<Instant>),
    playing: Option<(bool, Instant)>,
    sought: Option<(f64, Instant)>,
    volume: Option<(f32, Instant)>,
    volume_sent: Option<(f32, Instant)>,
    /// What the speaker button brings back.
    unmuted: f32,
}

impl Elsewhere {
    fn new(peer: &Peer, repeat: RepeatMode) -> Self {
        Self {
            id: peer.id.clone(),
            name: peer.name.clone(),
            now: peer.now.clone().map(|now| (now, Instant::now())),
            offline: None,
            start: None,
            expected: None,
            there: None,
            stamp: None,
            repeat: (repeat, None),
            playing: None,
            sought: None,
            volume: None,
            volume_sent: None,
            unmuted: 0.5,
        }
    }

    pub(super) fn offline(&self) -> bool {
        self.offline.is_some()
    }

    /// Where a track on its way there begins, and whether it plays.
    fn pending(&self) -> Option<(f64, bool)> {
        self.start.or(self
            .expected
            .map(|(_, position, playing, _)| (position, playing)))
    }

    fn plays(&self) -> bool {
        let said = self.now.as_ref().is_some_and(|(now, _)| now.playing);
        match self.playing {
            Some((playing, at)) if at.elapsed() < HELD => playing,
            _ => said,
        }
    }

    fn snapshot(&self, own_volume: f32) -> Snapshot {
        let (state, position) = if let Some((position, playing)) = self.pending() {
            let state = if playing {
                PlaybackState::Loading
            } else {
                PlaybackState::Paused
            };
            (state, position)
        } else if let Some((now, at)) = &self.now
            && let Some(track) = &now.track
        {
            let playing = self.plays();
            let later = |position: f64, since: &Instant| {
                position
                    + if playing {
                        since.elapsed().as_secs_f64()
                    } else {
                        0.0
                    }
            };
            let said = later(now.position, at);
            let position = match &self.sought {
                Some((sought, at))
                    if at.elapsed() < HELD && (later(*sought, at) - said).abs() > 1.0 =>
                {
                    later(*sought, at)
                }
                _ => said,
            };
            let state = if playing {
                PlaybackState::Playing
            } else {
                PlaybackState::Paused
            };
            (state, bounded_track_position(position, track.duration))
        } else {
            (PlaybackState::Stopped, 0.0)
        };
        Snapshot {
            state,
            position,
            // The sound waits for nothing here.
            buffered_until: position + 60.0,
            volume: self.shown_volume().unwrap_or(own_volume),
        }
    }

    fn shown_volume(&self) -> Option<f32> {
        let said = self.now.as_ref().and_then(|(now, _)| now.volume)?;
        let held = self.volume.filter(|(volume, at)| {
            at.elapsed() < HELD || self.volume_sent.is_none_or(|(sent, _)| sent != *volume)
        });
        Some(held.map_or(said, |(volume, _)| volume))
    }

    fn says_track(&self) -> bool {
        self.now
            .as_ref()
            .is_some_and(|(now, _)| now.track.is_some())
    }
}

/// How the device came to another track of the queue.
enum Step {
    Ahead,
    Back,
    Elsewhere,
}

/// A track of VK's: another device can find its sound.
fn sendable(key: TrackKey) -> bool {
    key.0 != 0 && key.1 > 0
}

/// The key a track of another device has here. A file of its own gets one
/// like the files of this computer have, which VK is never asked about.
fn key_of(track: &RemoteTrack) -> TrackKey {
    use std::hash::{DefaultHasher, Hash, Hasher};
    track.key.filter(|key| sendable(*key)).unwrap_or_else(|| {
        let mut hasher = DefaultHasher::new();
        track.id.hash(&mut hasher);
        (0, -((hasher.finish() >> 2) as i64) - 1)
    })
}

/// A track known only by what the device says of it.
fn shown(track: &RemoteTrack) -> Track {
    let (owner_id, id) = key_of(track);
    Track {
        id,
        owner_id,
        artist: track.artist.clone(),
        title: track.title.clone(),
        subtitle: None,
        duration: track.duration,
        url: None,
        cover_url: track.cover_url.clone(),
        artists: Vec::new(),
        album: None,
        library_liked: None,
        release_key: None,
        library_source_key: None,
        unavailable: None,
        added: None,
        explicit: false,
    }
}

impl MusicApp {
    pub(super) fn plays_elsewhere(&self) -> bool {
        self.remote.elsewhere.is_some()
    }

    /// What the player shows while another device plays.
    pub(super) fn elsewhere_snapshot(&self) -> Option<Snapshot> {
        let elsewhere = self.remote.elsewhere.as_ref()?;
        Some(elsewhere.snapshot(self.player.snapshot().volume))
    }

    fn ask_elsewhere(&self, command: Command) {
        if let (Some(elsewhere), Some(service)) = (&self.remote.elsewhere, &self.remote.service) {
            service.send(&elsewhere.id, command);
        }
    }

    /// The music goes to the device `id`, or back to this computer. What
    /// plays goes along; to a device that plays while nothing does here, only
    /// the controls go.
    pub(super) fn choose_device(&mut self, ctx: &egui::Context, id: Option<String>) {
        let chosen = self.remote.elsewhere.as_ref().map(|there| &there.id);
        if self.demo || chosen == id.as_ref() {
            return;
        }
        let Some(id) = id else {
            let plays = self.shows_pause();
            self.come_back(ctx, plays);
            return;
        };
        let peer = self.peers().into_iter().find(|peer| peer.id == id);
        let Some(peer) = peer.filter(|peer| peer.paired && peer.online) else {
            return;
        };
        crate::diagnostics::event("remote", "playing goes to another device");
        let (plays, position) = (self.shows_pause(), self.playback_snapshot().position);
        if plays {
            self.ask_elsewhere(Command::Pause);
        }
        self.silence();
        let own = self
            .playing
            .as_ref()
            .is_some_and(|track| sendable(track.key()));
        let mut there = Elsewhere::new(&peer, self.play_order.repeat());
        let theirs = there.says_track();
        if own && (plays || !theirs) {
            there.start = Some((position, plays));
        } else {
            self.playing = None;
            self.selected = None;
        }
        if theirs && there.start.is_none() {
            there.repeat.0 = peer.now.map_or(RepeatMode::Off, |now| now.repeat);
            self.play_order.set_repeat(there.repeat.0);
        }
        self.remote.elsewhere = Some(there);
        self.follow_elsewhere();
        ctx.request_repaint();
    }

    /// Stops the sound here; what is shown as playing stays.
    fn silence(&mut self) {
        self.listening_position();
        self.playback_retry.give_up();
        self.cancel_delayed_advance();
        if let Some(cancel) = self.playback_cancel.take() {
            cancel.store(true, Ordering::Release);
        }
        self.playback_pending = None;
        self.pause_after_resolve = false;
        self.drop_preload();
        self.crossfade_until = None;
        self.quality_switch = None;
        self.player.stop();
        self.playback_error = None;
        self.resume_position = None;
        self.seek_position = None;
        self.time_slots = None;
        self.finished_handled = true;
        self.playing_offline = false;
        self.playing_format = None;
    }

    /// Goes on here with what the other device played, or keeps it on pause.
    pub(super) fn come_back(&mut self, ctx: &egui::Context, play: bool) {
        let snapshot = self.playback_snapshot();
        if self.shows_pause() {
            self.ask_elsewhere(Command::Pause);
        }
        if self.remote.elsewhere.take().is_none() {
            return;
        }
        crate::diagnostics::event("remote", "playing is back here");
        // A file of the other device's own cannot sound here.
        let Some(track) = self.playing.clone().filter(|track| sendable(track.key())) else {
            self.playing = None;
            self.selected = None;
            return;
        };
        self.selected = Some(track.key());
        if play {
            self.play_track_at(ctx, track.key(), snapshot.position);
        } else {
            self.finished_handled = false;
            self.resume_position = Some(snapshot.position);
            self.synchronize_order();
        }
        ctx.request_repaint();
    }

    /// `track` is the next to sound on the chosen device.
    pub(super) fn play_elsewhere(&mut self, ctx: &egui::Context, track: Track, position: f64) {
        let position = bounded_track_position(position, track.duration);
        self.unavailable_playback.clear();
        self.playback_error = None;
        self.selected = Some(track.key());
        self.playing = Some(track);
        self.seek_position = None;
        self.time_slots = None;
        self.finished_handled = false;
        self.advance_on_load = false;
        if let Some(there) = &mut self.remote.elsewhere {
            there.start = Some((position, true));
            there.expected = None;
        }
        ctx.request_repaint();
    }

    /// Play or Pause for the device. Returns false when it has nothing to
    /// play or pause: then something is started as usual.
    pub(super) fn toggle_elsewhere(&mut self) -> bool {
        let plays = self.shows_pause();
        self.pause_elsewhere(plays)
    }

    pub(super) fn pause_elsewhere(&mut self, pause: bool) -> bool {
        let position = self.playback_snapshot().position;
        let Some(there) = &mut self.remote.elsewhere else {
            return false;
        };
        if let Some((position, _)) = there.pending() {
            there.start = Some((position, !pause));
            return true;
        }
        if !there.says_track() {
            return false;
        }
        if there.offline() {
            return true;
        }
        let now = Instant::now();
        there.playing = Some((!pause, now));
        there.sought = Some((position, now));
        self.ask_elsewhere(if pause { Command::Pause } else { Command::Play });
        true
    }

    /// Next and Previous in a queue of the device's own, not known here.
    pub(super) fn step_elsewhere(&mut self, next: bool) -> bool {
        let strange = self.remote.elsewhere.as_ref().is_some_and(|there| {
            there.there.is_none() && there.pending().is_none() && there.says_track()
        });
        if strange {
            self.ask_elsewhere(if next {
                Command::Next
            } else {
                Command::Previous
            });
        }
        strange
    }

    pub(super) fn seek_elsewhere(&mut self, position: f64) {
        let Some(there) = &mut self.remote.elsewhere else {
            return;
        };
        if let Some((_, playing)) = there.pending() {
            there.start = Some((position, playing));
            return;
        }
        let track = there.now.as_ref().and_then(|(now, _)| now.track.as_ref());
        if let Some(track) = track.map(|track| track.id.clone()) {
            there.sought = Some((position, Instant::now()));
            self.ask_elsewhere(Command::Seek { track, position });
        }
    }

    /// Whether there is a volume to set: a phone keeps its own to itself.
    pub(super) fn has_volume(&self) -> bool {
        self.remote
            .elsewhere
            .as_ref()
            .is_none_or(|there| there.shown_volume().is_some())
    }

    /// The volume of what plays, here or on the chosen device.
    pub(super) fn set_volume(&mut self, volume: f32) {
        let has_volume = self.has_volume();
        if let Some(there) = &mut self.remote.elsewhere {
            if has_volume {
                there.volume = Some((volume, Instant::now()));
            }
        } else {
            self.player.set_volume(volume);
            self.volume_save_at = Some(Instant::now() + Duration::from_millis(500));
        }
    }

    pub(super) fn toggle_mute(&mut self) {
        let volume = self.playback_snapshot().volume;
        if let Some(there) = &mut self.remote.elsewhere {
            let volume = if volume > 0.0 {
                there.unmuted = volume;
                0.0
            } else {
                there.unmuted
            };
            self.set_volume(volume);
        } else {
            self.player.toggle_mute();
            self.volume_save_at = Some(Instant::now() + Duration::from_millis(500));
        }
    }

    /// Takes in what the chosen device says of itself.
    pub(super) fn poll_elsewhere(&mut self, ctx: &egui::Context) {
        let Some(there) = &self.remote.elsewhere else {
            return;
        };
        let peer = self.peers().into_iter().find(|peer| peer.id == there.id);
        let Some(peer) = peer.filter(|peer| peer.paired) else {
            self.come_back(ctx, false);
            return;
        };
        let snapshot = self.playback_snapshot();
        let Some(there) = &mut self.remote.elsewhere else {
            return;
        };
        there.name = peer.name;
        if !peer.online {
            let now = Instant::now();
            let since = *there.offline.get_or_insert(now);
            if let Some((said, at)) = &mut there.now {
                (said.position, said.playing, *at) = (snapshot.position, false, now);
            }
            there.playing = None;
            there.sought = None;
            if since.elapsed() >= LOST {
                crate::diagnostics::event("remote", "the playing device is lost");
                self.come_back(ctx, false);
            } else {
                ctx.request_repaint_after(LOST - since.elapsed() + Duration::from_millis(10));
            }
            return;
        }
        there.offline = None;
        if let Some(now) = peer.now {
            let changed_here = there.repeat.1.is_some_and(|at| at.elapsed() < HELD);
            // Changed on the device itself.
            if now.track.is_some() && now.repeat != there.repeat.0 && !changed_here {
                there.repeat = (now.repeat, None);
                self.play_order.set_repeat(now.repeat);
            }
            there.now = Some((now, Instant::now()));
        }
        self.follow_elsewhere();
    }

    /// The device went to another track, by itself or by somebody's hand: so
    /// does the queue here.
    fn follow_elsewhere(&mut self) {
        let Some(there) = &mut self.remote.elsewhere else {
            return;
        };
        let Some((
            Now {
                track: Some(track), ..
            },
            _,
        )) = &there.now
        else {
            return;
        };
        let (track, key) = (track.clone(), key_of(track));
        if there.start.is_some() {
            return;
        }
        if let Some((expected, .., at)) = there.expected {
            if key != expected && at.elapsed() < START {
                return;
            }
            there.expected = None;
        }
        let current = self.playing.as_ref().map(Track::key);
        if current == Some(key) {
            if there.there.is_none() && there.stamp.is_none() {
                self.ask_what_follows();
            }
            return;
        }
        there.playing = None;
        there.sought = None;
        let known = there.there.is_some();
        let found = known
            .then(|| current.and_then(|current| self.step_order_to(current, key)))
            .flatten()
            .and_then(|step| Some((step, self.known_track(key)?)));
        if let (Some(there), Some((step, _))) = (&mut self.remote.elsewhere, &found) {
            let queue = there.there.get_or_insert_default();
            let index = queue.iter().position(|other| *other == key);
            match (step, index) {
                (Step::Back, _) => {
                    if let Some(current) = current.filter(|key| sendable(*key)) {
                        queue.push_front(current);
                    }
                }
                (_, Some(index)) => drop(queue.drain(..=index)),
                // Not by the order it was given: it is told again.
                (_, None) => queue.clear(),
            }
        }
        let strange = found.is_none();
        self.selected = Some(key);
        self.playing = Some(found.map_or_else(|| shown(&track), |(_, track)| track));
        self.seek_position = None;
        self.time_slots = None;
        if strange {
            self.ask_what_follows();
        }
    }

    /// The device plays a queue not known here.
    fn ask_what_follows(&mut self) {
        if let Some(there) = &mut self.remote.elsewhere {
            there.there = None;
            // Asked once for each track.
            there.stamp = Some((0, None, false));
        }
        self.ask_elsewhere(Command::Tell);
    }

    /// Moves the order from `current` to `key`, if it is in it.
    fn step_order_to(&mut self, current: TrackKey, key: TrackKey) -> Option<Step> {
        self.synchronize_order();
        let wrap = self.allow_queue_wrap();
        let ahead = self
            .play_order
            .following(Some(current), wrap)
            .iter()
            .take(LIST)
            .position(|entry| entry.key == key);
        if let Some(steps) = ahead {
            let mut at = current;
            for _ in 0..=steps {
                at = self.play_order.advance_next(at, wrap, false)?;
            }
            if at == key {
                return Some(Step::Ahead);
            }
        } else if self.play_order.previous(current, wrap) == Some(key) {
            self.play_order.advance_previous(current, wrap);
            return Some(Step::Back);
        }
        let keys = self.playback_keys();
        keys.contains(&key).then(|| {
            self.play_order.sync(&keys, Some(key));
            self.play_order.record_played(key);
            Step::Elsewhere
        })
    }

    /// The tracks after the playing one that another device can play.
    fn following_keys(&self) -> Vec<TrackKey> {
        let current = self.playing.as_ref().map(Track::key);
        self.play_order
            .following(current, self.allow_queue_wrap())
            .iter()
            .map(|entry| entry.key)
            .filter(|key| sendable(*key))
            .take(LIST - 1)
            .collect()
    }

    fn tracks_of(&self, keys: &[TrackKey]) -> Vec<Track> {
        let wanted: HashSet<_> = keys.iter().copied().collect();
        let mut known = HashMap::new();
        for track in self
            .play_queue
            .iter()
            .flatten()
            .chain(&self.library.tracks)
            .chain(self.queued_tracks.values())
            .chain(&self.recent)
        {
            if wanted.contains(&track.key()) {
                known.entry(track.key()).or_insert(track);
            }
        }
        keys.iter()
            .filter_map(|key| known.get(key).map(|track| (*track).clone()))
            .collect()
    }

    fn list_from(&self, position: f64, playing: bool) -> Option<List> {
        let track = self.playing.clone().filter(|track| sendable(track.key()))?;
        let mut tracks = vec![track];
        tracks.extend(self.tracks_of(&self.following_keys()));
        Some(List {
            tracks,
            position,
            playing,
        })
    }

    /// Tells the chosen device what has changed here since.
    pub(super) fn tell_elsewhere(&mut self) {
        let Some(there) = &self.remote.elsewhere else {
            return;
        };
        if there.offline() {
            return;
        }
        let now = Instant::now();
        let current = self.playing.as_ref().map(Track::key);
        if let Some((position, playing)) = there.start {
            self.synchronize_order();
            let list = self.list_from(position, playing);
            let Some(there) = &mut self.remote.elsewhere else {
                return;
            };
            there.start = None;
            if let (Some(list), Some(current)) = (list, current) {
                there.expected = Some((current, position, playing, now));
                there.there = Some(list.tracks[1..].iter().map(Track::key).collect());
                there.stamp = None;
                there.repeat.1 = Some(now);
                (there.playing, there.sought) = (None, None);
                self.ask_elsewhere(Command::Start(list));
                self.ask_elsewhere(Command::Repeat(self.play_order.repeat()));
            }
        }
        self.tell_what_follows(current);
        let repeat = self.play_order.repeat();
        let Some(there) = &mut self.remote.elsewhere else {
            return;
        };
        if let Some((.., at)) = there.expected {
            let left = START.saturating_sub(at.elapsed());
            self.ui_context
                .request_repaint_after(left + Duration::from_millis(10));
        }
        for at in [
            there.playing.map(|held| held.1),
            there.sought.map(|held| held.1),
        ]
        .into_iter()
        .flatten()
        {
            if let Some(left) = HELD.checked_sub(at.elapsed()) {
                self.ui_context.request_repaint_after(left);
            }
        }
        let mut asked = Vec::new();
        if there.repeat.0 != repeat {
            there.repeat = (repeat, Some(now));
            asked.push(Command::Repeat(repeat));
        }
        if let Some((volume, _)) = there.volume
            && there.volume_sent.is_none_or(|(sent, _)| sent != volume)
        {
            let wait = there
                .volume_sent
                .and_then(|(_, at)| VOLUME_PAUSE.checked_sub(at.elapsed()));
            if let Some(wait) = wait {
                self.ui_context.request_repaint_after(wait);
            } else {
                there.volume_sent = Some((volume, now));
                there.volume = Some((volume, now));
                asked.push(Command::Volume(volume));
            }
        }
        for command in asked {
            self.ask_elsewhere(command);
        }
    }

    fn tell_what_follows(&mut self, current: Option<TrackKey>) {
        let stamp = (self.play_order.revision(), current, self.allow_queue_wrap());
        let changed = self
            .remote
            .elsewhere
            .as_ref()
            .is_some_and(|there| there.there.is_some() && there.stamp != Some(stamp));
        if !changed {
            return;
        }
        self.synchronize_order();
        let wanted = self.following_keys();
        let Some(there) = &mut self.remote.elsewhere else {
            return;
        };
        there.stamp = Some(stamp);
        let Some(queue) = &there.there else { return };
        let same = queue.len() <= wanted.len() && queue.iter().eq(&wanted[..queue.len()]);
        if same && (queue.len() >= LOW || queue.len() == wanted.len()) {
            return;
        }
        there.there = Some(wanted.iter().copied().collect());
        let tracks = self.tracks_of(&wanted);
        self.ask_elsewhere(Command::Upcoming(tracks));
    }

    /// Another device says what it plays and what follows.
    pub(super) fn take_told(&mut self, from: &str, list: List) {
        let asked = self
            .remote
            .elsewhere
            .as_ref()
            .is_some_and(|there| there.id == from && there.there.is_none());
        let current = self.playing.as_ref().map(Track::key);
        // It has gone on since: it is asked again for what plays now.
        if !asked || list.tracks.first().map(Track::key) != current {
            return;
        }
        self.take_queue(list.tracks, 0);
        let keys = self.following_keys();
        let stamp = (self.play_order.revision(), current, self.allow_queue_wrap());
        if let Some(there) = &mut self.remote.elsewhere {
            there.there = Some(keys.into_iter().collect());
            there.stamp = Some(stamp);
        }
    }

    /// The queue is `tracks`, in this order; the one at `index` plays.
    fn take_queue(&mut self, tracks: Vec<Track>, index: usize) {
        let Some(current) = tracks.get(index).cloned() else {
            return;
        };
        self.unavailable_playback.clear();
        self.cancel_delayed_advance();
        self.leave_mix();
        self.play_order.clear_queued();
        self.queued_tracks.clear();
        self.replace_play_queue_from(Some(tracks), ORIGIN.into());
        let keys = self.playback_keys();
        // The list is in its order already. Not saved: the user's own choice
        // is back with the next start.
        self.play_order.set_shuffle(false, &keys, None);
        self.play_order.reset_source(&keys, None);
        self.play_order.select_source(current.key());
        self.play_order.sync(&keys, Some(current.key()));
        self.selected = Some(current.key());
        self.playing = Some(current);
        self.track_view_cache.invalidate();
    }

    /// Another device gives this computer music to play.
    pub(super) fn take_start(&mut self, ctx: &egui::Context, list: List) {
        let Some(first) = list.tracks.first().map(Track::key) else {
            return;
        };
        if self.session.is_none() {
            return;
        }
        crate::diagnostics::event("remote", "playing comes from another device");
        self.remote.elsewhere = None;
        self.silence();
        self.take_queue(list.tracks, 0);
        if list.playing {
            self.play_track_at(ctx, first, list.position);
        } else {
            self.finished_handled = false;
            self.resume_position = self
                .playing
                .as_ref()
                .map(|track| bounded_track_position(list.position, track.duration));
        }
        ctx.request_repaint();
    }

    /// What follows the playing track is this now.
    pub(super) fn take_upcoming(&mut self, tracks: Vec<Track>) {
        let Some(current) = self.playing.clone() else {
            return;
        };
        let key = current.key();
        let follows: HashSet<_> = tracks.iter().map(Track::key).collect();
        // What was before it stays there for Previous.
        let before = self.play_queue.iter().flatten();
        let mut queue: Vec<_> = before
            .take_while(|track| track.key() != key)
            .filter(|track| !follows.contains(&track.key()))
            .cloned()
            .collect();
        if self.play_order.shuffle() || self.play_order.is_queued_current(key) {
            queue.clear();
        }
        queue.drain(..queue.len().saturating_sub(LIST));
        let index = queue.len();
        queue.push(current);
        queue.extend(tracks.into_iter().filter(|track| track.key() != key));
        self.take_queue(queue, index);
    }

    /// What plays here and what follows, for a device that asks.
    pub(super) fn told_list(&mut self) -> Option<List> {
        self.synchronize_order();
        self.list_from(self.playback_snapshot().position, self.shows_pause())
    }

    /// While another device plays: its name, at the right of `room`, and the
    /// way to the list of devices. Without room for all of it only the name
    /// stays, cut short if it must be.
    pub(super) fn elsewhere_pill(&self, ui: &mut egui::Ui, room: egui::Rect) {
        let Some(there) = &self.remote.elsewhere else {
            return;
        };
        let t = |ru, en| self.language.text(ru, en);
        let text = if there.offline() {
            format!("{} {}", there.name, t("не в сети", "is offline"))
        } else {
            format!("{} {}", t("Играет на", "Playing on"), there.name)
        };
        let font = egui::TextStyle::Small.resolve(ui.style());
        let most = room.width() - PILL_SIDES;
        if most < PILL_TEXT {
            return;
        }
        let color = theme::accent();
        let mut galley = ui
            .painter()
            .layout_no_wrap(text.clone(), font.clone(), color);
        if galley.size().x > most {
            let mut job = egui::text::LayoutJob::simple_singleline(there.name.clone(), font, color);
            job.wrap = egui::text::TextWrapping::truncate_at_width(most);
            galley = ui.painter().layout_job(job);
        }
        let pixel = ui.pixels_per_point();
        let snapped = |value: f32| (value * pixel).round() / pixel;
        let size = egui::vec2((galley.size().x + PILL_SIDES).ceil(), PILL_HEIGHT);
        let rect = egui::Rect::from_min_size(
            egui::pos2(
                snapped(room.right() - size.x),
                snapped(room.center().y - size.y * 0.5),
            ),
            size,
        );
        let response = ui.interact(rect, ui.id().with("elsewhere"), Sense::click());
        response.widget_info(|| {
            egui::WidgetInfo::labeled(egui::WidgetType::Button, true, text.as_str())
        });
        let lit = response.hovered() || response.has_focus();
        ui.painter().rect_filled(
            rect,
            PILL_HEIGHT * 0.5,
            color.gamma_multiply(if lit { 0.24 } else { 0.14 }),
        );
        let icon = egui::Rect::from_center_size(
            rect.left_center() + egui::vec2(15.0, 0.0),
            egui::Vec2::splat(14.0),
        );
        icons::paint(ui.painter(), icon, Icon::Devices, color);
        let at = egui::Align2::LEFT_CENTER
            .anchor_size(rect.left_center() + egui::vec2(26.0, 0.0), galley.size());
        ui.painter().galley(at.min, galley, color);
        release_pointer_focus(&response);
        if response.clicked() {
            remote_app::open_list(ui.ctx());
        }
    }
}

const PILL_HEIGHT: f32 = 22.0;
/// The icon and the space round it and the text.
const PILL_SIDES: f32 = 36.0;
/// With less room for the name there is no pill: the button of devices is lit.
const PILL_TEXT: f32 = 36.0;
