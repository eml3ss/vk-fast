//! What plays: lists and VK's endless mixes, on the core's conductor. A mix is
//! continued from a thread here, so it goes on with the screen off.
use std::{
    collections::{HashMap, HashSet},
    sync::{
        Arc, Weak,
        atomic::{AtomicBool, Ordering},
        mpsc::{Receiver, RecvTimeoutError},
    },
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use vk_fast_core::{
    audio::{
        play_order::{RepeatMode, TrackKey},
        playback::PlaybackState,
    },
    diagnostics,
    model::Track,
    vk::{
        api::{ApiClient, ApiError, CatalogMix, MixPage, MixTuning},
        tokens,
    },
};

use crate::{
    Events, Failure, VkFast,
    account::{Signed, lock},
    ends_sign_in,
    home::LIBRARY,
    library::PART,
    say,
};

/// The id of the listener's own mix.
const OWN_MIX: &str = "mix";
/// A mix is asked for more once this many of its tracks are left.
const LEFT: usize = 3;

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct Song {
    /// "<owner>_<id>".
    pub id: String,
    pub title: String,
    pub artist: String,
    pub cover_url: Option<String>,
    pub seconds: u32,
    pub explicit: bool,
    /// VK does not let it be played.
    pub unavailable: bool,
    /// In the listener's own music.
    pub liked: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum Status {
    Nothing,
    Loading,
    Playing,
    Paused,
    Failed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum Repeat {
    Off,
    All,
    One,
}

#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct Now {
    pub song: Option<Song>,
    pub status: Status,
    pub position: f64,
    pub shuffle: bool,
    pub repeat: Repeat,
    /// Why it does not play.
    pub error: Option<String>,
    /// The id of the card it plays from.
    pub from: String,
    /// What that card is called, if anything.
    pub from_title: String,
    /// A mix has no end, no order of its own and nothing to repeat.
    pub endless: bool,
}

/// A track that comes next.
#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct Upcoming {
    pub song: Song,
    /// Added by hand: what `remove_upcoming` takes.
    pub added: Option<u64>,
    /// The tracks it can be moved among: those next to it with the same
    /// number. `None`: it keeps its place.
    pub group: Option<u8>,
}

#[derive(Clone)]
pub(crate) enum MixSource {
    /// With what the listener chose for it.
    Own(Option<MixTuning>),
    Catalog {
        mix: CatalogMix,
        session: u64,
    },
}

impl MixSource {
    fn batch(
        &self,
        client: &ApiClient,
        owner: i64,
        canceled: &AtomicBool,
    ) -> Result<MixPage, ApiError> {
        match self {
            Self::Own(Some(tuning)) => client.vk_mix_tuned(owner, tuning, canceled),
            Self::Own(None) => client.vk_mix(owner, canceled),
            Self::Catalog { mix, session } => client.catalog_mix(owner, mix, *session, canceled),
        }
    }
}

struct Mix {
    source: MixSource,
    known: HashSet<TrackKey>,
}

/// Where the music comes from.
#[derive(Default)]
pub(crate) struct Playing {
    from: String,
    title: String,
    mix: Option<Mix>,
    /// Counts the lists: an answer for an older one is late.
    number: u64,
}

/// What the listener liked or unliked here, over what the tracks say.
#[derive(Default)]
pub(crate) struct Likes {
    changed: HashMap<TrackKey, bool>,
    /// The copies VK made in the listener's music.
    copies: HashMap<TrackKey, TrackKey>,
}

pub(crate) fn song_id((owner, id): TrackKey) -> String {
    format!("{owner}_{id}")
}

impl Signed {
    pub fn liked(&self, track: &Track) -> bool {
        lock(&self.likes)
            .changed
            .get(&track.key())
            .copied()
            .or(track.library_liked)
            .unwrap_or(track.owner_id == self.owner)
    }

    pub fn song(&self, track: &Track) -> Song {
        Song {
            id: song_id(track.key()),
            title: match &track.subtitle {
                Some(subtitle) if !subtitle.is_empty() => format!("{} ({subtitle})", track.title),
                _ => track.title.clone(),
            },
            artist: track.artist.clone(),
            cover_url: track.cover_url.clone(),
            seconds: track.duration,
            explicit: track.explicit,
            unavailable: track.unavailable == Some(true),
            liked: self.liked(track),
        }
    }

    /// More songs of a page that plays go to its end.
    pub fn grow_list(&self, id: &str, tracks: Vec<Track>, more: bool) {
        let playing = lock(&self.playing);
        if playing.from == id {
            self.conductor.extend(tracks, more);
        }
    }

    /// Counts a list about to be loaded: a later one makes it late.
    pub fn claim(&self) -> u64 {
        let mut playing = lock(&self.playing);
        playing.number += 1;
        playing.number
    }

    /// Plays a loaded list, unless another was asked for meanwhile.
    pub fn play_list(
        &self,
        number: u64,
        from: &str,
        tracks: Vec<Track>,
        start: Option<usize>,
        mix: Option<MixSource>,
        more: bool,
    ) {
        let title = if from == OWN_MIX {
            say("VK Микс", "VK Mix")
        } else {
            let home = lock(&self.home);
            let page = from.strip_suffix(PART).unwrap_or(from);
            home.title(page).unwrap_or_default()
        };
        let mut playing = lock(&self.playing);
        if playing.number != number {
            return;
        }
        playing.from = from.to_owned();
        playing.title = title;
        playing.mix = mix.map(|source| Mix {
            source,
            known: tracks.iter().map(Track::key).collect(),
        });
        if playing.mix.is_some() {
            // VK picks the order of a mix.
            self.conductor.set_shuffle(false);
            self.conductor.set_repeat(RepeatMode::Off);
        }
        self.conductor.play(tracks, start, more);
    }

    /// Brings the next tracks of a playing mix when few are left. `Err`: ask
    /// again later.
    fn continue_mix(&self) -> Result<(), ApiError> {
        let now = self.conductor.now();
        if now.track.is_none() || !(now.waits_for_more || now.left < LEFT) {
            return Ok(());
        }
        let (number, source) = {
            let playing = lock(&self.playing);
            let Some(mix) = &playing.mix else {
                return Ok(());
            };
            (playing.number, mix.source.clone())
        };
        let page = self.ask(|client, owner, canceled| source.batch(client, owner, canceled))?;
        let mut playing = lock(&self.playing);
        if playing.number != number {
            return Ok(());
        }
        let Some(mix) = &mut playing.mix else {
            return Ok(());
        };
        let tracks: Vec<_> = page
            .tracks
            .into_iter()
            .filter(|track| mix.known.insert(track.key()))
            .collect();
        diagnostics::event("mix", &format!("continuation new={}", tracks.len()));
        if tracks.is_empty() && page.has_more {
            return Err(ApiError::Pagination);
        }
        if !page.has_more {
            playing.mix = None;
        }
        self.conductor.extend(tracks, page.has_more);
        Ok(())
    }
}

/// Continues the account's mixes for as long as it is signed in. `changes`
/// ends with its conductor.
pub(crate) fn keep_going(signed: Weak<Signed>, changes: Receiver<()>, events: Arc<dyn Events>) {
    let _ = thread::Builder::new().name("vk-mix".into()).spawn(move || {
        let mut again: Option<Instant> = None;
        let mut attempt = 0;
        loop {
            let heard = match again {
                Some(at) => changes.recv_timeout(at.saturating_duration_since(Instant::now())),
                None => changes.recv().map_err(|_| RecvTimeoutError::Disconnected),
            };
            if heard.is_ok()
                && let Some(signed) = signed.upgrade()
            {
                signed.note_recent();
            }
            match heard {
                Err(RecvTimeoutError::Disconnected) => return,
                // VK is left alone until the time set after a failure.
                Ok(()) if again.is_some_and(|at| Instant::now() < at) => continue,
                _ => {}
            }
            while changes.try_recv().is_ok() {}
            let Some(signed) = signed.upgrade() else {
                return;
            };
            match signed.continue_mix() {
                Ok(()) => {
                    again = None;
                    attempt = 0;
                }
                Err(error) if ends_sign_in(&error) => {
                    if let Failure::SignedOut { text } = error.into() {
                        events.signed_out(text);
                    }
                    return;
                }
                Err(_) => {
                    again = Some(Instant::now() + pause(attempt));
                    attempt += 1;
                }
            }
        }
    });
}

/// How long a mix waits after a failure: 10 s, doubling up to 2 min.
fn pause(attempt: u32) -> Duration {
    Duration::from_secs((10 << attempt.min(4)).min(120))
}

/// The random 13-digit number VK's player gives a mix.
pub(crate) fn mix_session() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(1_000_000_000_000, |time| time.as_millis() as u64)
}

