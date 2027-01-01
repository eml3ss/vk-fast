//! The words of the playing song: where they are looked for and what is found.
use std::sync::{Arc, Mutex};

use vk_fast_core::{
    lyrics::{ConfigAction, Error, Event, Lyrics, Query, Service, Source, VkSession},
    model::Track,
    vk::tokens,
};

use crate::{
    Events, VkFast,
    account::{Signed, lock},
    player::song_id,
    say,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum LyricsSource {
    Lrclib,
    Vk,
    Musixmatch,
    NetEase,
    Genius,
}

impl From<LyricsSource> for Source {
    fn from(source: LyricsSource) -> Self {
        match source {
            LyricsSource::Lrclib => Self::Lrclib,
            LyricsSource::Vk => Self::Vk,
            LyricsSource::Musixmatch => Self::Musixmatch,
            LyricsSource::NetEase => Self::NetEase,
            LyricsSource::Genius => Self::Genius,
        }
    }
}

impl From<Source> for LyricsSource {
    fn from(source: Source) -> Self {
        match source {
            Source::Lrclib => Self::Lrclib,
            Source::Vk => Self::Vk,
            Source::Musixmatch => Self::Musixmatch,
            Source::NetEase => Self::NetEase,
            Source::Genius => Self::Genius,
        }
    }
}

/// The order of a new install: as the desktop asks them.
pub(crate) const ORDER: [LyricsSource; 5] = [
    LyricsSource::Lrclib,
    LyricsSource::Vk,
    LyricsSource::Musixmatch,
    LyricsSource::NetEase,
    LyricsSource::Genius,
];

#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct LyricsLine {
    /// When it is sung, in seconds.
    pub at: Option<f64>,
    pub text: String,
}

#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct SongLyrics {
    /// The id of the song.
    pub song: String,
    pub lines: Vec<LyricsLine>,
    /// Every line has its time.
    pub timed: bool,
    pub instrumental: bool,
    /// Where they were found, or the source picked for this song.
    pub source: Option<LyricsSource>,
    pub picked: bool,
    /// Looked for now; there may be plain lines to show meanwhile.
    pub loading: bool,
    /// Why there are none.
    pub error: Option<String>,
}

#[derive(Default)]
struct State {
    service: Option<Service>,
    order: Vec<Source>,
    query: Option<Query>,
    pending: Option<u64>,
    data: Option<Arc<Lyrics>>,
    error: Option<Error>,
    /// The source picked for this song alone.
    picked: Option<Source>,
    /// What the service remembers was found in another order.
    reordered: bool,
}

impl State {
    /// Whether the events that have come change what is shown.
    fn take_events(&mut self) -> bool {
        let mut changed = false;
        while let Some(event) = self.service.as_ref().and_then(Service::poll) {
            changed |= self.take(event);
        }
        changed
    }

    fn take(&mut self, event: Event) -> bool {
        match event {
            Event::Provisional { id, lyrics, .. } if self.pending == Some(id) => {
                // Those on the screen wait for the final ones.
                let first = self.data.is_none();
                self.data.get_or_insert(lyrics);
                first
            }
            Event::Lyrics { id, result, .. } if self.pending == Some(id) => {
                self.pending = None;
                match result {
                    Ok(lyrics) => {
                        self.data = Some(lyrics);
                        self.error = None;
                    }
                    Err(error) => self.error = Some(error),
                }
                true
            }
            _ => false,
        }
    }

    /// Forgets what was found, and stops looking.
    fn forget(&mut self) {
        if let Some(service) = &self.service {
            service.cancel_fetch();
        }
        self.pending = None;
        self.data = None;
        self.error = None;
    }

