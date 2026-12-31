//! The suggestions popup under the search field: opening it, what it lists
//! its clicks, Enter and Escape. Synthetic data only;
//! nothing reaches VK.
use super::*;
use crate::app::tests::{
    account_ui_click, account_ui_frame, account_ui_shapes, account_ui_text_rect, page,
    search_test_app,
};

const SIZE: egui::Vec2 = egui::vec2(1040.0, 720.0);
const FIELD_HINT: &str = "Search all music";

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

const ORDINALS: [&str; 6] = ["one", "two", "three", "four", "five", "six"];

fn album(id: i64, title: &str) -> AlbumRef {
    AlbumRef {
        id,
        owner_id: -1,
        title: title.into(),
        access_key: None,
        cover_url: None,
    }
}

/// Twenty-five tracks ("Result one", "Result two", "Result three", then
/// "Result 4" and on), six artists and three albums and playlists.
fn results() -> Arc<crate::vk::api::SearchResults> {
    let ids: Vec<i64> = (11..36).collect();
    let mut tracks = page(ids.len(), &ids).items;
    for (index, track) in tracks.iter_mut().enumerate() {
        track.title = match ORDINALS.get(index).filter(|_| index < 3) {
            Some(ordinal) => format!("Result {ordinal}"),
            None => format!("Result {}", index + 1),
        };
    }
    let artist_names = ["First", "Second", "Third", "Fourth", "Fifth", "Sixth"];
    Arc::new(crate::vk::api::SearchResults {
        lyrics: Vec::new(),
        album_kinds: Default::default(),
        tracks,
        artists: artist_names
            .iter()
            .enumerate()
            .map(|(index, name)| ArtistRef {
                id: format!("{}00", index + 1),
                name: format!("{name} Artist"),
            })
            .collect(),
        artist_images: HashMap::new(),
        albums: (0..3)
            .map(|index| album(100 + index, &format!("Album {}", ORDINALS[index as usize])))
            .collect(),
        playlists: (0..3)
            .map(|index| crate::vk::api::UserPlaylist {
                release: Default::default(),
                album: album(
                    200 + index,
                    &format!("Playlist {}", ORDINALS[index as usize]),
                ),
                kind: crate::vk::api::CollectionKind::Playlist,
                byline: String::new(),
                original: None,
                subtitle: String::new(),
                track_count: None,
                can_add_tracks: false,
            })
            .collect(),
        has_more: false,
        next_offset: 0,
        more: Default::default(),
    })
}

