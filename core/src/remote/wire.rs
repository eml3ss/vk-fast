//! What two devices say to each other, as JSON inside the encrypted link.
//! A message this version does not know is passed over, so a newer
//! application can still be talked to.
use crate::{audio::play_order::RepeatMode, model};
use serde::{Deserialize, Serialize};

/// Names and titles are cut to this many characters.
const MAX_TEXT: usize = 300;
const MAX_NAME: usize = 60;
const MAX_LINK: usize = 2048;
/// So many tracks go to another device at a time; `LIST` is what is sent.
const MAX_TRACKS: usize = 500;
/// The playing track and those after it that an application sends.
pub const LIST: usize = 201;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Computer,
    Phone,
    #[serde(other)]
    Other,
}

/// What a device plays, or has on pause.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Track {
    /// Tells one track from another, also one that is not VK's.
    pub id: String,
    /// VK's `(owner_id, id)`. A file of the device's own has none.
    #[serde(default)]
    pub key: Option<(i64, i64)>,
    pub title: String,
    pub artist: String,
    pub cover_url: Option<String>,
    /// In seconds; 0 when not known.
    pub duration: u32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Now {
    pub track: Option<Track>,
    pub playing: bool,
    /// In seconds, at the moment this was said.
    pub position: f64,
    /// From 0 to 1; `None` where the application has no volume of its own.
    pub volume: Option<f32>,
    pub shuffle: bool,
    pub repeat: RepeatMode,
}

impl Now {
    /// Where the track is `seconds` later.
    pub(super) fn position_after(&self, seconds: f64) -> f64 {
        let position = self.position + if self.playing { seconds } else { 0.0 };
        match &self.track {
            Some(track) if track.duration > 0 => position.min(f64::from(track.duration)),
            _ => position,
        }
    }

    /// What came from another device, within bounds; `None` if it is no state
    /// at all.
    pub(super) fn checked(mut self) -> Option<Self> {
        if !self.position.is_finite() || self.volume.is_some_and(|volume| !volume.is_finite()) {
            return None;
        }
        self.position = self.position.clamp(0.0, f64::from(u32::MAX));
        self.volume = self.volume.map(|volume| volume.clamp(0.0, 1.0));
        if let Some(track) = &mut self.track {
            for text in [&mut track.id, &mut track.title, &mut track.artist] {
                *text = cut(text, MAX_TEXT);
            }
            track.cover_url = track.cover_url.take().filter(|url| public(url));
        }
        Some(self)
    }
}

/// What one device asks another to do.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Command {
    Play,
    Pause,
    Next,
    Previous,
    /// Only while `track` (`Track::id`) is still the one that plays.
    Seek {
        track: String,
        position: f64,
    },
    Volume(f32),
    Shuffle(bool),
    Repeat(RepeatMode),
    /// Play this from now on, in this order and not shuffled.
    Start(List),
    /// These follow the track that plays, in place of what was to.
    Upcoming(#[serde(with = "songs")] Vec<model::Track>),
    /// Say what you play and what follows it: answered by `Told`.
    Tell,
    Told(List),
}

/// What plays and what follows.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct List {
    /// The first of them is the one that plays, or is on pause. At most
    /// `LIST` of them, all of VK's: a file is not sent.
    #[serde(with = "songs")]
    pub tracks: Vec<model::Track>,
    /// Where the first one is, in seconds.
    pub position: f64,
    pub playing: bool,
}

/// How a track looks on its way: what shows it and what finds its sound.
mod songs {
    use crate::model::{AlbumRef, ArtistRef, Track};
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    #[derive(Serialize, Deserialize)]
    struct Song {
        id: i64,
        owner_id: i64,
        artist: String,
        title: String,
        subtitle: Option<String>,
        duration: u32,
        cover_url: Option<String>,
        #[serde(default)]
        artists: Vec<ArtistRef>,
        album: Option<AlbumRef>,
        release_key: Option<(i64, i64)>,
        library_source_key: Option<(i64, i64)>,
        #[serde(default)]
        explicit: bool,
    }