    fn shown(&self, song: String) -> SongLyrics {
        let data = self.data.as_ref();
        let nowhere = self.order.is_empty() && self.picked.is_none();
        SongLyrics {
            song,
            lines: data.map_or_else(Vec::new, |data| {
                let line = |line: &vk_fast_core::lyrics::Line| LyricsLine {
                    at: line.at.filter(|_| data.synced),
                    text: line.text.trim().to_owned(),
                };
                data.lines.iter().map(line).collect()
            }),
            timed: data.is_some_and(|data| data.synced),
            instrumental: data.is_some_and(|data| data.instrumental),
            source: data
                .and_then(|data| data.source)
                .or(self.picked)
                .map(Into::into),
            picked: self.picked.is_some(),
            loading: self.pending.is_some(),
            error: if data.is_some() {
                None
            } else if nowhere {
                Some(say(
                    "Все источники текстов выключены в настройках.",
                    "All lyrics sources are off in Settings.",
                ))
            } else {
                let language = tokens::language();
                self.error.map(|error| error.message(language).to_owned())
            },
        }
    }
}

pub(crate) struct Words {
    state: Arc<Mutex<State>>,
    events: Arc<dyn Events>,
}

impl Words {
    pub fn new(events: Arc<dyn Events>) -> Self {
        let state = State {
            order: ORDER.into_iter().map(Into::into).collect(),
            ..State::default()
        };
        Self {
            state: Arc::new(Mutex::new(state)),
            events,
        }
    }

    pub fn set_order(&self, order: &[LyricsSource]) {
        let order: Vec<Source> = order.iter().copied().map(Into::into).collect();
        let mut state = lock(&self.state);
        if state.order == order {
            return;
        }
        state.order = order;
        state.reordered = true;
        // What was found in the old order is not kept either.
        if let Some(service) = &state.service {
            service.configure(ConfigAction::Reload);
        }
        if state.picked.is_none() {
            state.forget();
            drop(state);
            self.events.lyrics_changed();
        }
    }

    /// The song's lyrics as far as they are known; looks for them if nobody
    /// has yet.
    fn of(&self, track: &Track, vk: impl FnOnce() -> VkSession) -> SongLyrics {
        let mut state = lock(&self.state);
        if state.query.as_ref().map(|query| query.key) != Some(track.key()) {
            state.forget();
            state.picked = None;
            state.query = Some(Query::from_track(track));
        }
        state.take_events();
        if state.data.is_none() && state.error.is_none() && state.pending.is_none() {
            self.look(&mut state, vk(), false);
        }
        state.shown(song_id(track.key()))
    }

    fn look(&self, state: &mut State, vk: VkSession, fresh: bool) {
        let Some(query) = state.query.clone() else {
            return;
        };
        if state.service.is_none() {
            let (words, events) = (Arc::downgrade(&self.state), self.events.clone());
            let service = Service::new(move || {
                let Some(words) = words.upgrade() else {
                    return;
                };
                let changed = lock(&words).take_events();
                if changed {
                    events.lyrics_changed();
                }
            });
            match service {
                Ok(service) => state.service = Some(service),
                Err(error) => state.error = Some(error),
            }
        }
        let Some(service) = &state.service else {
            return;
        };
        let id = match state.picked {
            Some(source) => service.fetch(query, Some(vk), true, Some(source)),
            None if state.order.is_empty() => return,
            None => {
                let fresh = fresh || std::mem::take(&mut state.reordered);
                service.fetch_in_order(query, Some(vk), fresh, state.order.clone())
            }
        };
        state.pending = Some(id);
    }

    fn again(&self, vk: VkSession, picked: Option<Option<LyricsSource>>) {
        let mut state = lock(&self.state);
        if let Some(picked) = picked {
            state.picked = picked.map(Into::into);
        }
        state.forget();
        self.look(&mut state, vk, true);
    }
}

impl Signed {
    fn vk_session(&self) -> VkSession {
        VkSession {
            owner: self.owner,
            client: self.client.clone(),
        }
    }
}

#[uniffi::export]
impl VkFast {
    /// The order a new install asks the sources in.
    pub fn lyrics_sources(&self) -> Vec<LyricsSource> {
        ORDER.to_vec()
    }

    /// The lyrics of the playing song, looked for from the first call on:
    /// `Events::lyrics_changed` tells when there is more to show.
    pub fn lyrics(&self) -> Option<SongLyrics> {
        let signed = self.signed()?;
        let track = signed.conductor.now().track?;
        Some(signed.words.of(&track, || signed.vk_session()))
    }

