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

/// Signed in, on Explore, with the tabs "One" and "Two".
fn app(ctx: &egui::Context) -> MusicApp {
    let mut app = search_test_app(ctx);
    app.library.exhausted = true;
    app.session.as_mut().unwrap().music = Some(ApiClient::synthetic());
    app.playlists_requested = true;
    app.page = MusicPage::Explore(None);
    app.explore.tabs = Some(Arc::new(ExploreTabs {
        tabs: vec![tab("One"), tab("Two")],
        first: 0,
    }));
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
fn explore_stands_between_home_and_search_with_its_own_pill() {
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
        assert!(explore.bottom() < at(language.text("Поиск", "Search")).top());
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
fn tabs_switch_and_show_all_opens_a_page_with_a_way_back() {
    let ctx = egui::Context::default();
    let mut app = app(&ctx);
    let mut list = block("list", tracks(&[1, 2]));
    let all = ExploreLink {
        title: "Everything".into(),
        source: ExploreSource::Section("all".into()),
    };
    list.all = Some(all.clone());
    put(&mut app, tab("One").source, answer(vec![list], None));
    let genre = ExploreLink {
        title: "Genre".into(),
        source: ExploreSource::Url("https://vk.ru/audio?section=genre".into()),
    };
    let chips = vec![card("Genre", ExploreTarget::Page(genre.clone()))];
    let chips = block("chips", ExploreItems::Cards(ExploreLook::Chip, chips));
    put(&mut app, tab("Two").source, answer(vec![chips], None));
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
    assert!(account_ui_text_rect(&output, "Two").is_none(), "no tabs");
    app.go_back(&ctx);
    let output = settled(&ctx, &mut app, SIZE, &mut frame);
    let two = account_ui_text_rect(&output, "Two").unwrap();
    account_ui_click(&ctx, &mut app, SIZE, &mut frame, two.center());
    let output = settled(&ctx, &mut app, SIZE, &mut frame);
    assert_eq!(app.explore.selected, 1);
    assert!(account_ui_text_rect(&output, "Song 1").is_none());
    let chip = account_ui_text_rect(&output, "Genre").unwrap();
    account_ui_click(&ctx, &mut app, SIZE, &mut frame, chip.center());
    assert!(app.page == MusicPage::Explore(Some(genre)));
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
fn a_failed_page_leaves_the_other_tab_and_a_failed_end_keeps_what_is_there() {
    let ctx = egui::Context::default();
    let mut app = app(&ctx);
    let (one, two) = (tab("One").source, tab("Two").source);
    put(
        &mut app,
        two.clone(),
        answer(vec![block("b", tracks(&[5]))], None),
    );
    let mut frame = 0;
    // Nothing yet: neither an error nor "nothing here".
    let output = settled(&ctx, &mut app, SIZE, &mut frame);
    assert!(account_ui_text_rect(&output, "Retry").is_none());
    answers(&mut app, &ctx, &one, false, Err(ApiError::Rejected));
    let output = settled(&ctx, &mut app, SIZE, &mut frame);
    assert!(account_ui_text_rect(&output, "Retry").is_some());
    assert_eq!(app.explore_error(), &Some(ApiError::Rejected));
    app.explore.selected = 1;
    let output = settled(&ctx, &mut app, SIZE, &mut frame);
    assert!(account_ui_text_rect(&output, "Song 5").is_some());
    assert!(account_ui_text_rect(&output, "Retry").is_none());

    let more = answer(vec![block("b", tracks(&[5]))], Some("next"));
    answers(&mut app, &ctx, &two, false, Ok(more));
    answers(&mut app, &ctx, &two, true, Err(ApiError::Network));
    let loaded = &app.explore.pages[&two];
    assert!(loaded.more_failed && loaded.page.is_some());
    let output = settled(&ctx, &mut app, SIZE, &mut frame);
    let song = account_ui_text_rect(&output, "Song 5").unwrap();
    assert!(song.top() < account_ui_text_rect(&output, "Retry").unwrap().top());
    let more = answer(vec![block("c", tracks(&[6]))], None);
    answers(&mut app, &ctx, &two, true, Ok(more));
    let output = settled(&ctx, &mut app, SIZE, &mut frame);
    assert!(account_ui_text_rect(&output, "Song 6").is_some());
    assert!(account_ui_text_rect(&output, "Retry").is_none());

    answers(&mut app, &ctx, &one, false, Ok(answer(Vec::new(), None)));
    app.explore.selected = 0;
    let output = settled(&ctx, &mut app, SIZE, &mut frame);
    assert!(account_ui_text_rect(&output, "There is nothing to show here yet.").is_some());
    // Another account's answer is not taken.
    app.session.as_mut().unwrap().profile.id = 43;
    answers(&mut app, &ctx, &one, false, Err(ApiError::Network));
    assert_eq!(app.explore_error(), &None);
}

#[test]
fn a_refresh_keeps_the_open_tab_and_its_blocks_until_the_answer() {
    let ctx = egui::Context::default();
    let mut app = app(&ctx);
    app.explore.selected = 1;
    let old = tab("Two").source;
    put(&mut app, old, answer(vec![block("b", tracks(&[5]))], None));
    let renamed = ExploreSource::Section("another id".into());
    // The session is gone by then, so nothing is sent for the page itself.
    app.session.as_mut().unwrap().music = None;
    app.explore.refresh = true;
    app.take_explore_tabs(
        &ctx,
        ExploreTabs {
            tabs: vec![
                tab("New"),
                tab("One"),
                ExploreLink {
                    title: "Two".into(),
                    source: renamed.clone(),
                },
            ],
            first: 0,
        },
    );
    assert_eq!(app.explore.selected, 2);
    assert!(app.explore_source() == Some(renamed.clone()));
    assert!(app.explore.pages[&renamed].page.is_some());
    assert_eq!(app.explore.pages.len(), 1);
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
    app.drive_explore(&ctx);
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