#[uniffi::export]
impl VkFast {
    pub fn now(&self) -> Now {
        let Some(signed) = self.signed() else {
            return Now {
                song: None,
                status: Status::Nothing,
                position: 0.0,
                shuffle: false,
                repeat: Repeat::Off,
                error: None,
                from: String::new(),
                from_title: String::new(),
                endless: false,
            };
        };
        let now = signed.conductor.now();
        let language = tokens::language();
        let mut error = now.error.map(|error| error.localized(language));
        let status = match (&now.track, now.state) {
            (None, _) => Status::Nothing,
            _ if error.is_some() => Status::Failed,
            (_, PlaybackState::Failed(failure)) => {
                error = Some(failure.localized(language));
                Status::Failed
            }
            (_, PlaybackState::Playing) => Status::Playing,
            (_, PlaybackState::Loading) => Status::Loading,
            // A mix that waits for its next tracks goes on by itself.
            (_, PlaybackState::Ended) if now.waits_for_more => Status::Loading,
            (_, PlaybackState::Paused | PlaybackState::Stopped | PlaybackState::Ended) => {
                Status::Paused
            }
        };
        let (from, from_title, endless) = {
            let playing = lock(&signed.playing);
            (
                playing.from.clone(),
                playing.title.clone(),
                playing.mix.is_some(),
            )
        };
        Now {
            song: now.track.as_ref().map(|track| signed.song(track)),
            status,
            position: now.position,
            shuffle: now.shuffle,
            repeat: match now.repeat {
                RepeatMode::Off => Repeat::Off,
                RepeatMode::All => Repeat::All,
                RepeatMode::One => Repeat::One,
            },
            error,
            from,
            from_title,
            endless,
        }
    }

