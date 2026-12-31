use super::*;
use crate::app::tests::{
    account_ui_app, account_ui_click, account_ui_frame, account_ui_shapes, account_ui_text_rect,
    page, search_test_app,
};
use crate::audio::audio_cache::MediaStore;

const KEY: CacheKey = CacheKey {
    account_id: 42,
    owner_id: 1,
    track_id: 91,
    duration: 200,
    format: Format::Mp3,
};

fn link(format: Format) -> AudioLink {
    AudioLink {
        url: format!("https://cdn.example.test/{}", format.vk_name()),
        format,
        twin: (format == Format::Flac).then(|| String::from("https://cdn.example.test/mp3").into()),
    }
}

/// A cache that keeps the track whole in these formats.
fn stored(formats: &[Format]) -> (tempfile::TempDir, AudioCache) {
    let directory = tempfile::tempdir().unwrap();
    let cache = AudioCache::test_at(directory.path().join("audio"), 1 << 26).unwrap();
    for format in formats {
        let store = MediaStore::new(cache.clone(), KEY.in_format(*format));
        assert!(store.write(16, 0, b"ID3\x04 synthetic.."));
        assert!(store.complete().is_some());
    }
    (directory, cache)
}

/// What plays with `formats` stored while VK has the track in `given`, or
/// does not answer: the format, and whether it comes from VK.
fn plays(
    quality: Quality,
    formats: &[Format],
    reachable: bool,
    given: Option<Format>,
) -> Option<(Format, bool)> {
    let (_directory, cache) = stored(formats);
    let wanted = Wanted::to_play(quality);
    let ask = || {
        assert!(reachable, "VK cannot be asked now");
        given.map(link).ok_or(UiError::Music(ApiError::Temporary))
    };
    let (key, link) = find(Some(&cache), KEY, wanted, reachable, ask).ok()?;
    assert!(link.url.is_none() || !formats.contains(&key.format));
    Some((key.format, link.url.is_some()))
}

#[test]
fn a_stored_file_as_good_as_chosen_plays_without_asking_vk() {
    use Format::*;
    for (quality, formats, plays_in) in [
        (Quality::Lossless, &[Mp3, Flac][..], Flac),
        (Quality::High, &[Mp3], Mp3),
        (Quality::High, &[AacLow, Flac], Flac),
        (Quality::Medium, &[AacLow, Aac], Aac),
        (Quality::Medium, &[Mp3], Mp3),
        (Quality::Low, &[Mp3], Mp3),
        (Quality::Low, &[AacLow], AacLow),
    ] {
        // Not even reachable: no question is asked.
        assert_eq!(
            plays(quality, formats, false, None),
            Some((plays_in, false))
        );
    }
}

#[test]
fn a_better_file_is_asked_of_vk_and_a_stored_one_plays_when_there_is_none() {
    use Format::*;
    let lossless = |formats, reachable, given| plays(Quality::Lossless, formats, reachable, given);
    assert_eq!(lossless(&[Mp3], true, Some(Flac)), Some((Flac, true)));
    // VK has no FLAC of it: the stored MP3 is not fetched again.
    assert_eq!(lossless(&[Mp3], true, Some(Mp3)), Some((Mp3, false)));
    // No answer, or no account yet right after the start.
    assert_eq!(lossless(&[Mp3], true, None), Some((Mp3, false)));
    assert_eq!(lossless(&[AacLow], false, None), Some((AacLow, false)));
    assert_eq!(lossless(&[], true, None), None);
    assert_eq!(
        plays(Quality::High, &[AacLow], true, Some(Mp3)),
        Some((Mp3, true))
    );
    assert_eq!(
        plays(Quality::Medium, &[AacLow], true, Some(Aac)),
        Some((Aac, true))
    );
}

#[test]
fn a_file_to_keep_is_the_chosen_one_and_a_flac_brings_its_mp3() {
    let (_directory, cache) = stored(&[Format::Flac]);
    let find = |quality, given| {
        let ask = || Ok(link(given));
        find(Some(&cache), KEY, Wanted::to_save(quality), true, ask).unwrap()
    };
    let (key, taken) = find(Quality::Lossless, Format::Mp3);
    assert_eq!(key.format, Format::Flac);
    assert!(taken.url.is_none());
    // An MP3 was chosen: the stored FLAC does not replace it.
    let (key, taken) = find(Quality::High, Format::Mp3);
    assert_eq!(key.format, Format::Mp3);
    assert!(taken.url.is_some() && taken.twin.is_none());

    let ask = || Ok(link(Format::Flac));
    let (_, taken) = super::find(None, KEY, Wanted::to_play(Quality::Lossless), true, ask).unwrap();
    assert!(taken.twin.is_some());
}

