//! VK's seasonal collections, such as the New Year's, come first and go
//! without a trace.
use super::*;
use crate::{
    app::tests::{page, search_test_app},
    storage::screen_cache::{Card, Home},
    vk::api::HomeCollection,
};

const NEW_YEAR: i64 = -41;
const FOR_YOU: i64 = -21;
const DISCOVERIES: i64 = -24;

fn source(id: i64) -> HomeCollection {
    HomeCollection {
        id: format!("42_{id}"),
        owner_id: 42,
        playlist_id: id,
        title: id.to_string(),
        subtitle: String::new(),
        cover_url: None,
        access_key: None,
        tracks: Vec::new(),
    }
}

/// Signed in as 42 with a client that never gets to send anything.
fn signed_in(ctx: &egui::Context) -> MusicApp {
    let mut app = search_test_app(ctx);
    app.demo = false;
    app.page = MusicPage::Home;
    app.session.as_mut().unwrap().music = Some(ApiClient::synthetic());
    app
}

/// VK answers the request being waited for.
fn answers(app: &mut MusicApp, ctx: &egui::Context, reply: Result<HomeReply, ApiError>) {
    let (sender, receiver) = mpsc::sync_channel(1);
    let collection = app
        .home_request
        .take()
        .and_then(|request| request.collection.clone());
    app.home_request = Some(HomeRequest {
        owner: 42,
        collection,
        canceled: Arc::default(),
        receiver,
    });
    assert!(sender.send(reply).is_ok());
    app.poll_home(ctx);
}

fn lists(app: &mut MusicApp, ctx: &egui::Context, ids: &[i64]) {
    let sources = ids.iter().map(|id| source(*id)).collect();
    answers(app, ctx, Ok(HomeReply::Catalog(sources)));
}

fn cards(app: &MusicApp) -> Vec<&str> {
    app.home_collections[..app.home_cards()]
        .iter()
        .map(|collection| collection.title.as_str())
        .collect()
}

#[test]
fn a_saved_home_shows_in_the_order_vk_will_answer_with() {
    let ctx = egui::Context::default();
    let mut app = signed_in(&ctx);
    // As the version before saved it: «Для вас» ahead of everything.
    let saved = [FOR_YOU, NEW_YEAR, DISCOVERIES].map(|id| {
        let source = source(id);
        Card {
            id: source.id,
            owner_id: source.owner_id,
            playlist_id: source.playlist_id,
            title: source.title,
            ..Default::default()
        }
    });
    let home = Home {
        cards: saved.into(),
        ..Default::default()
    };
    app.show_saved_screens(42, (Some(home), None, None, None));
    assert_eq!(cards(&app), ["-41", "-21", "-24"]);
    lists(&mut app, &ctx, &[NEW_YEAR, FOR_YOU, DISCOVERIES]);
    assert_eq!(cards(&app), ["-41", "-21", "-24"]);
    // The holidays are over.
    lists(&mut app, &ctx, &[FOR_YOU, DISCOVERIES]);
    assert_eq!(cards(&app), ["-21", "-24"]);
    assert_eq!(app.home_collections.len(), 2);
}

#[test]
fn a_page_open_on_a_collection_vk_took_down_keeps_its_tracks() {
    let ctx = egui::Context::default();
    let mut app = signed_in(&ctx);
    lists(&mut app, &ctx, &[NEW_YEAR, FOR_YOU]);
    app.open_collection(&ctx, "42_-41".into(), false);
    let tracks = page(2, &[7, 8]).items;
    answers(
        &mut app,
        &ctx,
        Ok(HomeReply::Tracks("42_-41".into(), tracks)),
    );
    app.start_queue_from(&ctx, page(2, &[7, 8]).items, "collection:42_-41".into());
    lists(&mut app, &ctx, &[FOR_YOU]);
    assert_eq!(cards(&app), ["-21"]);
    assert!(app.page == MusicPage::Collection("42_-41".into()));
    assert_eq!(app.view_tracks().len(), 2);
    assert_eq!(app.play_queue.as_ref().map(Vec::len), Some(2));

    // Back to it still works, and Home does not get its card again.
    app.navigate_music(&ctx, MusicPage::Home);
    app.go_back(&ctx);
    assert_eq!(app.view_tracks().len(), 2);
    lists(&mut app, &ctx, &[FOR_YOU]);
    assert_eq!(cards(&app), ["-21"]);
    // Another year.
    lists(&mut app, &ctx, &[NEW_YEAR, FOR_YOU]);
    assert_eq!(cards(&app), ["-41", "-21"]);
    assert_eq!(app.home_collections.len(), 2);
}