    /// Plays a mix: "mix" for the listener's own, or the id of a genre, a
    /// mood or an artist.
    pub async fn play_mix(&self, id: String) -> Result<(), Failure> {
        self.with_account("vk-mix-start", move |signed| {
            let source = if id == OWN_MIX {
                MixSource::Own(lock(&signed.tuning).clone())
            } else {
                MixSource::Catalog {
                    mix: lock(&signed.home).mix(&id).ok_or(ApiError::NoStream)?,
                    session: mix_session(),
                }
            };
            let number = signed.claim();
            let page =
                signed.ask(|client, owner, canceled| source.batch(client, owner, canceled))?;
            if page.tracks.is_empty() {
                return Err(ApiError::NoStream);
            }
            signed.play_list(number, &id, page.tracks, None, Some(source), page.has_more);
            Ok(())
        })
        .await
    }

    /// Plays a playlist or an album without opening it.
    pub async fn play_page(&self, id: String, shuffle: bool) -> Result<(), Failure> {
        self.start_page(id, shuffle, None).await
    }

    /// Plays all of a playlist from one song of it, such as those on a
    /// friend's card.
    pub async fn play_page_from(&self, id: String, song: String) -> Result<(), Failure> {
        self.start_page(id, false, Some(song)).await
    }

    /// Plays an opened page from its track at `index`.
    pub fn play_from(&self, id: String, index: u32) {
        let Some(signed) = self.signed() else { return };
        let opened = lock(&signed.home)
            .page(&id)
            .map(|page| (page.tracks.clone(), page.more));
        if let Some((tracks, more)) = opened {
            let number = signed.claim();
            signed.play_list(number, &id, tracks, Some(index as usize), None, more);
        }
    }

    /// Plays the song at `index` of an opened page after the playing one.
    pub fn play_next(&self, id: String, index: u32) {
        self.on_song(&id, index, |signed, track| {
            signed.conductor.play_next(track)
        });
    }

    /// Plays the song at `index` of an opened page after everything else.
    pub fn play_last(&self, id: String, index: u32) {
        self.on_song(&id, index, |signed, track| {
            signed.conductor.play_last(track)
        });
    }

