//! Explore drawn from made-up answers: nothing here asks VK.
use super::*;
use crate::{
    app::tests::{
        account_ui_click, account_ui_frame, account_ui_shapes, account_ui_text_rect, page,
        search_test_app,
    },
    vk::api::{CatalogMix, ExploreBlock, ExploreCard, ExploreLook, MixTile},
};

const SIZE: egui::Vec2 = egui::vec2(1240.0, 900.0);

fn tab(title: &str) -> ExploreLink {
    ExploreLink {
        title: title.into(),
        source: ExploreSource::Section(title.into()),
    }
}

fn album(id: i64) -> AlbumRef {
    AlbumRef {
        id,
        owner_id: -7,
        title: format!("Album {id}"),
        access_key: None,
        cover_url: None,
    }
}

fn card(title: &str, target: ExploreTarget) -> ExploreCard {
    ExploreCard {
        title: title.into(),
        subtitle: format!("About {title}"),
        image_url: None,
        target,
    }
}

fn block(id: &str, items: ExploreItems) -> ExploreBlock {
    ExploreBlock {
        id: id.into(),
        title: format!("Heading {id}"),
        subtitle: String::new(),
        all: None,
        list: false,
        items,
    }
}

fn tracks(ids: &[i64]) -> ExploreItems {
    let mut tracks = page(ids.len(), ids).items;
    for track in &mut tracks {
        track.title = format!("Song {}", track.id);
    }
    ExploreItems::Tracks(tracks)
}

fn answer(blocks: Vec<ExploreBlock>, next: Option<&str>) -> ExplorePage {
    ExplorePage::synthetic(blocks, next)
}

/// Signed in, on Explore, whose tab of the catalog is "One".
fn app(ctx: &egui::Context) -> MusicApp {
    let mut app = search_test_app(ctx);
    app.library.exhausted = true;
    app.session.as_mut().unwrap().music = Some(ApiClient::synthetic());
    app.playlists_requested = true;
    app.page = MusicPage::Explore(None);
    app.explore.tabs = Some(Arc::new(ExploreTabs::synthetic(tab("One").source)));
    app
}

fn put(app: &mut MusicApp, source: ExploreSource, page: ExplorePage) {
    app.explore.pages.entry(source).or_default().page = Some(Arc::new(page));
}

/// The answer to what the page `source` is waiting for.
fn answers(
    app: &mut MusicApp,
    ctx: &egui::Context,
    source: &ExploreSource,
    more: bool,
    reply: Result<ExplorePage, ApiError>,
) {
    let (sender, receiver) = mpsc::sync_channel(1);
    app.explore.pages.entry(source.clone()).or_default().request = Some(Request {
        owner: 42,
        more,
        canceled: Arc::default(),
        receiver,
    });
    assert!(sender.send(reply).is_ok());
    app.poll_explore(ctx);
}

fn settled(
    ctx: &egui::Context,
    app: &mut MusicApp,
    size: egui::Vec2,
    frame: &mut u32,
) -> egui::FullOutput {
    for _ in 0..6 {
        account_ui_frame(ctx, app, size, frame, Vec::new());
    }
    account_ui_frame(ctx, app, size, frame, Vec::new())
}

fn every_kind() -> Vec<ExploreBlock> {
    let cards = |look, title: &str, count: i64| {
        let cards = (1..=count)
            .map(|id| {
                card(
                    &format!("{title} {id}"),
                    ExploreTarget::Album(album(id + count * 100)),
                )
            })
            .collect();
        ExploreItems::Cards(look, cards)
    };
    vec![
        block("banner", cards(ExploreLook::Banner, "Banner", 2)),
        block("tracks", tracks(&[1, 2, 3, 4])),
        block("covers", cards(ExploreLook::Cover, "Cover", 30)),
        block("round", cards(ExploreLook::Round, "Round", 5)),
        block("chips", cards(ExploreLook::Chip, "Chip", 9)),
        block("posters", cards(ExploreLook::Poster, "Poster", 3)),
        block(
            "mixes",
            ExploreItems::Mixes(vec![MixTile {
                id: "pop".into(),
                title: "Pop".into(),
                image_url: None,
                mix: CatalogMix::Common {
                    options: vec![("additionals".into(), "pop".into())],
                },
            }]),
        ),
    ]
}

#[test]
fn explore_stands_between_home_and_my_music_with_its_own_pill() {
    for (language, name) in [(Language::Russian, "Обзор"), (Language::English, "Explore")] {
        let ctx = egui::Context::default();
        let mut app = app(&ctx);
        app.language = language;
        app.page = MusicPage::Home;
        let mut frame = 0;
        let output = settled(&ctx, &mut app, SIZE, &mut frame);
        let at = |label| account_ui_text_rect(&output, label).unwrap();
        let home = at(language.text("Главная", "Home"));
        let explore = at(name);
        assert!(home.bottom() < explore.top());
        assert!(explore.bottom() < at(language.text("Моя музыка", "My music")).top());
        account_ui_click(&ctx, &mut app, SIZE, &mut frame, explore.center());
        assert!(app.page == MusicPage::Explore(None));
        app.go_back(&ctx);
        assert!(app.page == MusicPage::Home);
    }
}

