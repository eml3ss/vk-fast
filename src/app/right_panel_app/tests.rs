use super::*;
use crate::app::tests::{account_ui_frame, account_ui_shapes, account_ui_text_rect, page};

const SIZE: egui::Vec2 = egui::vec2(1040.0, 720.0);

/// One frame at `time` of an edge asked to be at `shown`'s place.
fn step(ctx: &egui::Context, edge: &mut Motion<Shown>, time: f64, shown: Shown) -> f32 {
    let mut at = f32::NAN;
    let mut output = ctx.run_ui(
        egui::RawInput {
            time: Some(time),
            ..Default::default()
        },
        |ui| {
            let target = match shown {
                Shown::Queue => 1.0,
                Shown::Both => 0.4,
                Shown::Lyrics => 0.0,
            };
            at = edge.advance(ui.ctx(), shown, target);
        },
    );
    output.textures_delta.clear();
    at
}

#[test]
fn the_edge_turns_from_where_it_is_and_stands_at_once_in_a_panel_just_opened() {
    // The very first frame, with the panel as it was left: no move.
    let mut restored = Motion::default();
    assert_eq!(
        step(&egui::Context::default(), &mut restored, 0.0, Shown::Both),
        0.4
    );
    let ctx = egui::Context::default();
    let mut edge = Motion::default();
    assert_eq!(step(&ctx, &mut edge, 1.0, Shown::Queue), 1.0);
    // The frame of the click does not move it.
    assert_eq!(step(&ctx, &mut edge, 5.0, Shown::Both), 1.0);
    let up = step(&ctx, &mut edge, 5.05, Shown::Both);
    assert!(up < 1.0 && up > 0.4, "{up}");
    // Clicked again mid-way: back down from the same place.
    assert_eq!(step(&ctx, &mut edge, 5.05, Shown::Queue), up);
    let down = step(&ctx, &mut edge, 5.1, Shown::Queue);
    assert!(down > up && down < 1.0, "{down}");
    // Up again, and the queue closed on the way: on to the very top.
    assert_eq!(step(&ctx, &mut edge, 5.1, Shown::Both), down);
    let both = step(&ctx, &mut edge, 5.2, Shown::Both);
    assert_eq!(step(&ctx, &mut edge, 5.2, Shown::Lyrics), both);
    let mut last = both;
    for frame in 1..=4 {
        let at = step(&ctx, &mut edge, 5.2 + f64::from(frame) * 0.1, Shown::Lyrics);
        assert!(at < last || at == 0.0);
        last = at;
    }
    assert_eq!(last, 0.0);
    assert!(!edge.moving(), "it rests");
    // Not drawn for a frame (the panel was closed, or fullscreen lyrics
    // open): it opens as it is, without a move.
    let mut output = ctx.run_ui(egui::RawInput::default(), |_| {});
    output.textures_delta.clear();
    assert_eq!(step(&ctx, &mut edge, 9.0, Shown::Queue), 1.0);
}

#[test]
fn the_one_that_comes_slides_at_its_full_height_and_the_other_makes_room() {
    let full = egui::Rect::from_min_max(egui::pos2(10.0, 100.0), egui::pos2(300.0, 700.0));
    let split = 340.0;
    let places = |at| Places::new(full, split, at, 1.0);
    // Alone, each fills the panel and the other is not there.
    let queue = places(1.0);
    assert_eq!((queue.queue, queue.lyrics_in), (full, 0.0));
    let lyrics = places(0.0);
    assert_eq!((lyrics.lyrics, lyrics.queue_in), (full, 0.0));
    let both = places((split - full.top() + HALF_GAP) / (full.height() + 2.0 * HALF_GAP));
    assert_eq!((both.queue_in, both.lyrics_in), (1.0, 1.0));
    assert_eq!(both.queue, full.with_max_y(split - HALF_GAP));
    assert_eq!(both.lyrics, full.with_min_y(split + HALF_GAP));
    // Between the queue alone and both, the lyrics come up from below.
    let up = places(0.8);
    assert_eq!(up.lyrics.height(), both.lyrics.height());
    assert!(up.lyrics.bottom() > full.bottom() && up.lyrics_in > 0.0 && up.lyrics_in < 1.0);
    assert_eq!(up.queue.top(), full.top());
    assert_eq!(up.queue.bottom() + 2.0 * HALF_GAP, up.lyrics.top());
    // Between both and the lyrics alone, the queue leaves through the top.
    let out = places(0.2);
    assert_eq!(out.queue.height(), both.queue.height());
    assert!(out.queue.top() < full.top() && out.queue_in > 0.0 && out.queue_in < 1.0);
    assert_eq!(out.lyrics.bottom(), full.bottom());
}