    pub fn toggle(&self) {
        self.on_player(|signed| signed.conductor.toggle());
    }
    pub fn pause(&self) {
        self.on_player(|signed| signed.conductor.pause());
    }
    pub fn resume(&self) {
        self.on_player(|signed| signed.conductor.resume());
    }
    pub fn next(&self) {
        self.on_player(|signed| signed.conductor.next());
    }
    pub fn previous(&self) {
        self.on_player(|signed| signed.conductor.previous());
    }
    pub fn seek(&self, position: f64) {
        self.on_player(|signed| signed.conductor.seek(position));
    }
    pub fn set_shuffle(&self, on: bool) {
        self.on_player(|signed| signed.conductor.set_shuffle(on));
    }
    pub fn set_repeat(&self, repeat: Repeat) {
        self.on_player(|signed| {
            signed.conductor.set_repeat(match repeat {
                Repeat::Off => RepeatMode::Off,
                Repeat::All => RepeatMode::All,
                Repeat::One => RepeatMode::One,
            });
        });
    }

    /// At most `limit` of the tracks that come next.
    pub fn upcoming(&self, limit: u32) -> Vec<Upcoming> {
        let Some(signed) = self.signed() else {
            return Vec::new();
        };
        let next = signed.conductor.upcoming();
        next.into_iter()
            .take(limit as usize)
            .map(|next| Upcoming {
                song: signed.song(&next.track),
                added: next.added,
                group: next.group.map(|group| group as u8),
            })
            .collect()
    }

    /// What a swipe back plays: the track before the playing one.
    pub fn song_before(&self) -> Option<Song> {
        let signed = self.signed()?;
        let track = signed.conductor.before()?;
        Some(signed.song(&track))
    }

    /// Plays the track before, however much of this one has played.
    pub fn play_before(&self) {
        self.on_player(|signed| signed.conductor.back());
    }

    /// Plays the track at `index` of `upcoming` now.
    pub fn jump(&self, index: u32) {
        self.on_player(|signed| signed.conductor.jump(index as usize));
    }

    /// Moves the track at `from` of `upcoming` to the place of the one at
    /// `to`, within its group. The list it came from stays as it is.
    pub fn move_upcoming(&self, from: u32, to: u32) {
        self.on_player(|signed| {
            signed.conductor.move_upcoming(from as usize, to as usize);
        });
    }

    pub fn remove_upcoming(&self, added: u64) {
        self.on_player(|signed| signed.conductor.remove(added));
    }

    /// Plays the track at `index` of `upcoming`, or the playing one again,
    /// right after the playing one.
    pub fn queue_next(&self, index: Option<u32>) {
        self.on_queued(index, |signed, track| signed.conductor.play_next(track));
    }

    /// The same after everything else.
    pub fn queue_last(&self, index: Option<u32>) {
        self.on_queued(index, |signed, track| signed.conductor.play_last(track));
    }

    /// Adds the track at `index` of `upcoming` to the listener's music, or
    /// takes it out.
    pub async fn toggle_like_queued(&self, index: u32) -> Result<(), Failure> {
        let track = self
            .signed()
            .and_then(|signed| signed.conductor.upcoming().into_iter().nth(index as usize));
        match track {
            Some(next) => self.like(next.track).await,
            None => Ok(()),
        }
    }

    /// Adds the playing track to the listener's music, or takes it out.
    pub async fn toggle_like(&self) -> Result<(), Failure> {
        let Some(track) = self
            .signed()
            .and_then(|signed| signed.conductor.now().track)
        else {
            return Ok(());
        };
        self.like(track).await
    }

    /// The same for the song at `index` of an opened page.
    pub async fn toggle_like_on(&self, id: String, index: u32) -> Result<(), Failure> {
        let track = self
            .signed()
            .and_then(|signed| lock(&signed.home).track(&id, index));
        match track {
            Some(track) => self.like(track).await,
            None => Ok(()),
        }
    }
}