    pub fn serialize<S: Serializer>(tracks: &[Track], to: S) -> Result<S::Ok, S::Error> {
        to.collect_seq(tracks.iter().cloned().map(|track| Song {
            id: track.id,
            owner_id: track.owner_id,
            artist: track.artist,
            title: track.title,
            subtitle: track.subtitle,
            duration: track.duration,
            cover_url: track.cover_url,
            artists: track.artists,
            album: track.album,
            release_key: track.release_key,
            library_source_key: track.library_source_key,
            explicit: track.explicit,
        }))
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(from: D) -> Result<Vec<Track>, D::Error> {
        let songs = Vec::<Song>::deserialize(from)?;
        Ok(songs
            .into_iter()
            .map(|song| Track {
                id: song.id,
                owner_id: song.owner_id,
                artist: song.artist,
                title: song.title,
                subtitle: song.subtitle,
                duration: song.duration,
                url: None,
                cover_url: song.cover_url,
                artists: song.artists,
                album: song.album,
                library_liked: None,
                release_key: song.release_key,
                library_source_key: song.library_source_key,
                unavailable: None,
                added: None,
                explicit: song.explicit,
            })
            .collect())
    }
}

impl PartialEq for List {
    fn eq(&self, other: &Self) -> bool {
        self.position == other.position
            && self.playing == other.playing
            && keys(&self.tracks).eq(keys(&other.tracks))
    }
}

fn keys(tracks: &[model::Track]) -> impl Iterator<Item = (i64, i64)> + '_ {
    tracks.iter().map(model::Track::key)
}

/// Tracks as they may leave a device and come to one: VK's alone, without
/// links to their sound and without access keys. The other device finds the
/// sound itself, in its own account.
fn tracks(tracks: Vec<model::Track>) -> Vec<model::Track> {
    tracks
        .into_iter()
        .filter(|track| track.owner_id != 0 && track.id > 0)
        .take(MAX_TRACKS)
        .map(|mut track| {
            track.url = None;
            track.library_liked = None;
            for text in [&mut track.title, &mut track.artist] {
                *text = cut(text, MAX_TEXT);
            }
            track.cover_url = track.cover_url.take().filter(|url| public(url));
            if let Some(album) = &mut track.album {
                album.access_key = None;
                album.cover_url = album.cover_url.take().filter(|url| public(url));
            }
            track
        })
        .collect()
}

fn public(url: &str) -> bool {
    url.len() <= MAX_LINK && url.starts_with("https://")
}

impl List {
    fn checked(mut self) -> Option<Self> {
        self.position = if self.position.is_finite() {
            self.position.max(0.0)
        } else {
            0.0
        };
        self.tracks = tracks(self.tracks);
        (!self.tracks.is_empty()).then_some(self)
    }
}

impl Command {
    pub(super) fn checked(self) -> Option<Self> {
        match self {
            Self::Seek { position, .. } if !position.is_finite() || position < 0.0 => None,
            Self::Volume(volume) if !volume.is_finite() => None,
            Self::Volume(volume) => Some(Self::Volume(volume.clamp(0.0, 1.0))),
            Self::Start(list) => list.checked().map(Self::Start),
            Self::Told(list) => list.checked().map(Self::Told),
            Self::Upcoming(list) => Some(Self::Upcoming(tracks(list))),
            command => Some(command),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub(super) enum Message {
    /// The first thing each side says.
    Hello {
        name: String,
        kind: Kind,
        /// Where it takes links itself.
        port: u16,
        /// It is paired with the other side, as far as it knows.
        paired: bool,
    },
    /// Nothing else was said for a while.
    Ping,
    Paired {
        paired: bool,
    },
    State {
        now: Now,
    },
    Command {
        command: Command,
    },
    /// Pairing: a promise of the number in `Reveal`, then the other side's
    /// number, then the number itself. Both make the code out of the two, and
    /// neither could choose its own after seeing the other's.
    Ask {
        promise: String,
    },
    Answer {
        number: String,
    },
    Reveal {
        number: String,
    },
    /// The user saw the same code on both.
    Confirm,
    Refuse,
}

/// At most `most` characters of `text`, without control characters.
fn cut(text: &str, most: usize) -> String {
    text.chars()
        .filter(|letter| !letter.is_control())
        .take(most)
        .collect()
}

pub(super) fn name(name: &str) -> String {
    cut(name.trim(), MAX_NAME)
}
