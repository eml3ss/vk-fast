//! Plays a list of tracks by itself: finds where each one plays from, goes on
//! to the next one at its end, prepares that one ahead, and tries again or
//! moves on when a track fails. It lives on a thread of its own and needs no
//! window, so a list goes on with the screen off.
//!
//! The application tells it what to do and is told that something changed
//! (the callback of [`Conductor::new`]); it then reads [`Conductor::now`].
//! The desktop does the same work itself (`app/playback_app.rs`): there it is
//! bound to the pages and to mixes.
use std::{
    collections::{HashMap, HashSet},
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, RecvTimeoutError, Sender},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use crate::{
    audio::{
        audio_cache::{AudioCache, CacheKey},
        equalizer::Gains,
        find::{self, Wanted},
        local_music,
        media_decoder::Sound,
        play_order::{PlaybackOrder, RepeatMode, TrackKey},
        playback::{self, Link, PlaybackError, PlaybackState, Player},
        pulse::Levels,
        quality::{self, Format},
    },
    model::Track,
    vk::api::{ApiClient, ApiError},
};

#[cfg(test)]
mod tests;
#[cfg(test)]
pub(crate) use tests::track as test_track;

/// How long before the end of a track the next one is prepared.
const PREPARE: f64 = 10.0;
/// How often a track that is about to sound is looked at, and one that plays.
const LOADING_LOOK: Duration = Duration::from_millis(100);
const PLAYING_LOOK: Duration = Duration::from_secs(1);
/// How long after a failure a track is tried again.
const RETRY_DELAY: Duration = Duration::from_millis(if crate::TESTING { 20 } else { 1500 });
/// Seconds a track plays past the place it broke off to count as fine.
const PLAYED_ON: f64 = 10.0;
/// Failing tracks skipped in a row before the list stops.
const MAX_SKIPS: u8 = 3;
/// "Previous" starts a track over once this much of it has played.
const START_OVER: f64 = 3.0;

/// Finds where tracks play from. Called on a worker thread.
pub trait Source: Send + Sync + 'static {
    /// `again`: the last link did not work.
    fn find(
        &self,
        track: &Track,
        again: bool,
        canceled: &AtomicBool,
    ) -> Result<(CacheKey, Link), ApiError>;
}

/// The cache, VK and the files on this device.
pub struct Library {
    pub client: ApiClient,
    /// The signed-in account.
    pub owner: i64,
    pub cache: Option<AudioCache>,
}

impl Source for Library {
    fn find(
        &self,
        track: &Track,
        again: bool,
        canceled: &AtomicBool,
    ) -> Result<(CacheKey, Link), ApiError> {
        let key = CacheKey {
            account_id: self.owner,
            owner_id: track.owner_id,
            track_id: track.id,
            duration: track.duration,
            format: Format::Mp3,
        };
        if local_music::is_local(track) {
            let file = track.url.clone().ok_or(ApiError::NoStream)?;
            return Ok((key, Some(file).into()));
        }
        let cache = self.cache.as_ref();
        if !again && cache.is_some_and(|cache| find::decoded_whole(cache, &key)) {
            return Ok((key, Link::default()));
        }
        let reachable = if self.client.verified() {
            Ok(())
        } else {
            Err(ApiError::Unverified)
        };
        let wanted = Wanted::to_play(quality::current());
        find::find(cache, key, wanted, reachable, || {
            find::ask_vk(&self.client, self.owner, track.key(), again, canceled)
        })
    }
}

/// What plays, for the screen and the system's controls.
#[derive(Clone, Debug)]
pub struct Now {
    pub track: Option<Track>,
    /// `Loading` also while the track is looked for.
    pub state: PlaybackState,
    pub position: f64,
    /// Up to where it is ready to play.
    pub buffered_until: f64,
    pub shuffle: bool,
    pub repeat: RepeatMode,
    /// Why the track does not play, when it could not be found.
    pub error: Option<ApiError>,
    /// How many tracks are left after this one.
    pub left: usize,
    /// The list has run out, and [`Conductor::extend`] makes it go on.
    pub waits_for_more: bool,
}

/// A track that comes next.
#[derive(Clone, Debug)]
pub struct Next {
    pub track: Track,
    /// Added by hand: the number [`Conductor::remove`] takes.
    pub added: Option<u64>,
    /// The tracks it can be moved among; `None`: it keeps its place.
    pub group: Option<Group>,
}