#[test]
fn every_kind_of_block_is_drawn_in_wide_and_narrow_windows_and_stands_still() {
    for width in [760.0, 1240.0, 2200.0] {
        let ctx = egui::Context::default();
        let mut app = app(&ctx);
        put(&mut app, tab("One").source, answer(every_kind(), None));
        // Tall enough for all of them.
        let size = egui::vec2(width, 2600.0);
        let mut frame = 0;
        let output = settled(&ctx, &mut app, size, &mut frame);
        let labels = [
            "Heading banner",
            "Banner 1",
            "Heading tracks",
            "Song 4",
            "Cover 1",
            "About Cover 1",
            "Round 1",
            "Chip 2",
            "Poster 1",
            "Pop",
        ];
        let places = |output: &egui::FullOutput| {
            labels.map(|label| {
                account_ui_text_rect(output, label)
                    .unwrap_or_else(|| panic!("Missing {label} at {width}"))
            })
        };
        let first = places(&output);
        for rect in first {
            assert!(rect.right() <= width, "{rect:?} at {width}");
        }
        for pair in [(0, 2), (2, 3), (3, 4), (4, 6), (6, 7), (7, 8), (8, 9)] {
            assert!(first[pair.0].top() < first[pair.1].top(), "{pair:?}");
        }
        let later = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
        assert_eq!(first, places(&later));
        // Thirty covers slide in one row.
        assert!(account_ui_text_rect(&output, "Cover 30").is_none());
    }
}

#[test]
fn a_block_out_of_sight_keeps_its_place_when_the_page_is_drawn_again() {
    let ctx = egui::Context::default();
    let mut app = app(&ctx);
    let blocks = (0..60)
        .map(|index| {
            let id = index * 10;
            block(&index.to_string(), tracks(&[id + 1, id + 2, id + 3]))
        })
        .collect();
    put(&mut app, tab("One").source, answer(blocks, None));
    let mut frame = 0;
    let first = settled(&ctx, &mut app, SIZE, &mut frame);
    assert!(account_ui_text_rect(&first, "Song 1").is_some());
    assert!(account_ui_text_rect(&first, "Song 591").is_none());
    assert!(
        account_ui_shapes(&first).len() < 1500,
        "far blocks draw nothing"
    );
}

#[test]
fn show_all_and_a_card_open_pages_with_a_way_back() {
    let ctx = egui::Context::default();
    let mut app = app(&ctx);
    let mut list = block("list", tracks(&[1, 2]));
    let all = ExploreLink {
        title: "Everything".into(),
        source: ExploreSource::Section("all".into()),
    };
    list.all = Some(all.clone());
    let genre = ExploreLink {
        title: "Genre".into(),
        source: ExploreSource::Url("https://vk.ru/audio?section=genre".into()),
    };
    let chips = vec![card("Genre", ExploreTarget::Page(genre.clone()))];
    let chips = block("chips", ExploreItems::Cards(ExploreLook::Chip, chips));
    put(&mut app, tab("One").source, answer(vec![list, chips], None));
    put(
        &mut app,
        all.source.clone(),
        answer(vec![block("all", tracks(&[1, 2, 3]))], None),
    );
    let mut frame = 0;
    let output = settled(&ctx, &mut app, SIZE, &mut frame);
    let link = account_ui_text_rect(&output, "Show all").unwrap();
    account_ui_click(&ctx, &mut app, SIZE, &mut frame, link.center());
    assert!(app.page == MusicPage::Explore(Some(all)));
    let output = settled(&ctx, &mut app, SIZE, &mut frame);
    assert!(account_ui_text_rect(&output, "Everything").is_some());
    assert!(account_ui_text_rect(&output, "Song 3").is_some());
    app.go_back(&ctx);
    let output = settled(&ctx, &mut app, SIZE, &mut frame);
    let chip = account_ui_text_rect(&output, "Genre").unwrap();
    account_ui_click(&ctx, &mut app, SIZE, &mut frame, chip.center());
    assert!(app.page == MusicPage::Explore(Some(genre)));
}

/// The application on My music with these shortcuts on their way.
fn answers_tiles(app: &mut MusicApp, ctx: &egui::Context, cards: Vec<ExploreCard>) {
    let (sender, receiver) = mpsc::sync_channel(1);
    app.explore.tiles.request = Some(Request {
        owner: 42,
        more: false,
        canceled: Arc::default(),
        receiver,
    });
    assert!(sender.send(Ok(cards)).is_ok());
    app.poll_explore(ctx);
}

fn shortcuts() -> Vec<ExploreCard> {
    let page = |name: &str| {
        card(
            name,
            ExploreTarget::Page(ExploreLink {
                title: name.into(),
                source: ExploreSource::Section(name.into()),
            }),
        )
    };
    vec![
        card("Lately", ExploreTarget::Recent),
        page("Lists"),
        page("Books"),
    ]
}

