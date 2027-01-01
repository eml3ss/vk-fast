//! Where the last session stopped: the track, its list and what was added to
//! the queue, kept in a file of the account.
use vk_fast_core::{
    audio::{
        conductor::Left,
        playback_resume::{self, MAX_ADDED, MAX_QUEUE, Place, Queue, Snapshot},
    },
    diagnostics,
    vk::api::{ApiError, CatalogMix},
};

use crate::{
    Failure, VkFast,
    account::{Signed, lock},
    player::{MixSource, OWN_MIX, Repeat, mix_session, song_id, song_key},
};

/// What a list without a card plays from.
const NOWHERE: &str = "resume";

/// The list as it is kept: some of a very long one, around the track.
fn snapshot(mut left: Left, from: &str, title: &str) -> Snapshot {
    let start = left
        .at
        .saturating_sub(MAX_QUEUE / 10)
        .min(left.tracks.len().saturating_sub(MAX_QUEUE));
    let track = left.tracks[left.at].clone();
    left.tracks.drain(..start);
    left.tracks.truncate(MAX_QUEUE);
    left.added.truncate(MAX_ADDED);
    left.at_end.truncate(MAX_ADDED);
    Snapshot {
        track,
        position: left.position,
        queue: Some(Queue {
            origin: if from.is_empty() { NOWHERE } else { from }.to_owned(),
            tracks: left.tracks,
            added: left.added,
            at_end: left.at_end,
            place: (!title.trim().is_empty()).then(|| Place {
                name: title.to_owned(),
                album: false,
                artist: None,
            }),
        }),
    }
}

impl Signed {
    /// Keeps what plays, unless nothing but the position has changed. Writes
    /// a file: not for the screens' thread.
    pub fn keep_place(&self) {
        let stamp = self.conductor.stamp();
        {
            let mut kept = lock(&self.kept_place);
            if stamp.is_none() || *kept == stamp {
                return;
            }
            *kept = stamp;
        }
        let Some(left) = self.conductor.left() else {
            return;
        };
        let (from, title) = self.plays_from();
        let snapshot = snapshot(left, &from, &title);
        if !vk_fast_core::TESTING && playback_resume::save(self.owner, &snapshot).is_err() {
            diagnostics::event("playback", "place not saved");
        }
    }

    /// The mix a list came from, when it can go on by the id alone.
    fn mix_of(&self, from: &str) -> Option<MixSource> {
        if from == OWN_MIX {
            return Some(MixSource::Own(lock(&self.tuning).clone()));
        }
        if let Some(track) = from.strip_prefix("track-mix:") {
            return Some(MixSource::Track(vec![song_key(track)?]));
        }
        let artist = from.strip_prefix("artist-mix:")?;
        Some(MixSource::Catalog {
            mix: CatalogMix::Artist {
                entity_id: artist.to_owned(),
            },
            session: mix_session(),
        })
    }

    /// Shows the track paused in its place. Nothing is asked of VK.
    pub fn go_on(&self, snapshot: Snapshot, shuffle: bool, repeat: Repeat) {
        let Snapshot {
            track,
            position,
            queue,
        } = snapshot;
        let mut queue = queue.unwrap_or_default();
        let key = track.key();
        let at = queue.tracks.iter().position(|track| track.key() == key);
        let (tracks, at) = match at {
            Some(at) => (queue.tracks, at),
            None => (vec![track], 0),
        };
        let mix = self.mix_of(&queue.origin);
        let title = queue.place.take().map(|place| place.name);
        if mix.is_none() {
            self.conductor.set_shuffle(shuffle);
            self.conductor.set_repeat(repeat.into());
        }
        self.cue_list(
            &queue.origin,
            title.unwrap_or_default(),
            tracks,
            at,
            position,
            mix,
        );
        for track in queue.added {
            self.conductor.play_next(track);
        }
        for track in queue.at_end {
            self.conductor.play_last(track);
        }
    }
}

#[uniffi::export]
impl VkFast {
    /// Brings back what played when the application was last open, paused.
    /// `song` and `position`: the last place the phone has noted, newer than
    /// the one in the file. Does nothing if something plays already.
    pub async fn resume_last(
        &self,
        shuffle: bool,
        repeat: Repeat,
        song: Option<String>,
        position: f64,
    ) -> Result<(), Failure> {
        self.with_account("vk-resume", move |signed| {
            if vk_fast_core::TESTING {
                return Ok(());
            }
            let saved = playback_resume::load(signed.owner).map_err(|_| ApiError::Format)?;
            let Some(mut saved) = saved.filter(|saved| saved.track.owner_id != 0) else {
                return Ok(());
            };
            if song.is_some_and(|song| song == song_id(saved.track.key()))
                && position.is_finite()
                && position >= 0.0
            {
                saved.position = position.min(f64::from(saved.track.duration));
            }
            if signed.conductor.now().track.is_none() {
                signed.go_on(saved, shuffle, repeat);
            }
            Ok(())
        })
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::player::{
        Status,
        tests::{app, page, track},
    };

    #[test]
    fn a_list_comes_back_paused_in_its_place() {
        let (app, signed) = app();
        lock(&signed.home).keep_page("page", page(1..=4));
        app.play_from("page".into(), 1);
        signed.conductor.play_next(track(5, 9, None));
        let kept = snapshot(
            signed.conductor.left().expect("it plays"),
            "page",
            "My page",
        );

        let (later, signed) = crate::player::tests::app();
        signed.go_on(
            Snapshot {
                position: 42.0,
                ..kept
            },
            false,
            Repeat::All,
        );
        let now = later.now();
        assert_eq!(now.song.expect("the same song").id, "5_2");
        assert_eq!((now.status, now.position), (Status::Paused, 42.0));
        assert_eq!(
            (now.from.as_str(), now.from_title.as_str()),
            ("page", "My page")
        );
        assert_eq!(now.repeat, Repeat::All);
        let next = later.upcoming(9).into_iter().map(|next| next.song.id);
        assert_eq!(next.take(3).collect::<Vec<_>>(), ["5_9", "5_3", "5_4"]);
    }

    #[test]
    fn a_mix_comes_back_endless() {
        let (app, signed) = app();
        let left = Left {
            tracks: vec![track(5, 1, None), track(5, 2, None)],
            at: 0,
            position: 3.0,
            added: Vec::new(),
            at_end: Vec::new(),
        };
        for (from, endless) in [
            ("mix", true),
            ("track-mix:-8_91", true),
            ("artist-mix:12", true),
            ("genre:rock", false),
            ("track-mix:nonsense", false),
        ] {
            signed.go_on(snapshot(left.clone(), from, "Mix"), true, Repeat::Off);
            assert_eq!(app.now().endless, endless, "{from}");
        }
    }

    #[test]
    fn a_very_long_list_is_kept_around_its_track() {
        let tracks: Vec<_> = (1..=7_000).map(|id| track(5, id, None)).collect();
        let left = Left {
            tracks,
            at: 6_000,
            position: 0.0,
            added: Vec::new(),
            at_end: Vec::new(),
        };
        let kept = snapshot(left, "", " ");
        let queue = kept.queue.expect("a list");
        assert_eq!(kept.track.id, 6_001);
        assert_eq!(queue.origin, NOWHERE);
        assert_eq!(queue.place, None);
        assert_eq!(queue.tracks.len(), MAX_QUEUE);
        assert_eq!(queue.tracks[0].id, 2_001);
    }
}