/// What comes next stands in up to three groups, one after another.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Group {
    /// Added to play right after the current track.
    Next,
    /// The rest of the list.
    List,
    /// Added to play after the list.
    End,
}

/// What a later session needs to go on from here: for
/// [`cue`](Conductor::cue), and the tracks added by hand after it.
#[derive(Clone, Debug)]
pub struct Left {
    /// The list, with the current track at `at` even when it was added to it
    /// by hand.
    pub tracks: Vec<Track>,
    pub at: usize,
    pub position: f64,
    pub added: Vec<Track>,
    pub at_end: Vec<Track>,
}

/// A track being looked for.
struct Search {
    number: u64,
    canceled: Arc<AtomicBool>,
}

impl Drop for Search {
    fn drop(&mut self) {
        self.canceled.store(true, Ordering::Release);
    }
}

/// The next track, found ahead of its start.
struct Ahead {
    from: TrackKey,
    key: TrackKey,
    search: Option<Search>,
    /// Held by the player, paused and with its first seconds decoded.
    found: Option<(CacheKey, Link)>,
}

/// A track's second try, and the tracks given up in a row.
#[derive(Default)]
struct Retry {
    /// The list came to the current track by itself.
    automatic: bool,
    retried: bool,
    /// The failure is dealt with: tried again, skipped or shown.
    settled: bool,
    due: Option<(f64, Instant)>,
    broke_at: f64,
    skipped: u8,
}

/// What the callback tells about, apart from the position.
#[derive(Clone, PartialEq)]
struct Seen {
    key: Option<TrackKey>,
    starts: u64,
    state: PlaybackState,
    error: Option<ApiError>,
    order: u64,
    waits_for_more: bool,
}

struct Inner {
    player: Player,
    order: PlaybackOrder,
    tracks: HashMap<TrackKey, Track>,
    keys: Vec<TrackKey>,
    /// More of the list can still come (`extend`).
    more: bool,
    waits_for_more: bool,
    current: Option<Track>,
    /// Looked for now.
    search: Option<Search>,
    ahead: Option<Ahead>,
    /// The track that was given to the player last, as it is kept.
    sounding: Option<CacheKey>,
    /// The last number given to a search.
    number: u64,
    /// How many times a track was started.
    starts: u64,
    /// Where the track starts once it is found, or once it is resumed.
    from: Option<f64>,
    /// Paused before it could sound.
    held: bool,
    error: Option<ApiError>,
    /// The end of the current track is dealt with.
    ended: bool,
    retry: Retry,
    seen: Option<Seen>,
}

struct Shared {
    inner: Mutex<Inner>,
    source: Arc<dyn Source>,
    changed: Box<dyn Fn() + Send + Sync>,
    wake: Sender<()>,
    closed: AtomicBool,
}

/// See the module. All calls return at once: none waits for the network.
pub struct Conductor {
    shared: Arc<Shared>,
    worker: Option<JoinHandle<()>>,
}

impl Conductor {
    /// `changed` is called, from any thread, whenever [`now`](Self::now) says
    /// something else, except for the position moving on. Call back into the
    /// conductor from it freely. `None` without a thread to run on.
    pub fn new(
        player: Player,
        source: impl Source,
        changed: impl Fn() + Send + Sync + 'static,
    ) -> Option<Self> {
        let (wake, woken) = mpsc::channel();
        let ended = wake.clone();
        player.on_end(move || {
            let _ = ended.send(());
        });
        let shared = Arc::new(Shared {
            inner: Mutex::new(Inner {
                player,
                order: PlaybackOrder::default(),
                tracks: HashMap::new(),
                keys: Vec::new(),
                more: false,
                waits_for_more: false,
                current: None,
                search: None,
                ahead: None,
                sounding: None,
                number: 0,
                starts: 0,
                from: None,
                held: false,
                error: None,
                ended: false,
                retry: Retry::default(),
                seen: None,
            }),
            source: Arc::new(source),
            changed: Box::new(changed),
            wake,
            closed: AtomicBool::new(false),
        });
        let worker = {
            let shared = shared.clone();
            thread::Builder::new()
                .name("vk-conductor".into())
                .spawn(move || shared.run(&woken))
                .ok()?
        };
        Some(Self {
            shared,
            worker: Some(worker),
        })
    }