#[test]
fn my_music_makes_room_for_vks_shortcuts_and_they_open_their_pages() {
    let ctx = egui::Context::default();
    let mut app = app(&ctx);
    app.library.tracks = crate::app::tests::page(2, &[1, 2]).items;
    app.page = MusicPage::Library;
    let mut frame = 0;
    let output = settled(&ctx, &mut app, SIZE, &mut frame);
    let field = |output: &egui::FullOutput| {
        account_ui_text_rect(output, "TITLE")
            .expect("the header of the list")
            .top()
    };
    let without = field(&output);
    put(&mut app, tab("Lists").source, answer(Vec::new(), None));
    answers_tiles(&mut app, &ctx, shortcuts());
    let mut tops = vec![without];
    for _ in 0..60 {
        let output = account_ui_frame(&ctx, &mut app, SIZE, &mut frame, Vec::new());
        tops.push(field(&output));
    }
    assert_eq!(tops[1], without, "the frame they came in stands");
    for pair in tops.windows(2) {
        assert!(pair[1] >= pair[0] - 0.01, "{pair:?}");
    }
    let room = explore_ui::TILE_HEIGHT + 12.0;
    assert!((tops[60] - without - room).abs() < 0.6, "{tops:?}");
    let output = settled(&ctx, &mut app, SIZE, &mut frame);
    let at = |label| account_ui_text_rect(&output, label).unwrap();
    assert!(at("Lately").left() < at("Lists").left() && at("Lists").left() < at("Books").left());
    assert!(
        (at("Lately").top() - at("Books").top()).abs() < 0.5,
        "one row"
    );
    assert!(at("About Lists").bottom() < field(&output));
    account_ui_click(&ctx, &mut app, SIZE, &mut frame, at("Lists").center());
    assert!(matches!(&app.page, MusicPage::Explore(Some(link)) if link.title == "Lists"));
    // It belongs to My music in the sidebar, as it opened from there.
    assert!(app.open_tab() == Some(nav_tabs::Tab::Library));
    app.go_back(&ctx);
    assert!(app.page == MusicPage::Library);
    app.navigate_music(&ctx, MusicPage::Explore(None));
    app.navigate_music(&ctx, MusicPage::Explore(Some(tab("Deeper"))));
    assert!(app.open_tab() == Some(nav_tabs::Tab::Explore));
}

#[test]
fn sections_stand_as_far_apart_as_on_home() {
    let ctx = egui::Context::default();
    let mut app = app(&ctx);
    let tiles = |name: &str| -> Vec<_> {
        (0..8)
            .map(|index| crate::vk::api::MixTile {
                id: format!("{name}{index}"),
                title: format!("{name} {index}"),
                image_url: None,
                mix: CatalogMix::Common {
                    options: vec![(name.into(), index.to_string())],
                },
            })
            .collect()
    };
    app.home_catalog.genres = tiles("Genre");
    app.home_catalog.moods = tiles("Mood");
    let named = |title: &str| {
        let mut block = block(title, ExploreItems::Mixes(tiles(title)));
        block.title = title.into();
        block
    };
    let blocks = vec![named("Upper"), named("Lower")];
    put(&mut app, tab("One").source, answer(blocks, None));
    let size = egui::vec2(1240.0, 1600.0);
    let mut frame = 0;
    let explore = settled(&ctx, &mut app, size, &mut frame);
    app.session.as_mut().unwrap().music = None;
    app.page = MusicPage::Home;
    let home = settled(&ctx, &mut app, size, &mut frame);
    let steps = |output: &egui::FullOutput, texts: [&str; 3]| {
        let [upper, tile, lower] = texts.map(|text| {
            account_ui_text_rect(output, text)
                .expect("on the page")
                .center()
                .y
        });
        [tile - upper, lower - tile]
    };
    let there = steps(&home, ["Genres", "Genre 0", "Moods and activities"]);
    let here = steps(&explore, ["Upper", "Upper 0", "Lower"]);
    for (here, there) in here.into_iter().zip(there) {
        assert!(
            (here - there).abs() < 2.0,
            "{here} on Explore, {there} on Home"
        );
    }
}

#[test]
fn a_banners_long_name_and_description_stay_on_one_line_each() {
    let ctx = egui::Context::default();
    let mut app = app(&ctx);
    let name = "A very long synthetic name of a banner ".repeat(4);
    let about = "A very long synthetic description of a banner ".repeat(4);
    let banner = |name: &str| ExploreCard {
        subtitle: about.clone(),
        ..card(name, ExploreTarget::Playlist(album(5)))
    };
    let cards = vec![banner("Short"), banner(&name)];
    let cards = ExploreItems::Cards(ExploreLook::Banner, cards);
    put(
        &mut app,
        tab("One").source,
        answer(vec![block("b", cards)], None),
    );
    let mut frame = 0;
    let output = settled(&ctx, &mut app, SIZE, &mut frame);
    for long in [&name, &about] {
        assert!(output.shapes.iter().any(|shape| matches!(
            &shape.shape,
            egui::Shape::Text(text) if text.galley.text() == long
                && text.galley.elided
                && text.galley.rows.len() == 1
        )));
    }
    // They end as far from the play button, which starts 50 points before
    // the card's end, as they start from the card's left.
    let short = account_ui_text_rect(&output, "Short").unwrap().left();
    let long = account_ui_text_rect(&output, &name).unwrap();
    let end = long.left() + (long.left() - short - 14.0) - 18.0 - 50.0 - 18.0;
    let end = end.round();
    assert!(
        long.right() <= end + 1.0 && long.right() > end - 30.0,
        "{long:?} {end}"
    );
}

#[test]
fn two_banners_stay_side_by_side_until_the_page_is_narrow() {
    let ctx = egui::Context::default();
    let mut app = app(&ctx);
    let banner = |name: &str| card(name, ExploreTarget::Playlist(album(5)));
    let cards = ["One", "Two", "Three"].map(|name| banner(&format!("Banner {name}")));
    let cards = ExploreItems::Cards(ExploreLook::Banner, cards.to_vec());
    put(
        &mut app,
        tab("One").source,
        answer(vec![block("b", cards)], None),
    );
    let mut frame = 0;
    let mut shown = |page: f32| {
        // The window that leaves the page this much room.
        let mut width = page + 300.0;
        for _ in 0..3 {
            settled(&ctx, &mut app, egui::vec2(width, 900.0), &mut frame);
            width += page - (app.page_rect.width() - 16.0);
        }
        let output = settled(&ctx, &mut app, egui::vec2(width, 900.0), &mut frame);
        let left = |name| account_ui_text_rect(&output, name).map(|rect| rect.left());
        let first = left("Banner One").expect("the first banner");
        let step = left("Banner Two").map_or(f32::INFINITY, |second| second - first);
        // How many of these steps the page has room for.
        ((page / step).round() as usize).max(1)
    };
    assert_eq!(shown(1300.0), 3);
    assert_eq!(shown(1100.0), 2);
    assert_eq!(shown(795.0), 2);
    assert_eq!(shown(660.0), 2);
    assert_eq!(shown(560.0), 1);
}

