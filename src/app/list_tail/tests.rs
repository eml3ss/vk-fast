use super::*;
use crate::app::{
    owner_page_tests,
    tests::{account_ui_shapes, loading_ring, search_test_app},
    track_sort::Column,
};

/// Tracks of the community these tests open.
const ALL: usize = 450;

fn track(id: usize) -> Track {
    let mut track = demo_tracks().remove(0);
    (track.owner_id, track.id) = (-71, id as i64);
    track.title = format!("Song {id:04}");
    track.unavailable = None;
    track
}

fn tracks(range: std::ops::Range<usize>) -> Vec<Track> {
    range.map(|index| track(index + 1)).collect()
}

/// VK's answer to `limit` tracks from `offset`.
fn part(offset: usize, limit: usize) -> OwnerTracks {
    let tracks = tracks(offset..ALL.min(offset + limit));
    OwnerTracks {
        given: tracks.len(),
        tracks,
        total: Some(ALL),
    }
}

/// A community open with its first hundred tracks.
fn opened(ctx: &egui::Context) -> (MusicApp, String) {
    let mut app = search_test_app(ctx);
    app.demo = false;
    app.double_click_to_play = false;
    let mut owner = owner_page_tests::page(-71, 0, &[]);
    owner.next_offset = None;
    owner.tracks = tracks(0..100);
    owner.track_total = Some(ALL);
    owner.next_track = Some(100);
    app.page = MusicPage::Owner(owner_page_tests::creator(-71));
    let key = app.page.detail_key().unwrap();
    app.details
        .insert(key.clone(), Arc::new(DetailPage::Owner(owner)));
    (app, key)
}

fn frame(ctx: &egui::Context, app: &mut MusicApp, tick: &mut u32, scroll: f32) -> egui::FullOutput {
    *tick += 1;
    let mut events = vec![egui::Event::PointerMoved(egui::pos2(500.0, 500.0))];
    if scroll != 0.0 {
        events.push(egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: egui::vec2(0.0, -scroll),
            phase: egui::TouchPhase::Move,
            modifiers: egui::Modifiers::NONE,
        });
    }
    let mut output = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1100.0, 900.0),
            )),
            time: Some(f64::from(*tick) * 0.1),
            events,
            ..Default::default()
        },
        |ui| app.detail_content(ui),
    );
    output.textures_delta.clear();
    output
}

/// The part the application wants is asked for and answered.
fn answer(
    ctx: &egui::Context,
    app: &mut MusicApp,
    result: Result<(), ApiError>,
) -> Option<(usize, usize)> {
    let near = std::mem::take(&mut app.list_tail.near);
    let (rest, limit) = app.wanted_part(near)?;
    let asked = (rest.next, limit);
    let (sender, receiver) = mpsc::sync_channel(1);
    let reply = result.map(|()| part(rest.next, limit));
    sender.send(reply).ok().unwrap();
    app.list_tail.request = Some(Request {
        owner: 42,
        rest,
        canceled: Arc::default(),
        receiver,
    });
    app.take_part(ctx);
    Some(asked)
}

fn shown(app: &MusicApp, key: &str) -> usize {
    let tracks = app.details[key].tracks();
    let ids: Vec<_> = tracks.iter().map(|track| track.id).collect();
    assert_eq!(ids, (1..=tracks.len() as i64).collect::<Vec<_>>());
    tracks.len()
}

fn says(output: &egui::FullOutput, words: &str) -> Option<egui::Pos2> {
    account_ui_shapes(output)
        .into_iter()
        .find_map(|shape| match shape {
            egui::Shape::Text(text) if text.galley.text().contains(words) => {
                Some(text.visual_bounding_rect().center())
            }
            _ => None,
        })
}

#[test]
fn a_long_list_is_read_only_as_it_is_scrolled() {
    let ctx = egui::Context::default();
    let (mut app, key) = opened(&ctx);
    let mut tick = 0;
    for _ in 0..3 {
        frame(&ctx, &mut app, &mut tick, 0.0);
    }
    // At its top nothing more is asked for, however long it stays open.
    assert_eq!(answer(&ctx, &mut app, Ok(())), None);

    let mut asked = Vec::new();
    for _ in 0..200 {
        let output = frame(&ctx, &mut app, &mut tick, 400.0);
        let before = shown(&app, &key);
        if let Some(part) = answer(&ctx, &mut app, Ok(())) {
            // Before the last row comes up: nobody has to wait for it.
            assert!(says(&output, &format!("Song {before:04}")).is_none());
            asked.push(part);
        }
    }
    assert_eq!(asked, [(100, PART), (300, PART)]);
    assert_eq!(shown(&app, &key), ALL);
    let output = frame(&ctx, &mut app, &mut tick, 0.0);
    assert!(says(&output, "Song 0450").is_some());
    assert!(loading_ring(&output).is_none());
}