    /// Plays `tracks` from the one at `start`, or from the first in order
    /// (any of them with Shuffle on). `more`: the list goes on, see
    /// [`extend`](Self::extend).
    pub fn play(&self, tracks: Vec<Track>, start: Option<usize>, more: bool) {
        self.act(|inner, shared| {
            if let Some(key) = inner.take_list(tracks, start, more) {
                inner.start(shared, key, 0.0, false, false);
            }
        });
    }

    /// Shows `tracks` with the one at `start` paused at `position`, as the
    /// last session left them. Nothing is asked of VK until it is resumed.
    pub fn cue(&self, tracks: Vec<Track>, start: usize, position: f64, more: bool) {
        self.act(|inner, _| {
            let Some(key) = inner.take_list(tracks, Some(start), more) else {
                return;
            };
            inner.player.stop();
            inner.search = None;
            inner.error = None;
            inner.retry = Retry::default();
            inner.ended = false;
            inner.held = true;
            inner.from = Some(position.max(0.0));
            inner.current = inner.tracks.get(&key).cloned();
        });
    }

    /// Says something else whenever [`left`](Self::left) would, except for
    /// the position moving on.
    pub fn stamp(&self) -> Option<(TrackKey, u64, usize)> {
        let inner = self.shared.lock();
        let current = inner.current.as_ref()?.key();
        Some((current, inner.order.revision(), inner.keys.len()))
    }

    /// Nothing has been started yet: what shows was [`cue`](Self::cue)d.
    pub fn untouched(&self) -> bool {
        self.shared.lock().starts == 0
    }

    /// Where playback is now, to be kept for a later session.
    pub fn left(&self) -> Option<Left> {
        let inner = self.shared.lock();
        let current = inner.current.clone()?;
        let key = current.key();
        let known = |key: &TrackKey| inner.tracks.get(key).cloned();
        let mut tracks: Vec<Track> = inner.keys.iter().filter_map(known).collect();
        let place = |tracks: &[Track], key| tracks.iter().position(|track| track.key() == key);
        let at = place(&tracks, key).unwrap_or_else(|| {
            // Added by hand: it stands before what the list goes on with.
            let back = inner.order.history_ahead(Some(key));
            let next = inner.order.upcoming(Some(key), false).into_iter();
            let next = next.skip(back).find(|next| next.queued_id.is_none());
            let at = next.and_then(|next| place(&tracks, next.key));
            let at = at.unwrap_or(tracks.len());
            tracks.insert(at, current);
            at
        });
        let by_hand = |entry: &crate::audio::play_order::Queued| known(&entry.key);
        Some(Left {
            tracks,
            at,
            position: inner.position(),
            added: inner.order.queued().iter().filter_map(by_hand).collect(),
            at_end: inner.order.tail().iter().filter_map(by_hand).collect(),
        })
    }

    /// More of the same list; `more`: there is still some left after these. A
    /// list that had run out goes on with them.
    pub fn extend(&self, tracks: Vec<Track>, more: bool) {
        self.act(|inner, shared| {
            inner.add(tracks);
            inner.more = more;
            inner.sync();
            if std::mem::take(&mut inner.waits_for_more) {
                inner.advance(shared, true);
            }
        });
    }

    /// Plays `track` after the current one.
    pub fn play_next(&self, track: Track) {
        self.add_by_hand(track, PlaybackOrder::enqueue);
    }

    /// Plays `track` after the whole list.
    pub fn play_last(&self, track: Track) {
        self.add_by_hand(track, PlaybackOrder::append);
    }

    fn add_by_hand(&self, track: Track, add: fn(&mut PlaybackOrder, TrackKey) -> bool) {
        self.act(|inner, shared| {
            let key = track.key();
            if track.unavailable == Some(true) {
                return;
            }
            inner.tracks.insert(key, track);
            if add(&mut inner.order, key)
                && inner.current.is_none()
                && let Some(key) = inner.order.start_queued(None)
            {
                inner.start(shared, key, 0.0, false, false);
            }
        });
    }

    /// Takes a track added by hand out of the queue ([`Next::added`]).
    pub fn remove(&self, added: u64) {
        self.act(|inner, _| inner.order.remove_queued(added));
    }