fn prepared(ctx: &egui::Context) -> MusicApp {
    let mut app = crate::app::tests::search_test_app(ctx);
    app.demo = false;
    app.language = Language::English;
    let mut tracks = page(1, &[7, 8, 9]).items;
    for track in &mut tracks {
        track.duration = 180;
    }
    tracks[0].title = "PLAYING_TRACK".into();
    app.library.tracks = tracks.clone();
    app.library.exhausted = true;
    app.playing = Some(tracks[0].clone());
    app.selected = Some(tracks[0].key());
    app.resume_position = Some(100.0);
    app.lyrics
        .found_for_tests(&tracks[0], Some(crate::lyrics::test_data(18, true)));
    app
}

/// The panel's card, wherever it is.
fn card(output: &egui::FullOutput) -> egui::Rect {
    account_ui_shapes(output)
        .into_iter()
        .find_map(|shape| match shape {
            egui::Shape::Rect(rect)
                if rect.fill == theme::panel()
                    && rect.rect.left() > SIZE.x * 0.5
                    && rect.rect.height() > SIZE.y * 0.5 =>
            {
                Some(rect.rect)
            }
            _ => None,
        })
        .expect("the panel is open")
}

#[test]
fn opening_the_lyrics_moves_them_up_under_the_queue_and_closing_them_midway_turns_back() {
    let ctx = egui::Context::default();
    let mut app = prepared(&ctx);
    app.queue_ui.open = true;
    let mut frame = 0;
    let mut output = account_ui_frame(&ctx, &mut app, SIZE, &mut frame, Vec::new());
    for _ in 0..4 {
        output = account_ui_frame(&ctx, &mut app, SIZE, &mut frame, Vec::new());
    }
    let panel = card(&output);
    let queue = account_ui_text_rect(&output, "Queue").unwrap();
    let mut heading = |app: &mut MusicApp| {
        let output = account_ui_frame(&ctx, app, SIZE, &mut frame, Vec::new());
        // The card keeps its size and the queue its place all along.
        assert_eq!(card(&output), panel);
        assert_eq!(account_ui_text_rect(&output, "Queue").unwrap(), queue);
        account_ui_text_rect(&output, "Lyrics").map(|rect| rect.top())
    };
    app.toggle_lyrics(&ctx);
    assert_eq!(heading(&mut app), None, "the frame of the click stands");
    let low = heading(&mut app).unwrap();
    let high = heading(&mut app).unwrap();
    assert!(low < panel.bottom() && high < low);
    // Closed on the way up: down again from there, and gone.
    app.toggle_lyrics(&ctx);
    assert_eq!(heading(&mut app), Some(high));
    let down = heading(&mut app).unwrap();
    assert!(down > high && down < panel.bottom());
    for _ in 0..3 {
        heading(&mut app);
    }
    assert_eq!(heading(&mut app), None);
    // Opened to the end, they rest at the divider.
    app.toggle_lyrics(&ctx);
    for _ in 0..5 {
        heading(&mut app);
    }
    let rest = heading(&mut app).unwrap();
    assert_eq!(heading(&mut app), Some(rest));
    assert!((rest - panel.center().y).abs() < 40.0);
}

