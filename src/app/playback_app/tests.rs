//! Without crossfades the next track is found and opened shortly before the
//! playing one ends, and starts right at its end.
use super::*;
use crate::app::tests::{page, search_test_app};
use crate::audio::playback::TestCommands;

/// The first of three queued 200 s tracks plays at `position`.
fn playing_at(ctx: &egui::Context, position: f64) -> (MusicApp, Vec<(i64, i64)>) {
    let mut app = search_test_app(ctx);
    app.demo = false;
    let mut queue = page(3, &[91, 92, 93]).items;
    for track in &mut queue {
        track.duration = 200;
    }
    let keys = queue.iter().map(Track::key).collect();
    app.playing = Some(queue[0].clone());
    app.selected = app.playing.as_ref().map(Track::key);
    app.play_queue = Some(queue);
    app.queue_origin = Some("playlist:42_9".into());
    app.synchronize_order();
    // Not inspected here, but dropping them fails the player.
    std::mem::forget(plays_at(&mut app, position));
    assert!(!app.crossfade, "off by default");
    (app, keys)
}

fn plays_at(app: &mut MusicApp, position: f64) -> TestCommands {
    let (player, commands) = Player::test_playing(200, position);
    app.player = player;
    commands
}

fn ends(app: &mut MusicApp) -> TestCommands {
    let (player, commands) = Player::test_ended(200);
    app.player = player;
    commands
}

fn playing(app: &MusicApp) -> Option<(i64, i64)> {
    app.playing.as_ref().map(Track::key)
}

fn preloading(app: &MusicApp) -> Option<(i64, i64)> {
    app.crossfade_preload.as_ref().map(|preload| preload.key)
}

/// Waits for the background searches, which find nothing without VK.
fn finish_searches(app: &mut MusicApp) -> usize {
    let searches = std::mem::take(&mut app.workers);
    let count = searches.len();
    for search in searches {
        assert_eq!(search.thread().name(), Some("vk-resolve-audio"));
        search.join().unwrap();
    }
    count
}

/// The search for the next track finds it, as one with VK would.
fn found(app: &mut MusicApp) {
    finish_searches(app);
    let key = preloading(app).expect("a next track is being looked for");
    let (sender, receiver) = mpsc::sync_channel(1);
    let track = app.known_track(key).unwrap();
    sender
        .send(Ok(ResolvedTrack {
            stand_in: false,
            cache_key: CacheKey {
                account_id: 42,
                owner_id: key.0,
                track_id: key.1,
                duration: track.duration,
                format: crate::audio::quality::Format::Mp3,
            },
            link: Some("https://example.com/next.mp3".into()).into(),
            track,
        }))
        .unwrap();
    app.crossfade_preload.as_mut().unwrap().receiver = Some(receiver);
}

fn repeat(app: &mut MusicApp, mode: RepeatMode) {
    app.play_order.set_repeat(mode);
}

#[test]
fn the_next_track_opens_before_the_end_and_starts_right_at_it() {
    let ctx = egui::Context::default();
    let (mut app, keys) = playing_at(&ctx, 189.0);
    app.broadcast = true;
    app.poll_playback(&ctx);
    assert!(app.crossfade_preload.is_none() && app.workers.is_empty());
    let commands = plays_at(&mut app, 191.0);
    app.poll_playback(&ctx);
    assert_eq!(preloading(&app), Some(keys[1]));
    found(&mut app);
    app.poll_playback(&ctx);
    assert_eq!(commands.names(), ["preload"]);
    // Preparing it is not playing it: nothing shows or tells of it yet.
    assert_eq!(playing(&app), Some(keys[0]));
    assert!(app.playback_pending.is_none() && app.resume_position.is_none());
    assert!(app.recent.is_empty() && app.broadcast_pending.is_none());
    assert_eq!(app.play_order.next(keys[0], true), Some(keys[1]));

    // The end: the player gets it in the same poll, and no stop, which
    // would close the track it holds open.
    let commands = ends(&mut app);
    app.poll_playback(&ctx);
    assert_eq!(commands.names(), ["play"]);
    assert_eq!(app.player.snapshot().state, PlaybackState::Loading);
    assert_eq!(playing(&app), Some(keys[1]));
    assert_eq!(app.recent.first().map(Track::key), Some(keys[1]));
    assert_eq!(
        app.broadcast_pending.map(|(key, _)| key),
        Some(Some(keys[1]))
    );
    assert!(app.playback_pending.is_none() && app.crossfade_preload.is_none());
    assert!(!app.crossfading());
}