    /// The tracks that come next, in the order they will play.
    pub fn upcoming(&self) -> Vec<Next> {
        let inner = self.shared.lock();
        let current = inner.current.as_ref().map(Track::key);
        let upcoming = inner.order.upcoming(current, !inner.more);
        let back = inner.order.history_ahead(current);
        let list = inner.order.source_reorderable(current);
        let next = |(index, next): (usize, crate::audio::play_order::Upcoming)| {
            Some(Next {
                track: inner.tracks.get(&next.key)?.clone(),
                added: next.queued_id,
                group: match next.queued_id {
                    _ if index < back => None,
                    Some(_) if next.at_end => Some(Group::End),
                    Some(_) => Some(Group::Next),
                    None => list.then_some(Group::List),
                },
            })
        };
        upcoming.into_iter().enumerate().filter_map(next).collect()
    }

    /// Moves a track of [`upcoming`](Self::upcoming) to the place of another
    /// of its group. The library or the playlist it came from stays as it is.
    pub fn move_upcoming(&self, from: usize, to: usize) -> bool {
        let next = self.upcoming();
        let (Some(moved), Some(other)) = (next.get(from), next.get(to)) else {
            return false;
        };
        let Some(group) = moved
            .group
            .filter(|_| from != to && moved.group == other.group)
        else {
            return false;
        };
        let (key, other) = (moved.track.key(), other.track.key());
        let first = next.iter().position(|next| next.group == Some(group));
        let first = first.unwrap_or_default();
        let mut done = false;
        self.act(|inner, _| {
            done = match group {
                Group::Next => inner.order.move_queued(from - first, to - first),
                Group::End => inner.order.move_appended(from - first, to - first),
                Group::List if inner.order.shuffle() => {
                    inner.order.move_remaining(key, other, to > from)
                }
                Group::List => inner.move_key(key, other, to > from),
            };
        });
        done
    }

    /// Plays the track at `position` of [`upcoming`](Self::upcoming) now.
    pub fn jump(&self, position: usize) {
        self.act(|inner, shared| {
            let current = inner.sync();
            if let Some(key) = inner.order.jump_to(position, current, !inner.more) {
                inner.start(shared, key, 0.0, false, false);
            }
        });
    }

    pub fn pause(&self) {
        self.act(|inner, _| inner.pause());
    }

    pub fn resume(&self) {
        self.act(|inner, shared| inner.resume(shared));
    }

    pub fn toggle(&self) {
        self.act(|inner, shared| match inner.state() {
            PlaybackState::Playing | PlaybackState::Loading => inner.pause(),
            _ => inner.resume(shared),
        });
    }

    pub fn next(&self) {
        self.act(|inner, shared| {
            inner.leave_repeat_one();
            inner.advance(shared, false);
        });
    }

    /// Starts the track over, or plays the one before it when this one has
    /// only begun.
    pub fn previous(&self) {
        self.act(|inner, shared| {
            if inner.position() > START_OVER {
                inner.seek(0.0);
            } else {
                inner.go_back(shared);
            }
        });
    }

    /// Plays the track before this one, however long this one has played: a
    /// swipe to the cover [`before`](Self::before) showed.
    pub fn back(&self) {
        self.act(|inner, shared| inner.go_back(shared));
    }

    /// The track [`back`](Self::back) would play. Changes nothing.
    pub fn before(&self) -> Option<Track> {
        let inner = self.shared.lock();
        let current = inner.current.as_ref()?.key();
        let key = if inner.order.repeat() == RepeatMode::One {
            // A press turns it into repeating the list, which has one before
            // the first too.
            let mut order = inner.order.clone();
            order.set_repeat(RepeatMode::All);
            order.previous(current, !inner.more)
        } else {
            inner.order.previous(current, !inner.more)
        }?;
        inner.tracks.get(&key).cloned()
    }

    pub fn seek(&self, position: f64) {
        self.act(|inner, _| inner.seek(position));
    }

    pub fn set_shuffle(&self, on: bool) {
        self.act(|inner, _| {
            let current = inner.current.as_ref().map(Track::key);
            let keys = std::mem::take(&mut inner.keys);
            inner.order.set_shuffle(on, &keys, current);
            inner.keys = keys;
        });
    }

    pub fn set_repeat(&self, repeat: RepeatMode) {
        self.act(|inner, _| inner.order.set_repeat(repeat));
    }

    pub fn set_volume(&self, volume: f32) {
        self.shared.lock().player.set_volume(volume);
    }

