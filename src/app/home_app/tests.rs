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

/// VK answers what Home asked.
fn answers(app: &mut MusicApp, ctx: &egui::Context, reply: Result<Vec<HomeCollection>, ApiError>) {
    let (sender, receiver) = mpsc::sync_channel(1);
    app.home_request = Some(HomeRequest {
        owner: 42,
        canceled: Arc::default(),
        receiver,
    });
    assert!(sender.send(reply).is_ok());
    app.poll_home(ctx);
}

fn lists(app: &mut MusicApp, ctx: &egui::Context, ids: &[i64]) {
    answers(app, ctx, Ok(ids.iter().map(|id| source(*id)).collect()));
}

fn cards(app: &MusicApp) -> Vec<&str> {
    let titles = app.home_sources.iter();
    titles.map(|source| source.title.as_str()).collect()
}

/// A click on the card.
fn opens(app: &mut MusicApp, ctx: &egui::Context, id: i64) -> MusicPage {
    let page = app.sidebar_collection_page(source(id).playlist());
    app.navigate_music(ctx, page.clone());
    page
}

fn content(id: i64, tracks: Vec<Track>) -> crate::vk::api::AlbumPage {
    crate::vk::api::AlbumPage {
        unfinished: false,
        album: source(id).playlist(),
        artists: Vec::new(),
        year: None,
        description: None,
        creator: None,
        total_tracks: Some(tracks.len()),
        tracks,
        stats: crate::vk::api::AlbumStats {
            plays: Some(0),
            created_at: None,
            updated_at: Some(1_700_000_000),
        },
        kind: Default::default(),
    }
}

/// VK answers what the open page asked.
fn page_answers(
    app: &mut MusicApp,
    ctx: &egui::Context,
    reply: Result<crate::vk::api::AlbumPage, ApiError>,
) {
    let (sender, receiver) = mpsc::sync_channel(1);
    app.detail_request = Some(DetailRequest {
        owner: 42,
        key: app.page.data_key().unwrap(),
        canceled: Arc::default(),
        receiver,
    });
    assert!(sender.send(reply.map(DetailPage::Playlist)).is_ok());
    app.poll_detail(ctx);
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
    app.show_saved_screens(42, (Some(home), None, None, None, None));
    assert_eq!(cards(&app), ["-41", "-21", "-24"]);
    lists(&mut app, &ctx, &[NEW_YEAR, FOR_YOU, DISCOVERIES]);
    assert_eq!(cards(&app), ["-41", "-21", "-24"]);
    // The holidays are over.
    lists(&mut app, &ctx, &[FOR_YOU, DISCOVERIES]);
    assert_eq!(cards(&app), ["-21", "-24"]);
}

#[test]
fn a_card_opens_as_a_playlist_without_the_plays_vk_does_not_count() {
    let ctx = egui::Context::default();
    let mut app = signed_in(&ctx);
    lists(&mut app, &ctx, &[FOR_YOU]);
    let page_open = opens(&mut app, &ctx, FOR_YOU);
    assert!(matches!(&page_open, MusicPage::Playlist(open) if open.title == "-21"));
    page_answers(&mut app, &ctx, Ok(content(FOR_YOU, page(2, &[7, 8]).items)));
    assert!(app.page == page_open && app.detail_error.is_none());
    assert_eq!(app.view_tracks().len(), 2);
    let stats = match app.details["playlist:42_-21"].as_ref() {
        DetailPage::Playlist(playlist) => playlist.stats.clone(),
        _ => panic!("a playlist"),
    };
    assert_eq!((stats.plays, stats.updated_at), (None, Some(1_700_000_000)));

    // The user's own new playlist does have none.
    app.page = MusicPage::Playlist(source(5).playlist());
    page_answers(&mut app, &ctx, Ok(content(5, page(1, &[7]).items)));
    assert!(matches!(
        app.details["playlist:42_5"].as_ref(),
        DetailPage::Playlist(playlist) if playlist.stats.plays == Some(0)
    ));
}