#[test]
fn a_changed_queue_drops_the_preloaded_track_for_the_one_that_follows_now() {
    let ctx = egui::Context::default();
    let (mut app, keys) = playing_at(&ctx, 191.0);
    app.poll_playback(&ctx);
    found(&mut app);
    let commands = plays_at(&mut app, 192.0);
    app.poll_playback(&ctx);
    // "Play next" puts another track first.
    let mut added = page(1, &[70]).items.remove(0);
    added.duration = 200;
    app.play_order.enqueue(added.key());
    app.queued_tracks.insert(added.key(), added.clone());
    app.poll_playback(&ctx);
    assert!(app.crossfade_preload.is_none());
    assert_eq!(commands.names(), ["preload", "drop preload"]);
    app.poll_playback(&ctx);
    assert_eq!(preloading(&app), Some(added.key()));
    found(&mut app);
    app.poll_playback(&ctx);
    // Changed at the very end, before a poll could see it: the right track
    // plays all the same, loaded the usual way.
    app.play_order.clear_queued();
    let commands = ends(&mut app);
    app.poll_playback(&ctx);
    assert_eq!(playing(&app), Some(keys[1]));
    assert!(app.playback_pending.is_some());
    assert_eq!(commands.names(), ["drop preload", "stop"]);
    finish_searches(&mut app);
}

#[test]
fn repeat_modes_and_the_queue_s_end_decide_what_is_preloaded() {
    let ctx = egui::Context::default();
    // Repeat one plays the same track from its end, as ever.
    let (mut app, keys) = playing_at(&ctx, 195.0);
    repeat(&mut app, RepeatMode::One);
    app.poll_playback(&ctx);
    assert!(app.crossfade_preload.is_none() && app.workers.is_empty());
    // Turned on after the next track was opened, it still wins.
    repeat(&mut app, RepeatMode::Off);
    app.poll_playback(&ctx);
    found(&mut app);
    app.poll_playback(&ctx);
    repeat(&mut app, RepeatMode::One);
    let _commands = ends(&mut app);
    app.poll_playback(&ctx);
    assert_eq!(playing(&app), Some(keys[0]));
    assert!(app.playback_pending.is_some() && app.crossfade_preload.is_none());
    finish_searches(&mut app);

    // The last track: nothing follows it, unless the queue repeats.
    let (mut app, keys) = playing_at(&ctx, 195.0);
    app.playing = Some(app.play_queue.as_ref().unwrap()[2].clone());
    app.poll_playback(&ctx);
    assert!(app.crossfade_preload.is_none());
    repeat(&mut app, RepeatMode::All);
    app.poll_playback(&ctx);
    assert_eq!(preloading(&app), Some(keys[0]));
    finish_searches(&mut app);

    // Shuffled, it is the very track the end goes on to.
    let (mut app, _) = playing_at(&ctx, 195.0);
    app.toggle_shuffle();
    app.poll_playback(&ctx);
    let next = preloading(&app).unwrap();
    found(&mut app);
    app.poll_playback(&ctx);
    let _commands = ends(&mut app);
    app.poll_playback(&ctx);
    assert_eq!(playing(&app), Some(next));
}

#[test]
fn nothing_is_preloaded_for_a_track_that_will_not_play() {
    type Change<'a> = &'a dyn Fn(&mut MusicApp);
    let ctx = egui::Context::default();
    let unavailable = |app: &mut MusicApp| {
        // Known only to the added tracks: the queue itself skips such rows.
        let mut track = page(1, &[70]).items.remove(0);
        track.unavailable = Some(true);
        app.play_order.enqueue(track.key());
        app.queued_tracks.insert(track.key(), track);
    };
    let signed_out = |app: &mut MusicApp| app.session = None;
    let stopped = |app: &mut MusicApp| app.player.stop();
    let paused = |app: &mut MusicApp| app.player = Player::test_paused(200, 195.0).0;
    let unknown_length = |app: &mut MusicApp| app.playing.as_mut().unwrap().duration = 0;
    let cases: [(&str, Change); 5] = [
        ("unavailable", &unavailable),
        ("signed out", &signed_out),
        ("stopped", &stopped),
        ("paused", &paused),
        ("unknown length", &unknown_length),
    ];
    for (name, change) in cases {
        let (mut app, _) = playing_at(&ctx, 195.0);
        change(&mut app);
        app.poll_playback(&ctx);
        assert!(app.crossfade_preload.is_none(), "{name}");
        assert!(app.workers.is_empty(), "{name}");
    }
}

