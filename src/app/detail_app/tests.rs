//! Sorted pages: the kept row order against a list sorted anew.
use super::*;
use crate::app::tests::{
    account_ui_click, account_ui_frame, account_ui_shapes, account_ui_text_rect, page,
    search_test_app,
};
use crate::app::track_sort::{Column, Extra, Sort};
use crate::vk::api::{AlbumPage, OwnerPage, PlaylistCreator};

/// Prime, so every column below puts the rows in its own full order.
const COUNT: i64 = 23;

fn album(id: i64, title: String) -> AlbumRef {
    AlbumRef {
        id,
        owner_id: 42,
        title,
        access_key: None,
        cover_url: None,
    }
}

fn track(id: i64) -> Track {
    let mut track = page(1, &[id]).items.remove(0);
    track.owner_id = 42;
    track.title = format!("Song {:02}", id * 7 % COUNT);
    track.duration = (60 + id * 11 % COUNT) as u32;
    track.added = Some(1_700_000_000 + (id * 5 % COUNT) * 86_400);
    track.album = Some(album(id, format!("Record {:02}", id * 3 % COUNT)));
    track
}

fn own_playlist() -> AlbumRef {
    album(7, "Mine".into())
}

fn playlist(tracks: Vec<Track>) -> DetailPage {
    DetailPage::Playlist(AlbumPage {
        unfinished: false,
        next_track: None,
        kind: Default::default(),
        album: own_playlist(),
        artists: Vec::new(),
        year: None,
        description: None,
        creator: None,
        total_tracks: Some(tracks.len()),
        tracks,
        stats: Default::default(),
    })
}

fn publisher() -> PlaylistCreator {
    PlaylistCreator {
        owner_id: -71,
        name: "Publisher".into(),
    }
}

fn owner(tracks: Vec<Track>, offset: usize) -> DetailPage {
    DetailPage::Owner(OwnerPage {
        creator: publisher(),
        image_url: None,
        description: None,
        closed: None,
        track_total: Some(tracks.len()),
        tracks,
        tracks_error: None,
        next_track: None,
        playlists: Vec::new(),
        total: Some(0),
        offset,
        next_offset: None,
        playlists_error: None,
        retry_offset: None,
    })
}

fn open(app: &mut MusicApp, route: MusicPage, page: DetailPage) {
    app.demo = false;
    app.double_click_to_play = false;
    app.page = route;
    app.details
        .insert(app.page.detail_key().unwrap(), Arc::new(page));
    // The dates it came with are remembered, as after a real load.
    app.apply_playlist_dates();
}

/// The page comes from VK again, through the request that loads it.
fn reload(ctx: &egui::Context, app: &mut MusicApp, page: DetailPage) {
    let (sender, receiver) = mpsc::sync_channel(1);
    sender.send(Ok(page)).ok().unwrap();
    app.detail_request = Some(DetailRequest {
        owner: 42,
        key: app.page.detail_key().unwrap(),
        canceled: Arc::new(AtomicBool::new(false)),
        receiver,
    });
    app.poll_detail(ctx);
    assert!(app.detail_request.is_none());
}

fn frame(
    ctx: &egui::Context,
    app: &mut MusicApp,
    tick: &mut u32,
    events: Vec<egui::Event>,
) -> egui::FullOutput {
    *tick += 1;
    let mut output = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1100.0, 900.0),
            )),
            time: Some(f64::from(*tick) * 0.1),
            events,
            ..Default::default()
        },
        |ui| app.detail_content(ui),
    );
    output.textures_delta.clear();
    output
}

fn click(
    ctx: &egui::Context,
    app: &mut MusicApp,
    tick: &mut u32,
    pos: egui::Pos2,
) -> egui::FullOutput {
    let button = |pressed| {
        vec![
            egui::Event::PointerMoved(pos),
            egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            },
        ]
    };
    frame(ctx, app, tick, button(true));
    frame(ctx, app, tick, button(false))
}

/// The track titles on screen from top to bottom, and where they are.
fn shown(output: &egui::FullOutput) -> Vec<(String, egui::Rect)> {
    let mut rows: Vec<_> = account_ui_shapes(output)
        .into_iter()
        .filter_map(|shape| match shape {
            egui::Shape::Text(text) if text.galley.text().starts_with("Song ") => {
                Some((text.galley.text().to_owned(), text.visual_bounding_rect()))
            }
            _ => None,
        })
        .collect();
    rows.sort_by(|a, b| a.1.top().total_cmp(&b.1.top()));
    rows
}