#[test]
fn a_page_open_on_a_collection_vk_took_down_keeps_its_tracks() {
    let ctx = egui::Context::default();
    let mut app = signed_in(&ctx);
    lists(&mut app, &ctx, &[NEW_YEAR, FOR_YOU]);
    let page_open = opens(&mut app, &ctx, NEW_YEAR);
    page_answers(
        &mut app,
        &ctx,
        Ok(content(NEW_YEAR, page(2, &[7, 8]).items)),
    );
    lists(&mut app, &ctx, &[FOR_YOU]);
    assert_eq!(cards(&app), ["-21"]);
    assert!(app.page == page_open);
    assert_eq!(app.view_tracks().len(), 2);
    // Refreshed, it is refused; what is there stays, and nothing is wrong.
    page_answers(&mut app, &ctx, Err(ApiError::Rejected));
    lists(&mut app, &ctx, &[FOR_YOU]);
    assert!(app.page == page_open && app.detail_error.is_none());
    assert_eq!(app.view_tracks().len(), 2);

    // Back to it still works.
    app.navigate_music(&ctx, MusicPage::Home);
    app.go_back(&ctx);
    assert_eq!(app.view_tracks().len(), 2);
}

#[test]
fn a_card_left_from_a_collection_vk_took_down_goes_quietly_when_opened() {
    let ctx = egui::Context::default();
    for reply in [
        Err(ApiError::Rejected),
        Err(ApiError::Format),
        Ok(content(NEW_YEAR, Vec::new())),
    ] {
        let mut app = signed_in(&ctx);
        lists(&mut app, &ctx, &[NEW_YEAR, FOR_YOU]);
        let page_open = opens(&mut app, &ctx, NEW_YEAR);
        page_answers(&mut app, &ctx, reply);
        // Home is asked again instead of showing an error.
        assert!(app.page == page_open && app.detail_error.is_none());
        assert!(app.asking_about_collection() && app.home_request.is_some());
        lists(&mut app, &ctx, &[FOR_YOU]);
        assert!(app.page == MusicPage::Home);
        assert!(app.home_error.is_none() && app.detail_error.is_none());
        assert_eq!(cards(&app), ["-21"]);
        assert!(app.home_request.is_none() && app.home_refused.is_none());
    }
}

#[test]
fn a_refused_collection_that_is_still_there_shows_the_error() {
    let ctx = egui::Context::default();
    let mut app = signed_in(&ctx);
    lists(&mut app, &ctx, &[FOR_YOU, DISCOVERIES]);
    let page_open = opens(&mut app, &ctx, DISCOVERIES);
    page_answers(&mut app, &ctx, Err(ApiError::Rejected));
    assert!(app.detail_error.is_none());
    lists(&mut app, &ctx, &[FOR_YOU, DISCOVERIES]);
    assert_eq!(app.detail_error, Some(ApiError::Rejected));
    assert!(app.page == page_open && app.home_error.is_none());
    // Home does not answer either: the page still says what happened to it.
    page_answers(&mut app, &ctx, Err(ApiError::Rejected));
    assert!(app.detail_error.is_none());
    answers(&mut app, &ctx, Err(ApiError::Network));
    assert_eq!(app.detail_error, Some(ApiError::Rejected));
    // A bad connection says nothing about the collection.
    page_answers(&mut app, &ctx, Err(ApiError::Network));
    assert_eq!(app.detail_error, Some(ApiError::Network));
    assert!(app.home_request.is_none());
}

#[test]
fn a_card_played_in_place_does_not_open_its_page() {
    let ctx = egui::Context::default();
    let mut app = signed_in(&ctx);
    lists(&mut app, &ctx, &[DISCOVERIES]);
    let playlist = source(DISCOVERIES).playlist();
    let list = content(DISCOVERIES, page(2, &[7, 8]).items);
    app.details.insert(
        "playlist:42_-24".into(),
        Arc::new(DetailPage::Playlist(list)),
    );
    let its_page = app.sidebar_collection_page(playlist.clone());
    app.play_cover(&ctx, playlist, its_page);
    assert!(app.page == MusicPage::Home);
    assert_eq!(app.queue_origin.as_deref(), Some("playlist:42_-24"));
    assert_eq!(app.play_queue.as_ref().map(Vec::len), Some(2));
}