#[test]
fn a_failed_search_is_not_repeated_before_the_end() {
    let ctx = egui::Context::default();
    let (mut app, keys) = playing_at(&ctx, 191.0);
    let mut searches = 0;
    for _ in 0..5 {
        app.poll_playback(&ctx);
        searches += finish_searches(&mut app);
    }
    assert_eq!(searches, 1, "VK is asked once, not every frame");
    assert!(app.playback_error.is_none(), "nothing has failed to play");
    // At the end the track loads as it always did.
    let _commands = ends(&mut app);
    app.poll_playback(&ctx);
    assert_eq!(playing(&app), Some(keys[1]));
    assert!(app.playback_pending.is_some());
    assert_eq!(finish_searches(&mut app), 1);
}

#[test]
fn an_end_that_comes_before_the_search_is_over_waits_for_it() {
    let ctx = egui::Context::default();
    let (mut app, keys) = playing_at(&ctx, 199.0);
    app.poll_playback(&ctx);
    finish_searches(&mut app);
    let (sender, receiver) = mpsc::sync_channel(1);
    app.crossfade_preload.as_mut().unwrap().receiver = Some(receiver);
    let commands = ends(&mut app);
    app.poll_playback(&ctx);
    assert_eq!(playing(&app), Some(keys[1]));
    assert!(app.playback_pending.is_some() && app.workers.is_empty());
    // Nothing is open yet, so the ended track is stopped as before, and a
    // failure cannot look like another end.
    assert_eq!(commands.names(), ["stop"]);
    sender.send(Err(UiError::Interrupted)).unwrap();
    app.poll_playback(&ctx);
    assert_eq!(playing(&app), Some(keys[1]));
    assert!(app.playback_error.is_some());
}

#[test]
fn a_pause_keeps_the_preloaded_track_and_a_seek_back_or_a_stop_drops_it() {
    let ctx = egui::Context::default();
    let opened = |position| {
        let (mut app, keys) = playing_at(&ctx, 191.0);
        app.poll_playback(&ctx);
        found(&mut app);
        app.poll_playback(&ctx);
        let commands = plays_at(&mut app, position);
        (app, keys, commands)
    };
    let (mut app, keys, _commands) = opened(195.0);
    app.player.pause();
    app.poll_playback(&ctx);
    assert_eq!(preloading(&app), Some(keys[1]));
    assert_eq!(playing(&app), Some(keys[0]));

    // Within the last seconds the end stays near, and the track with it.
    let (mut app, keys, commands) = opened(195.0);
    app.commit_playback_seek(192.0);
    app.poll_playback(&ctx);
    assert_eq!(preloading(&app), Some(keys[1]));
    assert_eq!(commands.names(), ["seek"]);
    app.commit_playback_seek(60.0);
    app.poll_playback(&ctx);
    assert!(app.crossfade_preload.is_none());
    assert_eq!(commands.names(), ["drop preload", "seek"]);

    // Next pressed by the user starts the track the usual way.
    let (mut app, keys, commands) = opened(195.0);
    app.next_track(&ctx);
    assert_eq!(playing(&app), Some(keys[1]));
    assert_eq!(commands.names(), ["drop preload", "stop"]);
    finish_searches(&mut app);

    // Signing out, or another account.
    let (mut app, _, commands) = opened(195.0);
    app.reset();
    assert!(app.crossfade_preload.is_none());
    assert_eq!(commands.names(), ["drop preload", "stop"]);
}

#[test]
fn local_files_follow_each_other_without_an_account() {
    let ctx = egui::Context::default();
    let (mut app, _) = playing_at(&ctx, 195.0);
    app.session = None;
    let mut queue = app.play_queue.take().unwrap();
    for (number, track) in queue.iter_mut().enumerate() {
        track.owner_id = 0;
        track.id = -1 - number as i64;
        track.url = Some(format!(
            "{}/music/{number}.mp3",
            crate::audio::local_music::PREFIX
        ));
    }
    app.playing = Some(queue[0].clone());
    app.play_queue = Some(queue);
    app.synchronize_order();
    let commands = plays_at(&mut app, 195.0);
    app.poll_playback(&ctx);
    assert_eq!(preloading(&app), Some((0, -2)));
    // A local file is found without VK, and opened.
    finish_searches(&mut app);
    app.poll_playback(&ctx);
    assert_eq!(commands.names(), ["preload"]);
    let commands = ends(&mut app);
    app.poll_playback(&ctx);
    assert_eq!(commands.names(), ["play"]);
    assert_eq!(playing(&app), Some((0, -2)));
}