/// The open page sorted from nothing, as every frame once did it.
fn sorted_anew(app: &MusicApp) -> Vec<Track> {
    let tracks = app.view_tracks();
    track_sort::order(tracks, 0..tracks.len(), app.current_sort())
        .into_iter()
        .map(|index| tracks[index].clone())
        .collect()
}

fn assert_shown_in_order(app: &MusicApp, output: &egui::FullOutput, when: &str) {
    let tracks = app.view_tracks();
    let kept = app
        .page_order
        .as_ref()
        .expect("a sorted page")
        .rows()
        .indices;
    assert_eq!(
        kept[..],
        track_sort::order(tracks, 0..tracks.len(), app.current_sort())[..],
        "{when}"
    );
    let expected: Vec<_> = sorted_anew(app)
        .into_iter()
        .map(|track| track.title)
        .collect();
    let titles: Vec<_> = shown(output).into_iter().map(|row| row.0).collect();
    assert!(
        titles.len() > 3 && expected.starts_with(&titles),
        "{when}: {titles:?} of {expected:?}"
    );
}

fn sorts() -> Vec<Sort> {
    let mut sorts = vec![Sort {
        column: Column::Original,
        descending: true,
    }];
    for column in [
        Column::Title,
        Column::Album,
        Column::Added,
        Column::Duration,
    ] {
        for descending in [false, true] {
            sorts.push(Sort { column, descending });
        }
    }
    sorts
}