impl VkFast {
    async fn like(&self, track: Track) -> Result<(), Failure> {
        let events = self.events.clone();
        self.with_account("vk-like", move |signed| {
            static BUSY: AtomicBool = AtomicBool::new(false);
            // A second press while VK answers the first would undo it blindly.
            if BUSY.swap(true, Ordering::AcqRel) {
                return Ok(());
            }
            let like = !signed.liked(&track);
            let key = track.key();
            // Shown at once; taken back if VK refuses.
            lock(&signed.likes).changed.insert(key, like);
            events.playback_changed();
            let result = signed.change_library(&track, like);
            if result.is_err() {
                lock(&signed.likes).changed.insert(key, !like);
                events.playback_changed();
            } else {
                events.page_changed(LIBRARY.into());
            }
            BUSY.store(false, Ordering::Release);
            result
        })
        .await
    }
}

impl Signed {
    fn change_library(&self, track: &Track, like: bool) -> Result<(), ApiError> {
        let key = track.key();
        if like {
            let copy =
                self.ask(|client, owner, canceled| client.add_to_library(owner, key, canceled))?;
            lock(&self.likes).copies.insert(key, copy);
            self.library_changed(track, Some(copy), key);
            return Ok(());
        }
        let copy = lock(&self.likes)
            .copies
            .get(&key)
            .copied()
            .or((key.0 == self.owner).then_some(key));
        self.ask(|client, owner, canceled| match copy {
            Some(copy) => client.remove_from_library(owner, copy, canceled),
            None => client.remove_source_from_library(owner, key, canceled),
        })?;
        self.library_changed(track, None, copy.unwrap_or(key));
        Ok(())
    }

    /// Shows in the listener's own music what VK has just done there: `copy`
    /// of the track was added, or `key` was taken out.
    pub fn library_changed(&self, track: &Track, copy: Option<TrackKey>, key: TrackKey) {
        let added = copy.map(|(owner_id, id)| Track {
            owner_id,
            id,
            library_liked: Some(true),
            ..track.clone()
        });
        {
            let mut likes = lock(&self.likes);
            if let Some(copy) = copy {
                likes.changed.remove(&copy);
            } else {
                // What it was a copy of has no heart any more either.
                let sources: Vec<_> = likes
                    .copies
                    .iter()
                    .filter(|(source, copy)| **copy == key || **source == key)
                    .map(|(source, _)| *source)
                    .collect();
                for source in sources {
                    likes.copies.remove(&source);
                    likes.changed.insert(source, false);
                }
            }
        }
        let removed = copy.is_none().then_some(key);
        lock(&self.home).change_library(added, removed);
    }
}

impl VkFast {
    async fn start_page(
        &self,
        id: String,
        shuffle: bool,
        song: Option<String>,
    ) -> Result<(), Failure> {
        let events = self.events.clone();
        self.with_account("vk-page-start", move |signed| {
            let number = signed.claim();
            if lock(&signed.home).page(&id).is_none() {
                signed.load_page(&id, &events)?;
            }
            let (tracks, more) = lock(&signed.home)
                .page(&id)
                .filter(|page| !page.tracks.is_empty())
                .map(|page| (page.tracks.clone(), page.more))
                .ok_or(ApiError::NoStream)?;
            signed.conductor.set_shuffle(shuffle);
            // A song VK has taken out meanwhile leaves the list's own start.
            let start =
                song.and_then(|song| tracks.iter().position(|track| song_id(track.key()) == song));
            signed.play_list(number, &id, tracks, start, None, more);
            Ok(())
        })
        .await
    }

    fn on_song(&self, id: &str, index: u32, act: impl FnOnce(&Signed, Track)) {
        self.on_player(|signed| {
            let track = lock(&signed.home).track(id, index);
            if let Some(track) = track {
                act(signed, track);
            }
        });
    }

    /// One added by hand moves, one of the list plays once more.
    fn on_queued(&self, index: Option<u32>, act: impl FnOnce(&Signed, Track)) {
        self.on_player(|signed| {
            let track = match index {
                None => signed.conductor.now().track,
                Some(index) => {
                    let next = signed.conductor.upcoming().into_iter().nth(index as usize);
                    if let Some(added) = next.as_ref().and_then(|next| next.added) {
                        signed.conductor.remove(added);
                    }
                    next.map(|next| next.track)
                }
            };
            if let Some(track) = track {
                act(signed, track);
            }
        });
    }

    fn on_player(&self, act: impl FnOnce(&Signed)) {
        if let Some(signed) = self.signed() {
            act(&signed);
        }
    }
}

#[cfg(test)]
pub(crate) mod tests;