#[test]
fn the_accounts_own_lists_open_as_cards_from_what_the_sidebar_has() {
    use crate::vk::api::{CollectionKind, FollowedArtist};
    let ctx = egui::Context::default();
    let mut app = app(&ctx);
    // Nothing can be asked: it is all here.
    app.session.as_mut().unwrap().music = None;
    let item = |id: i64, kind| playlist_ui::PlaylistItem {
        reference: album(id),
        kind,
        release: Default::default(),
        subtitle: format!("Line {id}"),
        can_edit: false,
        pinned: false,
    };
    app.playlist_items = vec![
        item(1, CollectionKind::Playlist),
        item(2, CollectionKind::Album),
        item(3, CollectionKind::Playlist),
    ];
    app.library_browser.artists = vec![FollowedArtist {
        artist: ArtistRef {
            id: "synthetic".into(),
            name: "Somebody".into(),
        },
        image_url: None,
    }];
    let titles = |app: &mut MusicApp, list| {
        app.fill_library_list(&ctx, list);
        let page = app.explore.pages[&ExploreSource::Library(list)]
            .page
            .clone();
        match &page.unwrap().blocks[0].items {
            ExploreItems::Cards(_, cards) => cards
                .iter()
                .map(|card| card.title.clone())
                .collect::<Vec<_>>(),
            _ => panic!("cards"),
        }
    };
    assert_eq!(
        titles(&mut app, LibraryList::Playlists),
        ["Album 1", "Album 3"]
    );
    assert_eq!(titles(&mut app, LibraryList::Albums), ["Album 2"]);
    assert_eq!(titles(&mut app, LibraryList::Artists), ["Somebody"]);
    // One removed goes from the page too.
    app.playlist_items.remove(0);
    assert_eq!(titles(&mut app, LibraryList::Playlists), ["Album 3"]);
    app.playlist_items.clear();
    app.fill_library_list(&ctx, LibraryList::Albums);
    let empty = &app.explore.pages[&ExploreSource::Library(LibraryList::Albums)];
    assert!(empty.page.as_ref().unwrap().blocks.is_empty());
}

fn curator() -> crate::vk::api::Curator {
    crate::vk::api::Curator {
        id: 5,
        name: "Synthetic Curator".into(),
        description: "What they are about".into(),
        image_url: None,
        url: "https://vk.ru/music/curator/synthetic".into(),
        followed: Some(true),
    }
}

fn curator_card() -> ExploreCard {
    let source = ExploreSource::Curator {
        id: "code".into(),
        url: curator().url,
    };
    card(
        "Synthetic Curator",
        ExploreTarget::Page(ExploreLink {
            title: "Synthetic Curator".into(),
            source,
        }),
    )
}

#[test]
fn a_curators_page_has_an_artists_header_with_their_words_under_it() {
    let ctx = egui::Context::default();
    let mut app = app(&ctx);
    let ExploreTarget::Page(link) = curator_card().target else {
        unreachable!()
    };
    let mut page = answer(vec![block("tracks", tracks(&[1, 2]))], None);
    page.curator = Some(curator());
    put(&mut app, link.source.clone(), page);
    app.navigate_music(&ctx, MusicPage::Explore(Some(link)));
    let mut frame = 0;
    let output = settled(&ctx, &mut app, SIZE, &mut frame);
    let at = |label| account_ui_text_rect(&output, label).unwrap_or_else(|| panic!("{label}"));
    let name = at("Synthetic Curator");
    assert!(account_ui_text_rect(&output, "Go back").is_none());
    assert!(at("CURATOR").bottom() <= name.top() + 1.0);
    assert!(name.bottom() < at("Listen").top());
    assert!(at("Listen").bottom() < at("What they are about").top());
    assert!(at("What they are about").bottom() < at("Song 1").top());
    let names = output.shapes.iter().filter(|shape| {
        matches!(&shape.shape, egui::Shape::Text(text)
            if text.galley.text() == "Synthetic Curator")
    });
    assert_eq!(names.count(), 1, "only in the header");
}