/// The page: where its background is.
pub(in crate::app) fn page_rect(output: &egui::FullOutput) -> egui::Rect {
    let filled = |fill: egui::Color32| {
        account_ui_shapes(output)
            .into_iter()
            .filter_map(move |shape| match shape {
                egui::Shape::Rect(rect)
                    if rect.fill == fill
                        && rect.rect.top() > 20.0
                        && rect.rect.height() > SIZE.y * 0.5 =>
                {
                    Some(rect.rect)
                }
                _ => None,
            })
    };
    filled(theme::background())
        .reduce(egui::Rect::union)
        // Home stands on VK Mix's colours: its own frame is clear. The right
        // panel's is too, further right.
        .or_else(|| filled(egui::Color32::TRANSPARENT).min_by(|a, b| a.left().total_cmp(&b.left())))
        .unwrap_or(egui::Rect::NOTHING)
}

/// The right edge of the page.
fn page_right(output: &egui::FullOutput) -> f32 {
    page_rect(output).right()
}

/// The panel slides in with the page making room for it all along, turns
/// back from where it is, and its widgets are the same once it stands.
#[test]
fn the_panel_slides_in_beside_the_page_and_turns_back_from_where_it_is() {
    let ctx = egui::Context::default();
    let mut app = prepared(&ctx);
    let mut frame = 0;
    let mut output = account_ui_frame(&ctx, &mut app, SIZE, &mut frame, Vec::new());
    for _ in 0..3 {
        output = account_ui_frame(&ctx, &mut app, SIZE, &mut frame, Vec::new());
    }
    assert_eq!(page_right(&output), SIZE.x);
    let mut left = |app: &mut MusicApp| {
        let output = account_ui_frame(&ctx, app, SIZE, &mut frame, Vec::new());
        let card = account_ui_shapes(&output)
            .into_iter()
            .find_map(|shape| match shape {
                egui::Shape::Rect(rect)
                    if rect.fill == theme::panel()
                        && rect.rect.left() > SIZE.x * 0.5
                        && rect.rect.height() > SIZE.y * 0.5 =>
                {
                    Some(rect.rect)
                }
                _ => None,
            });
        let left = card.map_or(SIZE.x, |card| card.left());
        let page = page_right(&output);
        assert!(
            (page - left).abs() < 1.0,
            "the page ends at {page}, not {left}"
        );
        // As wide as it will stand, not squeezed into the room it has.
        assert!(card.is_none_or(|card| (card.width() - 332.0).abs() < 0.1));
        left
    };
    app.toggle_queue(&ctx);
    assert_eq!(left(&mut app), SIZE.x, "the frame of the click stands");
    let first = left(&mut app);
    let scrolls = ctx.data(|data| data.count::<egui::scroll_area::State>());
    let second = left(&mut app);
    assert!(second < first && first < SIZE.x);
    // Closed on the way in: out again from there.
    app.toggle_queue(&ctx);
    assert_eq!(left(&mut app), second);
    let out = left(&mut app);
    assert!(out > second && out < SIZE.x);
    app.toggle_queue(&ctx);
    assert_eq!(left(&mut app), out);
    for _ in 0..4 {
        left(&mut app);
    }
    let rest = left(&mut app);
    assert_eq!(rest, SIZE.x - crate::app::DEFAULT_PANEL_WIDTHS[1]);
    assert_eq!(
        ctx.data(|data| data.count::<egui::scroll_area::State>()),
        scrolls,
        "the queue's list keeps its place"
    );
    app.toggle_queue(&ctx);
    assert_eq!(left(&mut app), rest);
    for _ in 0..4 {
        left(&mut app);
    }
    assert_eq!(left(&mut app), SIZE.x);
}