    pub fn set_equalizer(&self, enabled: bool, gains: &Gains) {
        self.shared.lock().player.set_equalizer(enabled, gains);
    }

    /// Evens the loudness of tracks out, from the next one on.
    pub fn set_normalization(&self, enabled: bool) {
        self.shared.lock().player.set_normalization(enabled);
    }

    /// Stops and forgets the list, as on signing out.
    pub fn clear(&self) {
        self.act(|inner, _| {
            inner.player.stop();
            inner.search = None;
            inner.drop_ahead();
            inner.order.clear_queued();
            inner.order.reset_source(&[], None);
            inner.tracks.clear();
            inner.keys.clear();
            inner.more = false;
            inner.waits_for_more = false;
            inner.current = None;
            inner.from = None;
            inner.held = false;
            inner.error = None;
            inner.retry = Retry::default();
        });
    }

    pub fn now(&self) -> Now {
        let inner = self.shared.lock();
        let snapshot = inner.player.snapshot();
        let position = inner.from.unwrap_or(snapshot.position);
        let current = inner.current.as_ref().map(Track::key);
        Now {
            track: inner.current.clone(),
            state: inner.state(),
            position,
            buffered_until: snapshot.buffered_until.max(position),
            shuffle: inner.order.shuffle(),
            repeat: inner.order.repeat(),
            error: inner.trouble(),
            left: current.map_or(0, |key| inner.order.remaining_after(key)),
            waits_for_more: inner.waits_for_more,
        }
    }

    /// What the current track sounds like; `None` until its decoder knows.
    pub fn sound(&self) -> Option<Sound> {
        let inner = self.shared.lock();
        let current = inner.current.as_ref()?.key();
        let key = inner.sounding?;
        ((key.owner_id, key.track_id) == current)
            .then(|| playback::sound(key))
            .flatten()
    }

    /// See [`Player::levels`].
    pub fn levels(&self, ago: f64) -> Option<Levels> {
        self.shared.lock().player.levels(ago)
    }

    /// Does `what` and lets the thread look at what came of it.
    fn act<R>(&self, what: impl FnOnce(&mut Inner, &Arc<Shared>) -> R) -> R {
        let mut inner = self.shared.lock();
        let result = what(&mut inner, &self.shared);
        self.shared.told(inner);
        let _ = self.shared.wake.send(());
        result
    }
}

impl Drop for Conductor {
    fn drop(&mut self) {
        self.shared.closed.store(true, Ordering::Release);
        {
            let mut inner = self.shared.lock();
            inner.search = None;
            inner.ahead = None;
            inner.player.stop();
        }
        let _ = self.shared.wake.send(());
        if let Some(worker) = self.worker.take()
            // The last owner may be a callback on that very thread.
            && worker.thread().id() != thread::current().id()
        {
            let _ = worker.join();
        }
    }
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Lets go of `inner` and calls back if it says something new.
    fn told(&self, mut inner: MutexGuard<'_, Inner>) {
        let seen = Seen {
            key: inner.current.as_ref().map(Track::key),
            starts: inner.starts,
            state: inner.state(),
            error: inner.trouble(),
            order: inner.order.revision(),
            waits_for_more: inner.waits_for_more,
        };
        let new = inner.seen.as_ref() != Some(&seen);
        inner.seen = Some(seen);
        drop(inner);
        if new && !self.closed.load(Ordering::Acquire) {
            (self.changed)();
        }
    }

    fn run(self: &Arc<Self>, woken: &Receiver<()>) {
        let mut wait = None;
        loop {
            let asked = match wait {
                Some(wait) => woken.recv_timeout(wait),
                None => woken.recv().map_err(|_| RecvTimeoutError::Disconnected),
            };
            if self.closed.load(Ordering::Acquire) || asked == Err(RecvTimeoutError::Disconnected) {
                return;
            }
            while woken.try_recv().is_ok() {}
            let mut inner = self.lock();
            wait = inner.look(self, Instant::now());
            self.told(inner);
        }
    }

