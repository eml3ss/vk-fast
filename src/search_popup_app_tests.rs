//! The suggestions popup under the search field: opening it, what it lists
//! in both search modes, its clicks, Enter and Escape. Synthetic data only;
//! nothing reaches VK.
use super::*;
use crate::app::tests::{
    account_ui_click, account_ui_frame, account_ui_shapes, account_ui_text_rect, page,
    search_test_app,
};

const SIZE: egui::Vec2 = egui::vec2(1040.0, 720.0);
const FIELD_HINT: &str = "Tracks, artists, albums, playlists";

fn key(key: egui::Key) -> egui::Event {
    egui::Event::Key {
        key,
        physical_key: Some(key),
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    }
}

fn library_app(ctx: &egui::Context) -> MusicApp {
    let mut app = search_test_app(ctx);
    let mut tracks = page(2, &[1, 2]).items;
    tracks[0].title = "Library first".into();
    tracks[1].title = "Library second".into();
    app.library.tracks = tracks;
    app.library.exhausted = true;
    app.page = MusicPage::Library;
    app.search_history = true;
    app.search.history = vec!["Older search".into()];
    app
}

fn results() -> Arc<crate::web_audio::SearchResults> {
    let mut tracks = page(3, &[11, 12, 13]).items;
    for (track, title) in tracks
        .iter_mut()
        .zip(["Result one", "Result two", "Result three"])
    {
        track.title = title.into();
    }
    Arc::new(crate::web_audio::SearchResults {
        tracks,
        artists: vec![
            ArtistRef {
                id: "100".into(),
                name: "First Artist".into(),
            },
            ArtistRef {
                id: "200".into(),
                name: "Second Artist".into(),
            },
        ],
        artist_images: HashMap::new(),
        albums: Vec::new(),
        playlists: Vec::new(),
        has_more: false,
        next_offset: 0,
    })
}

/// Settles the window, clicks the search field and returns the field.
fn open(ctx: &egui::Context, app: &mut MusicApp, tick: &mut u32) -> egui::Rect {
    let mut output = account_ui_frame(ctx, app, SIZE, tick, Vec::new());
    for _ in 0..3 {
        output = account_ui_frame(ctx, app, SIZE, tick, Vec::new());
    }
    let field = account_ui_text_rect(&output, FIELD_HINT).unwrap();
    account_ui_click(ctx, app, SIZE, tick, field.center());
    field
}

fn typed(ctx: &egui::Context, app: &mut MusicApp, tick: &mut u32, text: &str) {
    account_ui_frame(ctx, app, SIZE, tick, vec![egui::Event::Text(text.into())]);
}

#[test]
fn a_click_opens_the_popup_over_the_page_without_moving_it() {
    let ctx = egui::Context::default();
    let mut app = library_app(&ctx);
    let mut tick = 0;
    let mut output = account_ui_frame(&ctx, &mut app, SIZE, &mut tick, Vec::new());
    for _ in 0..3 {
        output = account_ui_frame(&ctx, &mut app, SIZE, &mut tick, Vec::new());
    }
    let page_before = app.page_rect;
    let row_before = account_ui_text_rect(&output, "Library second").unwrap();
    assert!(account_ui_text_rect(&output, "Older search").is_none());
    let field = account_ui_text_rect(&output, FIELD_HINT).unwrap();
    account_ui_click(&ctx, &mut app, SIZE, &mut tick, field.center());
    let output = account_ui_frame(&ctx, &mut app, SIZE, &mut tick, Vec::new());
    assert!(app.search_popup_shown());
    assert!(app.page == MusicPage::Library);
    let recent = account_ui_text_rect(&output, "Older search").expect("recent searches");
    assert!(recent.top() > field.bottom(), "under the field");
    let popup = app.search.popup_rect.unwrap();
    assert!(popup.contains_rect(recent));
    assert!(popup.top() > field.bottom() && popup.top() < field.bottom() + 20.0);
    // The page under it stays exactly where it was.
    assert_eq!(app.page_rect, page_before);
    assert_eq!(
        account_ui_text_rect(&output, "Library second").unwrap(),
        row_before
    );
    // Its shadow spreads evenly around it, not to the lower right.
    let shadow = account_ui_shapes(&output)
        .into_iter()
        .find_map(|shape| match shape {
            egui::Shape::Rect(rect) if rect.blur_width > 0.0 && rect.rect.contains_rect(recent) => {
                Some(rect.rect.expand(rect.blur_width * 0.5))
            }
            _ => None,
        })
        .expect("popup shadow");
    let gaps = [
        popup.left() - shadow.left(),
        shadow.right() - popup.right(),
        popup.top() - shadow.top(),
        shadow.bottom() - popup.bottom(),
    ];
    assert!(gaps[0] > 1.0, "{gaps:?}");
    assert!(
        gaps.iter().all(|gap| (gap - gaps[0]).abs() < 0.5),
        "{gaps:?}"
    );
    // Over the page: the popup's layer is the one under the pointer.
    assert_eq!(
        ctx.layer_id_at(recent.center()).map(|layer| layer.order),
        Some(egui::Order::Foreground)
    );
}

