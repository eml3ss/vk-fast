use super::*;
use crate::app::tests::{
    account_ui_app, account_ui_click, account_ui_frame, account_ui_shapes, account_ui_text_rect,
    page,
};
use crate::vk::artist_releases::Kind;

fn release(id: i64, title: &str, kind: Kind, year: u32) -> Release {
    Release {
        album: AlbumRef {
            id,
            owner_id: -5,
            title: title.into(),
            access_key: None,
            cover_url: None,
        },
        kind,
        year: Some(year),
        artists: None,
    }
}

fn album_page(
    release: &Release,
    titles: &[&str],
    first_id: i64,
) -> crate::vk::web_audio::AlbumPage {
    let ids: Vec<i64> = (first_id..first_id + titles.len() as i64).collect();
    let mut tracks = page(titles.len(), &ids).items;
    for (track, title) in tracks.iter_mut().zip(titles) {
        track.title = (*title).into();
        track.album = Some(release.album.clone());
    }
    crate::vk::web_audio::AlbumPage {
        kind: Default::default(),
        album: release.album.clone(),
        artists: Vec::new(),
        year: release.year,
        description: None,
        creator: None,
        total_tracks: Some(tracks.len()),
        tracks,
        stats: Default::default(),
    }
}

/// Where a label's line of text is laid out: its row, not its ink, so
/// letters with and without descenders compare alike.
fn line_rect(output: &egui::FullOutput, label: &str) -> egui::Rect {
    account_ui_shapes(output)
        .into_iter()
        .find_map(|shape| match shape {
            egui::Shape::Text(text) if text.galley.text() == label => {
                Some(text.galley.rect.translate(text.pos.to_vec2()))
            }
            _ => None,
        })
        .unwrap_or_else(|| panic!("missing {label}"))
}