    /// The search `number` is over.
    fn found(self: &Arc<Self>, number: u64, result: Result<(CacheKey, Link), ApiError>) {
        if self.closed.load(Ordering::Acquire) {
            return;
        }
        let mut inner = self.lock();
        if inner
            .search
            .as_ref()
            .is_some_and(|own| own.number == number)
        {
            inner.search = None;
            match result {
                Ok((key, link)) => inner.begin(key, link),
                Err(error) => {
                    crate::diagnostics::event("playback", "conductor: track not found");
                    inner.error = Some(error);
                }
            }
        } else if let Some(ahead) = &mut inner.ahead
            && ahead
                .search
                .as_ref()
                .is_some_and(|own| own.number == number)
        {
            ahead.search = None;
            // Not found, it is looked for again when its time comes.
            if let Ok((key, link)) = result {
                ahead.found = Some((key, link.clone()));
                inner.player.preload_cached(key, link);
            }
        }
        self.told(inner);
        let _ = self.wake.send(());
    }
}

/// A failure that may pass on its own: the network or VK's server.
fn transient(error: &ApiError) -> bool {
    error.passes()
        || matches!(
            error,
            ApiError::Network | ApiError::Timeout | ApiError::Http(500..=599)
        )
}

impl Inner {
    fn state(&self) -> PlaybackState {
        if self.current.is_none() {
            PlaybackState::Stopped
        } else if self.held {
            PlaybackState::Paused
        } else if self.search.is_some() || self.retry.due.is_some() {
            PlaybackState::Loading
        } else {
            self.player.snapshot().state
        }
    }

    fn position(&self) -> f64 {
        self.from.unwrap_or_else(|| self.player.snapshot().position)
    }

    fn add(&mut self, tracks: Vec<Track>) {
        let mut known: HashSet<_> = self.keys.iter().copied().collect();
        for track in tracks {
            let key = track.key();
            if track.unavailable != Some(true) && known.insert(key) {
                self.keys.push(key);
            }
            self.tracks.insert(key, track);
        }
    }

    fn move_key(&mut self, key: TrackKey, other: TrackKey, after: bool) -> bool {
        let place = |keys: &[TrackKey], key| keys.iter().position(|known| *known == key);
        let (Some(from), true) = (place(&self.keys, key), key != other) else {
            return false;
        };
        if place(&self.keys, other).is_none() {
            return false;
        }
        self.keys.remove(from);
        let at = place(&self.keys, other).unwrap_or_default() + usize::from(after);
        self.keys.insert(at, key);
        self.sync();
        true
    }

    /// Why the track does not play, unless it is about to be tried again.
    fn trouble(&self) -> Option<ApiError> {
        self.error
            .clone()
            .filter(|_| self.retry.due.is_none() && self.retry.settled)
    }

    /// A new list, and the track of it to begin with.
    fn take_list(
        &mut self,
        tracks: Vec<Track>,
        start: Option<usize>,
        more: bool,
    ) -> Option<TrackKey> {
        let chosen = start.and_then(|start| tracks.get(start)).map(Track::key);
        // What was added by hand still plays after the new list's first track.
        let by_hand = self.order.queued().iter().chain(self.order.tail());
        let by_hand: HashSet<_> = by_hand.map(|entry| entry.key).collect();
        self.tracks.retain(|key, _| by_hand.contains(key));
        self.keys.clear();
        self.add(tracks);
        self.more = more;
        self.waits_for_more = false;
        self.drop_ahead();
        self.current = None;
        self.order.reset_source(&self.keys, None);
        let key = chosen.or_else(|| self.order.first())?;
        self.order.select_source(key);
        Some(key)
    }

    /// Tells the order of the list as it is now; returns the current track.
    fn sync(&mut self) -> Option<TrackKey> {
        let current = self.current.as_ref().map(Track::key);
        self.order.sync(&self.keys, current);
        current
    }

    fn look_for(&mut self, shared: &Arc<Shared>, track: Track, again: bool) -> Option<Search> {
        self.number += 1;
        let number = self.number;
        let canceled = Arc::new(AtomicBool::new(false));
        let search = Search {
            number,
            canceled: canceled.clone(),
        };
        let shared = shared.clone();
        thread::Builder::new()
            .name("vk-resolve-audio".into())
            .spawn(move || {
                let result = shared.source.find(&track, again, &canceled);
                if !canceled.load(Ordering::Acquire) {
                    shared.found(number, result);
                }
            })
            .ok()?;
        Some(search)
    }