#[test]
fn the_popup_shows_two_tracks_and_one_artist_in_both_modes_and_the_page_stays() {
    for search_on_enter in [false, true] {
        popup_results(search_on_enter);
    }
}

fn popup_results(search_on_enter: bool) {
    let ctx = egui::Context::default();
    let mut app = library_app(&ctx);
    app.search_on_enter = search_on_enter;
    let mut tick = 0;
    let field = open(&ctx, &mut app, &mut tick);
    typed(&ctx, &mut app, &mut tick, "res");
    let output = account_ui_frame(&ctx, &mut app, SIZE, &mut tick, Vec::new());
    // Typing no longer opens the search page by itself.
    assert!(app.page == MusicPage::Library);
    assert!(app.search_popup_shown());
    assert!(account_ui_text_rect(&output, "Result one").is_none());
    assert!(account_ui_text_rect(&output, "No results found.").is_none());
    app.search.results = Some(results());
    app.search.results_query = "res".into();
    let output = account_ui_frame(&ctx, &mut app, SIZE, &mut tick, Vec::new());
    let popup = app.search.popup_rect.unwrap();
    let first = account_ui_text_rect(&output, "Result one").unwrap();
    let second = account_ui_text_rect(&output, "Result two").unwrap();
    let artist = account_ui_text_rect(&output, "First Artist").unwrap();
    assert!(popup.contains_rect(first) && popup.contains_rect(second));
    assert!(
        popup.contains_rect(artist) && artist.top() > second.bottom(),
        "{popup:?} {second:?} {artist:?}"
    );
    assert!(account_ui_text_rect(&output, "Result three").is_none());
    assert!(account_ui_text_rect(&output, "Second Artist").is_none());
    // A click on a track plays it and closes the popup.
    account_ui_click(&ctx, &mut app, SIZE, &mut tick, first.center());
    assert_eq!(app.selected, Some((1, 11)));
    assert!(!app.search_popup_shown());
    assert!(app.page == MusicPage::Library);
    // A click on the artist opens the artist's page.
    account_ui_click(&ctx, &mut app, SIZE, &mut tick, field.center());
    let output = account_ui_frame(&ctx, &mut app, SIZE, &mut tick, Vec::new());
    let artist = account_ui_text_rect(&output, "First Artist").unwrap();
    account_ui_click(&ctx, &mut app, SIZE, &mut tick, artist.center());
    assert!(matches!(&app.page, MusicPage::Artist(artist) if artist.id == "100"));
    assert!(!app.search_popup_shown());
}

#[test]
fn suggestions_stand_above_the_results_and_a_click_searches_it() {
    let ctx = egui::Context::default();
    let mut app = library_app(&ctx);
    app.search_on_enter = true;
    let mut tick = 0;
    open(&ctx, &mut app, &mut tick);
    typed(&ctx, &mut app, &mut tick, "res");
    app.search.hints = vec!["result hint".into(), "resting hint".into()];
    app.search.hints_for = "res".into();
    app.search.hints_due = None;
    app.search.results = Some(results());
    app.search.results_query = "res".into();
    let output = account_ui_frame(&ctx, &mut app, SIZE, &mut tick, Vec::new());
    let hint = account_ui_text_rect(&output, "result hint").unwrap();
    let popup = app.search.popup_rect.unwrap();
    assert!(popup.contains_rect(hint));
    // With Enter too, the first results stand under the suggestions.
    let track = account_ui_text_rect(&output, "Result one").unwrap();
    let artist = account_ui_text_rect(&output, "First Artist").unwrap();
    assert!(popup.contains_rect(track) && popup.contains_rect(artist));
    assert!(track.top() > hint.bottom() && artist.top() > track.bottom());
    account_ui_click(&ctx, &mut app, SIZE, &mut tick, hint.center());
    assert!(matches!(&app.page, MusicPage::Search(query) if query == "result hint"));
    assert!(!app.search.popup);
}