#[test]
fn the_queue_comes_from_above_and_the_current_line_stays_in_sight() {
    let ctx = egui::Context::default();
    let mut app = prepared(&ctx);
    app.lyrics.active = true;
    app.lyrics.open = true;
    let line = "Synthetic lyric line 10";
    let mut frame = 0;
    let mut output = account_ui_frame(&ctx, &mut app, SIZE, &mut frame, Vec::new());
    for _ in 0..12 {
        output = account_ui_frame(&ctx, &mut app, SIZE, &mut frame, Vec::new());
    }
    let panel = card(&output);
    let alone = account_ui_text_rect(&output, "Lyrics").unwrap().top();
    assert!(app.lyrics.view.artwork.is_some(), "the track's card");
    let (mut lyrics, mut queue) = (alone, f32::NEG_INFINITY);
    let mut check = |app: &mut MusicApp, opening: bool| {
        let output = account_ui_frame(&ctx, app, SIZE, &mut frame, Vec::new());
        assert_eq!(card(&output), panel);
        let heading = account_ui_text_rect(&output, "Lyrics").unwrap();
        let shown = account_ui_text_rect(&output, line).expect("the current line is drawn");
        assert!(
            shown.top() > heading.bottom() && shown.bottom() < panel.bottom(),
            "{shown:?} under {heading:?} in {panel:?}"
        );
        let top = account_ui_text_rect(&output, "Queue").map_or(f32::NEG_INFINITY, |r| r.top());
        if opening {
            assert!(heading.top() >= lyrics && top >= queue);
        } else {
            assert!(heading.top() <= lyrics && top <= queue);
        }
        (lyrics, queue) = (heading.top(), top);
        (lyrics, queue)
    };
    app.toggle_queue(&ctx);
    assert_eq!(check(&mut app, true).0, alone);
    let midway = check(&mut app, true);
    // Turned back at once, and opened again from there.
    app.toggle_queue(&ctx);
    assert_eq!(check(&mut app, false), midway);
    assert!(check(&mut app, false).0 < midway.0);
    app.toggle_queue(&ctx);
    for _ in 0..6 {
        check(&mut app, true);
    }
    assert!((lyrics - panel.center().y).abs() < 40.0 && queue > panel.top());
    assert!(
        app.lyrics.view.artwork.is_none(),
        "the queue shows the track"
    );
}

/// Lyrics closed while they are still being looked for leave with the
/// spinner they had, not with an invitation to play a track.
#[test]
fn lyrics_closed_while_loading_leave_as_they_were() {
    let ctx = egui::Context::default();
    let mut app = prepared(&ctx);
    app.queue_ui.open = true;
    app.lyrics.active = true;
    app.lyrics.open = true;
    let track = app.playing.clone().unwrap();
    app.lyrics.found_for_tests(&track, None);
    let mut frame = 0;
    for _ in 0..3 {
        account_ui_frame(&ctx, &mut app, SIZE, &mut frame, Vec::new());
    }
    app.toggle_lyrics(&ctx);
    let output = account_ui_frame(&ctx, &mut app, SIZE, &mut frame, Vec::new());
    let output_text = |text: &str| account_ui_text_rect(&output, text).is_some();
    assert!(crate::app::tests::loading_ring(&output).is_some());
    assert!(!output_text("Play a track to see its lyrics."));
}

const TALL: f32 = 1700.0;

/// What of a page is told apart by its text: where it is, how strongly it
/// shows, and whether it is far from the edges of what can be seen.
struct Seen {
    at: egui::Pos2,
    strength: f32,
    inside: bool,
}

/// Every text that is on the page once.
fn page_texts(output: &egui::FullOutput) -> HashMap<String, Seen> {
    let mut texts: HashMap<String, Option<Seen>> = HashMap::new();
    for clipped in &output.shapes {
        let egui::Shape::Text(text) = &clipped.shape else {
            continue;
        };
        if text.galley.text().is_empty() {
            continue;
        }
        let rect = text.visual_bounding_rect();
        let seen = rect.intersect(clipped.clip_rect);
        // The page: right of the sidebar, under the header, above the player.
        let page = page_rect(output).with_min_y(60.0).with_max_y(TALL - 100.0);
        if !seen.is_positive() || !page.contains(seen.center()) {
            continue;
        }
        let color = text
            .override_text_color
            .unwrap_or(text.galley.job.sections[0].format.color);
        let seen = Seen {
            // Not of the letters: a shortened text has others.
            at: text.pos + text.galley.rect.min.to_vec2(),
            strength: text.opacity_factor * f32::from(color.a()) / 255.0,
            inside: clipped.clip_rect.shrink(120.0).contains(rect.center())
                && page.shrink(120.0).contains(rect.center()),
        };
        texts
            .entry(text.galley.text().to_owned())
            .and_modify(|seen| *seen = None)
            .or_insert(Some(seen));
    }
    texts
        .into_iter()
        .filter_map(|(text, seen)| Some((text, seen?)))
        .collect()
}