/// Rolls the popup's list to its end.
fn scroll_to_end(
    ctx: &egui::Context,
    app: &mut MusicApp,
    tick: &mut u32,
    over: egui::Pos2,
) -> egui::FullOutput {
    let wheel = egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        delta: egui::vec2(0.0, -6000.0),
        phase: egui::TouchPhase::Move,
        modifiers: egui::Modifiers::NONE,
    };
    account_ui_frame(
        ctx,
        app,
        SIZE,
        tick,
        vec![egui::Event::PointerMoved(over), wheel],
    );
    let mut output = account_ui_frame(ctx, app, SIZE, tick, Vec::new());
    for _ in 0..30 {
        output = account_ui_frame(ctx, app, SIZE, tick, vec![egui::Event::PointerMoved(over)]);
    }
    output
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
fn the_popup_lists_tracks_artists_albums_and_playlists_and_the_page_stays() {
    let ctx = egui::Context::default();
    let mut app = library_app(&ctx);
    let mut tick = 0;
    let field = open(&ctx, &mut app, &mut tick);
    typed(&ctx, &mut app, &mut tick, "res");
    // The field and the popup under it have widened.
    for _ in 0..5 {
        account_ui_frame(&ctx, &mut app, SIZE, &mut tick, Vec::new());
    }
    let output = account_ui_frame(&ctx, &mut app, SIZE, &mut tick, Vec::new());
    // Typing no longer opens the search page by itself.
    assert!(app.page == MusicPage::Library);
    assert!(app.search_popup_shown());
    assert!(account_ui_text_rect(&output, "Result one").is_none());
    assert!(account_ui_text_rect(&output, "No results found.").is_none());
    // Placeholders only: no scrollbar yet.
    let narrow = app.search.popup_rect.unwrap();
    app.search.typed.results = Some(results());
    app.search.typed.query = "res".into();
    // The scrollbar shows from the frame after the list outgrew the popup.
    account_ui_frame(&ctx, &mut app, SIZE, &mut tick, Vec::new());
    let output = account_ui_frame(&ctx, &mut app, SIZE, &mut tick, Vec::new());
    let popup = app.search.popup_rect.unwrap();
    // Two tracks, two artists, two albums and two playlists, in that
    // order, then the other tracks.
    let order = [
        "Result one",
        "Result two",
        "First Artist",
        "Second Artist",
        "Album one",
        "Album two",
        "Playlist one",
        "Playlist two",
        "Result three",
    ];
    let rects: Vec<egui::Rect> = order
        .iter()
        .map(|label| {
            account_ui_text_rect(&output, label).unwrap_or_else(|| panic!("missing {label}"))
        })
        .collect();
    for (pair, labels) in rects.windows(2).zip(order.windows(2)) {
        assert!(pair[1].top() > pair[0].bottom(), "{labels:?} {pair:?}");
    }
    assert!(rects.iter().all(|rect| popup.contains_rect(*rect)));
    assert!(account_ui_text_rect(&output, "Album three").is_none());
    assert!(account_ui_text_rect(&output, "Playlist three").is_none());
    // Each but the tracks says under its name what it is.
    for (name, kind) in [
        ("First Artist", "Artist"),
        ("Album one", "Album"),
        ("Playlist one", "Playlist"),
    ] {
        let name = account_ui_text_rect(&output, name).unwrap();
        let below = account_ui_shapes(&output).into_iter().any(|shape| {
            matches!(shape, egui::Shape::Text(text)
            if text.galley.text() == kind && {
                let rect = text.visual_bounding_rect();
                rect.top() > name.bottom()
                    && rect.top() - name.bottom() < 12.0
                    && (rect.left() - name.left()).abs() < 2.0
            })
        });
        assert!(below, "{kind} under {name:?}");
    }
    // The list is taller than the popup, which scrolls, and the
    // scrollbar takes its room from the rows, not from a wider popup.
    assert!(popup.height() <= 600.0 + 1.0, "{popup:?}");
    assert!(
        (popup.width() - narrow.width()).abs() < 0.5,
        "{narrow:?} {popup:?}"
    );
    let row_right = account_ui_shapes(&output)
        .into_iter()
        .filter_map(|shape| match shape {
            egui::Shape::Text(text)
                if text.galley.text() == "0:01"
                    && popup.contains_rect(text.visual_bounding_rect()) =>
            {
                Some(text.visual_bounding_rect().right())
            }
            _ => None,
        })
        .fold(f32::NEG_INFINITY, f32::max);
    assert!(
        row_right < popup.right() - 8.0 - 14.0,
        "{row_right} {popup:?}"
    );
    // A click on a track plays it; the popup stays open.
    account_ui_click(&ctx, &mut app, SIZE, &mut tick, rects[0].center());
    assert_eq!(app.selected, Some((1, 11)));
    assert!(app.search_popup_shown());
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
fn albums_and_playlists_open_from_the_popup() {
    for (label, album_page) in [("Album two", true), ("Playlist one", false)] {
        let ctx = egui::Context::default();
        let mut app = library_app(&ctx);
        let mut tick = 0;
        open(&ctx, &mut app, &mut tick);
        typed(&ctx, &mut app, &mut tick, "res");
        app.search.typed.results = Some(results());
        app.search.typed.query = "res".into();
        let output = account_ui_frame(&ctx, &mut app, SIZE, &mut tick, Vec::new());
        let row = account_ui_text_rect(&output, label).unwrap();
        account_ui_click(&ctx, &mut app, SIZE, &mut tick, row.center());
        if album_page {
            assert!(matches!(&app.page, MusicPage::Album(album) if album.id == 101));
        } else {
            assert!(matches!(&app.page, MusicPage::Playlist(playlist) if playlist.id == 200));
        }
        assert!(!app.search_popup_shown());
    }
}

#[test]
fn twenty_more_tracks_and_five_artists_in_all_follow_the_top_block() {
    let ctx = egui::Context::default();
    let mut app = library_app(&ctx);
    let mut tick = 0;
    open(&ctx, &mut app, &mut tick);
    typed(&ctx, &mut app, &mut tick, "res");
    app.search.typed.results = Some(results());
    app.search.typed.query = "res".into();
    account_ui_frame(&ctx, &mut app, SIZE, &mut tick, Vec::new());
    let popup = app.search.popup_rect.unwrap();
    let output = scroll_to_end(&ctx, &mut app, &mut tick, popup.center());
    // The last of the twenty is the twenty-second track; the rest of the
    // five artists come after it.
    let last = account_ui_text_rect(&output, "Result 22").expect("twenty more tracks");
    assert!(account_ui_text_rect(&output, "Result 23").is_none());
    let mut above = last;
    for name in ["Third Artist", "Fourth Artist", "Fifth Artist"] {
        let artist = account_ui_text_rect(&output, name).unwrap();
        assert!(artist.top() > above.bottom(), "{name}");
        assert!(popup.contains_rect(artist), "{name} {popup:?} {artist:?}");
        above = artist;
    }
    assert!(account_ui_text_rect(&output, "Sixth Artist").is_none());
}

#[test]
fn suggestions_stand_above_the_results_and_a_click_searches_it() {
    let ctx = egui::Context::default();
    let mut app = library_app(&ctx);
    let mut tick = 0;
    open(&ctx, &mut app, &mut tick);
    typed(&ctx, &mut app, &mut tick, "res");
    app.search.hints = vec!["result hint".into(), "resting hint".into()];
    app.search.hints_for = "res".into();
    app.search.hints_due = None;
    app.search.typed.results = Some(results());
    app.search.typed.query = "res".into();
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
fn enter_opens_the_search_page_and_closes_the_popup() {
    let ctx = egui::Context::default();
    let mut app = library_app(&ctx);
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
    query: &str,
) -> (
    SearchRequest<crate::vk::api::SearchResults>,
    mpsc::SyncSender<Result<crate::vk::api::SearchResults, ApiError>>,
) {
    let (sender, receiver) = mpsc::sync_channel(1);
    let request = SearchRequest {
        owner: 42,
        query: query.into(),
        offset: 0,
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
    let (request, _answer) = pending("res");
    app.search.typed.query = "res".into();
    app.search.typed.request = Some(request);
    let (sender, receiver) = mpsc::sync_channel(1);
    app.search.typed.preview_receiver = Some(receiver);
    let mut preview = results().as_ref().clone();
    preview.albums.clear();
    preview.playlists.clear();
    sender.send(preview).unwrap();
    app.poll_search(&ctx);
    // The first page is still on its way; its tracks and artists show,
    // and the albums' and playlists' places wait.
    assert!(app.search.typed.request.is_some());
    assert!(app.search.typed.results.is_none());
    let output = account_ui_frame(&ctx, &mut app, SIZE, &mut tick, Vec::new());
    let popup = app.search.popup_rect.unwrap();
    let track = account_ui_text_rect(&output, "Result one").unwrap();
    let artist = account_ui_text_rect(&output, "First Artist").unwrap();
    assert!(popup.contains_rect(track) && popup.contains_rect(artist));
    assert!(account_ui_text_rect(&output, "No results found.").is_none());
    let more = account_ui_text_rect(&output, "Result three").unwrap();
    let second = account_ui_text_rect(&output, "Second Artist").unwrap();
    // Four rows of places between the artists and the other tracks.
    assert!(
        more.top() - second.bottom() > 4.0 * 48.0,
        "{second:?} {more:?}"
    );
    // A preview for other text is not shown.
    app.search.typed.query = "other".into();
    let output = account_ui_frame(&ctx, &mut app, SIZE, &mut tick, Vec::new());
    assert!(account_ui_text_rect(&output, "Result one").is_none());
}

#[test]
fn enter_keeps_the_popups_search_on_its_way_instead_of_starting_again() {
    let ctx = egui::Context::default();
    let mut app = library_app(&ctx);
    app.search.input = "query".into();
    let (request, _answer) = pending("query");
    let canceled = request.canceled.clone();
    app.search.typed.query = request.query.clone();
    app.search.typed.request = Some(request);
    app.submit_search(&ctx, "query");
    let kept = app
        .search
        .results_request
        .as_ref()
        .expect("still on its way");
    assert!(Arc::ptr_eq(&kept.canceled, &canceled));
    assert!(!canceled.load(Ordering::Acquire));
    assert!(matches!(&app.page, MusicPage::Search(query) if query == "query"));

    // A search for other text is dropped.
    app.search.input = "next".into();
    app.search.edit();
    let (request, _next_answer) = pending("next");
    let canceled = request.canceled.clone();
    app.search.typed.query = request.query.clone();
    app.search.typed.request = Some(request);
    app.submit_search(&ctx, "different");
    assert!(canceled.load(Ordering::Acquire));
}

#[test]
fn enter_shows_a_fresh_first_page_without_asking_vk_again() {
    let ctx = egui::Context::default();
    let mut app = library_app(&ctx);
    app.demo = false;
    // Unverified, so nothing reaches VK.
    app.session.as_mut().unwrap().music = Some(ApiClient::synthetic());
    app.library.offset = 100;
    assert!(app.search_ready());
    let found = results();
    app.search.cache.insert("query".into(), found.clone());
    app.search.fetched = Some(("query".into(), Instant::now()));
    app.submit_search(&ctx, "query");
    assert!(app.search.results_request.is_none(), "fresh: no new search");
    assert!(Arc::ptr_eq(app.search.results.as_ref().unwrap(), &found));
    // Older than a minute, it is searched again.
    app.page = MusicPage::Library;
    app.search.results_query.clear();
    app.search.fetched = Some(("query".into(), Instant::now() - SEARCH_FRESH * 2));
    app.submit_search(&ctx, "query");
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

#[test]
fn a_hovered_track_dims_its_cover_under_a_play_sign_as_in_the_queue() {
    let ctx = egui::Context::default();
    let mut app = library_app(&ctx);
    let mut tick = 0;
    open(&ctx, &mut app, &mut tick);
    typed(&ctx, &mut app, &mut tick, "res");
    app.search.typed.results = Some(results());
    app.search.typed.query = "res".into();
    let output = account_ui_frame(&ctx, &mut app, SIZE, &mut tick, Vec::new());
    let popup = app.search.popup_rect.unwrap();
    let dimmed = |output: &egui::FullOutput| -> Vec<egui::Rect> {
        account_ui_shapes(output)
            .into_iter()
            .filter_map(|shape| match shape {
                egui::Shape::Rect(rect)
                    if rect.fill == egui::Color32::from_black_alpha(165)
                        && popup.contains_rect(rect.rect) =>
                {
                    Some(rect.rect)
                }
                _ => None,
            })
            .collect()
    };
    // Nothing plays and nothing is hovered: no cover is dimmed.
    assert!(dimmed(&output).is_empty());
    let title = account_ui_text_rect(&output, "Result two").unwrap();
    account_ui_frame(
        &ctx,
        &mut app,
        SIZE,
        &mut tick,
        vec![egui::Event::PointerMoved(title.center())],
    );
    let output = account_ui_frame(&ctx, &mut app, SIZE, &mut tick, Vec::new());
    let dimmed = dimmed(&output);
    // Only the hovered row's cover, left of its title on the same line.
    assert_eq!(dimmed.len(), 1, "{dimmed:?}");
    let cover = dimmed[0];
    assert!((cover.width() - 40.0).abs() < 0.5, "{cover:?}");
    assert!(cover.right() < title.left() && (cover.center().y - title.bottom()).abs() < 20.0);
}

/// Enter, then another page before VK answered: the popup asks again instead
/// of showing loading rows for good.
#[test]
fn the_popup_searches_again_for_a_search_left_before_its_results_came() {
    let ctx = egui::Context::default();
    let mut app = library_app(&ctx);
    app.demo = false;
    app.session.as_mut().unwrap().music = Some(crate::vk::api::ApiClient::synthetic());
    app.library.offset = 100;
    app.page = MusicPage::Home;
    app.search.input = "query".into();
    app.search.typed.query = "query".into();
    app.search.popup = true;
    app.search.hints_due = Some(Instant::now());
    app.drive_search(&ctx);
    assert!(app.search.typed.request.is_some());
}

#[test]
fn the_field_is_as_long_as_its_hint_and_widens_while_it_is_typed_in() {
    for (language, hint) in [
        (Language::Russian, "Поиск по всей музыке"),
        (Language::English, FIELD_HINT),
    ] {
        let ctx = egui::Context::default();
        let mut app = library_app(&ctx);
        app.language = language;
        let mut tick = 0;
        let width = |app: &MusicApp| app.search.popup_anchor.unwrap().width();
        let mut output = account_ui_frame(&ctx, &mut app, SIZE, &mut tick, Vec::new());
        for _ in 0..3 {
            output = account_ui_frame(&ctx, &mut app, SIZE, &mut tick, Vec::new());
        }
        // The whole hint in the middle: as much room after it as the
        // magnifier takes before it.
        let text = account_ui_text_rect(&output, hint).expect("the hint is not cut");
        let field = app.search.popup_anchor.unwrap();
        let (before, after) = (text.left() - field.left(), field.right() - text.right());
        assert!((before - after).abs() < 2.0, "{before} and {after}");
        let rest = field.width();

        account_ui_click(&ctx, &mut app, SIZE, &mut tick, text.center());
        let mut widths = vec![width(&app)];
        for _ in 0..60 {
            account_ui_frame(&ctx, &mut app, SIZE, &mut tick, Vec::new());
            widths.push(width(&app));
        }
        assert!(widths.is_sorted(), "{widths:?}");
        assert!(widths.iter().any(|at| *at > rest + 5.0 && *at < 500.0));
        assert!((widths.last().unwrap() - search_ui::INPUT_WIDTH).abs() < 1.0);
        // Its left end and its height stay.
        let open = app.search.popup_anchor.unwrap();
        assert!((open.left_top() - field.left_top()).length() < 0.1);
        assert!((open.height() - field.height()).abs() < 0.1);

        // Text does not keep it wide: only typing in it does.
        account_ui_frame(
            &ctx,
            &mut app,
            SIZE,
            &mut tick,
            vec![egui::Event::Text("a long search that does not fit".into())],
        );
        let elsewhere = egui::pos2(950.0, 400.0);
        account_ui_click(&ctx, &mut app, SIZE, &mut tick, elsewhere);
        assert!(!app.search_popup_shown());
        let mut widths = vec![width(&app)];
        for _ in 0..60 {
            account_ui_frame(&ctx, &mut app, SIZE, &mut tick, Vec::new());
            widths.push(width(&app));
        }
        assert!(widths.is_sorted_by(|a, b| a >= b), "{widths:?}");
        assert!(widths.iter().any(|at| *at > rest + 5.0 && *at < 500.0));
        assert!((widths.last().unwrap() - rest).abs() < 1.0);
    }
}

/// The page of results is a page like any other: typing on over it leaves it
/// alone, each search is a step of its own, and Back goes through them.
#[test]
fn typing_over_the_results_leaves_them_and_each_search_is_a_step_back() {
    let ctx = egui::Context::default();
    let mut app = library_app(&ctx);
    let mut tick = 0;
    app.search.cache.insert("first".into(), results());
    let field = open(&ctx, &mut app, &mut tick);
    typed(&ctx, &mut app, &mut tick, "first");
    account_ui_frame(&ctx, &mut app, SIZE, &mut tick, vec![key(egui::Key::Enter)]);
    assert!(app.page == MusicPage::Search("first".into()));
    let mut output = account_ui_frame(&ctx, &mut app, SIZE, &mut tick, Vec::new());
    for _ in 0..8 {
        output = account_ui_frame(&ctx, &mut app, SIZE, &mut tick, Vec::new());
    }
    assert!(account_ui_text_rect(&output, "Playlist one").is_some());
    let shown = app.search.results.clone().unwrap();

    // Another word is typed after it: the popup opens over the results.
    account_ui_click(&ctx, &mut app, SIZE, &mut tick, field.center());
    account_ui_frame(&ctx, &mut app, SIZE, &mut tick, vec![key(egui::Key::End)]);
    typed(&ctx, &mut app, &mut tick, " more");
    assert_eq!(app.search.input, "first more");
    assert!(app.search_popup_shown());
    assert!(app.page == MusicPage::Search("first".into()));
    assert!(Arc::ptr_eq(app.search.results.as_ref().unwrap(), &shown));
    assert_eq!(app.view_tracks().len(), shown.tracks.len());

    account_ui_frame(&ctx, &mut app, SIZE, &mut tick, vec![key(egui::Key::Enter)]);
    assert!(app.page == MusicPage::Search("first more".into()));
    assert!(app.search.results.is_none() && !app.search_popup_shown());
    account_ui_frame(&ctx, &mut app, SIZE, &mut tick, Vec::new());
    app.go_back(&ctx);
    assert!(app.page == MusicPage::Search("first".into()));
    assert_eq!(app.search.input, "first");
    assert!(app.search.results.is_some());
    account_ui_frame(&ctx, &mut app, SIZE, &mut tick, Vec::new());
    app.go_back(&ctx);
    assert!(app.page == MusicPage::Library);
}

/// The bar is the pages' own: over the rows, only while the list scrolls.
#[test]
fn the_popups_bar_shows_only_while_it_is_scrolled_and_takes_no_room() {
    let ctx = egui::Context::default();
    let mut app = library_app(&ctx);
    let mut tick = 0;
    theme::fade_bars_in_tests(true);
    open(&ctx, &mut app, &mut tick);
    typed(&ctx, &mut app, &mut tick, "res");
    app.search.typed.results = Some(results());
    app.search.typed.query = "res".into();
    let mut rest = egui::FullOutput::default();
    for _ in 0..8 {
        rest = account_ui_frame(&ctx, &mut app, SIZE, &mut tick, Vec::new());
    }
    let popup = app.search.popup_rect.unwrap();
    let bars = |output: &egui::FullOutput| {
        account_ui_shapes(output)
            .into_iter()
            .filter(|shape| match shape {
                egui::Shape::Rect(rect) => {
                    (3.5..8.5).contains(&rect.rect.width())
                        && rect.rect.height() >= 12.0
                        && popup.contains_rect(rect.rect)
                        && rect.rect.right() > popup.right() - 12.0
                        && rect.fill.a() > 0
                }
                _ => false,
            })
            .count()
    };
    let over = popup.center();
    let wheel = egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        delta: egui::vec2(0.0, -80.0),
        phase: egui::TouchPhase::Move,
        modifiers: egui::Modifiers::NONE,
    };
    let events = vec![egui::Event::PointerMoved(over), wheel];
    account_ui_frame(&ctx, &mut app, SIZE, &mut tick, events);
    let mut moving = egui::FullOutput::default();
    for _ in 0..2 {
        moving = account_ui_frame(&ctx, &mut app, SIZE, &mut tick, Vec::new());
    }
    let mut after = egui::FullOutput::default();
    for _ in 0..25 {
        after = account_ui_frame(&ctx, &mut app, SIZE, &mut tick, Vec::new());
    }
    theme::fade_bars_in_tests(false);
    assert_eq!((bars(&rest), bars(&moving), bars(&after)), (0, 1, 0));
}