    /// Asks for the playing song's lyrics once more.
    pub fn find_lyrics_again(&self) {
        if let Some(signed) = self.signed() {
            signed.words.again(signed.vk_session(), None);
            self.events.lyrics_changed();
        }
    }

    /// Asks one source alone, until the next song; `None`: all in their order
    /// again.
    pub fn pick_lyrics_source(&self, source: Option<LyricsSource>) {
        if let Some(signed) = self.signed() {
            signed.words.again(signed.vk_session(), Some(source));
            self.events.lyrics_changed();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::player::tests::{app, page};
    use std::time::{Duration, Instant};
    use vk_fast_core::lyrics::test_data;

    fn answered(app: &VkFast) -> SongLyrics {
        let until = Instant::now() + Duration::from_secs(5);
        loop {
            let lyrics = app.lyrics().expect("a song plays");
            if !lyrics.loading {
                return lyrics;
            }
            assert!(Instant::now() < until, "no answer");
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    #[test]
    fn lyrics_belong_to_the_song_that_plays() {
        let (app, signed) = app();
        assert_eq!(app.lyrics(), None);
        lock(&signed.home).keep_page("page", page(1..=2));
        app.play_from("page".into(), 0);
        // Tests ask nobody: there is an answer all the same.
        let lyrics = answered(&app);
        assert_eq!(lyrics.song, "5_1");
        assert!(lyrics.error.is_some() && lyrics.lines.is_empty());
        {
            let mut state = lock(&signed.words.state);
            (state.data, state.error) = (Some(Arc::new(test_data(3, true))), None);
        }
        let lyrics = app.lyrics().expect("a song plays");
        assert!(lyrics.timed && lyrics.error.is_none());
        assert_eq!(lyrics.lines.len(), 3);
        assert!(lyrics.lines.iter().all(|line| line.at.is_some()));
        // A source picked is for this song alone.
        app.pick_lyrics_source(Some(LyricsSource::Genius));
        let lyrics = answered(&app);
        assert!(lyrics.picked && lyrics.lines.is_empty());
        assert_eq!(lyrics.source, Some(LyricsSource::Genius));
        app.jump(0);
        let lyrics = answered(&app);
        assert_eq!((lyrics.song.as_str(), lyrics.picked), ("5_2", false));
    }

    #[test]
    fn a_new_order_looks_again_and_an_empty_one_says_why_there_is_nothing() {
        let (app, signed) = app();
        lock(&signed.home).keep_page("page", page(1..=1));
        app.play_from("page".into(), 0);
        answered(&app);
        lock(&signed.words.state).data = Some(Arc::new(test_data(2, false)));
        let order = |sources: &[LyricsSource]| signed.words.set_order(sources);
        order(&ORDER);
        assert_eq!(app.lyrics().expect("it").lines.len(), 2, "nothing changed");
        order(&[LyricsSource::Vk, LyricsSource::Lrclib]);
        assert!(answered(&app).lines.is_empty());
        order(&[]);
        let lyrics = app.lyrics().expect("it");
        assert!(!lyrics.loading);
        assert!(lyrics.error.expect("a reason").contains("Settings"));
    }

    #[test]
    fn plain_lines_show_until_the_final_ones_come() {
        let (plain, timed) = (Arc::new(test_data(4, false)), Arc::new(test_data(5, true)));
        let mut state = State {
            pending: Some(3),
            ..State::default()
        };
        let query = || Query::from_track(&crate::player::tests::track(5, 1, None));
        let provisional = |id| Event::Provisional {
            id,
            query: query(),
            lyrics: plain.clone(),
        };
        assert!(!state.take(provisional(2)), "of an older search");
        assert!(state.take(provisional(3)));
        let shown = state.shown("5_1".into());
        assert!(shown.loading && !shown.timed && shown.lines.len() == 4);
        let last = Event::Lyrics {
            id: 3,
            query: query(),
            result: Ok(timed),
        };
        assert!(state.take(last));
        let shown = state.shown("5_1".into());
        assert!(!shown.loading && shown.timed && shown.lines.len() == 5);
    }
}