/// Opens and closes a panel beside the page `app` is on, with `toggle`, and
/// watches every text on the page: it goes straight from its place without the
/// panel to the one beside it, never back and forth, arrives together with the
/// panel, and neither appears nor vanishes at once in the middle of the page.
fn watch(ctx: &egui::Context, app: &mut MusicApp, toggle: impl Fn(&mut MusicApp)) {
    const FRAME: f64 = 1.0 / 120.0;
    // The frames the panel takes.
    let slide = (f64::from(flow::SECONDS) / FRAME).ceil() as usize + 1;
    // Tall, so more of the page is in sight.
    let size = egui::vec2(SIZE.x, TALL);
    let mut time = ctx.input(|input| input.time).max(1.0);
    let mut frame = |app: &mut MusicApp| {
        time += FRAME;
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
                time: Some(time),
                ..Default::default()
            },
            |ui| app.render(ui),
        );
        output.textures_delta.clear();
        page_texts(&output)
    };
    for _ in 0..slide + 6 {
        frame(app);
    }
    let mut before = frame(app);
    assert!(before.len() > 5, "there is a page: {} texts", before.len());
    for _ in 0..2 {
        toggle(app);
        let mut paths: HashMap<String, Vec<egui::Pos2>> = HashMap::new();
        for tick in 0..slide + 6 {
            let now = frame(app);
            for (text, seen) in &now {
                paths.entry(text.clone()).or_default().push(seen.at);
                match before.get(text) {
                    Some(old) => {
                        let step = (seen.at - old.at).length();
                        assert!(
                            tick <= slide || step < 0.1,
                            "{text:?} still moves after the panel: {step} on frame {tick}"
                        );
                    }
                    None => assert!(
                        seen.strength < 0.35 || !seen.inside,
                        "{text:?} appeared at once at {:?} on frame {tick}",
                        seen.at
                    ),
                }
            }
            for (text, old) in &before {
                assert!(
                    now.contains_key(text) || old.strength < 0.35 || !old.inside,
                    "{text:?} vanished at once from {:?} on frame {tick}",
                    old.at
                );
            }
            before = now;
        }
        let mut moved = false;
        for (text, path) in &paths {
            let way = *path.last().unwrap() - path[0];
            moved |= way.length() > 1.0;
            for (from, to) in path.iter().zip(&path[1..]) {
                let step = *to - *from;
                // Letters stand on whole pixels.
                assert!(
                    step.x * way.x.signum() > -1.6 && step.y * way.y.signum() > -1.6,
                    "{text:?} turned back at {from:?} on its way of {way:?}"
                );
                // The panel is fastest at first: 3 of its lengths in its time.
                // What only came into sight on the way has a longer one.
                let most = if path.len() == slide + 6 {
                    way.length() * 3.0 * (FRAME / f64::from(flow::SECONDS)) as f32
                } else {
                    60.0
                };
                assert!(
                    step.length() < most + 4.0,
                    "{text:?} jumped {step:?} at {from:?} on its way of {way:?}"
                );
            }
        }
        assert!(moved, "something moves");
    }
}