#[test]
fn a_curators_heart_shows_what_was_asked_and_the_row_follows_vks_answer() {
    let ctx = egui::Context::default();
    let mut app = app(&ctx);
    let ExploreTarget::Page(link) = curator_card().target else {
        unreachable!()
    };
    let mut page = answer(Vec::new(), None);
    page.curator = Some(curator());
    put(&mut app, link.source.clone(), page);
    app.explore.curators.asked = true;
    app.explore.curators.shown = Some(block(
        "row",
        ExploreItems::Cards(ExploreLook::Round, vec![curator_card()]),
    ));
    let own = |app: &MusicApp| {
        let page = app.explore.pages[&link.source].page.clone().unwrap();
        page.curator.clone().unwrap()
    };
    let ask = |app: &mut MusicApp, follow: bool| {
        let (sender, receiver) = mpsc::sync_channel(1);
        app.explore.curators.follow = Some(curators::Follow {
            request: Request {
                owner: 42,
                more: false,
                canceled: Arc::default(),
                receiver,
            },
            curator: own(app),
            follow,
        });
        sender
    };
    let view = |app: &MusicApp| app.curator_follow_view(&own(app)).unwrap();
    assert!(view(&app).saved && !view(&app).busy);
    // Refused: as it was.
    let answer = ask(&mut app, false);
    assert!(!view(&app).saved && view(&app).pending);
    answer.send(Err(ApiError::Rejected)).unwrap();
    app.poll_explore(&ctx);
    assert!(view(&app).saved && !view(&app).busy);
    assert!(app.track_menu_error.is_some() && app.explore.curators.shown.is_some());
    ask(&mut app, false).send(Ok(())).unwrap();
    app.poll_explore(&ctx);
    assert!(!view(&app).saved && app.explore.curators.shown.is_none());
    ask(&mut app, true).send(Ok(())).unwrap();
    app.poll_explore(&ctx);
    assert!(
        view(&app).saved && !app.explore.curators.asked,
        "the row is read anew"
    );
}

#[test]
fn followed_artists_and_curators_stand_apart_on_one_page() {
    let ctx = egui::Context::default();
    let mut app = app(&ctx);
    app.library_browser = library_app::State::fixture();
    app.library_browser.artists = vec![crate::vk::api::FollowedArtist {
        artist: ArtistRef {
            id: "synthetic".into(),
            name: "Somebody".into(),
        },
        image_url: None,
    }];
    app.explore.curators.asked = true;
    app.explore.curators.shown = Some(block(
        "row",
        ExploreItems::Cards(ExploreLook::Round, vec![curator_card()]),
    ));
    let source = ExploreSource::Library(LibraryList::Artists);
    let title = "Artists and curators".to_owned();
    app.navigate_music(
        &ctx,
        MusicPage::Explore(Some(ExploreLink { title, source })),
    );
    app.fill_library_list(&ctx, LibraryList::Artists);
    let size = egui::vec2(1240.0, 1100.0);
    let mut frame = 0;
    let output = settled(&ctx, &mut app, size, &mut frame);
    let top = |label| {
        account_ui_text_rect(&output, label)
            .unwrap_or_else(|| panic!("{label}"))
            .top()
    };
    let order = ["Artists", "Somebody", "Curators", "Synthetic Curator"].map(top);
    assert!(order.is_sorted(), "{order:?}");
    // One no longer followed goes from the page.
    app.curator_followed(&curator(), false);
    app.fill_library_list(&ctx, LibraryList::Artists);
    let output = settled(&ctx, &mut app, size, &mut frame);
    assert!(account_ui_text_rect(&output, "Curators").is_none());
    assert!(account_ui_text_rect(&output, "Somebody").is_some());
}

#[test]
fn a_shortcuts_long_name_is_shown_whole() {
    let ctx = egui::Context::default();
    let mut app = app(&ctx);
    let mut cards = shortcuts();
    cards[1].title = "Исполнители и кураторы".into();
    answers_tiles(&mut app, &ctx, cards);
    app.page = MusicPage::Library;
    let mut frame = 0;
    for width in [900.0, 1240.0] {
        let size = egui::vec2(width, 700.0);
        let output = settled(&ctx, &mut app, size, &mut frame);
        assert!(output.shapes.iter().any(|shape| matches!(
            &shape.shape,
            egui::Shape::Text(text) if text.galley.text() == "Исполнители и кураторы"
                && !text.galley.elided
        )));
    }
}

#[test]
fn saved_shortcuts_stand_from_the_first_frame_and_open_once_vk_answers() {
    let ctx = egui::Context::default();
    let mut app = app(&ctx);
    answers_tiles(&mut app, &ctx, shortcuts());
    let saved = app.saved_library_tiles();
    app.explore = State::default();
    app.restore_library_tiles(saved);
    app.page = MusicPage::Library;
    let mut frame = 0;
    let first = settled(&ctx, &mut app, SIZE, &mut frame);
    let lists = account_ui_text_rect(&first, "Lists").unwrap();
    account_ui_click(&ctx, &mut app, SIZE, &mut frame, lists.center());
    assert!(app.page == MusicPage::Library, "not known yet");
    answers_tiles(&mut app, &ctx, shortcuts());
    assert!(matches!(&app.page, MusicPage::Explore(Some(link)) if link.title == "Lists"));
    app.go_back(&ctx);
    let output = settled(&ctx, &mut app, SIZE, &mut frame);
    assert_eq!(account_ui_text_rect(&output, "Lists"), Some(lists));
}

#[test]
fn home_shows_vks_own_picks_last_and_opens_them() {
    let ctx = egui::Context::default();
    let mut app = app(&ctx);
    app.session.as_mut().unwrap().music = None;
    app.page = MusicPage::Home;
    let all = tab("Everything");
    let mut picks = block(
        crate::vk::api::EDITORIAL_ID,
        ExploreItems::Cards(
            ExploreLook::Cover,
            vec![card("Pick", ExploreTarget::Playlist(album(5)))],
        ),
    );
    picks.title = "Picks".into();
    picks.all = Some(all.clone());
    app.home_catalog.editorial = Some(picks);
    let size = egui::vec2(1240.0, 1600.0);
    let mut frame = 0;
    let output = settled(&ctx, &mut app, size, &mut frame);
    let at = |label| account_ui_text_rect(&output, label).unwrap_or_else(|| panic!("{label}"));
    assert!(at("Made for you").bottom() < at("Picks").top());
    assert!(at("Picks").bottom() < at("Pick").top());
    account_ui_click(&ctx, &mut app, size, &mut frame, at("Pick").center());
    assert!(matches!(&app.page, MusicPage::Playlist(own) if own.id == 5));
    app.go_back(&ctx);
    account_ui_click(&ctx, &mut app, size, &mut frame, at("Show all").center());
    assert!(app.page == MusicPage::Explore(Some(all)));
    assert!(app.open_tab() == Some(nav_tabs::Tab::Home));
}