/// A VK track in the player at 70 s, loaded as an MP3.
fn playing(ctx: &egui::Context) -> MusicApp {
    let mut app = search_test_app(ctx);
    app.demo = false;
    let mut track = page(1, &[91]).items.remove(0);
    track.duration = 200;
    app.selected = Some(track.key());
    app.playing = Some(track);
    app.playing_format = Some(Format::Mp3);
    app
}

/// Chooses lossless and has the search find `format`.
fn found(ctx: &egui::Context, app: &mut MusicApp, format: Format) {
    app.set_quality(ctx, Quality::Lossless);
    for worker in std::mem::take(&mut app.workers) {
        worker.join().unwrap();
    }
    let (sender, receiver) = mpsc::sync_channel(1);
    let (cache_key, link) = (KEY.in_format(format), Some(link(format).url).into());
    let track = app.playing.clone().unwrap();
    let _ = sender.send(Ok(ResolvedTrack {
        stand_in: false,
        track,
        link,
        cache_key,
    }));
    let switch = app.quality_switch.as_mut().expect("being looked for");
    switch.receiver = receiver;
    app.poll_quality_switch(ctx);
    assert!(app.quality_switch.is_none());
}

#[test]
fn the_playing_track_goes_on_in_the_new_quality_from_the_same_place() {
    let ctx = egui::Context::default();
    for paused in [false, true] {
        let mut app = playing(&ctx);
        let (player, commands) = if paused {
            Player::test_paused(200, 70.0)
        } else {
            Player::test_playing(200, 70.0)
        };
        app.player = player;
        found(&ctx, &mut app, Format::Flac);
        assert_eq!(app.playing_format, Some(Format::Flac));
        assert!((app.player.snapshot().position - 70.0).abs() < 0.01);
        let names = commands.names();
        assert!(names.contains(&"play"), "{names:?}");
        assert_eq!(names.contains(&"pause"), paused, "{names:?}");
        // Not a new start: the history has nothing to add.
        assert!(app.recent.is_empty() && !app.playing_offline);
    }
}

/// Right after the start the account is not confirmed yet: an older copy plays
/// at once, and the track goes on in FLAC as soon as VK can be asked.
#[test]
fn an_older_copy_gives_way_to_flac_once_the_account_is_confirmed() {
    let ctx = egui::Context::default();
    let mut app = playing(&ctx);
    let (_directory, cache) = stored(&[Format::Mp3]);
    app.audio_cache = Some(cache.clone());
    app.quality = Quality::Lossless;
    app.session.as_mut().unwrap().music = Some(ApiClient::synthetic());
    let (player, _commands) = Player::test_playing(200, 70.0);
    app.player = player;
    let finish = |app: &mut MusicApp| {
        for worker in std::mem::take(&mut app.workers) {
            worker.join().unwrap();
        }
        app.poll_playback(&ctx);
    };
    let track = app.playing.clone().unwrap();
    app.playback_pending = app.spawn_resolve(
        &ctx,
        track,
        KEY,
        Default::default(),
        playback_app::Ask::First,
    );
    finish(&mut app);
    assert_eq!(app.playing_format, Some(Format::Mp3));
    assert!(app.quality_stand_in && app.quality_switch.is_none());

    // Kept as a file here, so that the test asks nothing of VK.
    let store = MediaStore::new(cache, KEY.in_format(Format::Flac));
    assert!(store.write(16, 0, b"ID3\x04 synthetic.."));
    app.session.as_mut().unwrap().music = Some(ApiClient::synthetic_for(42));
    app.poll_playback(&ctx);
    assert!(app.quality_switch.is_some());
    finish(&mut app);
    assert_eq!(app.playing_format, Some(Format::Flac));
    // Found once and for all: it is not looked for again.
    app.poll_playback(&ctx);
    assert!(!app.quality_stand_in && app.quality_switch.is_none());
}

