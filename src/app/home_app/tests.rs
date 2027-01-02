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
        next_track: None,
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

#[test]
fn the_mixs_colours_end_just_above_homes_heading_and_at_the_queue() {
    use crate::app::{
        right_panel_app::tests::page_rect,
        tests::{account_ui_frame, account_ui_text_rect, search_test_app},
    };
    let ctx = egui::Context::default();
    let mut app = search_test_app(&ctx);
    app.page = MusicPage::Home;
    app.queue_ui.open = true;
    let size = egui::vec2(1400.0, 800.0);
    let mut tick = 0;
    let mut output = egui::FullOutput::default();
    for _ in 0..40 {
        output = account_ui_frame(&ctx, &mut app, size, &mut tick, Vec::new());
    }
    let page = page_rect(&output);
    assert!(page.right() < size.x - 200.0, "the queue is open");
    let (clip, mesh) = output
        .shapes
        .iter()
        .filter_map(|shape| match &shape.shape {
            egui::Shape::Mesh(mesh) => Some((shape.clip_rect, mesh)),
            _ => None,
        })
        .max_by(|a, b| {
            let area = |mesh: &egui::Mesh| mesh.calc_bounds().area();
            area(a.1).total_cmp(&area(b.1))
        })
        .expect("the colours");
    // No edge of the page or of the toolbar cuts them.
    let whole = egui::Rect::from_min_max(
        egui::pos2(page.left(), page.top()),
        egui::pos2(size.x, 300.0),
    );
    assert!(clip.contains_rect(whole) && mesh.calc_bounds().contains_rect(whole));
    let ground = theme::background().to_array();
    let strongest = |within: egui::Rect| {
        mesh.vertices
            .iter()
            .filter(|vertex| within.contains(vertex.pos))
            .flat_map(|vertex| {
                let color = vertex.color.to_array();
                (0..3).map(move |i| color[i].abs_diff(ground[i]))
            })
            .max()
            // No colours reach there.
            .unwrap_or(0)
    };
    let heading = account_ui_text_rect(&output, "Home").unwrap();
    let band = |top: f32, bottom: f32| {
        egui::Rect::from_x_y_ranges(page.left()..=page.right(), top..=bottom)
    };
    // Behind the heading there is colour; above it, by the middle of the
    // toolbar, next to none.
    let heading = page.top() + 16.0..=heading.bottom().max(page.top() + 54.0);
    assert!(strongest(band(*heading.start(), *heading.end())) > 15);
    assert!(strongest(band(0.0, page.top() * 0.5)) <= 5);
    // Nor over the queue's card, which starts 6 points below.
    let over = egui::Rect::from_min_max(
        egui::pos2(page.right(), 0.0),
        egui::pos2(size.x, page.top() + 8.0),
    );
    assert!(strongest(over) <= 2);
    // Right of the queue there is none at all.
    let beside = egui::Rect::from_min_max(egui::pos2(size.x - 60.0, 0.0), size.to_pos2());
    assert_eq!(strongest(beside), 0);
}

#[test]
fn the_mixs_block_stands_halfway_between_homes_heading_and_the_cards() {
    use crate::app::tests::{account_ui_frame, account_ui_shapes, search_test_app};
    let ctx = egui::Context::default();
    let mut app = search_test_app(&ctx);
    app.page = MusicPage::Home;
    let size = egui::vec2(1400.0, 800.0);
    let mut tick = 0;
    let mut output = egui::FullOutput::default();
    for _ in 0..4 {
        output = account_ui_frame(&ctx, &mut app, size, &mut tick, Vec::new());
    }
    let shapes = account_ui_shapes(&output);
    let text = |label: &str| {
        shapes
            .iter()
            .filter_map(|shape| match shape {
                egui::Shape::Text(text) if text.galley.text() == label => {
                    Some(text.visual_bounding_rect())
                }
                _ => None,
            })
            .max_by(|a, b| a.left().total_cmp(&b.left()))
            .unwrap_or_else(|| panic!("Missing {label}"))
    };
    // The plate, button or card a text is on.
    let under = |label: &str| {
        let text = text(label);
        shapes
            .iter()
            .filter_map(|shape| match shape {
                egui::Shape::Rect(rect) if rect.fill.a() > 0 && rect.rect.contains_rect(text) => {
                    Some(rect.rect)
                }
                _ => None,
            })
            .min_by(|a, b| a.area().total_cmp(&b.area()))
            .unwrap_or_else(|| panic!("Nothing under {label}"))
    };
    let title = text("Listen to VK Mix");
    let above = title.top() - text("Home").bottom();
    let below = under("My music").top() - under("Configure").bottom();
    assert!((above - below).abs() <= 0.75, "{above} over, {below} under");
    assert!((above - 28.0).abs() <= 0.75, "{above}");
}