#[test]
fn open_list_sits_like_show_all_and_opens_every_release_with_its_tracks() {
    let ctx = egui::Context::default();
    let mut app = account_ui_app(&ctx, Language::Russian);
    let artist = ArtistRef {
        id: "disco-artist".into(),
        name: "Исполнитель".into(),
    };
    let album = release(1, "Первый альбом", Kind::Album, 2024);
    let single = release(2, "Новый сингл", Kind::Single, 2026);
    // Never opened, and this test has no session: it stays loading.
    let waiting = release(3, "Старый альбом", Kind::Album, 2019);
    let mut popular = page(3, &[101, 102, 103]).items;
    for (index, track) in popular.iter_mut().enumerate() {
        track.title = format!("Хит {index}");
    }
    app.details.insert(
        MusicPage::Artist(artist.clone()).detail_key().unwrap(),
        Arc::new(DetailPage::Artist(crate::vk::web_audio::ArtistPage {
            artist: artist.clone(),
            image_url: None,
            tracks: popular,
            popular_source: crate::vk::artist_catalog::PopularTracksSource {
                total: Some(3),
                ..Default::default()
            },
            latest_releases: vec![single.clone(), album.clone()],
            discography: vec![album.clone(), waiting.clone(), single.clone()],
            releases_error: None,
            releases_pending: false,
            related: Vec::new(),
            featuring: Vec::new(),
        })),
    );
    // The releases were opened before: their tracks come from those pages,
    // so the test asks VK for nothing.
    for (release, titles, first) in [
        (&album, &["Трек один", "Трек два"][..], 11),
        (&single, &["Сингл трек"][..], 21),
    ] {
        app.details.insert(
            MusicPage::Album(release.album.clone())
                .detail_key()
                .unwrap(),
            Arc::new(DetailPage::Album(album_page(release, titles, first))),
        );
    }
    app.navigate_music(&ctx, MusicPage::Artist(artist.clone()));
    let size = egui::vec2(1040.0, 1400.0);
    let mut frame = 0;
    let mut output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
    for _ in 0..3 {
        output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
    }
    let popular = line_rect(&output, "Популярное");
    let show_all = line_rect(&output, "Показать все");
    let latest = line_rect(&output, "Последние релизы");
    let open = line_rect(&output, "Открыть список");
    assert!(
        open.left() > latest.right() + 200.0 && (open.center().y - latest.center().y).abs() < 1.0,
        "open list sits on the right of its heading, at its height: {open:?} {latest:?}"
    );
    assert!(
        (open.right() - show_all.right()).abs() < 0.5
            && (open.height() - show_all.height()).abs() < 0.5
            && (latest.left() - popular.left()).abs() < 0.5
            && ((open.center().y - latest.center().y) - (show_all.center().y - popular.center().y))
                .abs()
                < 0.5,
        "the same place, size and height as Popular's show all: {open:?} {show_all:?}"
    );

    account_ui_click(&ctx, &mut app, size, &mut frame, open.center());
    assert!(
        matches!(&app.page, MusicPage::ArtistDiscography(opened) if opened.id == "disco-artist")
    );
    for _ in 0..4 {
        output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
    }
    assert!(account_ui_text_rect(&output, "Дискография · Исполнитель").is_some());
    // Newest first, each laid out like its album page: the kind above the
    // title, the year, the page's buttons, then its tracks.
    let first = account_ui_text_rect(&output, "Новый сингл").expect("the single");
    let second = account_ui_text_rect(&output, "Первый альбом").expect("the album");
    assert!(first.bottom() < second.top(), "newest first");
    let single_kind = account_ui_text_rect(&output, "СИНГЛ").expect("the single's kind");
    let album_kind = account_ui_text_rect(&output, "АЛЬБОМ").expect("the album's kind");
    assert!(single_kind.bottom() < first.top() && album_kind.bottom() < second.top());
    for label in ["2026", "2024", "Перемешать"] {
        assert!(account_ui_text_rect(&output, label).is_some(), "{label}");
    }
    let single_row = account_ui_text_rect(&output, "Сингл трек").expect("single's track");
    let row = account_ui_text_rect(&output, "Трек два").expect("album's track");
    assert!(first.bottom() < single_row.top() && single_row.bottom() < album_kind.top());
    assert!(row.top() > second.bottom());
    assert!(
        account_ui_text_rect(&output, "НАЗВАНИЕ").is_some(),
        "the column header"
    );

    // The artist and the year keep the album page's spacing between them.
    let artist_line = line_rect(&output, "Исполнитель");
    let year_line = line_rect(&output, "2026");
    let gap = year_line.top() - artist_line.bottom();
    assert!((gap - 8.0).abs() < 1.0, "artist to year: {gap}");
    let play = line_rect(&output, "Слушать");
    assert!(
        year_line.bottom() < play.top(),
        "the year fits above the buttons"
    );

    // A release still loading holds one row, its spinner and note centred
    // in it, clear of the column header's line above.
    let texts = |label: &str| -> Vec<egui::Rect> {
        account_ui_shapes(&output)
            .into_iter()
            .filter_map(|shape| match shape {
                egui::Shape::Text(text) if text.galley.text() == label => {
                    Some(text.galley.rect.translate(text.pos.to_vec2()))
                }
                _ => None,
            })
            .collect()
    };
    let note = texts("Загружаем…")
        .into_iter()
        .min_by(|a, b| a.left().total_cmp(&b.left()))
        .expect("the waiting row");
    let columns = texts("НАЗВАНИЕ")
        .into_iter()
        .filter(|header| header.bottom() < note.top())
        .max_by(|a, b| a.top().total_cmp(&b.top()))
        .expect("its column header");
    let below = note.center().y - columns.bottom();
    assert!((20.0..40.0).contains(&below), "waiting row centre: {below}");

    // A track plays with its release as the queue.
    account_ui_click(&ctx, &mut app, size, &mut frame, row.center());
    let queue: Vec<_> = app
        .play_queue
        .as_ref()
        .expect("the release's queue")
        .iter()
        .map(|track| track.title.clone())
        .collect();
    assert_eq!(queue, ["Трек один", "Трек два"]);
    assert_eq!(app.queue_origin.as_deref(), Some("album:-5_1"));

    // Only singles and EPs.
    app.discography.filter = Filter::Singles;
    for _ in 0..3 {
        output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
    }
    assert!(account_ui_text_rect(&output, "Новый сингл").is_some());
    assert!(account_ui_text_rect(&output, "Первый альбом").is_none());

    // Release date order: oldest first, then newest first again.
    app.discography.filter = Filter::All;
    for _ in 0..3 {
        output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
    }
    let order = account_ui_text_rect(&output, "Дата выпуска").expect("the order");
    account_ui_click(&ctx, &mut app, size, &mut frame, order.center());
    for _ in 0..3 {
        output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
    }
    assert!(app.discography.oldest_first);
    let album_title = account_ui_text_rect(&output, "Первый альбом").expect("the album");
    let single_title = account_ui_text_rect(&output, "Новый сингл").expect("the single");
    assert!(album_title.bottom() < single_title.top(), "oldest first");

    app.go_back(&ctx);
    assert!(
        matches!(&app.page, MusicPage::Artist(opened) if opened.id == "disco-artist"),
        "back to the artist"
    );
}

#[test]
fn a_release_growing_above_the_view_moves_the_view_with_it() {
    let mut state = State::default();
    let header = 226.0;
    let waiting = block_height(header, None);
    state.blocks.insert((1, 1), (0.0, waiting));
    state.blocks.insert((1, 2), (waiting, waiting));
    state.offset = waiting + 10.0;
    state.header = header;
    // Above the view: the view follows by the rows it gained.
    let page = crate::vk::web_audio::AlbumPage {
        kind: Default::default(),
        album: AlbumRef {
            id: 1,
            owner_id: 1,
            title: String::new(),
            access_key: None,
            cover_url: None,
        },
        artists: Vec::new(),
        year: None,
        description: None,
        creator: None,
        tracks: page(3, &[1, 2, 3]).items,
        total_tracks: Some(3),
        stats: Default::default(),
    };
    let grown = block_height(header, Some(3)) - waiting;
    let ctx = egui::Context::default();
    let mut app = account_ui_app(&ctx, Language::English);
    app.discography = state;
    app.release_page_arrived((1, 1), page.clone());
    assert!((app.discography.shift - grown).abs() < 0.01);
    // Under the view's top: nothing on screen moves, so neither does the view.
    app.release_page_arrived((1, 2), page);
    assert!((app.discography.shift - grown).abs() < 0.01);
}