/// Whether VK has it in FLAC is asked behind the MP3 that is there.
#[test]
fn a_stored_track_starts_at_once_whatever_its_quality() {
    let ctx = egui::Context::default();
    let mut app = playing(&ctx);
    let (_directory, cache) = stored(&[Format::Mp3]);
    app.audio_cache = Some(cache);
    app.quality = Quality::Lossless;
    // VK could be asked now.
    app.session.as_mut().unwrap().music = Some(ApiClient::synthetic_for(42));
    let track = app.playing.clone().unwrap();
    app.play_track_at(&ctx, track.key(), 0.0);
    let answer = app.playback_pending.take().unwrap().recv().unwrap();
    let resolved = answer.ok().unwrap();
    assert_eq!(resolved.cache_key.format, Format::Mp3);
    assert!(resolved.link.url.is_none() && resolved.stand_in);
}

#[test]
fn a_track_without_the_new_format_or_no_longer_playing_is_left_alone() {
    let ctx = egui::Context::default();
    let mut app = playing(&ctx);
    let (player, commands) = Player::test_playing(200, 70.0);
    app.player = player;
    found(&ctx, &mut app, Format::Mp3);
    assert!(commands.names().is_empty(), "it is the same file");

    // Another track started meanwhile.
    app.set_quality(&ctx, Quality::High);
    let cancel = app.quality_switch.as_ref().unwrap().cancel.clone();
    app.playing = Some(page(1, &[92]).items.remove(0));
    app.poll_quality_switch(&ctx);
    assert!(app.quality_switch.is_none() && cancel.load(Ordering::Acquire));
    assert!(commands.names().is_empty());

    // Nothing plays: the choice is for the next track.
    app.playing = None;
    app.set_quality(&ctx, Quality::Low);
    assert!(app.quality_switch.is_none());
}

#[test]
fn the_quality_is_chosen_in_the_playback_settings_and_found_by_flac() {
    for (language, title, medium, lossless, hint) in [
        (
            Language::Russian,
            "Качество звука",
            "Среднее (AAC, 256 кбит/с)",
            "Без потерь (FLAC)",
            "Треки без FLAC играют в MP3. Трафика уходит в 3–5 раз больше.",
        ),
        (
            Language::English,
            "Sound quality",
            "Medium (AAC, 256 kbps)",
            "Lossless (FLAC)",
            "Tracks without FLAC play as MP3. Uses 3–5 times more data.",
        ),
    ] {
        quality::set(Quality::default());
        let ctx = egui::Context::default();
        let mut app = account_ui_app(&ctx, language);
        app.settings_open = true;
        app.settings_section = SettingsSection::Playback;
        app.settings_query = "flac".into();
        let size = egui::vec2(1120.0, 850.0);
        let mut tick = 0;
        let show = |app: &mut MusicApp, tick: &mut u32| {
            account_ui_frame(&ctx, app, size, tick, Vec::new());
            account_ui_frame(&ctx, app, size, tick, Vec::new());
            account_ui_frame(&ctx, app, size, tick, Vec::new())
        };
        let output = show(&mut app, &mut tick);
        assert!(account_ui_text_rect(&output, title).is_some());
        let closed = account_ui_text_rect(&output, medium).expect("AAC 256 by default");
        account_ui_click(&ctx, &mut app, size, &mut tick, closed.center());
        let output = show(&mut app, &mut tick);
        // The whole list, the best first; the closed one shows a name too.
        let rows = ["(FLAC)", "(MP3,", "(AAC, 256", "(AAC, 128"].map(|part| {
            let named = |shape: &&egui::Shape| match shape {
                egui::Shape::Text(text) => text.galley.text().contains(part),
                _ => false,
            };
            let shapes = account_ui_shapes(&output);
            let row = shapes.into_iter().rfind(named);
            row.unwrap_or_else(|| panic!("no {part}"))
                .visual_bounding_rect()
                .top()
        });
        assert!(rows.is_sorted(), "{rows:?}");
        let choice = account_ui_text_rect(&output, lossless).expect("in the open list");
        account_ui_click(&ctx, &mut app, size, &mut tick, choice.center());
        assert_eq!(app.quality, Quality::Lossless);
        assert_eq!(quality::current(), Quality::Lossless);
        let output = show(&mut app, &mut tick);
        assert!(account_ui_text_rect(&output, hint).is_some());
        assert!(!account_ui_shapes(&output).is_empty());
    }
}
