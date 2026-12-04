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
