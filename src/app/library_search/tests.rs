//! Made-up answers: nothing here asks VK.
use super::*;
use crate::app::tests::{
    account_ui_click, account_ui_frame, account_ui_text_rect, search_test_app,
};

const SIZE: egui::Vec2 = egui::vec2(1100.0, 900.0);

fn tracks(ids: std::ops::RangeInclusive<i64>, title: &str) -> Vec<Track> {
    ids.map(|id| {
        let mut track = crate::app::tests::page(1, &[id]).items.remove(0);
        track.owner_id = 42;
        track.title = format!("{title} {id:03}");
        // Nothing is left to ask VK about it.
        track.subtitle = Some(String::new());
        track.library_liked = Some(true);
        track.artists = vec![ArtistRef {
            id: "1".into(),
            name: "Synthetic".into(),
        }];
        track
    })
    .collect()
}

/// My music with its first 100 tracks here and the rest at VK.
fn app(ctx: &egui::Context) -> MusicApp {
    let mut app = search_test_app(ctx);
    app.demo = false;
    app.session.as_mut().unwrap().music = Some(ApiClient::synthetic());
    app.playlists_requested = true;
    app.page = MusicPage::Library;
    app.library.tracks = tracks(1..=100, "Song");
    app.library.total = Some(3000);
    app.library.exhausted = false;
    app
}

/// Typed; VK would be asked a moment later, which a test does not wait for.
fn types(app: &mut MusicApp, ctx: &egui::Context, query: &str) {
    app.filter = query.into();
    app.drive_library_search(ctx);
    let state = &mut app.library_search;
    assert!(state.request.is_none(), "not at every letter");
    assert!(state.ask_at.take().is_some(), "asked once it is typed");
}

fn answers(
    app: &mut MusicApp,
    ctx: &egui::Context,
    more: bool,
    reply: Result<Vec<Track>, ApiError>,
) {
    let (sender, receiver) = mpsc::sync_channel(1);
    let reply = reply.map(|tracks| LibraryFound { tracks, next: None });
    assert!(sender.send(reply).is_ok());
    app.library_search.request = Some(explore_app::Request {
        owner: 42,
        more,
        canceled: Arc::default(),
        receiver,
    });
    app.poll_library_search(ctx);
    assert!(app.library_search.request.is_none());
}

fn shown(app: &mut MusicApp, ctx: &egui::Context) -> Vec<i64> {
    app.drive_library_search(ctx);
    let tracks = app.view_tracks();
    let rows = app
        .track_view_cache
        .visible_found(tracks, &app.filter, app.library_matches_from());
    (0..rows.len())
        .map(|row| tracks[rows.source_index(row)].id)
        .collect()
}

#[test]
fn vk_finds_what_is_not_here_yet_and_the_list_is_not_downloaded() {
    let ctx = egui::Context::default();
    let mut app = app(&ctx);
    types(&mut app, &ctx, "song 007");
    assert_eq!(shown(&mut app, &ctx), [7], "at once, from what is here");
    // One of them is here already; the other matches by VK's own rules.
    let mut reply = tracks(7..=7, "Song");
    reply.extend(tracks(2500..=2500, "Otherwise spelled"));
    answers(&mut app, &ctx, false, Ok(reply));
    assert_eq!(shown(&mut app, &ctx), [7, 2500]);

    let mut frame = 0;
    let mut output = egui::FullOutput::default();
    for _ in 0..8 {
        output = account_ui_frame(&ctx, &mut app, SIZE, &mut frame, Vec::new());
    }
    assert!(app.pending.is_none(), "the rest is not read for a search");
    assert!(account_ui_text_rect(&output, "7").is_some());
    assert!(account_ui_text_rect(&output, "Otherwise spelled 2500").is_some());
    assert_eq!(
        account_ui_text_rect(&output, "101"),
        None,
        "its place in My music is not known"
    );

    // The next query keeps those of them that match it, until VK answers.
    types(&mut app, &ctx, "otherwise");
    assert_eq!(shown(&mut app, &ctx), [2500]);
    types(&mut app, &ctx, "nothing like this");
    assert!(shown(&mut app, &ctx).is_empty());
    types(&mut app, &ctx, "otherwise");

    // It plays first, and My music after it, which is still joined by pages.
    // (A demo sends nothing, and would read the list instead.)
    app.demo = true;
    app.library.exhausted = true;
    let output = account_ui_frame(&ctx, &mut app, SIZE, &mut frame, Vec::new());
    let title = account_ui_text_rect(&output, "Otherwise spelled 2500").expect("drawn");
    let cover = title.left_bottom() - egui::vec2(28.0, 0.0);
    account_ui_click(&ctx, &mut app, SIZE, &mut frame, cover);
    assert_eq!(app.selected, Some((42, 2500)));
    app.play_from_view(&ctx, (42, 2500));
    let queue: Vec<_> = app.play_queue.iter().flatten().map(|own| own.id).collect();
    assert_eq!((queue[0], queue[1], queue.len()), (2500, 1, 101));
    assert_eq!(app.queue_origin.as_deref(), Some("library"));
    app.demo = false;

    // Without the search it is My music as it was.
    app.filter.clear();
    assert_eq!(shown(&mut app, &ctx).len(), 100);
}

#[test]
fn a_found_track_taken_out_of_my_music_goes_from_the_list() {
    let ctx = egui::Context::default();
    let mut app = app(&ctx);
    types(&mut app, &ctx, "far");
    answers(&mut app, &ctx, false, Ok(tracks(2500..=2501, "Far")));
    assert_eq!(shown(&mut app, &ctx), [2500, 2501]);
    assert!(app.known_track((42, 2501)).is_some());
    app.removed_from_library.insert((42, 2500));
    app.track_view_cache.invalidate();
    assert_eq!(shown(&mut app, &ctx), [2501]);
    // Read with a page meanwhile, it stands at its own place, once.
    app.library.tracks.extend(tracks(2501..=2501, "Far"));
    app.track_view_cache.invalidate();
    assert_eq!(shown(&mut app, &ctx), [2501]);
    assert_eq!(app.library_found_from(), None);
}

#[test]
fn where_vk_does_not_look_the_whole_list_is_read_as_before() {
    let ctx = egui::Context::default();
    let mut app = app(&ctx);
    types(&mut app, &ctx, "far");
    assert!(app.vk_searches_library());
    answers(&mut app, &ctx, false, Err(ApiError::Format));
    assert!(!app.vk_searches_library());
    // A continuation that brings nothing new is the last one.
    types(&mut app, &ctx, "farther");
    assert!(app.vk_searches_library(), "the next query is asked again");
    answers(&mut app, &ctx, false, Ok(tracks(2500..=2500, "Farther")));
    answers(&mut app, &ctx, true, Ok(tracks(2500..=2501, "Farther")));
    assert_eq!(shown(&mut app, &ctx), [2500, 2501]);
    // Another account's answer is nobody's.
    let count = app.library_search.found.len();
    app.session.as_mut().unwrap().profile.id = 43;
    answers(&mut app, &ctx, false, Ok(Vec::new()));
    assert_eq!(app.library_search.found.len(), count);
}