#[test]
fn only_the_gradient_look_of_vk_mix_takes_the_toolbars_background() {
    use crate::app::tests::{account_ui_frame, account_ui_shapes, search_test_app};
    let size = egui::vec2(1400.0, 800.0);
    for style in preferences::MixStyle::ALL {
        let ctx = egui::Context::default();
        let mut app = search_test_app(&ctx);
        app.page = MusicPage::Home;
        app.mix_style = style;
        // The mix plays, with more to come.
        app.library.tracks = page(3, &[1, 2, 3]).items;
        app.library.exhausted = true;
        app.playing = Some(app.library.tracks[0].clone());
        app.mix_active = true;
        app.synchronize_order();
        let mut tick = 0;
        let mut output = egui::FullOutput::default();
        for _ in 0..4 {
            output = account_ui_frame(&ctx, &mut app, size, &mut tick, Vec::new());
        }
        let shapes = account_ui_shapes(&output);
        let grounds = shapes
            .iter()
            .filter(|shape| {
                matches!(shape, egui::Shape::Rect(rect)
                    if rect.fill == theme::background() && rect.rect.width() > 500.0)
            })
            .count();
        let gradient = style == preferences::MixStyle::Gradient;
        assert_eq!(grounds == 0, gradient, "{style:?}");
        let texts: Vec<&str> = shapes
            .iter()
            .filter_map(|shape| match shape {
                egui::Shape::Text(text) => Some(text.galley.text()),
                _ => None,
            })
            .collect();
        assert_eq!(texts.contains(&"Listen to VK Mix"), gradient);
        assert_eq!(texts.contains(&"VK Mix"), !gradient);
        assert!(texts.contains(&"Personal music recommendations for you"));
    }
}

#[test]
fn every_look_of_vk_mix_is_in_the_open_list_at_once() {
    use crate::app::tests::{account_ui_click, account_ui_frame, search_test_app};
    let ctx = egui::Context::default();
    let mut app = search_test_app(&ctx);
    app.settings_open = true;
    app.settings_section = SettingsSection::Interface;
    app.settings_query = "vk mix".into();
    let size = egui::vec2(1120.0, 850.0);
    let mut tick = 0;
    let mut show = |app: &mut MusicApp, click: Option<egui::Pos2>| {
        if let Some(at) = click {
            account_ui_click(&ctx, app, size, &mut tick, at);
        }
        let mut output = egui::FullOutput::default();
        for _ in 0..4 {
            output = account_ui_frame(&ctx, app, size, &mut tick, Vec::new());
        }
        output
    };
    // The last text with this name: the open list is over the closed one.
    let row = |output: &egui::FullOutput, label: &str| {
        output
            .shapes
            .iter()
            .rev()
            .find_map(|shape| match &shape.shape {
                egui::Shape::Text(text) if text.galley.text() == label => {
                    Some((text.visual_bounding_rect(), shape.clip_rect))
                }
                _ => None,
            })
            .unwrap_or_else(|| panic!("Missing {label}"))
    };
    let output = show(&mut app, None);
    let closed = row(&output, "Gradient").0.center();
    let output = show(&mut app, Some(closed));
    let rows =
        ["Gradient", "Strip", "Card in the row", "Fan of covers"].map(|label| row(&output, label));
    let clip = rows[0].1;
    for (text, own) in rows {
        assert_eq!(own, clip);
        // With the row's own padding, not cut anywhere.
        assert!(
            clip.contains_rect(text.expand2(egui::vec2(0.0, 6.0))),
            "{text:?} {clip:?}"
        );
    }
    let output = show(&mut app, Some(rows[2].0.center()));
    assert_eq!(app.mix_style, preferences::MixStyle::Card);
    assert_eq!(row(&output, "Card in the row").0.center().y, closed.y);
}