#[test]
fn home_slides_tracks_like_one_played_lately_above_listen_with_friends() {
    let ctx = egui::Context::default();
    let mut app = app(&ctx);
    app.session.as_mut().unwrap().music = None;
    app.page = MusicPage::Home;
    let all = tab("Everything");
    let mut similar = block("home-similar", tracks(&[1, 2, 3, 4, 5, 6, 7]));
    similar.title = "Similar".into();
    similar.subtitle = "Song (Band)".into();
    similar.all = Some(all.clone());
    // What is saved of it comes back the same, but for VK's section.
    let saved = saved::shown_block((0, saved::saved_block(&similar)));
    assert_eq!((saved.title, saved.items.len()), ("Similar".into(), 7));
    assert!(saved.all.is_none());
    app.home_catalog.similar = Some(similar);
    app.home_catalog.friends = vec![crate::vk::api::FriendPlaylist {
        playlist: album(1),
        owner_name: "Friend".into(),
        owner_photo: None,
        match_percent: Some(90),
        color: None,
        tracks: Vec::new(),
    }];
    let size = egui::vec2(1100.0, 1600.0);
    let mut frame = 0;
    let output = settled(&ctx, &mut app, size, &mut frame);
    let at = |label| account_ui_text_rect(&output, label).unwrap_or_else(|| panic!("{label}"));
    // The line under the heading is a note to it, not a row of its own.
    let apart = at("Song (Band)").top() - at("Similar").bottom();
    assert!((8.0..10.0).contains(&apart), "{apart}");
    assert!(at("Song (Band)").bottom() < at("Song 1").top());
    // Three under one another, and the next three beside them.
    assert!((at("Song 3").top() - at("Song 1").top() - 2.0 * 58.0).abs() < 0.5);
    assert!((at("Song 4").top() - at("Song 1").top()).abs() < 0.5);
    assert!(at("Song 4").left() > at("Song 1").right());
    assert!(at("Song 3").bottom() < at("Listen with friends").top());
    let all_at = at("Show all").center();

    // The cover of a track plays the row from it on (a demo sends nothing).
    app.demo = true;
    let cover = at("Song 2").left_bottom() - egui::vec2(28.0, 0.0);
    account_ui_click(&ctx, &mut app, size, &mut frame, cover);
    assert_eq!(app.home_catalog.similar.as_ref().unwrap().items.len(), 7);
    let queue: Vec<_> = app.play_queue.iter().flatten().map(|own| own.id).collect();
    assert_eq!(queue, [1, 2, 3, 4, 5, 6, 7]);
    let place = app.queue_place.as_ref().expect("named");
    assert!(app.queue_origin.as_deref().unwrap().starts_with("explore:"));
    assert_eq!(place.name, "Similar");

    account_ui_click(&ctx, &mut app, size, &mut frame, all_at);
    assert!(app.page == MusicPage::Explore(Some(all)));
}

#[test]
fn listen_with_friends_opens_the_page_vk_has_for_all_of_them() {
    let ctx = egui::Context::default();
    let mut app = app(&ctx);
    app.page = MusicPage::Home;
    app.home_catalog.friends = vec![crate::vk::api::FriendPlaylist {
        playlist: album(1),
        owner_name: "Friend".into(),
        owner_photo: None,
        match_percent: Some(90),
        color: None,
        tracks: Vec::new(),
    }];
    let size = egui::vec2(1240.0, 1600.0);
    let mut frame = 0;
    let output = settled(&ctx, &mut app, size, &mut frame);
    assert!(account_ui_text_rect(&output, "Listen with friends").is_some());
    assert_eq!(account_ui_text_rect(&output, "Show all"), None);

    let source = tab("Everyone").source;
    app.home_catalog.friends_all = Some(source.clone());
    let output = settled(&ctx, &mut app, size, &mut frame);
    let all = account_ui_text_rect(&output, "Show all").expect("the link");
    account_ui_click(&ctx, &mut app, size, &mut frame, all.center());
    assert!(matches!(&app.page, MusicPage::Explore(Some(link))
        if link.source == source && link.title == "Listen with friends"));
}

#[test]
fn cards_open_the_exact_pages() {
    let ctx = egui::Context::default();
    let mut app = app(&ctx);
    let artist = ArtistRef {
        id: "synthetic".into(),
        name: "Artist".into(),
    };
    let owner = crate::vk::api::PlaylistCreator {
        owner_id: -71,
        name: "Owner".into(),
    };
    for (target, page) in [
        (ExploreTarget::Album(album(5)), MusicPage::Album(album(5))),
        (
            ExploreTarget::Playlist(album(6)),
            MusicPage::Playlist(album(6)),
        ),
        (
            ExploreTarget::Artist(artist.clone()),
            MusicPage::Artist(artist),
        ),
        (ExploreTarget::Owner(owner.clone()), MusicPage::Owner(owner)),
        (ExploreTarget::Library, MusicPage::Library),
        (ExploreTarget::Recent, MusicPage::Recent),
    ] {
        app.page = MusicPage::Explore(None);
        app.explore_intent(&ctx, Intent::Cards(explore_ui::Action::Open(target)));
        assert!(app.page == page);
    }
}