fn glides(page: MusicPage, prepare: impl FnOnce(&mut MusicApp)) {
    let ctx = egui::Context::default();
    let mut app = prepared(&ctx);
    app.page = page;
    prepare(&mut app);
    // As in the app, where they take no room from the rows.
    theme::fade_bars_in_tests(true);
    watch(&ctx, &mut app, |app| app.toggle_queue(&ctx));
    // The sidebar, beside the page alone, beside the queue, and beside a
    // queue so wide that it gives way too.
    for queue in [None, Some(340.0), Some(560.0)] {
        app.queue_ui.open = queue.is_some();
        app.panel_widths[1] = queue.unwrap_or(340.0);
        watch(&ctx, &mut app, |app| {
            app.left_sidebar_collapsed = !app.left_sidebar_collapsed;
        });
    }
    theme::fade_bars_in_tests(false);
}

fn details(page: &MusicPage, data: DetailPage) -> impl FnOnce(&mut MusicApp) + use<> {
    let key = page.detail_key().unwrap();
    move |app| {
        app.details.insert(key, Arc::new(data));
    }
}

fn record(id: i64, name: &str) -> AlbumRef {
    AlbumRef {
        owner_id: -5,
        id,
        title: format!("{name} {id}"),
        access_key: None,
        cover_url: None,
    }
}

/// Tracks with an album and a date of their own.
fn dated(ids: std::ops::RangeInclusive<i64>) -> Vec<Track> {
    let ids: Vec<i64> = ids.collect();
    let mut tracks = page(1, &ids).items;
    for (track, id) in tracks.iter_mut().zip(ids) {
        track.title = format!("Title {id}");
        track.added = Some(1_700_000_000 + id * 86_400);
        track.album = Some(record(id, "Record"));
    }
    tracks
}

fn singer(id: usize) -> ArtistRef {
    ArtistRef {
        id: format!("90{id}"),
        name: format!("Singer {id}"),
    }
}

#[test]
fn a_community_glides_beside_the_sliding_panels() {
    let ids: Vec<i64> = (1..=14).collect();
    let page = MusicPage::Owner(crate::app::owner_page_tests::creator(-71));
    let data = crate::app::owner_page_tests::page(-71, 0, &ids);
    let prepare = details(&page, DetailPage::Owner(data));
    glides(page, prepare);
}

#[test]
fn my_music_glides_beside_the_sliding_panels() {
    glides(MusicPage::Library, |app| {
        app.library.tracks = dated(1..=30);
    });
}

#[test]
fn an_artist_glides_beside_the_sliding_panels() {
    let release = |id: i64| crate::vk::artist_releases::Release {
        album: record(id, "Release"),
        kind: crate::vk::artist_releases::Kind::Album,
        year: Some(1990 + id as u32),
        artists: None,
    };
    let related = |id: usize| crate::vk::api::RelatedArtist {
        artist: singer(id),
        image_url: None,
    };
    let page = MusicPage::Artist(singer(0));
    let data = DetailPage::Artist(crate::vk::api::ArtistPage {
        artist: singer(0),
        image_url: None,
        tracks: dated(901..=906),
        popular_source: Default::default(),
        latest_releases: (1..=8).map(release).collect(),
        discography: (11..=30).map(release).collect(),
        releases_error: None,
        releases_pending: false,
        related: (1..=8).map(related).collect(),
        featuring: Vec::new(),
    });
    let prepare = details(&page, data);
    glides(page, prepare);
}

#[test]
fn a_playlist_glides_beside_the_sliding_panels() {
    let page = MusicPage::Playlist(record(1, "Playlist"));
    let data = DetailPage::Playlist(crate::vk::api::AlbumPage {
        unfinished: false,
        next_track: None,
        kind: Default::default(),
        album: record(1, "Playlist"),
        artists: Vec::new(),
        year: None,
        description: Some("Words that need another line in a narrow page. ".repeat(4)),
        creator: None,
        tracks: dated(1..=20),
        total_tracks: Some(20),
        stats: Default::default(),
    });
    let prepare = details(&page, data);
    glides(page, prepare);
}