    /// Starts the track `key`. `automatic`: the list came to it by itself.
    fn start(
        &mut self,
        shared: &Arc<Shared>,
        key: TrackKey,
        position: f64,
        automatic: bool,
        again: bool,
    ) {
        let Some(track) = self.tracks.get(&key).cloned() else {
            return;
        };
        self.search = None;
        self.order.sync(&self.keys, Some(key));
        self.order.record_played(key);
        self.starts += 1;
        self.waits_for_more = false;
        self.held = false;
        self.error = None;
        self.ended = false;
        self.from = Some(position.max(0.0));
        self.retry = Retry {
            automatic,
            retried: again,
            broke_at: if again { self.retry.broke_at } else { 0.0 },
            // Chosen by hand, a track begins the count anew.
            skipped: if automatic || again {
                self.retry.skipped
            } else {
                0
            },
            ..Retry::default()
        };
        self.current = Some(track.clone());
        if track.unavailable == Some(true) {
            self.player.stop();
            self.drop_ahead();
            self.error = Some(ApiError::NoStream);
            return;
        }
        // Prepared for this very moment, it replaces the ended one without a
        // gap: a stop would close it.
        let ready = !again
            && position == 0.0
            && self.player.snapshot().state == PlaybackState::Ended
            && self.ahead.as_ref().is_some_and(|ahead| ahead.key == key);
        if ready && let Some(ahead) = self.ahead.take() {
            if let Some((key, link)) = ahead.found {
                self.begin(key, link);
                return;
            }
            if ahead.search.is_some() {
                self.player.stop();
                self.search = ahead.search;
                return;
            }
        }
        self.drop_ahead();
        self.player.stop();
        self.search = self.look_for(shared, track, again);
        if self.search.is_none() {
            self.error = Some(ApiError::Temporary);
        }
    }

    /// Plays the current track from where it was found.
    fn begin(&mut self, key: CacheKey, link: Link) {
        let Some(position) = self.from.take() else {
            return;
        };
        self.sounding = Some(key);
        self.player.play_cached(key, link, position);
    }

    fn drop_ahead(&mut self) {
        if let Some(ahead) = self.ahead.take()
            && ahead.found.is_some()
        {
            self.player.drop_preload();
        }
    }

    fn leave_repeat_one(&mut self) -> bool {
        let repeated = self.order.repeat() == RepeatMode::One && self.current.is_some();
        if repeated {
            self.order.set_repeat(RepeatMode::All);
        }
        repeated
    }

    /// Plays the track before the current one, or this one from its start when
    /// there is none.
    fn go_back(&mut self, shared: &Arc<Shared>) {
        let Some(current) = self.sync() else { return };
        let repeated = self.leave_repeat_one();
        if let Some(key) = self.order.advance_previous(current, !self.more) {
            self.start(shared, key, 0.0, false, false);
            return;
        }
        if repeated {
            self.order.set_repeat(RepeatMode::One);
        }
        self.seek(0.0);
    }

    /// On to the next track. `end`: the current one is over.
    fn advance(&mut self, shared: &Arc<Shared>, end: bool) {
        let Some(current) = self.sync() else {
            if let Some(key) = self.order.first() {
                self.start(shared, key, 0.0, false, false);
            }
            return;
        };
        if let Some(key) = self.order.advance_next(current, !self.more, end) {
            self.start(shared, key, 0.0, end, false);
        } else if self.more {
            self.waits_for_more = true;
        }
    }

    fn pause(&mut self) {
        let Some(from) = self.from.or(self.retry.due.map(|(position, _)| position)) else {
            self.player.pause();
            return;
        };
        if self.current.is_some() {
            self.search = None;
            self.retry.due = None;
            self.from = Some(from);
            self.held = true;
        }
    }

    fn resume(&mut self, shared: &Arc<Shared>) {
        let Some(current) = self.sync() else {
            self.advance(shared, false);
            return;
        };
        let state = self.player.snapshot().state;
        if self.held || self.error.is_some() {
            let from = self.from.unwrap_or(0.0);
            self.start(shared, current, from, false, false);
        } else if state == PlaybackState::Ended {
            self.start(shared, current, 0.0, false, false);
        } else if matches!(state, PlaybackState::Failed(_) | PlaybackState::Stopped)
            && self.search.is_none()
        {
            let position = self.position();
            self.start(shared, current, position, false, false);
        } else {
            self.player.resume();
        }
    }