#[test]
fn a_failed_page_offers_a_retry_and_a_failed_end_keeps_what_is_there() {
    let ctx = egui::Context::default();
    let mut app = app(&ctx);
    let one = tab("One").source;
    let mut frame = 0;
    // Nothing yet: neither an error nor "nothing here".
    let output = settled(&ctx, &mut app, SIZE, &mut frame);
    assert!(crate::app::tests::loading_ring(&output).is_some());
    assert!(account_ui_text_rect(&output, "Retry").is_none());
    answers(&mut app, &ctx, &one, false, Err(ApiError::Rejected));
    let output = settled(&ctx, &mut app, SIZE, &mut frame);
    assert!(account_ui_text_rect(&output, "Retry").is_some());
    assert_eq!(app.explore_error(), &Some(ApiError::Rejected));

    let more = answer(vec![block("b", tracks(&[5]))], Some("next"));
    answers(&mut app, &ctx, &one, false, Ok(more));
    answers(&mut app, &ctx, &one, true, Err(ApiError::Network));
    let loaded = &app.explore.pages[&one];
    assert!(loaded.more_failed && loaded.page.is_some());
    let output = settled(&ctx, &mut app, SIZE, &mut frame);
    let song = account_ui_text_rect(&output, "Song 5").unwrap();
    assert!(song.top() < account_ui_text_rect(&output, "Retry").unwrap().top());
    let more = answer(vec![block("c", tracks(&[6]))], None);
    answers(&mut app, &ctx, &one, true, Ok(more));
    let output = settled(&ctx, &mut app, SIZE, &mut frame);
    assert!(account_ui_text_rect(&output, "Song 6").is_some());
    assert!(account_ui_text_rect(&output, "Retry").is_none());

    answers(&mut app, &ctx, &one, false, Ok(answer(Vec::new(), None)));
    let output = settled(&ctx, &mut app, SIZE, &mut frame);
    assert!(account_ui_text_rect(&output, "There is nothing to show here yet.").is_some());
    // Another account's answer is not taken.
    app.session.as_mut().unwrap().profile.id = 43;
    answers(&mut app, &ctx, &one, false, Err(ApiError::Network));
    assert_eq!(app.explore_error(), &None);
}

#[test]
fn a_refresh_keeps_the_blocks_until_the_answer_and_other_tabs_never_stand_in() {
    let ctx = egui::Context::default();
    let mut app = app(&ctx);
    let old = tab("One").source;
    put(&mut app, old, answer(vec![block("b", tracks(&[5]))], None));
    let renamed = ExploreSource::Section("another id".into());
    // The session is gone by then, so nothing is sent for the page itself.
    app.session.as_mut().unwrap().music = None;
    app.explore.refresh = true;
    app.take_explore_tabs(&ctx, ExploreTabs::synthetic(renamed.clone()));
    assert!(app.explore_source() == Some(renamed.clone()));
    assert!(app.explore.pages[&renamed].page.is_some());
    assert_eq!(app.explore.pages.len(), 1);
    app.take_explore_tabs(&ctx, ExploreTabs::default());
    assert!(app.explore_source().is_none());
    assert_eq!(app.explore_error(), &Some(ApiError::Format));
}

#[test]
fn a_track_plays_its_block_and_names_the_queue_by_it() {
    let ctx = egui::Context::default();
    let mut app = app(&ctx);
    app.demo = false;
    app.session.as_mut().unwrap().music = None;
    let blocks = vec![block("a", tracks(&[1, 2])), block("b", tracks(&[3, 4, 5]))];
    put(&mut app, tab("One").source, answer(blocks, None));
    app.play_explore_track(&ctx, 1, (1, 4));
    let queue: Vec<_> = app.play_queue.iter().flatten().map(|own| own.id).collect();
    assert_eq!(queue, [3, 4, 5]);
    let origin = app.queue_origin.clone().unwrap();
    assert!(origin.starts_with("explore:"));
    app.playing = page(1, &[4]).items.pop();
    let (name, place) = app.playing_place().unwrap();
    assert_eq!(name, "Heading b");
    assert!(place == Some(MusicPage::Explore(None)));
    // Restored without its name, it is still Explore.
    app.queue_place = None;
    assert_eq!(app.playing_place().unwrap().0, "Explore");
}

#[test]
fn signed_out_explore_offers_to_sign_in_and_asks_nothing() {
    let ctx = egui::Context::default();
    let mut app = search_test_app(&ctx);
    app.session = None;
    app.demo = false;
    app.page = MusicPage::Explore(None);
    let mut frame = 0;
    let output = settled(&ctx, &mut app, SIZE, &mut frame);
    assert!(account_ui_text_rect(&output, "Sign in to VK to explore its music.").is_some());
    app.fill_library_list(&ctx, LibraryList::Artists);
    app.reload_explore(&ctx);
    assert!(app.explore.request.is_none() && app.workers.is_empty());
}