type Change = (&'static str, fn(&egui::Context, &mut MusicApp));

/// Draws `route` in every sort through all `changes`: the frame right after
/// each shows the rows as sorted anew, and frames without one sort nothing.
fn follow(route: MusicPage, first: fn() -> DetailPage, changes: &[Change]) {
    let mut moved = vec![0; changes.len()];
    for sort in sorts() {
        let ctx = egui::Context::default();
        let mut app = search_test_app(&ctx);
        open(&mut app, route.clone(), first());
        // Only the tracks of a community's page, without its playlists.
        ctx.data_mut(|data| {
            data.insert_temp(
                egui::Id::new(("owner-tab", publisher().owner_id)),
                (Tab::Tracks, tab_swipe::Swipe::default()),
            );
        });
        app.track_sorts.insert(app.view_queue_origin(), sort);
        let mut tick = 0;
        frame(&ctx, &mut app, &mut tick, Vec::new());
        let output = frame(&ctx, &mut app, &mut tick, Vec::new());
        assert_shown_in_order(&app, &output, &format!("{sort:?} at first"));
        for (index, (name, change)) in changes.iter().enumerate() {
            let keys =
                |app: &MusicApp| -> Vec<_> { sorted_anew(app).iter().map(Track::key).collect() };
            let before = keys(&app);
            let kept = app.page_order.as_ref().unwrap().rows().indices;
            frame(&ctx, &mut app, &mut tick, Vec::new());
            assert!(
                Arc::ptr_eq(&kept, &app.page_order.as_ref().unwrap().rows().indices),
                "a frame without a change sorted the page again"
            );
            change(&ctx, &mut app);
            let output = frame(&ctx, &mut app, &mut tick, Vec::new());
            assert_shown_in_order(&app, &output, &format!("{sort:?} after {name}"));
            moved[index] += usize::from(keys(&app) != before);
        }
    }
    for ((name, _), moved) in changes.iter().zip(moved) {
        assert!(moved > 0, "{name} changed nothing: it checks nothing");
    }
}

#[test]
fn a_sorted_playlist_follows_every_change_of_its_tracks() {
    let first = || {
        let mut tracks: Vec<_> = (1..=COUNT).map(track).collect();
        // Its date and album come later.
        tracks[4].added = None;
        tracks[4].album = None;
        playlist(tracks)
    };
    follow(
        MusicPage::Playlist(own_playlist()),
        first,
        &[
            ("an edit of known tracks", |_, app| {
                app.update_known_tracks(|track| {
                    track.library_liked = Some(true);
                    if track.id == 9 {
                        track.title = "Song 00 renamed".into();
                        track.duration = 1;
                    }
                });
            }),
            ("metadata", |ctx, app| {
                let mut fresh = track(5);
                fresh.album = Some(album(5, "A record".into()));
                fresh.added = Some(1);
                let (sender, receiver) = mpsc::sync_channel(1);
                sender.send(Ok(vec![fresh])).unwrap();
                app.metadata_request = Some(MetadataRequest {
                    owner: 42,
                    canceled: Arc::new(AtomicBool::new(false)),
                    receiver,
                });
                app.poll_metadata(ctx);
            }),
            ("a reload with added tracks", |ctx, app| {
                let mut tracks: Vec<_> = (0..=COUNT + 2).map(track).collect();
                // VK's website lists them without dates: the saved ones
                // fill in, and the new tracks have none.
                for track in &mut tracks {
                    track.added = None;
                }
                reload(ctx, app, playlist(tracks));
            }),
            ("saved dates", |_, app| {
                for dates in app.playlist_dates.values_mut() {
                    dates.insert((42, COUNT + 1), 5);
                    dates.insert((42, COUNT + 2), 2_000_000_000);
                }
                app.apply_playlist_dates();
            }),
            ("a removal", |ctx, app| {
                app.remove_from_playlist(ctx, &track(12), own_playlist());
            }),
            ("its undo", |_, app| app.undo_playlist_removal()),
            ("a change in place", |_, app| {
                let key = app.page.detail_key().unwrap();
                let DetailPage::Playlist(page) = Arc::make_mut(app.details.get_mut(&key).unwrap())
                else {
                    panic!()
                };
                page.tracks.swap(0, 1);
                page.tracks[2].duration = 1000;
            }),
        ],
    );
}

#[test]
fn a_sorted_community_list_follows_its_reloads() {
    follow(
        MusicPage::Owner(publisher()),
        || owner((1..=COUNT).map(track).collect(), 0),
        &[
            ("a reload", |ctx, app| {
                reload(ctx, app, owner((8..=COUNT + 9).map(track).collect(), 0));
            }),
            ("more playlists, then other tracks", |ctx, app| {
                reload(ctx, app, owner(Vec::new(), 100));
                let output = frame(ctx, app, &mut 1000, Vec::new());
                assert_shown_in_order(app, &output, "more playlists");
                reload(ctx, app, owner((2..COUNT).map(track).collect(), 0));
            }),
        ],
    );
}

#[test]
fn a_click_in_a_sorted_playlist_plays_the_row_under_it_and_its_order() {
    let ctx = egui::Context::default();
    let mut app = search_test_app(&ctx);
    let route = MusicPage::Playlist(own_playlist());
    open(&mut app, route, playlist((1..=COUNT).map(track).collect()));
    let mut tick = 0;
    frame(&ctx, &mut app, &mut tick, Vec::new());
    let output = frame(&ctx, &mut app, &mut tick, Vec::new());
    assert!(app.page_order.is_none(), "VK's own order needs none");
    // The column header sorts the very frame it is clicked in.
    let header = account_ui_shapes(&output)
        .into_iter()
        .find_map(|shape| match shape {
            egui::Shape::Text(text) if text.galley.text() == "TITLE" => {
                Some(text.visual_bounding_rect().center())
            }
            _ => None,
        })
        .unwrap();
    click(&ctx, &mut app, &mut tick, header);
    assert!(app.current_sort().active() && app.page_order.is_some());
    // Its rows slide to their places first.
    for _ in 0..5 {
        frame(&ctx, &mut app, &mut tick, Vec::new());
    }
    let output = frame(&ctx, &mut app, &mut tick, Vec::new());
    assert_shown_in_order(&app, &output, "after the header's click");
    // The names change under the kept order: the click takes the new one.
    app.update_known_tracks(|track| {
        if track.id == 9 {
            track.title = "Song 00 renamed".into();
        }
    });
    let output = frame(&ctx, &mut app, &mut tick, Vec::new());
    let expected = sorted_anew(&app);
    for row in [2, 1] {
        let place = shown(&output)[row].1.center();
        click(&ctx, &mut app, &mut tick, place);
        assert_eq!(
            app.playing.as_ref().map(Track::key),
            Some(expected[row].key())
        );
        let queue: Vec<_> = app.play_queue.iter().flatten().map(Track::key).collect();
        assert_eq!(queue, expected.iter().map(Track::key).collect::<Vec<_>>());
    }
}

#[test]
fn rows_of_an_order_are_drawn_exactly_like_a_sorted_copy() {
    // Everything drawn and every widget's identity, frame by frame, with a
    // track listed twice, scrolling and a click.
    let mut tracks: Vec<_> = (1..=200).map(track).collect();
    tracks.push(tracks[3].clone());
    let sort = Sort {
        column: Column::Title,
        descending: true,
    };
    let page: Arc<[Track]> = tracks.clone().into();
    let order = track_sort::PageOrder::new(track_sort::PageList::Local(&page), sort, "").rows();
    let copy: Vec<_> = order
        .indices
        .iter()
        .map(|index| tracks[*index].clone())
        .collect();
    let extra = Extra {
        album: true,
        date: true,
        header: true,
    };
    let play = egui::pos2(500.0, 300.0);
    let run = |sorted: bool| {
        let ctx = egui::Context::default();
        let mut app = search_test_app(&ctx);
        app.double_click_to_play = false;
        let (mut drawn, mut played) = (Vec::new(), Vec::new());
        for tick in 0..12 {
            let offset = [0.0, 4000.0, 10_900.0][tick / 4];
            let button = |pressed| egui::Event::PointerButton {
                pos: play,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            };
            let events = match tick % 4 {
                2 => vec![egui::Event::PointerMoved(play), button(true)],
                3 => vec![button(false)],
                _ => Vec::new(),
            };
            let mut action = None;
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1100.0, 700.0),
                    )),
                    time: Some(tick as f64 * 0.1),
                    events,
                    ..Default::default()
                },
                |ui| {
                    egui::ScrollArea::vertical()
                        .vertical_scroll_offset(offset)
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            let (rows, order) = if sorted {
                                (&copy, None)
                            } else {
                                (&tracks, Some(&order))
                            };
                            action = app.ordered_track_rows(
                                ui, rows, order, 1, false, "rows", extra, false,
                            );
                        });
                },
            );
            output.textures_delta.clear();
            if let Some(TrackAction::Play(key)) = action {
                played.push(key);
            }
            let widgets: Vec<_> = ctx.viewport(|viewport| {
                viewport
                    .prev_pass
                    .widgets
                    .layers()
                    .flat_map(|(_, widgets)| widgets.iter())
                    .map(|widget| (widget.id, widget.rect))
                    .collect()
            });
            drawn.push((output.shapes, widgets));
        }
        (drawn, played)
    };
    let (by_order, by_copy) = (run(false), run(true));
    assert_eq!(by_order.1, by_copy.1);
    assert_eq!(by_order.1.len(), 3, "every click landed on a row");
    for (tick, (order, copy)) in by_order.0.iter().zip(&by_copy.0).enumerate() {
        assert!(!order.1.is_empty() && order.1 == copy.1, "widgets, {tick}");
        assert!(order.0 == copy.0, "shapes, {tick}");
    }
}

