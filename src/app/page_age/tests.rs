//! Opening pages by the header's buttons, and reading old ones again.
use super::*;
use crate::app::tests::{
    account_ui_click, account_ui_frame, account_ui_shapes, account_ui_text_rect, search_test_app,
};

const SIZE: egui::Vec2 = egui::vec2(1240.0, 900.0);

fn album(id: i64) -> MusicPage {
    MusicPage::Album(AlbumRef {
        id,
        owner_id: -7,
        title: format!("Album {id}"),
        access_key: None,
        cover_url: None,
    })
}

fn settled(ctx: &egui::Context, app: &mut MusicApp, frame: &mut u32) -> egui::FullOutput {
    for _ in 0..8 {
        account_ui_frame(ctx, app, SIZE, frame, Vec::new());
    }
    account_ui_frame(ctx, app, SIZE, frame, Vec::new())
}

fn plate(output: &egui::FullOutput) -> egui::Rect {
    let mut plates = account_ui_shapes(output)
        .into_iter()
        .filter_map(|shape| match shape {
            egui::Shape::Rect(rect) => Some(rect.rect),
            _ => None,
        })
        .filter(|rect| (rect.size() - egui::vec2(history_buttons::WIDTH, 38.0)).length() < 0.1);
    plates.next().expect("no buttons in the header")
}

#[test]
fn a_page_is_read_again_only_once_it_is_old_or_after_it_failed() {
    let mut age = PageAge::default();
    assert!(!age.due(&MusicPage::Home, false));
    age.ahead = STALE;
    assert!(age.due(&MusicPage::Home, false));
    assert!(!age.due(&MusicPage::Home, false));
    // Each page has an age of its own.
    assert!(age.due(&album(1), false));
    assert!(!age.due(&album(1), false));
    assert!(age.due(&album(1), true));
    age.ahead = STALE * 2;
    assert!(age.due(&MusicPage::Home, false));
    for id in 0..300 {
        age.due(&album(id), false);
    }
    assert_eq!(age.read.len(), PAGES);
}

#[test]
fn a_page_read_again_by_itself_keeps_quiet_about_a_lost_connection() {
    let ctx = egui::Context::default();
    let mut app = search_test_app(&ctx);
    app.page = album(1);
    for (quiet, error, told) in [
        (true, ApiError::Network, false),
        (true, ApiError::TooOften, false),
        (false, ApiError::Network, true),
    ] {
        let (sender, receiver) = mpsc::sync_channel(1);
        sender.send(Err(error)).ok().unwrap();
        app.detail_request = Some(DetailRequest {
            owner: 42,
            key: app.page.data_key().unwrap(),
            canceled: Arc::default(),
            receiver,
        });
        app.detail_error = None;
        app.detail_quiet = quiet;
        app.poll_detail(&ctx);
        assert!(app.detail_request.is_none());
        assert_eq!(app.detail_error.is_some(), told);
    }
}

#[test]
fn the_headers_buttons_go_back_and_forward_through_the_pages() {
    let ctx = egui::Context::default();
    let mut app = search_test_app(&ctx);
    app.library.exhausted = true;
    app.page = MusicPage::Library;
    let mut frame = 0;
    let output = settled(&ctx, &mut app, &mut frame);
    let plate_rect = plate(&output);
    let hint = account_ui_text_rect(&output, "Search all music").unwrap();
    assert!(plate_rect.right() < hint.left() - 38.0 + 0.5);
    assert!((plate_rect.center().y - hint.center().y).abs() < 1.5);
    let back = plate_rect.left_center() + egui::vec2(20.0, 0.0);
    let forward = plate_rect.right_center() - egui::vec2(20.0, 0.0);
    // Nowhere to go yet.
    account_ui_click(&ctx, &mut app, SIZE, &mut frame, back);
    account_ui_click(&ctx, &mut app, SIZE, &mut frame, forward);
    assert!(app.page == MusicPage::Library);
    app.navigate_music(&ctx, MusicPage::Recent);
    let output = settled(&ctx, &mut app, &mut frame);
    assert_eq!(plate(&output), plate_rect, "the buttons stay in place");
    account_ui_click(&ctx, &mut app, SIZE, &mut frame, back);
    assert!(app.page == MusicPage::Library);
    settled(&ctx, &mut app, &mut frame);
    account_ui_click(&ctx, &mut app, SIZE, &mut frame, forward);
    assert!(app.page == MusicPage::Recent);
    // Out of the settings too.
    app.back_history.push(app.location());
    app.settings_open = true;
    let output = settled(&ctx, &mut app, &mut frame);
    assert_eq!(plate(&output), plate_rect);
    account_ui_click(&ctx, &mut app, SIZE, &mut frame, back);
    assert!(!app.settings_open && app.page == MusicPage::Recent);
}

#[test]
fn the_whole_plate_of_the_search_field_is_the_field() {
    let ctx = egui::Context::default();
    let mut app = search_test_app(&ctx);
    app.library.exhausted = true;
    app.page = MusicPage::Library;
    let mut frame = 0;
    let output = settled(&ctx, &mut app, &mut frame);
    let hint = account_ui_text_rect(&output, "Search all music").unwrap();
    let field = app.search.popup_anchor.unwrap();
    assert!(field.left() < hint.left() - 30.0 && field.right() > hint.right() + 30.0);
    for at in [
        field.left_center() + egui::vec2(2.0, 0.0),
        field.right_center() - egui::vec2(2.0, 0.0),
        field.center_top() + egui::vec2(0.0, 1.0),
        field.center_bottom() - egui::vec2(0.0, 1.0),
        // The magnifier over an empty field.
        field.left_center() + egui::vec2(20.0, 0.0),
    ] {
        account_ui_click(&ctx, &mut app, SIZE, &mut frame, at);
        settled(&ctx, &mut app, &mut frame);
        assert!(
            ctx.text_edit_focused() && app.search_popup_shown(),
            "{at:?}"
        );
        // Away from it, on the page.
        account_ui_click(&ctx, &mut app, SIZE, &mut frame, egui::pos2(1150.0, 600.0));
        settled(&ctx, &mut app, &mut frame);
        assert!(!ctx.text_edit_focused(), "{at:?}");
    }
}

