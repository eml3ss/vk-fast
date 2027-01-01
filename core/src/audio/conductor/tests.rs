use super::*;
use crate::audio::playback::TestCommands;
use std::sync::atomic::AtomicUsize;

pub(crate) fn track(owner_id: i64, id: i64) -> Track {
    Track {
        id,
        owner_id,
        artist: "Synthetic artist".into(),
        title: format!("Track {id}"),
        duration: 200,
        url: None,
        cover_url: None,
        subtitle: None,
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

fn list(ids: &[i64]) -> Vec<Track> {
    ids.iter().map(|id| track(1, *id)).collect()
}

/// What was asked for (the track and whether once more), and what it answers:
/// the tracks that fail, and how.
#[derive(Clone, Default)]
struct Answers {
    asked: Arc<Mutex<Vec<(i64, bool)>>>,
    fails: Arc<Mutex<HashMap<i64, ApiError>>>,
}

impl Source for Answers {
    fn find(
        &self,
        track: &Track,
        again: bool,
        _: &AtomicBool,
    ) -> Result<(CacheKey, Link), ApiError> {
        self.asked.lock().unwrap().push((track.id, again));
        if let Some(error) = self.fails.lock().unwrap().get(&track.id) {
            return Err(error.clone());
        }
        let key = CacheKey {
            account_id: 42,
            owner_id: track.owner_id,
            track_id: track.id,
            duration: track.duration,
            format: Format::Mp3,
        };
        Ok((key, Link::default()))
    }
}

struct Window {
    conductor: Conductor,
    commands: TestCommands,
    answers: Answers,
    changes: Arc<AtomicUsize>,
    /// How many starts [`starts`](Self::starts) has seen.
    started: std::cell::Cell<u64>,
}

fn wait_until(mut ready: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !ready() {
        assert!(Instant::now() < deadline, "it never came");
        thread::sleep(Duration::from_millis(2));
    }
}

impl Window {
    fn new() -> Self {
        let (player, commands) = Player::test_paused(200, 0.0);
        let answers = Answers::default();
        let changes = Arc::new(AtomicUsize::new(0));
        let counted = changes.clone();
        let conductor = Conductor::new(player, answers.clone(), move || {
            counted.fetch_add(1, Ordering::Relaxed);
        })
        .unwrap();
        Self {
            conductor,
            commands,
            answers,
            changes,
            started: Default::default(),
        }
    }

    fn id(&self) -> Option<i64> {
        self.conductor.now().track.map(|track| track.id)
    }

    /// The player says it does `state`, and the conductor is woken as by it.
    fn says(&self, state: PlaybackState, position: f64) {
        self.conductor
            .act(|inner, _| inner.player.test_says(state, position));
    }

    /// Waits for the player to have been told to play the track `id`.
    fn starts(&self, id: i64) {
        wait_until(|| {
            let inner = self.conductor.shared.lock();
            let current = inner.current.as_ref().map(|track| track.id);
            inner.starts > self.started.get()
                && current == Some(id)
                && inner.search.is_none()
                && inner.from.is_none()
        });
        self.started.set(self.conductor.shared.lock().starts);
        assert!(self.commands.names().contains(&"play"));
        self.says(PlaybackState::Playing, 0.0);
    }

    fn asked(&self) -> Vec<(i64, bool)> {
        std::mem::take(&mut self.answers.asked.lock().unwrap())
    }
}

#[test]
fn a_list_goes_on_by_itself_and_the_next_track_is_ready_before_its_time() {
    let window = Window::new();
    window.conductor.play(list(&[1, 2, 3]), Some(1), false);
    assert_eq!(window.id(), Some(2), "shown at once");
    assert_eq!(window.conductor.now().state, PlaybackState::Loading);
    window.starts(2);
    assert_eq!(window.asked(), [(2, false)]);
    window.says(PlaybackState::Playing, 150.0);
    thread::sleep(Duration::from_millis(30));
    assert!(window.asked().is_empty(), "too early for the next one");
    window.says(PlaybackState::Playing, 191.0);
    wait_until(|| window.commands.names().contains(&"preload"));
    assert_eq!(window.asked(), [(3, false)]);
    let before = window.changes.load(Ordering::Relaxed);
    window.says(PlaybackState::Ended, 200.0);
    window.starts(3);
    assert!(window.asked().is_empty(), "it was found already");
    assert!(window.changes.load(Ordering::Relaxed) > before);
    window.says(PlaybackState::Ended, 200.0);
    thread::sleep(Duration::from_millis(30));
    assert_eq!(window.id(), Some(3), "the list is over");
    assert_eq!(window.conductor.now().state, PlaybackState::Ended);
}

#[test]
fn what_was_prepared_is_dropped_when_something_else_comes_next() {
    let window = Window::new();
    window.conductor.play(list(&[1, 2, 3]), Some(0), false);
    window.starts(1);
    window.says(PlaybackState::Playing, 195.0);
    wait_until(|| window.commands.names().contains(&"preload"));
    window.conductor.play_next(track(1, 9));
    wait_until(|| window.commands.names().contains(&"preload"));
    assert_eq!(window.asked(), [(1, false), (2, false), (9, false)]);
    let next = window.conductor.upcoming();
    let ids: Vec<_> = next.iter().map(|next| next.track.id).collect();
    assert_eq!(ids, [9, 2, 3]);
    window.conductor.remove(next[0].added.unwrap());
    wait_until(|| window.commands.names().contains(&"preload"));
    window.says(PlaybackState::Ended, 200.0);
    window.starts(2);
}

#[test]
fn a_failed_track_is_tried_once_more_and_then_skipped_only_if_nobody_chose_it() {
    let window = Window::new();
    let fails = |ids: &[i64], error: ApiError| {
        *window.answers.fails.lock().unwrap() = ids.iter().map(|id| (*id, error.clone())).collect();
    };
    fails(&[2], ApiError::Network);
    window.conductor.play(list(&[1, 2, 3]), Some(1), false);
    wait_until(|| window.conductor.now().error.is_some());
    assert_eq!(window.asked(), [(2, false), (2, true)]);
    assert_eq!(window.id(), Some(2), "it was chosen: it stays");

    window.conductor.play(list(&[1, 2, 3]), Some(0), false);
    window.starts(1);
    window.says(PlaybackState::Ended, 200.0);
    window.starts(3);
    assert_eq!(
        window.asked(),
        [(1, false), (2, false), (2, true), (3, false)]
    );

    // Broken off in the middle, it goes on from there.
    window.says(PlaybackState::Failed(PlaybackError::Decoder), 77.0);
    wait_until(|| window.asked() == [(3, true)]);
    assert!(window.conductor.now().position == 77.0);

    // Signed out, nothing else would play either.
    fails(&[2, 3], ApiError::Expired);
    window.conductor.play(list(&[1, 2, 3]), Some(0), false);
    window.starts(1);
    window.says(PlaybackState::Ended, 200.0);
    wait_until(|| window.conductor.now().error == Some(ApiError::Expired));
    thread::sleep(Duration::from_millis(30));
    assert_eq!(window.id(), Some(2));
}

#[test]
fn a_list_of_failing_tracks_stops_after_a_few() {
    let window = Window::new();
    let failing = (2..=9).map(|id| (id, ApiError::NoStream)).collect();
    *window.answers.fails.lock().unwrap() = failing;
    window
        .conductor
        .play(list(&[1, 2, 3, 4, 5, 6, 7, 8, 9]), Some(0), false);
    window.starts(1);
    window.says(PlaybackState::Ended, 200.0);
    wait_until(|| window.conductor.now().error.is_some() && window.id() == Some(5));
    thread::sleep(Duration::from_millis(30));
    assert_eq!(window.id(), Some(5));
}

#[test]
fn a_list_with_more_to_come_waits_for_it_and_goes_on() {
    let window = Window::new();
    window.conductor.play(list(&[1]), Some(0), true);
    window.starts(1);
    window.says(PlaybackState::Ended, 200.0);
    wait_until(|| window.conductor.now().waits_for_more);
    window.conductor.extend(list(&[1, 2]), false);
    window.starts(2);
    assert!(!window.conductor.now().waits_for_more);
}

#[test]
fn a_cued_track_asks_nothing_until_it_is_resumed_and_keeps_its_place() {
    let window = Window::new();
    window.conductor.cue(list(&[1, 2]), 1, 61.0, false);
    thread::sleep(Duration::from_millis(30));
    let now = window.conductor.now();
    assert_eq!((now.state, now.position), (PlaybackState::Paused, 61.0));
    assert!(window.asked().is_empty());
    window.conductor.seek(70.0);
    window.conductor.toggle();
    assert_eq!(window.conductor.now().position, 70.0);
    wait_until(|| window.commands.names().contains(&"play"));
    assert_eq!(window.conductor.now().position, 70.0);
    // Paused while it is looked for, it does not start by itself.
    window.conductor.next();
    window.conductor.play(list(&[3]), Some(0), false);
    window.conductor.pause();
    window.commands.names();
    thread::sleep(Duration::from_millis(30));
    assert!(!window.commands.names().contains(&"play"));
    assert_eq!(window.conductor.now().state, PlaybackState::Paused);
}

#[test]
fn previous_starts_over_first_and_repeat_one_gives_way_to_a_press() {
    let window = Window::new();
    window.conductor.play(list(&[1, 2, 3]), Some(1), false);
    window.starts(2);
    window.says(PlaybackState::Playing, 30.0);
    window.conductor.previous();
    assert_eq!(window.id(), Some(2));
    assert!(window.commands.names().contains(&"seek"));
    window.conductor.set_repeat(RepeatMode::One);
    window.says(PlaybackState::Ended, 200.0);
    window.starts(2);
    window.conductor.next();
    window.starts(3);
    assert_eq!(window.conductor.now().repeat, RepeatMode::All);
    window.conductor.previous();
    window.starts(2);
    window.conductor.clear();
    assert!(window.id().is_none() && window.conductor.upcoming().is_empty());
}

#[test]
fn the_track_before_is_known_ahead_and_a_swipe_goes_to_it_at_any_time() {
    let window = Window::new();
    let before = || window.conductor.before().map(|track| track.id);
    assert_eq!(before(), None);
    window.conductor.play(list(&[1, 2, 3]), Some(1), false);
    window.starts(2);
    assert_eq!(before(), Some(1));
    window.says(PlaybackState::Playing, 90.0);
    window.conductor.back();
    window.starts(1);
    assert_eq!(before(), None, "the first of the list");
    window.says(PlaybackState::Playing, 90.0);
    window.conductor.back();
    assert_eq!(window.id(), Some(1));
    assert!(window.commands.names().contains(&"seek"));
    // What it says is what a press does, with repeat one too.
    window.conductor.set_repeat(RepeatMode::One);
    assert_eq!(before(), Some(3));
    assert_eq!(window.conductor.now().repeat, RepeatMode::One);
    window.conductor.back();
    window.starts(3);
}

#[test]
fn what_comes_next_is_moved_within_its_group() {
    let window = Window::new();
    let conductor = &window.conductor;
    conductor.play(list(&[1, 2, 3, 4]), Some(0), false);
    let next = || -> Vec<i64> {
        let next = conductor.upcoming();
        next.into_iter().map(|next| next.track.id).collect()
    };
    assert!(conductor.move_upcoming(0, 2));
    assert_eq!(next(), [3, 4, 2]);
    assert!(conductor.move_upcoming(1, 0));
    assert_eq!(next(), [4, 3, 2]);
    // The ones added by hand have places of their own.
    for id in [11, 12] {
        conductor.play_next(track(1, id));
    }
    for id in [21, 22] {
        conductor.play_last(track(1, id));
    }
    let before = next();
    assert_eq!(before.len(), 7);
    assert!(!conductor.move_upcoming(0, 3), "out of its group");
    assert!(!conductor.move_upcoming(4, 9), "out of the queue");
    assert_eq!(next(), before);
    assert!(conductor.move_upcoming(1, 0));
    assert!(conductor.move_upcoming(5, 6));
    let after = next();
    assert_eq!(after[..2], [before[1], before[0]]);
    assert_eq!(after[2..5], before[2..5]);
    assert_eq!(after[5..], [before[6], before[5]]);
}

#[test]
fn a_shuffled_list_is_moved_too_and_later_tracks_join_it() {
    let window = Window::new();
    let conductor = &window.conductor;
    conductor.set_shuffle(true);
    conductor.play(list(&[1, 2, 3, 4, 5]), Some(0), true);
    let next = || -> Vec<i64> {
        let next = conductor.upcoming();
        next.into_iter().map(|next| next.track.id).collect()
    };
    let before = next();
    assert!(conductor.move_upcoming(3, 0));
    assert_eq!(next(), [before[3], before[0], before[1], before[2]]);
    conductor.extend(list(&[6]), false);
    assert_eq!(next().len(), 5);
}

#[test]
fn what_was_left_goes_on_in_a_later_session() {
    let window = Window::new();
    let conductor = &window.conductor;
    assert!(conductor.left().is_none() && conductor.stamp().is_none());
    conductor.cue(list(&[1, 2, 3]), 1, 61.0, false);
    conductor.play_next(track(1, 11));
    conductor.play_last(track(1, 21));
    let ids = |tracks: &[Track]| tracks.iter().map(|track| track.id).collect::<Vec<_>>();
    let left = conductor.left().unwrap();
    assert_eq!((ids(&left.tracks), left.at), (vec![1, 2, 3], 1));
    assert_eq!(left.position, 61.0);
    assert_eq!((ids(&left.added), ids(&left.at_end)), (vec![11], vec![21]));
    let stamp = conductor.stamp();
    // One added by hand that plays stands where the list goes on.
    conductor.next();
    assert_ne!(conductor.stamp(), stamp);
    let left = conductor.left().unwrap();
    assert_eq!((ids(&left.tracks), left.at), (vec![1, 2, 11, 3], 2));
    assert!(left.added.is_empty());
}

#[test]
fn the_sound_is_told_of_the_current_track_alone() {
    let window = Window::new();
    window.conductor.play(list(&[901, 902]), Some(0), false);
    assert_eq!(window.conductor.sound(), None, "not found yet");
    window.starts(901);
    let sound = Sound {
        codec: "MP3",
        kbps: Some(318),
        rate: 44_100,
        bits: None,
        channels: 2,
    };
    let key = window.conductor.shared.lock().sounding.unwrap();
    crate::audio::playback::heard_for_test(key, sound);
    let label = || window.conductor.sound()?.label();
    assert_eq!(label().as_deref(), Some("320 MP3"));
    window.conductor.next();
    assert_eq!(label(), None);
}