/// The menu under a header's three dots copies the name the header shows.
#[test]
fn a_header_s_menu_copies_the_artist_s_name_or_the_title() {
    let size = egui::vec2(1100.0, 800.0);
    let artist = ArtistRef {
        id: "9001".into(),
        name: "Synthetic Artist".into(),
    };
    let record = album(5, "Synthetic Record".into());
    let release = crate::vk::artist_releases::Release {
        album: record.clone(),
        kind: crate::vk::artist_releases::Kind::Album,
        year: Some(2020),
        artists: None,
    };
    let artist_page = || {
        DetailPage::Artist(crate::vk::api::ArtistPage {
            artist: artist.clone(),
            image_url: None,
            tracks: vec![track(1), track(2)],
            popular_source: Default::default(),
            latest_releases: vec![release.clone()],
            discography: vec![release.clone()],
            releases_error: None,
            releases_pending: false,
            related: Vec::new(),
            featuring: Vec::new(),
        })
    };
    let record_page = DetailPage::Album(AlbumPage {
        unfinished: false,
        next_track: None,
        kind: Default::default(),
        album: record.clone(),
        artists: vec![artist.clone()],
        year: Some(2020),
        description: None,
        creator: None,
        total_tracks: Some(2),
        tracks: vec![track(1), track(2)],
        stats: Default::default(),
    });
    for (open, data, item, name) in [
        (
            MusicPage::Artist(artist.clone()),
            artist_page(),
            "Copy name",
            "Synthetic Artist",
        ),
        (
            MusicPage::Album(record.clone()),
            record_page,
            "Copy title",
            "Synthetic Record",
        ),
        (
            MusicPage::Playlist(own_playlist()),
            playlist(vec![track(1), track(2)]),
            "Copy title",
            "Mine",
        ),
        // A release on the page of the whole discography.
        (
            MusicPage::ArtistDiscography(artist.clone()),
            artist_page(),
            "Copy title",
            "Synthetic Record",
        ),
    ] {
        let ctx = egui::Context::default();
        let mut app = search_test_app(&ctx);
        app.details.insert(open.data_key().unwrap(), Arc::new(data));
        app.page = open;
        let mut tick = 0;
        let mut output = egui::FullOutput::default();
        for _ in 0..3 {
            output = account_ui_frame(&ctx, &mut app, size, &mut tick, Vec::new());
        }
        // The dots are the last button of the row "Shuffle" is in.
        let row = account_ui_text_rect(&output, "Shuffle").unwrap().center();
        let dots = account_ui_shapes(&output)
            .into_iter()
            .filter_map(|shape| match shape {
                egui::Shape::Rect(rect)
                    if rect.rect.size() == egui::vec2(36.0, 36.0)
                        && rect.rect.y_range().contains(row.y) =>
                {
                    Some(rect.rect.center())
                }
                _ => None,
            })
            .max_by(|a, b| a.x.total_cmp(&b.x))
            .unwrap();
        account_ui_click(&ctx, &mut app, size, &mut tick, dots);
        account_ui_frame(&ctx, &mut app, size, &mut tick, Vec::new());
        output = account_ui_frame(&ctx, &mut app, size, &mut tick, Vec::new());
        let copy = account_ui_text_rect(&output, item)
            .unwrap_or_else(|| panic!("no {item} for {name}"))
            .center();
        output = account_ui_click(&ctx, &mut app, size, &mut tick, copy);
        assert!(
            output.platform_output.commands.iter().any(|command| {
                matches!(command, egui::OutputCommand::CopyText(text) if text == name)
            }),
            "{name}"
        );
    }
}

