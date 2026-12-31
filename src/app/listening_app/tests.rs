//! What VK would be told, from what the player does. Nothing is sent here.
use super::*;

const A: (i64, i64) = (-2001, 1);
const B: (i64, i64) = (-2001, 2);
const LIST: Option<(i64, i64)> = Some((-2000, 5));

/// (began, track, seconds, reason) of what gathered since the last call.
fn told(state: &mut State) -> Vec<(bool, (i64, i64), u32, Reason)> {
    std::mem::take(&mut state.gathered)
        .into_iter()
        .map(|event| (event.started, event.track, event.position, event.reason))
        .collect()
}

#[test]
fn a_track_begins_pauses_goes_on_and_gives_way_to_the_next() {
    let mut state = State::default();
    state.observe(Now::Between, LIST, 100);
    assert!(told(&mut state).is_empty());
    state.observe(Now::Plays(A, 0.2), LIST, 100);
    // Many looks at the same track tell nothing more.
    for second in 1..40 {
        state.observe(Now::Plays(A, f64::from(second)), LIST, 100);
    }
    state.observe(Now::Paused(A, 40.9), LIST, 141);
    state.observe(Now::Paused(A, 40.9), LIST, 150);
    state.observe(Now::Plays(A, 41.0), LIST, 160);
    assert_eq!(
        told(&mut state),
        [
            (true, A, 0, Reason::New),
            (false, A, 40, Reason::Pause),
            (true, A, 41, Reason::Continue),
        ]
    );
    state.reason = Some(Reason::Next);
    state.turn += 1;
    state.observe(Now::Between, LIST, 170);
    state.observe(Now::Plays(B, 0.0), None, 171);
    let last = state.gathered.last().unwrap().clone();
    assert_eq!((last.began, last.playlist), (171, None));
    assert_eq!((last.previous, last.previous_playlist), (Some(A), LIST));
    assert_eq!(state.gathered[0].began, 100);
    assert_eq!(
        told(&mut state),
        [(false, A, 41, Reason::Next), (true, B, 0, Reason::Next)]
    );
    // Stopped on a pause: that was told already.
    state.observe(Now::Paused(B, 3.0), None, 180);
    state.observe(Now::Silent(Reason::Stop), None, 181);
    state.observe(Now::Silent(Reason::Stop), None, 182);
    assert_eq!(told(&mut state), [(false, B, 3, Reason::Pause)]);
}

#[test]
fn a_repeated_track_counts_again_and_a_seek_or_a_retry_does_not() {
    let mut state = State::default();
    state.observe(Now::Plays(A, 100.0), None, 0);
    state.observe(Now::Plays(A, 2.0), None, 1);
    assert_eq!(told(&mut state).len(), 1);
    state.turn += 1;
    state.reason = Some(Reason::Next);
    state.observe(Now::Plays(A, 0.0), None, 2);
    assert_eq!(
        told(&mut state),
        [(false, A, 2, Reason::Next), (true, A, 0, Reason::Next)]
    );
}

#[test]
fn a_long_run_of_skips_stays_within_one_request() {
    let mut state = State::default();
    for id in 1..200 {
        state.observe(Now::Plays((-1, id), 0.0), None, id);
    }
    assert_eq!(state.gathered.len(), MOST);
    assert_eq!(state.gathered.last().unwrap().track, (-1, 199));
}

#[test]
fn nothing_gathers_unless_it_is_turned_on_and_local_files_never_count() {
    let ctx = egui::Context::default();
    let mut app = crate::app::tests::search_test_app(&ctx);
    app.listening.observe(Now::Plays(A, 1.0), None, 0);
    app.poll_listening(&ctx);
    assert!(app.listening.gathered.is_empty() && app.listening.heard.is_none());

    app.share_listening = true;
    app.demo = false;
    app.listening.observe(Now::Plays(A, 1.0), None, 0);
    let mut local = crate::model::demo_tracks().remove(0);
    (local.owner_id, local.id) = (0, -7);
    app.playing = Some(local);
    assert_eq!(app.listening_now(), Now::Silent(Reason::Next));
    app.poll_listening(&ctx);
    assert_eq!(
        told(&mut app.listening),
        [(true, A, 1, Reason::New), (false, A, 1, Reason::Next)]
    );
    // They wait for more to come before they go, and leave the list then.
    app.listening.observe(Now::Plays(B, 0.0), None, 0);
    app.listening.due = Some(Instant::now() - Duration::from_millis(1));
    app.poll_listening(&ctx);
    assert!(app.listening.gathered.is_empty() && app.listening.due.is_none());
    assert!(app.workers.is_empty(), "a test sends nothing");
}

#[test]
fn the_playlist_is_told_only_where_the_queue_is_one() {
    let ctx = egui::Context::default();
    let mut app = crate::app::tests::search_test_app(&ctx);
    for (origin, playlist) in [
        ("playlist:-2000_5", LIST),
        ("album:-2000_5", LIST),
        ("friend-playlist:42_9", Some((42, 9))),
        ("library", None),
        ("search:playlist:1_2", None),
        ("artist:42_9", None),
        ("mix", None),
    ] {
        app.queue_origin = Some(origin.into());
        assert_eq!(app.listening_playlist(), playlist, "{origin}");
    }
}

/// A skip while the window is hidden: nothing looked at the player since the
/// track began, and VK is still told how far it went.
#[test]
fn a_skip_from_the_tray_tells_where_the_track_was() {
    use crate::app::tests::{page, search_test_app};
    let ctx = egui::Context::default();
    let mut app = search_test_app(&ctx);
    app.demo = false;
    app.share_listening = true;
    let mut queue = page(3, &[91, 92, 93]).items;
    for track in &mut queue {
        track.duration = 200;
    }
    let keys: Vec<_> = queue.iter().map(Track::key).collect();
    app.playing = Some(queue[1].clone());
    app.selected = Some(keys[1]);
    app.play_queue = Some(queue);
    app.queue_origin = Some("playlist:42_9".into());
    app.synchronize_order();
    let plays = |app: &mut MusicApp, position: f64| {
        let (player, commands) = Player::test_playing(200, position);
        app.player = player;
        std::mem::forget(commands);
    };
    plays(&mut app, 0.0);
    app.poll_listening(&ctx);
    assert_eq!(told(&mut app.listening), [(true, keys[1], 0, Reason::New)]);
    for (reason, expected) in [(Reason::Next, keys[2]), (Reason::Previous, keys[1])] {
        let before = app.playing.as_ref().map(Track::key).unwrap();
        plays(&mut app, 2.5);
        match reason {
            Reason::Next => app.next_track(&ctx),
            _ => app.previous_track(&ctx),
        }
        assert_eq!(app.playing.as_ref().map(Track::key), Some(expected));
        app.poll_listening(&ctx);
        assert!(app.listening.gathered.is_empty(), "it is not heard yet");
        for worker in std::mem::take(&mut app.workers) {
            worker.join().unwrap();
        }
        // Its audio was found and it plays.
        app.playback_pending = None;
        app.resume_position = None;
        app.listening_starts();
        plays(&mut app, 0.0);
        app.poll_listening(&ctx);
        assert_eq!(app.listening.gathered[1].playlist, Some((42, 9)));
        assert_eq!(
            told(&mut app.listening),
            [(false, before, 2, reason), (true, expected, 0, reason)]
        );
    }
}