#[test]
fn reset_forgets_the_catalog_and_cancels_what_was_asked() {
    let ctx = egui::Context::default();
    let mut app = app(&ctx);
    let canceled = Arc::new(AtomicBool::new(false));
    let (_sender, receiver) = mpsc::sync_channel(1);
    app.explore.request = Some(Request {
        owner: 42,
        more: false,
        canceled: canceled.clone(),
        receiver,
    });
    app.reset();
    assert!(canceled.load(Ordering::Acquire));
    assert!(app.explore.tabs.is_none() && app.explore.pages.is_empty());
}

/// What the last launch left, as it comes from the disk.
fn saved(app: &MusicApp, page: &ExplorePage) -> screen_cache::Explore {
    let text = serde_json::to_string(&app.saved_explore(page)).unwrap();
    // No keys, no links to audio and none of VK's ids of its sections.
    for secret in ["synthetic-key", "audio-link", "section-id"] {
        assert!(!text.contains(secret), "{secret}");
    }
    serde_json::from_str(&text).unwrap()
}

/// «Обзор» with everything in it that must not reach the disk.
fn private_page() -> ExplorePage {
    let mut blocks = every_kind();
    if let ExploreItems::Tracks(tracks) = &mut blocks[1].items {
        tracks[0].url = Some("https://example.invalid/audio-link".into());
        tracks[0].album = Some(AlbumRef {
            access_key: Some("synthetic-key".into()),
            ..album(5)
        });
    }
    let link = ExploreLink {
        title: "Inside".into(),
        source: ExploreSource::Section("section-id".into()),
    };
    let leads = card("Leads on", ExploreTarget::Page(link.clone()));
    blocks[4].items = ExploreItems::Cards(ExploreLook::Chip, vec![leads]);
    blocks[4].all = Some(link);
    answer(blocks, Some("section-id"))
}

#[test]
fn the_last_explore_stands_from_the_first_frame_and_gives_way_to_vks_answer() {
    let ctx = egui::Context::default();
    let mut app = app(&ctx);
    let mut fresh = private_page();
    let last = saved(&app, &fresh);
    // It does not go on: nothing more is asked for here.
    fresh.next = None;
    // Just started.
    app.explore = State::default();
    app.show_saved_screens(42, (None, None, None, None, Some(last)));
    let one = tab("One").source;
    app.explore.tabs = Some(Arc::new(ExploreTabs::synthetic(one.clone())));
    let (_wait, receiver) = mpsc::sync_channel(1);
    app.explore.pages.entry(one.clone()).or_default().request = Some(Request {
        owner: 42,
        more: false,
        canceled: Arc::default(),
        receiver,
    });
    let size = egui::vec2(1240.0, 2600.0);
    let mut frame = 0;
    // The launch opens on another page.
    app.page = MusicPage::Recent;
    settled(&ctx, &mut app, size, &mut frame);
    app.page = MusicPage::Explore(None);
    let first = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
    assert!(crate::app::tests::loading_ring(&first).is_none());
    assert!(account_ui_text_rect(&first, "Song 4").is_some());
    let labels = [
        "Banner 1", "Song 4", "Cover 1", "Round 1", "Leads on", "Pop",
    ];
    let places = |output: &egui::FullOutput| {
        labels.map(|label| account_ui_text_rect(output, label).unwrap_or_else(|| panic!("{label}")))
    };
    let before = places(&settled(&ctx, &mut app, size, &mut frame));
    // Where this one leads only VK knows: it opens with the answer.
    account_ui_click(&ctx, &mut app, size, &mut frame, before[4].center());
    assert!(app.page == MusicPage::Explore(None));
    assert!(app.explore.wanted.is_some());
    answers(&mut app, &ctx, &one, false, Ok(fresh));
    assert!(matches!(&app.page, MusicPage::Explore(Some(link)) if link.title == "Inside"));
    assert!(app.explore.saved.is_none());
    app.go_back(&ctx);
    // Nothing moves for it.
    assert_eq!(places(&settled(&ctx, &mut app, size, &mut frame)), before);
}

#[test]
fn a_saved_explore_in_another_language_is_not_shown() {
    let ctx = egui::Context::default();
    let mut app = app(&ctx);
    let last = saved(&app, &private_page());
    app.language = Language::Russian;
    app.restore_explore(last.clone());
    assert!(app.explore.saved.is_none());
    app.language = Language::English;
    app.restore_explore(last);
    assert!(app.explore.saved.is_some());
    // It is of the tab alone, not of the pages opened from it.
    app.page = MusicPage::Explore(Some(tab("Two")));
    assert!(app.explore_page(app.explore_source().as_ref()).is_none());
}

#[test]
fn a_page_that_goes_on_shows_nothing_and_a_refresh_a_sign_beside_the_title() {
    let ctx = egui::Context::default();
    let mut app = app(&ctx);
    let one = tab("One").source;
    let page = answer(vec![block("b", tracks(&[5]))], Some("next"));
    put(&mut app, one.clone(), page);
    let mut frame = 0;
    for more in [true, false] {
        let (_wait, receiver) = mpsc::sync_channel(1);
        app.explore.pages.get_mut(&one).unwrap().request = Some(Request {
            owner: 42,
            more,
            canceled: Arc::default(),
            receiver,
        });
        settled(&ctx, &mut app, SIZE, &mut frame);
        let output = settled(&ctx, &mut app, SIZE, &mut frame);
        let song = account_ui_text_rect(&output, "Song 5").unwrap();
        let sign = crate::app::tests::loading_ring(&output);
        assert_eq!(sign.is_some(), !more);
        if let Some(sign) = sign {
            assert!(sign.y < song.top() && sign.x > 252.0, "{sign:?}");
        }
    }
}