/// The menu of an artist's page blocks the artist, greys out the tracks on it
/// and then offers to unblock.
#[test]
fn an_artist_s_page_blocks_the_artist_and_unblocks() {
    let size = egui::vec2(1100.0, 800.0);
    let ctx = egui::Context::default();
    let mut app = search_test_app(&ctx);
    let artist = ArtistRef {
        id: "9001".into(),
        name: "Synthetic Artist".into(),
    };
    let mut song = track(1);
    song.artists = vec![artist.clone()];
    app.page = MusicPage::Artist(artist.clone());
    app.details.insert(
        app.page.data_key().unwrap(),
        Arc::new(DetailPage::Artist(crate::vk::api::ArtistPage {
            artist: artist.clone(),
            image_url: None,
            tracks: vec![song.clone()],
            popular_source: Default::default(),
            latest_releases: Vec::new(),
            discography: Vec::new(),
            releases_error: None,
            releases_pending: false,
            related: Vec::new(),
            featuring: Vec::new(),
        })),
    );
    let mut tick = 0;
    for (item, blocked) in [("Block artist", true), ("Unblock artist", false)] {
        let mut output = egui::FullOutput::default();
        for _ in 0..3 {
            output = account_ui_frame(&ctx, &mut app, size, &mut tick, Vec::new());
        }
        let row = account_ui_text_rect(&output, "Shuffle").unwrap().center();
        let dots = account_ui_shapes(&output)
            .into_iter()
            .filter_map(|shape| match shape {
                egui::Shape::Rect(rect)
                    if rect.rect.size() == egui::vec2(36.0, 36.0)
                        && rect.rect.y_range().contains(row.y) =>
                {
                    Some(rect.rect.center())
                }
                _ => None,
            })
            .max_by(|a, b| a.x.total_cmp(&b.x))
            .unwrap();
        account_ui_click(&ctx, &mut app, size, &mut tick, dots);
        account_ui_frame(&ctx, &mut app, size, &mut tick, Vec::new());
        output = account_ui_frame(&ctx, &mut app, size, &mut tick, Vec::new());
        let at = account_ui_text_rect(&output, item)
            .unwrap_or_else(|| panic!("no {item}"))
            .center();
        account_ui_click(&ctx, &mut app, size, &mut tick, at);
        assert_eq!(app.blocked_artists.contains(&artist), blocked, "{item}");
        assert_eq!(app.unplayable(&song), blocked, "{item}");
    }
}