    fn seek(&mut self, position: f64) {
        let Some(track) = &self.current else { return };
        if !position.is_finite() {
            return;
        }
        let end = if track.duration == 0 {
            f64::MAX
        } else {
            f64::from(track.duration)
        };
        let position = position.clamp(0.0, end);
        self.ended = false;
        if let Some(from) = &mut self.from {
            *from = position;
        } else if let Some((from, _)) = &mut self.retry.due {
            *from = position;
        } else {
            self.player.seek(position);
        }
    }

    /// Looks at what plays; returns when to look again, if nothing calls.
    fn look(&mut self, shared: &Arc<Shared>, now: Instant) -> Option<Duration> {
        self.current.as_ref()?;
        if self.held {
            return None;
        }
        if let Some((position, at)) = self.retry.due {
            if now < at {
                return Some(at - now);
            }
            self.retry.due = None;
            let key = self.sync()?;
            crate::diagnostics::event("playback", "conductor: once more with a fresh link");
            let automatic = self.retry.automatic;
            self.start(shared, key, position, automatic, true);
        }
        if self.search.is_some() {
            return None;
        }
        self.recover(shared, now);
        let snapshot = self.player.snapshot();
        if self.search.is_none()
            && self.error.is_none()
            && snapshot.state == PlaybackState::Ended
            && !self.ended
        {
            self.ended = true;
            crate::diagnostics::event("playback", "conductor: track ended; advancing");
            self.advance(shared, true);
        }
        self.prepare(shared);
        if let Some((_, at)) = self.retry.due {
            return Some(at.saturating_duration_since(now));
        }
        match self.player.snapshot().state {
            _ if self.search.is_some() => None,
            PlaybackState::Loading => Some(LOADING_LOOK),
            PlaybackState::Playing => Some(PLAYING_LOOK),
            _ => None,
        }
    }

    /// Tries a failed track once more, then skips it, when the list came to it
    /// by itself: nobody may be there to do it.
    fn recover(&mut self, shared: &Arc<Shared>, now: Instant) {
        let snapshot = self.player.snapshot();
        if snapshot.state == PlaybackState::Playing && self.error.is_none() {
            self.retry.skipped = 0;
            if self.retry.retried && snapshot.position > self.retry.broke_at + PLAYED_ON {
                self.retry.retried = false;
                self.retry.settled = false;
            }
        }
        if self.retry.settled {
            return;
        }
        let (position, may_pass) = match (&self.error, &snapshot.state) {
            (Some(error), _) => (self.from.unwrap_or(0.0), transient(error)),
            (None, PlaybackState::Failed(PlaybackError::Decoder)) => (snapshot.position, true),
            _ => return,
        };
        // Signed out, no other track would play either.
        let alone = !matches!(
            self.error,
            Some(ApiError::Expired | ApiError::NoSession | ApiError::WrongAccount)
        );
        self.retry.settled = true;
        self.retry.broke_at = position;
        if may_pass && !self.retry.retried {
            self.retry.due = Some((position, now + RETRY_DELAY));
        } else if alone && self.retry.automatic && self.retry.skipped < MAX_SKIPS {
            crate::diagnostics::event("playback", "conductor: a failing track is skipped");
            self.retry.skipped += 1;
            let repeats = self.order.repeat() == RepeatMode::One;
            // It would only repeat its failure.
            self.advance(shared, !repeats);
        }
    }

    /// Finds the next track shortly before its time.
    fn prepare(&mut self, shared: &Arc<Shared>) {
        let Some((current, duration)) = self
            .current
            .as_ref()
            .map(|track| (track.key(), f64::from(track.duration)))
        else {
            return;
        };
        let follower = self
            .order
            .next_on_end(current, !self.more)
            .filter(|key| *key != current);
        if let Some(ahead) = &self.ahead {
            if ahead.from == current && Some(ahead.key) == follower {
                return;
            }
            self.drop_ahead();
        }
        let snapshot = self.player.snapshot();
        if snapshot.state != PlaybackState::Playing
            || self.from.is_some()
            // Without a known length there is no telling when it ends.
            || duration == 0.0
            || duration - snapshot.position > PREPARE
        {
            return;
        }
        let Some(next) = follower.and_then(|key| self.tracks.get(&key)).cloned() else {
            return;
        };
        let key = next.key();
        let search = self.look_for(shared, next, false);
        self.ahead = Some(Ahead {
            from: current,
            key,
            search,
            found: None,
        });
    }
}