#[test]
fn found_cards_glide_beside_the_sliding_panels() {
    glides(MusicPage::Search("words".into()), |app| {
        app.search.input = "words".into();
        app.search.results_query = "words".into();
        app.search.results = Some(Arc::new(crate::vk::api::SearchResults {
            lyrics: Vec::new(),
            tracks: dated(1..=8),
            artists: (1..=6).map(singer).collect(),
            artist_images: Default::default(),
            albums: (1..=6).map(|id| record(id, "Found")).collect(),
            playlists: Vec::new(),
            has_more: false,
            next_offset: 0,
            more: Default::default(),
            album_kinds: Default::default(),
        }));
    });
}

#[test]
fn home_glides_beside_the_sliding_panels() {
    glides(MusicPage::Home, |app| {
        let tile = |id: usize| crate::vk::api::MixTile {
            id: format!("tile-{id}"),
            title: format!("Genre {id}"),
            image_url: None,
            mix: crate::vk::api::CatalogMix::Common {
                options: vec![("additionals".into(), id.to_string())],
            },
        };
        let friend = |id: i64| crate::vk::api::FriendPlaylist {
            playlist: record(id, "Shared"),
            owner_name: format!("Friend {id}"),
            owner_photo: None,
            match_percent: Some(90),
            color: None,
            tracks: Vec::new(),
        };
        app.home_catalog.genres = (0..8).map(tile).collect();
        app.home_catalog.friends = (1..=5).map(friend).collect();
        app.home_catalog.recent = Some(record(3, "Release"));
    });
}

/// The bars of the queue and the lyrics are the pages' own: over the rows and
/// only for the list being scrolled.
#[test]
fn the_queue_and_the_lyrics_show_their_bars_only_while_they_are_scrolled() {
    let ctx = egui::Context::default();
    let mut app = prepared(&ctx);
    let ids: Vec<i64> = (101..=140).collect();
    for track in page(ids.len(), &ids).items {
        app.play_order.enqueue(track.key());
        app.queued_tracks.insert(track.key(), track);
    }
    let playing = app.playing.clone().unwrap();
    app.lyrics
        .found_for_tests(&playing, Some(crate::lyrics::test_data(80, true)));
    app.toggle_lyrics(&ctx);
    app.toggle_queue(&ctx);
    theme::fade_bars_in_tests(true);
    let mut tick = 0;
    let mut frames = |app: &mut MusicApp, at: Option<egui::Pos2>, wheel: f32, count: u32| {
        let mut output = egui::FullOutput::default();
        for index in 0..count {
            let mut events: Vec<_> = at.map(egui::Event::PointerMoved).into_iter().collect();
            if wheel != 0.0 && index == 0 {
                events.push(egui::Event::MouseWheel {
                    unit: egui::MouseWheelUnit::Point,
                    delta: egui::vec2(0.0, wheel),
                    phase: egui::TouchPhase::Move,
                    modifiers: egui::Modifiers::NONE,
                });
            }
            output = account_ui_frame(&ctx, app, SIZE, &mut tick, events);
        }
        let bar = |shape: &egui::Shape| match shape {
            egui::Shape::Rect(rect)
                if (3.5..8.5).contains(&rect.rect.width())
                    && rect.rect.height() >= 12.0
                    && rect.rect.left() > SIZE.x - 40.0
                    && rect.fill.a() > 0 =>
            {
                Some(rect.rect)
            }
            _ => None,
        };
        account_ui_shapes(&output)
            .into_iter()
            .filter_map(bar)
            .collect::<Vec<_>>()
    };
    assert!(frames(&mut app, None, 0.0, 8).is_empty(), "at rest");
    let (queue, lyrics) = (
        egui::pos2(SIZE.x - 120.0, 300.0),
        egui::pos2(SIZE.x - 120.0, 520.0),
    );
    let mut seen = Vec::new();
    for at in [queue, lyrics] {
        let shown = frames(&mut app, Some(at), -80.0, 3);
        assert_eq!(shown.len(), 1, "{at:?} {shown:?}");
        seen.push(shown[0]);
        assert!(frames(&mut app, Some(at), 0.0, 25).is_empty(), "{at:?}");
    }
    theme::fade_bars_in_tests(false);
    assert!(seen[0].bottom() < seen[1].top(), "{seen:?}");
}
