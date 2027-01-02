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

fn album_page(release: &Release, titles: &[&str], first_id: i64) -> crate::vk::api::AlbumPage {
    let ids: Vec<i64> = (first_id..first_id + titles.len() as i64).collect();
    let mut tracks = page(titles.len(), &ids).items;
    for (track, title) in tracks.iter_mut().zip(titles) {
        track.title = (*title).into();
        track.album = Some(release.album.clone());
    }
    crate::vk::api::AlbumPage {
        unfinished: false,
        next_track: None,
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
        Arc::new(DetailPage::Artist(crate::vk::api::ArtistPage {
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
        open.left() > latest.right() + 200.0 && (open.center().y - latest.center().y).abs() < 2.0,
        "open list sits on the right of its heading, on its line: {open:?} {latest:?}"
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
    for _ in 0..8 {
        account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
    }
    let waiting = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
    let note = crate::app::tests::loading_ring(&waiting).expect("the waiting row");
    let columns = texts("НАЗВАНИЕ")
        .into_iter()
        .filter(|header| header.bottom() < note.y)
        .max_by(|a, b| a.top().total_cmp(&b.top()))
        .expect("its column header");
    let below = note.y - columns.bottom();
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
    let place = app.queue_place.as_ref().expect("the queue's name");
    assert_eq!(place.name, "Первый альбом");
    assert_eq!(place.origin, "album:-5_1");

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
    let page = crate::vk::api::AlbumPage {
        unfinished: false,
        next_track: None,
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

#[test]
fn every_release_keeps_its_place_and_only_those_near_the_view_load() {
    let ctx = egui::Context::default();
    let mut app = account_ui_app(&ctx, Language::English);
    let artist = ArtistRef {
        id: "long-disco".into(),
        name: "Artist".into(),
    };
    const RELEASES: i64 = 40;
    let releases: Vec<Release> = (0..RELEASES)
        .map(|id| {
            let kind = [Kind::Album, Kind::Single, Kind::Ep][id as usize % 3];
            release(id + 1, &format!("Release {id}"), kind, 2026 - id as u32)
        })
        .collect();
    app.details.insert(
        MusicPage::Artist(artist.clone()).detail_key().unwrap(),
        Arc::new(DetailPage::Artist(crate::vk::api::ArtistPage {
            artist: artist.clone(),
            image_url: None,
            tracks: Vec::new(),
            popular_source: Default::default(),
            latest_releases: Vec::new(),
            discography: releases.clone(),
            releases_error: None,
            releases_pending: false,
            related: Vec::new(),
            featuring: Vec::new(),
        })),
    );
    // Every release was opened before, one of them empty: no request is
    // needed, and a loaded page shows the view came near it.
    for (index, release) in releases.iter().enumerate() {
        let titles: Vec<String> = (0..if index == 4 { 0 } else { 2 + index % 5 })
            .map(|row| format!("Row {index} {row}"))
            .collect();
        let titles: Vec<&str> = titles.iter().map(String::as_str).collect();
        app.details.insert(
            MusicPage::Album(release.album.clone())
                .detail_key()
                .unwrap(),
            Arc::new(DetailPage::Album(album_page(
                release,
                &titles,
                1000 + index as i64 * 10,
            ))),
        );
    }
    let key = |release: &Release| (release.album.owner_id, release.album.id);
    let size = egui::vec2(1040.0, 900.0);
    let mut frame = 0;
    app.navigate_music(&ctx, MusicPage::ArtistDiscography(artist));
    // One that failed keeps its waiting row and is not asked for again.
    account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
    app.discography.failed.insert(key(&releases[2]));
    app.discography.pages.remove(&key(&releases[2]));
    /// Each block against its place counted from every release's tracks.
    fn check(app: &MusicApp, releases: &[Release]) {
        let state = &app.discography;
        let arranged = discography_ui::arrange(releases, state.filter, state.oldest_first);
        assert_eq!(state.blocks.len(), arranged.len());
        let block = |release: &Release| state.blocks[&(release.album.owner_id, release.album.id)];
        // The list's own space between two releases.
        let first = block(arranged[0]);
        let gap = block(arranged[1]).0 - first.0 - first.1;
        let mut top = 0.0;
        for release in arranged {
            let album = &release.album;
            let count = state
                .tracks((album.owner_id, album.id))
                .map(|tracks| tracks.to_vec().len());
            let height = block_height(state.header, count);
            let (at, tall) = block(release);
            assert!(
                (at - top).abs() < 0.1 && (tall - height).abs() < 0.01,
                "{}: {at}+{tall}, not {top}+{height}",
                album.title
            );
            top += height + gap;
        }
    }
    let mut output = egui::FullOutput::default();
    for _ in 0..4 {
        output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
    }
    check(&app, &releases);
    let loaded = |app: &MusicApp| -> Vec<bool> {
        releases
            .iter()
            .map(|release| app.discography.pages.contains_key(&key(release)))
            .collect()
    };
    let near = loaded(&app);
    assert!(near[0] && near[1] && !near[2], "{near:?}");
    assert!(!near[20] && !near[39], "far releases wait: {near:?}");
    assert!(account_ui_text_rect(&output, "Row 0 1").is_some());

    // To the end, again once the releases there have grown: what is passed
    // over fast is not loaded, the end is.
    for _ in 0..3 {
        app.discography.shift = 1e6;
        for _ in 0..4 {
            output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
        }
    }
    check(&app, &releases);
    let now = loaded(&app);
    assert!(now[39] && now[38] && !now[15], "{now:?}");
    let row = account_ui_text_rect(&output, "Row 39 1").expect("the last release's track");
    let expected: Vec<_> = app
        .discography
        .tracks(key(&releases[39]))
        .unwrap()
        .iter()
        .map(Track::key)
        .collect();
    account_ui_click(&ctx, &mut app, size, &mut frame, row.center());
    let queue: Vec<_> = app.play_queue.iter().flatten().map(Track::key).collect();
    assert_eq!(queue, expected, "the release is the queue");

    for (filter, oldest_first) in [
        (Filter::Singles, false),
        (Filter::Albums, true),
        (Filter::All, true),
    ] {
        app.discography.filter = filter;
        app.discography.oldest_first = oldest_first;
        for _ in 0..4 {
            account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
        }
        check(&app, &releases);
    }
}