/// A playlist of `COUNT` tracks with only its first five yet.
fn beginning() -> DetailPage {
    let DetailPage::Playlist(mut page) = playlist((1..=COUNT).map(track).collect()) else {
        unreachable!()
    };
    page.tracks.truncate(5);
    page.unfinished = true;
    DetailPage::Playlist(page)
}

/// Opens the playlist, whose first tracks have come and the rest have not.
fn opening(ctx: &egui::Context) -> (MusicApp, mpsc::SyncSender<Result<DetailPage, ApiError>>) {
    let mut app = search_test_app(ctx);
    app.demo = false;
    app.double_click_to_play = false;
    app.page = MusicPage::Playlist(own_playlist());
    let (sender, receiver) = mpsc::sync_channel(2);
    app.detail_request = Some(DetailRequest {
        owner: 42,
        key: app.page.detail_key().unwrap(),
        canceled: Arc::new(AtomicBool::new(false)),
        receiver,
    });
    sender.send(Ok(beginning())).ok().unwrap();
    app.poll_detail(ctx);
    assert!(app.detail_request.is_some() && app.list_unfinished());
    (app, sender)
}

fn whole() -> Result<DetailPage, ApiError> {
    Ok(playlist((1..=COUNT).map(track).collect()))
}

fn ids(tracks: &[Track]) -> Vec<i64> {
    tracks.iter().map(|track| track.id).collect()
}

fn says(output: &egui::FullOutput, words: &str) -> Option<egui::Rect> {
    account_ui_shapes(output)
        .into_iter()
        .find_map(|shape| match shape {
            egui::Shape::Text(text) if text.galley.text().contains(words) => {
                Some(text.visual_bounding_rect())
            }
            _ => None,
        })
}

#[test]
fn a_long_playlist_shows_its_first_tracks_while_the_rest_load() {
    let ctx = egui::Context::default();
    let (mut app, sender) = opening(&ctx);
    let mut tick = 0;
    for _ in 0..5 {
        frame(&ctx, &mut app, &mut tick, Vec::new());
    }
    let output = frame(&ctx, &mut app, &mut tick, Vec::new());
    let first = shown(&output);
    assert_eq!(first.len(), 5);
    // How many there are is known already, how long they play is not.
    assert!(says(&output, "23").is_some() && says(&output, "min").is_none());
    // A sign under them says that more is coming.
    let end = first.last().unwrap().1.bottom();
    let signs = account_ui_shapes(&output);
    let mut signs = signs
        .into_iter()
        .filter_map(crate::ui::spinner::painted_sign);
    assert!(signs.any(|sign| sign.y > end));
    // Nothing can be moved or missed in a list that is not all here.
    assert!(!app.playlist_reorderable());

    sender.send(whole()).ok().unwrap();
    app.poll_detail(&ctx);
    assert!(app.detail_request.is_none() && !app.list_unfinished());
    let output = frame(&ctx, &mut app, &mut tick, Vec::new());
    let all = shown(&output);
    assert!(all.len() > 5);
    assert_eq!(all[..5], first[..], "the rows stay where they were");
    assert!(says(&output, "min").is_some());
    assert!(crate::app::tests::loading_ring(&output).is_none());
}

#[test]
fn a_sort_and_a_search_wait_for_all_tracks() {
    let ctx = egui::Context::default();
    let (mut app, sender) = opening(&ctx);
    let mut tick = 0;
    let ring = crate::app::tests::loading_ring;
    app.set_sort(Column::Title);
    for _ in 0..60 {
        frame(&ctx, &mut app, &mut tick, Vec::new());
    }
    let output = frame(&ctx, &mut app, &mut tick, Vec::new());
    assert!(shown(&output).is_empty() && ring(&output).is_some());
    app.track_sorts.clear();
    app.filter = "no such track yet".into();
    let output = frame(&ctx, &mut app, &mut tick, Vec::new());
    assert!(says(&output, "No matching").is_none() && ring(&output).is_some());

    app.filter.clear();
    app.set_sort(Column::Title);
    sender.send(whole()).ok().unwrap();
    app.poll_detail(&ctx);
    for _ in 0..5 {
        frame(&ctx, &mut app, &mut tick, Vec::new());
    }
    let output = frame(&ctx, &mut app, &mut tick, Vec::new());
    assert_shown_in_order(&app, &output, "all of them");
}