#[test]
fn the_end_of_a_list_says_that_more_is_coming_or_what_went_wrong() {
    let ctx = egui::Context::default();
    let (mut app, key) = opened(&ctx);
    let mut tick = 0;
    for _ in 0..40 {
        frame(&ctx, &mut app, &mut tick, 400.0);
    }
    let output = frame(&ctx, &mut app, &mut tick, 0.0);
    let last = says(&output, "Song 0100").unwrap();
    assert!(loading_ring(&output).unwrap().y > last.y + 20.0);

    assert!(answer(&ctx, &mut app, Err(ApiError::Network)).is_some());
    frame(&ctx, &mut app, &mut tick, 400.0);
    for _ in 0..10 {
        frame(&ctx, &mut app, &mut tick, 400.0);
    }
    let output = frame(&ctx, &mut app, &mut tick, 0.0);
    assert!(says(&output, "Retry").is_some() && loading_ring(&output).is_none());
    // Not by itself, over and over.
    assert_eq!(answer(&ctx, &mut app, Ok(())), None);
    assert_eq!(shown(&app, &key), 100);
    app.list_tail.forget_error(&key);
    app.list_tail.near = true;
    assert_eq!(answer(&ctx, &mut app, Ok(())), Some((100, PART)));
    assert_eq!(shown(&app, &key), 300);
}

#[test]
fn what_plays_goes_on_through_the_whole_list_by_itself() {
    let ctx = egui::Context::default();
    let (mut app, key) = opened(&ctx);
    app.start_queue(&ctx, app.view_tracks().to_vec());
    assert_eq!(answer(&ctx, &mut app, Ok(())), None, "enough to play");
    // Another page is open, and this one is not kept any more.
    app.page = MusicPage::Recent;
    app.details.remove(&key);
    app.playing = Some(track(95));
    app.synchronize_order();
    assert!(app.next_available() && !app.allow_queue_wrap());
    assert_eq!(answer(&ctx, &mut app, Ok(())), Some((100, PART)));
    assert_eq!(app.play_queue.as_ref().unwrap().len(), 300);
    assert_eq!(app.play_order.next((-71, 100), false), Some((-71, 101)));
    app.playing = Some(track(299));
    app.synchronize_order();
    assert_eq!(answer(&ctx, &mut app, Ok(())), Some((300, PART)));
    assert_eq!(app.play_queue.as_ref().unwrap().len(), ALL);
    // That is all of it: now it may begin anew.
    assert!(!app.list_tail.queue_goes_on() && app.allow_queue_wrap());
}

#[test]
fn a_track_that_has_not_come_yet_starts_when_it_does() {
    let ctx = egui::Context::default();
    let (mut app, _) = opened(&ctx);
    app.start_queue(&ctx, app.view_tracks().to_vec());
    app.playing = Some(track(100));
    app.synchronize_order();
    app.next_track(&ctx);
    assert!(app.advance_on_load);
    assert!(answer(&ctx, &mut app, Ok(())).is_some());
    assert!(!app.advance_on_load);
    assert_eq!(app.playing.as_ref().unwrap().id, 101);

    // It does not come: nothing waits for it for ever, and Next asks again.
    app.playing = Some(track(300));
    app.synchronize_order();
    app.next_track(&ctx);
    assert!(answer(&ctx, &mut app, Err(ApiError::Network)).is_some());
    assert!(!app.advance_on_load);
    assert_eq!(answer(&ctx, &mut app, Ok(())), None);
    app.next_track(&ctx);
    assert!(answer(&ctx, &mut app, Ok(())).is_some());
    assert_eq!(app.playing.as_ref().unwrap().id, 301);
}

#[test]
fn a_shuffled_list_goes_on_past_its_first_part() {
    let ctx = egui::Context::default();
    let (mut app, _) = opened(&ctx);
    app.handle_track_action(&ctx, TrackAction::Shuffle);
    let mut played = HashSet::new();
    for _ in 0..ALL {
        assert!(played.insert(app.playing.as_ref().unwrap().id));
        answer(&ctx, &mut app, Ok(()));
        if played.len() < ALL {
            app.next_track(&ctx);
        }
    }
    assert_eq!(played.len(), ALL);
}

#[test]
fn a_sort_and_a_download_read_all_of_the_list() {
    let ctx = egui::Context::default();
    let (mut app, key) = opened(&ctx);
    let mut tick = 0;
    app.set_sort(Column::Title);
    for _ in 0..10 {
        frame(&ctx, &mut app, &mut tick, 0.0);
    }
    let output = frame(&ctx, &mut app, &mut tick, 0.0);
    assert!(says(&output, "Song ").is_none() && loading_ring(&output).is_some());
    assert_eq!(answer(&ctx, &mut app, Ok(())), Some((100, PART_OF_ALL)));
    assert_eq!(shown(&app, &key), ALL);
    let output = frame(&ctx, &mut app, &mut tick, 0.0);
    assert!(says(&output, "Song 0001").is_some());

    let (mut app, key) = opened(&ctx);
    app.start_queue_from(&ctx, vec![track(900)], "recent".into());
    app.wait_for_all(key.clone(), WithAll::PlayNext);
    assert_eq!(answer(&ctx, &mut app, Ok(())), Some((100, PART_OF_ALL)));
    assert!(app.list_tail.waits.is_none());
    assert!(app.play_order.has_added());
    assert_eq!(app.play_order.remaining_after((-71, 900)), ALL);
}

#[test]
fn a_part_is_not_added_to_a_list_read_anew() {
    let ctx = egui::Context::default();
    let (mut app, key) = opened(&ctx);
    let rest = Rest::of(&key, &app.details[&key]).unwrap();
    let Some(DetailPage::Owner(page)) = app.details.get_mut(&key).map(Arc::make_mut) else {
        unreachable!()
    };
    page.tracks = tracks(0..50);
    page.next_track = Some(50);
    app.add_part_to_page(&rest, &part(100, 200), Some(300));
    assert_eq!(shown(&app, &key), 50);
}