#[test]
fn pages_start_at_their_top_with_no_row_of_buttons() {
    let ctx = egui::Context::default();
    let mut app = search_test_app(&ctx);
    app.library.exhausted = true;
    let mut frame = 0;
    let mut titles = Vec::new();
    for (page, title) in [
        (MusicPage::Library, "My music"),
        (MusicPage::Home, "Home"),
        (MusicPage::Explore(None), "Explore"),
        (MusicPage::Recent, "Recent"),
    ] {
        app.page = page;
        let output = settled(&ctx, &mut app, &mut frame);
        // The sidebar has the same names, smaller.
        let title = account_ui_shapes(&output)
            .into_iter()
            .filter_map(|shape| match shape {
                egui::Shape::Text(text) if text.galley.text() == title => Some(text),
                _ => None,
            })
            .map(|text| text.galley.rect.translate(text.pos.to_vec2()))
            .find(|rect| rect.height() > 24.0)
            .unwrap_or_else(|| panic!("{title}"));
        titles.push(title.center().y);
    }
    for title in &titles {
        assert!((title - titles[0]).abs() <= 1.0, "{titles:?}");
    }
    app.page = album(1);
    let output = settled(&ctx, &mut app, &mut frame);
    assert!(account_ui_text_rect(&output, "Go back").is_none());
    let kicker = account_ui_text_rect(&output, "ALBUM").unwrap();
    assert!(kicker.top() - app.page_rect.top() < 50.0, "{kicker:?}");
}

/// The spinners of this frame: small meshes of one colour that turn.
fn spinners(
    ctx: &egui::Context,
    app: &mut MusicApp,
    frame: &mut u32,
) -> (egui::FullOutput, Vec<egui::Rect>) {
    let small = |output: &egui::FullOutput| -> Vec<egui::Rect> {
        account_ui_shapes(output)
            .into_iter()
            .filter_map(|shape| match shape {
                egui::Shape::Mesh(mesh) => Some(mesh.calc_bounds()),
                _ => None,
            })
            .filter(|rect| rect.width() > 1.0 && rect.width() < 20.0 && rect.height() < 20.0)
            .collect()
    };
    let before = small(&account_ui_frame(ctx, app, SIZE, frame, Vec::new()));
    let output = account_ui_frame(ctx, app, SIZE, frame, Vec::new());
    let turning = small(&output)
        .into_iter()
        .filter(|rect| !before.contains(rect))
        .collect();
    (output, turning)
}

/// My music with this many tracks and more of them in VK.
fn my_music(ctx: &egui::Context, tracks: i64) -> MusicApp {
    let mut app = crate::app::tests::search_test_app(ctx);
    let ids: Vec<i64> = (1..=tracks).collect();
    app.library.tracks = crate::app::tests::page(ids.len(), &ids).items;
    app.library.total = Some(705);
    app.page = MusicPage::Library;
    app
}

#[test]
fn a_page_read_again_tells_it_after_its_title_only_when_that_takes_long() {
    let ctx = egui::Context::default();
    let mut app = my_music(&ctx, 40);
    let mut frame = 0;
    settled(&ctx, &mut app, &mut frame);
    let (_wait, receiver) = mpsc::channel();
    app.pending = Some(receiver);
    let (output, none) = spinners(&ctx, &mut app, &mut frame);
    let number = account_ui_text_rect(&output, "705").unwrap();
    assert!(none.is_empty(), "a quick answer is not told: {none:?}");
    for _ in 0..8 {
        spinners(&ctx, &mut app, &mut frame);
    }
    // In place of the number, which is what VK is asked for.
    let (_, shown) = spinners(&ctx, &mut app, &mut frame);
    assert_eq!(shown.len(), 1, "{shown:?}");
    let place = shown[0];
    assert!(place.left() >= number.left() - 1.0 && place.right() <= number.left() + 17.0);
    assert!((place.center().y - number.center().y).abs() < 9.0);
    app.pending = None;
    for _ in 0..3 {
        spinners(&ctx, &mut app, &mut frame);
    }
    let (output, none) = spinners(&ctx, &mut app, &mut frame);
    assert!(none.is_empty(), "{none:?}");
    assert_eq!(account_ui_text_rect(&output, "705"), Some(number));
}

#[test]
fn my_music_goes_on_at_the_end_of_its_list_and_keeps_its_number() {
    let ctx = egui::Context::default();
    let mut app = my_music(&ctx, 6);
    let (_wait, receiver) = mpsc::channel();
    app.pending = Some(receiver);
    app.library_continues = true;
    let mut frame = 0;
    for _ in 0..8 {
        spinners(&ctx, &mut app, &mut frame);
    }
    let (output, shown) = spinners(&ctx, &mut app, &mut frame);
    assert!(account_ui_text_rect(&output, "705").is_some());
    assert_eq!(shown.len(), 1, "{shown:?}");
    // Under the last row, in the middle of the page.
    let title = app.library.tracks[5].title.clone();
    let last = account_ui_text_rect(&output, &title).unwrap();
    assert!(shown[0].top() > last.bottom(), "{last:?} {shown:?}");
    assert!(shown[0].left() > last.right() && shown[0].right() < SIZE.x - 200.0);
}