#[test]
fn what_plays_from_the_first_tracks_goes_on_through_the_rest() {
    let playing = |app: &mut MusicApp, ctx: &egui::Context| {
        app.start_queue(ctx, app.view_tracks().to_vec());
        assert_eq!(app.playing.as_ref().map(|track| track.id), Some(1));
        assert_eq!(ids(app.play_queue.as_deref().unwrap()), [1, 2, 3, 4, 5]);
    };
    let all: Vec<i64> = (1..=COUNT).collect();
    let ctx = egui::Context::default();
    // On the page, after it was left, and back on it before they came.
    for (leave, back) in [(false, false), (true, false), (true, true)] {
        let (mut app, sender) = opening(&ctx);
        playing(&mut app, &ctx);
        if leave {
            app.navigate_music(&ctx, MusicPage::Recent);
            assert!(app.detail_request.is_none() && app.detail_behind.is_some());
        }
        if back {
            app.navigate_music(&ctx, MusicPage::Playlist(own_playlist()));
            assert!(app.detail_request.is_some() && app.detail_behind.is_none());
        }
        sender.send(whole()).ok().unwrap();
        app.poll_detail(&ctx);
        assert_eq!(ids(app.play_queue.as_deref().unwrap()), all);
        assert_eq!(app.play_order.next((42, 5), false), Some((42, 6)));
        assert!(app.detail_behind.is_none() && !app.queue_unfinished);
        let key = MusicPage::Playlist(own_playlist()).detail_key().unwrap();
        assert_eq!(ids(app.details[&key].tracks()), all);
    }

    // A list nothing plays from is let go, and a queue from elsewhere stays.
    let (mut app, _sender) = opening(&ctx);
    app.navigate_music(&ctx, MusicPage::Recent);
    assert!(app.detail_request.is_none() && app.detail_behind.is_none());
    let (mut app, sender) = opening(&ctx);
    app.start_queue_from(&ctx, vec![track(9)], "recent".into());
    sender.send(whole()).ok().unwrap();
    app.poll_detail(&ctx);
    assert_eq!(ids(app.play_queue.as_deref().unwrap()), [9]);
}

#[test]
fn shuffle_waits_for_all_tracks_even_after_the_page_is_left() {
    let ctx = egui::Context::default();
    let mut tick = 0;
    for leave in [false, true] {
        let (mut app, sender) = opening(&ctx);
        frame(&ctx, &mut app, &mut tick, Vec::new());
        let output = frame(&ctx, &mut app, &mut tick, Vec::new());
        let button = says(&output, "Shuffle").unwrap().center();
        click(&ctx, &mut app, &mut tick, button);
        assert!(app.playing.is_none() && app.playlist_controls.loading_play());
        if leave {
            app.navigate_music(&ctx, MusicPage::Recent);
        }
        sender.send(whole()).ok().unwrap();
        app.poll_detail(&ctx);
        assert!(app.playing.is_some() && app.play_order.shuffle());
        assert!(!app.playlist_controls.loading_play());
        assert_eq!(app.play_queue.as_ref().unwrap().len(), COUNT as usize);
    }
    // Something else was played meanwhile: that is what goes on.
    let (mut app, sender) = opening(&ctx);
    app.playlist_controls.shuffle_waits = Some(app.page.clone());
    app.start_queue_from(&ctx, vec![track(9)], "recent".into());
    sender.send(whole()).ok().unwrap();
    app.poll_detail(&ctx);
    assert_eq!(app.playing.as_ref().map(|track| track.id), Some(9));
}

#[test]
fn a_list_cut_short_by_an_error_keeps_its_first_tracks_and_says_so() {
    let ctx = egui::Context::default();
    let (mut app, sender) = opening(&ctx);
    app.playlist_controls.shuffle_waits = Some(app.page.clone());
    sender.send(Err(ApiError::Rejected)).ok().unwrap();
    app.poll_detail(&ctx);
    assert!(app.page == MusicPage::Playlist(own_playlist()));
    assert!(app.detail_error.is_some() && !app.playlist_controls.loading_play());
    let mut tick = 0;
    for _ in 0..5 {
        frame(&ctx, &mut app, &mut tick, Vec::new());
    }
    let output = frame(&ctx, &mut app, &mut tick, Vec::new());
    assert_eq!(shown(&output).len(), 5);
    assert!(says(&output, "Loading").is_none());
}