#[test]
fn enter_opens_the_search_page_in_both_modes_and_closes_the_popup() {
    for search_on_enter in [true, false] {
        let ctx = egui::Context::default();
        let mut app = library_app(&ctx);
        app.search_on_enter = search_on_enter;
        let mut tick = 0;
        open(&ctx, &mut app, &mut tick);
        typed(&ctx, &mut app, &mut tick, "query");
        assert!(app.search_popup_shown());
        account_ui_frame(&ctx, &mut app, SIZE, &mut tick, vec![key(egui::Key::Enter)]);
        assert!(matches!(&app.page, MusicPage::Search(query) if query == "query"));
        assert!(!app.search.popup);
        let output = account_ui_frame(&ctx, &mut app, SIZE, &mut tick, Vec::new());
        assert!(app.search.popup_rect.is_none());
        assert!(account_ui_text_rect(&output, "Older search").is_none());
        app.go_back(&ctx);
        assert!(app.page == MusicPage::Library);
    }
}

#[test]
fn escape_and_a_click_elsewhere_close_the_popup() {
    let ctx = egui::Context::default();
    let mut app = library_app(&ctx);
    let mut tick = 0;
    let field = open(&ctx, &mut app, &mut tick);
    typed(&ctx, &mut app, &mut tick, "q");
    assert!(app.search_popup_shown());
    account_ui_frame(
        &ctx,
        &mut app,
        SIZE,
        &mut tick,
        vec![key(egui::Key::Escape)],
    );
    account_ui_frame(&ctx, &mut app, SIZE, &mut tick, Vec::new());
    assert!(!app.search_popup_shown());
    assert_eq!(app.search.input, "q", "Escape keeps what was typed");
    assert!(app.page == MusicPage::Library);
    // Opened again, a click on the page closes it without searching.
    account_ui_click(&ctx, &mut app, SIZE, &mut tick, field.center());
    account_ui_frame(&ctx, &mut app, SIZE, &mut tick, Vec::new());
    assert!(app.search_popup_shown());
    let popup = app.search.popup_rect.unwrap();
    let elsewhere = egui::pos2(popup.center().x, SIZE.y - 140.0);
    assert!(!popup.contains(elsewhere));
    account_ui_click(&ctx, &mut app, SIZE, &mut tick, elsewhere);
    assert!(!app.search_popup_shown());
    assert!(app.page == MusicPage::Library);
}

/// A search request that never answers, as if still on its way to VK, and
/// the end that would answer it.
fn pending(
    app: &MusicApp,
    query: &str,
) -> (
    SearchRequest<crate::web_audio::SearchResults>,
    mpsc::SyncSender<Result<crate::web_audio::SearchResults, WebAudioError>>,
) {
    let (sender, receiver) = mpsc::sync_channel(1);
    let request = SearchRequest {
        owner: 42,
        query: query.into(),
        offset: 0,
        generation: app.search.generation,
        canceled: Arc::new(AtomicBool::new(false)),
        receiver,
    };
    (request, sender)
}

#[test]
fn the_popup_shows_tracks_and_artists_before_albums_and_playlists_arrive() {
    let ctx = egui::Context::default();
    let mut app = library_app(&ctx);
    let mut tick = 0;
    open(&ctx, &mut app, &mut tick);
    typed(&ctx, &mut app, &mut tick, "res");
    let (request, _answer) = pending(&app, "res");
    app.search.results_request = Some(request);
    let (sender, receiver) = mpsc::sync_channel(1);
    app.search.preview_receiver = Some(receiver);
    sender.send(results().as_ref().clone()).unwrap();
    app.poll_search(&ctx);
    // The first page is still on its way; its tracks and artist show.
    assert!(app.search.results_request.is_some());
    assert!(app.search.results.is_none());
    let output = account_ui_frame(&ctx, &mut app, SIZE, &mut tick, Vec::new());
    let popup = app.search.popup_rect.unwrap();
    let track = account_ui_text_rect(&output, "Result one").unwrap();
    let artist = account_ui_text_rect(&output, "First Artist").unwrap();
    assert!(popup.contains_rect(track) && popup.contains_rect(artist));
    // A preview for other text is not shown.
    app.search.preview.as_mut().unwrap().0 = "other".into();
    let output = account_ui_frame(&ctx, &mut app, SIZE, &mut tick, Vec::new());
    assert!(account_ui_text_rect(&output, "Result one").is_none());
}