#[test]
fn a_card_left_from_a_collection_vk_took_down_goes_quietly_when_opened() {
    let ctx = egui::Context::default();
    for refused in [true, false] {
        let mut app = signed_in(&ctx);
        lists(&mut app, &ctx, &[NEW_YEAR, FOR_YOU]);
        app.open_collection(&ctx, "42_-41".into(), false);
        assert!(app.page == MusicPage::Collection("42_-41".into()));
        let reply = if refused {
            Err(ApiError::Rejected)
        } else {
            Ok(HomeReply::Tracks("42_-41".into(), Vec::new()))
        };
        answers(&mut app, &ctx, reply);
        // Home is asked again instead of showing an error.
        assert!(app.home_error.is_none());
        let request = app.home_request.as_ref().expect("Home is asked again");
        assert!(request.collection.is_none());
        lists(&mut app, &ctx, &[FOR_YOU]);
        assert!(app.page == MusicPage::Home && app.home_error.is_none());
        assert_eq!(cards(&app), ["-21"]);
        assert!(app.home_request.is_none() && app.home_refused.is_none());
    }
}

#[test]
fn a_refused_collection_that_is_still_there_shows_the_error() {
    let ctx = egui::Context::default();
    let mut app = signed_in(&ctx);
    lists(&mut app, &ctx, &[FOR_YOU, DISCOVERIES]);
    app.play_home_collection(&ctx, "42_-24".into());
    assert!(app.home_autoplay.is_some());
    answers(&mut app, &ctx, Err(ApiError::Rejected));
    assert!(app.home_error.is_none() && app.home_autoplay.is_none());
    lists(&mut app, &ctx, &[FOR_YOU, DISCOVERIES]);
    assert_eq!(app.home_error, Some(ApiError::Rejected));
    assert_eq!(cards(&app), ["-21", "-24"]);
    // A bad connection says nothing about the collection.
    app.play_home_collection(&ctx, "42_-24".into());
    answers(&mut app, &ctx, Err(ApiError::Network));
    assert_eq!(app.home_error, Some(ApiError::Network));
    assert!(app.home_request.is_none());
}

#[test]
fn a_loading_collection_says_so_as_close_to_the_search_as_my_music() {
    use crate::app::tests::{account_ui_frame, account_ui_text_rect};
    let ctx = egui::Context::default();
    let mut app = signed_in(&ctx);
    app.language = Language::English;
    lists(&mut app, &ctx, &[DISCOVERIES]);
    app.library.tracks.clear();
    app.library.total = None;
    let mut tick = 0;
    let mut gap = |app: &mut MusicApp| {
        // Held so that the page keeps loading.
        let (_tracks, pending) = mpsc::sync_channel(1);
        let (_reply, receiver) = mpsc::sync_channel(1);
        app.pending = Some(pending);
        app.home_request = Some(HomeRequest {
            owner: 42,
            collection: Some("42_-24".into()),
            canceled: Arc::default(),
            receiver,
        });
        let mut output = egui::FullOutput::default();
        for _ in 0..3 {
            let size = egui::vec2(1120.0, 800.0);
            output = account_ui_frame(&ctx, app, size, &mut tick, Vec::new());
        }
        let search = account_ui_text_rect(&output, "Search tracks").expect("the search");
        let loading = account_ui_text_rect(&output, "Loading tracks…").expect("the spinner's text");
        loading.top() - search.bottom()
    };
    app.page = MusicPage::Collection("42_-24".into());
    let collection = gap(&mut app);
    app.page = MusicPage::Library;
    let library = gap(&mut app);
    assert!((collection - library).abs() < 0.5, "{collection} {library}");
}