#[test]
fn enter_keeps_the_popups_search_on_its_way_instead_of_starting_again() {
    let ctx = egui::Context::default();
    let mut app = library_app(&ctx);
    app.search.input = "query".into();
    let (request, _answer) = pending(&app, "query");
    let canceled = request.canceled.clone();
    app.search.results_request = Some(request);
    app.submit_search(&ctx, "query".into());
    let kept = app
        .search
        .results_request
        .as_ref()
        .expect("still on its way");
    assert!(Arc::ptr_eq(&kept.canceled, &canceled));
    assert!(!canceled.load(Ordering::Acquire));
    // Its answer still counts after Enter.
    assert_eq!(kept.generation, app.search.generation);
    assert!(matches!(&app.page, MusicPage::Search(query) if query == "query"));

    // A search for other text is dropped.
    app.search.input = "next".into();
    app.search.edit();
    let (request, _next_answer) = pending(&app, "next");
    let canceled = request.canceled.clone();
    app.search.results_request = Some(request);
    app.submit_search(&ctx, "different".into());
    assert!(canceled.load(Ordering::Acquire));
}

#[test]
fn enter_shows_a_fresh_first_page_without_asking_vk_again() {
    let ctx = egui::Context::default();
    let mut app = library_app(&ctx);
    app.demo = false;
    // Unverified, so nothing reaches VK.
    app.session.as_mut().unwrap().music = Some(
        WebAudioClient::new(vec![SessionCookie {
            domain: ".vk.ru".into(),
            path: "/".into(),
            name: "remixsid".into(),
            value: "synthetic-session".into(),
            secure: true,
            expires_unix: None,
        }])
        .unwrap(),
    );
    app.library.offset = 100;
    assert!(app.search_ready());
    let found = results();
    app.search.cache.insert("query".into(), found.clone());
    app.search.fetched = Some(("query".into(), Instant::now()));
    app.submit_search(&ctx, "query".into());
    assert!(app.search.results_request.is_none(), "fresh: no new search");
    assert!(Arc::ptr_eq(app.search.results.as_ref().unwrap(), &found));
    // Older than a minute, it is searched again.
    app.page = MusicPage::Library;
    app.search.results_query.clear();
    app.search.fetched = Some(("query".into(), Instant::now() - SEARCH_FRESH * 2));
    app.submit_search(&ctx, "query".into());
    assert!(app.search.results_request.is_some());
    app.search.cancel_requests();
}

#[test]
fn the_magnifier_searches_what_is_typed_and_does_nothing_over_an_empty_field() {
    let ctx = egui::Context::default();
    let mut app = library_app(&ctx);
    let mut tick = 0;
    let mut output = account_ui_frame(&ctx, &mut app, SIZE, &mut tick, Vec::new());
    for _ in 0..3 {
        output = account_ui_frame(&ctx, &mut app, SIZE, &mut tick, Vec::new());
    }
    let hint = account_ui_text_rect(&output, FIELD_HINT).unwrap();
    // The magnifier opens the field, 12 points in.
    let field = app.search.popup_anchor.unwrap();
    let magnifier = egui::pos2(field.left() + 12.0 + 9.0, field.center().y);
    assert!(magnifier.x < hint.left());
    account_ui_click(&ctx, &mut app, SIZE, &mut tick, magnifier);
    assert!(
        app.page == MusicPage::Library,
        "an empty field searches nothing"
    );
    account_ui_click(&ctx, &mut app, SIZE, &mut tick, hint.center());
    typed(&ctx, &mut app, &mut tick, "query");
    // egui hit-tests by last frame's widgets: the magnifier became a button
    // in the frame after the text came.
    account_ui_frame(&ctx, &mut app, SIZE, &mut tick, Vec::new());
    account_ui_click(&ctx, &mut app, SIZE, &mut tick, magnifier);
    assert!(matches!(&app.page, MusicPage::Search(query) if query == "query"));
    assert!(!app.search_popup_shown());
}
