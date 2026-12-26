//! The "Add tracks" window: what it lists, what a plus sends, and closing.
use super::*;
use crate::app::tests::{page, search_test_app};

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
                egui::vec2(1040.0, 720.0),
            )),
            time: Some(f64::from(*tick) * 0.1),
            events,
            ..Default::default()
        },
        |ui| app.add_tracks_window(ui.ctx()),
    );
    output.textures_delta.clear();
    output
}

fn text(output: &egui::FullOutput, label: &str) -> Option<egui::Rect> {
    fn find(shape: &egui::Shape, label: &str) -> Option<egui::Rect> {
        match shape {
            egui::Shape::Text(text) if text.galley.text() == label => {
                Some(text.visual_bounding_rect())
            }
            egui::Shape::Vec(shapes) => shapes.iter().find_map(|shape| find(shape, label)),
            _ => None,
        }
    }
    output
        .shapes
        .iter()
        .find_map(|shape| find(&shape.shape, label))
}

#[test]
fn a_plus_adds_one_track_at_a_time_and_tracks_already_there_are_marked() {
    let ctx = egui::Context::default();
    let mut app = search_test_app(&ctx);
    app.demo = false;
    let mut tracks = page(3, &[61, 62, 63]).items;
    for (track, title) in tracks
        .iter_mut()
        .zip(["Alpha song", "Beta song", "Gamma tune"])
    {
        track.title = title.into();
    }
    app.library.tracks = tracks.clone();
    let playlist = AlbumRef {
        id: 14,
        owner_id: 42,
        title: "Own playlist".into(),
        access_key: None,
        cover_url: None,
    };
    let present = HashSet::from([tracks[0].key()]);
    let (dialog, work, reply) = playlist_add_app::AddTracks::new(playlist, present);
    app.add_tracks = Some(dialog);
    let mut tick = 0;
    frame(&ctx, &mut app, &mut tick, Vec::new());
    let output = frame(&ctx, &mut app, &mut tick, Vec::new());
    for title in ["Alpha song", "Beta song", "Gamma tune"] {
        assert!(text(&output, title).is_some(), "{title}");
    }
    // The plus sits right of the duration on the track's own row.
    let beta = text(&output, "Beta song").unwrap();
    let duration = output
        .shapes
        .iter()
        .find_map(|shape| match &shape.shape {
            egui::Shape::Text(text)
                if text.galley.text() == tracks[1].duration_label()
                    && (text.visual_bounding_rect().center().y - beta.center().y).abs() < 16.0 =>
            {
                Some(text.visual_bounding_rect())
            }
            _ => None,
        })
        .unwrap();
    // Title and artists sit in the middle of the row, like its time.
    let artist = output
        .shapes
        .iter()
        .find_map(|shape| match &shape.shape {
            egui::Shape::Text(text)
                if text.galley.text() == tracks[1].artist
                    && text.visual_bounding_rect().top() > beta.top() =>
            {
                Some(text.visual_bounding_rect())
            }
            _ => None,
        })
        .unwrap();
    let middle = (beta.top() + artist.bottom()) * 0.5;
    assert!(
        (middle - duration.center().y).abs() < 1.0,
        "text centred: {middle} vs {}",
        duration.center().y
    );
    let plus = egui::pos2(duration.right() + 10.0 + 11.0, duration.center().y);
    for pressed in [true, false] {
        frame(
            &ctx,
            &mut app,
            &mut tick,
            vec![
                egui::Event::PointerMoved(plus),
                egui::Event::PointerButton {
                    pos: plus,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
        );
    }
    assert_eq!(work.try_recv().unwrap().key(), tracks[1].key());
    assert!(work.try_recv().is_err(), "one press, one addition");
    // A track the playlist has is never sent.
    playlist_add_app::AddTracks::send_for_test(app.add_tracks.as_mut().unwrap(), &tracks[0]);
    assert!(work.try_recv().is_err());

    // VK's answer marks it added.
    reply.send((tracks[1].key(), Ok((7, 1)))).unwrap();
    frame(&ctx, &mut app, &mut tick, Vec::new());
    assert_eq!(app.add_tracks.as_ref().unwrap().added_count(), 1);

    // A query keeps only matching tracks of My music.
    app.add_tracks.as_mut().unwrap().set_query("gamma");
    let output = frame(&ctx, &mut app, &mut tick, Vec::new());
    assert!(text(&output, "Gamma tune").is_some());
    assert!(text(&output, "Alpha song").is_none());
    assert!(text(&output, "VK search").is_some());

    // A click on a row plays it, in My music's matches.
    app.double_click_to_play = false;
    let output = frame(&ctx, &mut app, &mut tick, Vec::new());
    let gamma = text(&output, "Gamma tune").unwrap().center();
    for pressed in [true, false] {
        frame(
            &ctx,
            &mut app,
            &mut tick,
            vec![
                egui::Event::PointerMoved(gamma),
                egui::Event::PointerButton {
                    pos: gamma,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
        );
    }
    assert_eq!(app.playing.as_ref().map(Track::key), Some(tracks[2].key()));
    assert_eq!(
        app.play_queue.as_ref().map(|queue| queue.len()),
        Some(1),
        "the matches it was clicked in"
    );
    assert!(work.try_recv().is_err(), "playing adds nothing");

    // Escape closes it and says how many were added.
    frame(
        &ctx,
        &mut app,
        &mut tick,
        vec![egui::Event::Key {
            key: egui::Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }],
    );
    frame(&ctx, &mut app, &mut tick, Vec::new());
    assert!(app.add_tracks.is_none());
    assert_eq!(app.track_menu_notice.as_ref().unwrap().0, "Tracks added: 1");
}

#[test]
fn headings_keep_even_gaps_and_a_hovered_cover_offers_play() {
    let ctx = egui::Context::default();
    let mut app = search_test_app(&ctx);
    app.demo = false;
    let mut tracks = page(2, &[61, 62]).items;
    for (track, title) in tracks.iter_mut().zip(["Alpha song", "Beta song"]) {
        track.title = title.into();
    }
    app.library.tracks = tracks.clone();
    let playlist = AlbumRef {
        id: 14,
        owner_id: 42,
        title: "Own playlist".into(),
        access_key: None,
        cover_url: None,
    };
    let (mut dialog, _work, _reply) = playlist_add_app::AddTracks::new(playlist, HashSet::new());
    dialog.set_query("song");
    app.add_tracks = Some(dialog);
    let mut tick = 0;
    // The window settles its size and place over the first frames.
    for _ in 0..4 {
        frame(&ctx, &mut app, &mut tick, Vec::new());
    }
    let output = frame(&ctx, &mut app, &mut tick, Vec::new());
    let shapes: Vec<egui::Shape> = output
        .shapes
        .iter()
        .map(|clipped| clipped.shape.clone())
        .collect();
    let rects = |size: egui::Vec2| -> Vec<egui::Rect> {
        let mut found: Vec<egui::Rect> = shapes
            .iter()
            .filter_map(|shape| match shape {
                egui::Shape::Rect(rect) if (rect.rect.size() - size).length() < 0.5 => {
                    Some(rect.rect)
                }
                _ => None,
            })
            .collect();
        found.sort_by(|a, b| a.top().total_cmp(&b.top()));
        found
    };
    let covers = rects(egui::vec2(36.0, 36.0));
    assert_eq!(covers.len(), 2);
    // A row's highlight is centred on its cover, 48 points tall.
    let highlight = |cover: egui::Rect| (cover.top() - 6.0, cover.bottom() + 6.0);
    let my_music = text(&output, "My music").unwrap();
    let field_bottom = shapes
        .iter()
        .filter_map(|shape| match shape {
            egui::Shape::Rect(rect)
                if rect.rect.height() >= 30.0
                    && rect.rect.bottom() <= my_music.top()
                    && rect.rect.width() > 300.0 =>
            {
                Some(rect.rect.bottom())
            }
            _ => None,
        })
        .fold(f32::MIN, f32::max);
    let galley = |label: &str| {
        shapes
            .iter()
            .find_map(|shape| match shape {
                egui::Shape::Text(text) if text.galley.text() == label => {
                    Some(egui::Rect::from_min_size(text.pos, text.galley.size()))
                }
                _ => None,
            })
            .unwrap()
    };
    let (my_music, vk) = (galley("My music"), galley("VK search"));
    let gaps = [
        my_music.top() - field_bottom,
        highlight(covers[0]).0 - my_music.bottom(),
        vk.top() - highlight(covers[1]).1,
    ];
    for gap in gaps {
        assert!((gap - gaps[0]).abs() < 1.0, "uneven gaps {gaps:?}");
    }
    // The list, and so its scrollbar, starts where it always did: 18 points
    // under the field.
    assert!((gaps[0] - 18.0).abs() < 1.0, "{gaps:?}");

    // Hovering a row dims its cover under a white play sign, as on Home's
    // recent tracks: no round button, no outline.
    let row = text(&output, "Beta song").unwrap().center();
    frame(
        &ctx,
        &mut app,
        &mut tick,
        vec![egui::Event::PointerMoved(row)],
    );
    let output = frame(&ctx, &mut app, &mut tick, Vec::new());
    assert!(output.shapes.iter().any(|shape| matches!(&shape.shape,
        egui::Shape::Rect(rect) if rect.fill == egui::Color32::from_black_alpha(165)
            && (rect.rect.center() - covers[1].center()).length() < 1.0)));
    assert!(!output.shapes.iter().any(|shape| matches!(&shape.shape,
        egui::Shape::Circle(circle) if (circle.center - covers[1].center()).length() < 1.0)));
}

fn dialog_for(found: Vec<Track>) -> (AddTracks, mpsc::Receiver<Track>, mpsc::Sender<Reply>) {
    let (mut dialog, work, reply) = AddTracks::new(
        AlbumRef {
            id: 14,
            owner_id: 42,
            title: "Own playlist".into(),
            access_key: None,
            cover_url: None,
        },
        HashSet::new(),
    );
    dialog.found = found;
    (dialog, work, reply)
}

#[test]
fn the_window_lists_what_copying_every_track_listed() {
    #[derive(Debug, PartialEq)]
    enum Line {
        Heading(String),
        Note(String),
        Track((i64, i64), String, bool),
    }
    /// The list as every frame once made it, with copies of the tracks.
    fn copied(app: &MusicApp, dialog: &AddTracks, query: &str) -> Vec<Line> {
        let mut lines = vec![Line::Heading("My music".into())];
        let mine: Vec<Track> = if query.is_empty() {
            app.library.tracks.clone()
        } else {
            app.library
                .tracks
                .iter()
                .filter(|track| {
                    track.title.to_lowercase().contains(query)
                        || track.artist.to_lowercase().contains(query)
                })
                .take(LIBRARY_MATCHES)
                .cloned()
                .collect()
        };
        if mine.is_empty() {
            lines.push(Line::Note("Nothing found.".into()));
        }
        lines.extend(
            mine.into_iter()
                .map(|track| Line::Track(track.key(), track.title, false)),
        );
        if !query.is_empty() {
            lines.push(Line::Heading("VK search".into()));
            if let Some(error) = &dialog.search_error {
                lines.push(Line::Note(error.localized(Language::English)));
            } else if dialog.search_due.is_some() {
                lines.push(Line::Note("Searching…".into()));
            } else if dialog.found.is_empty() {
                lines.push(Line::Note("Nothing found.".into()));
            }
            lines.extend(
                dialog
                    .found
                    .iter()
                    .map(|track| Line::Track(track.key(), track.title.clone(), true)),
            );
        }
        lines
    }
    let ctx = egui::Context::default();
    let mut app = search_test_app(&ctx);
    let mut tracks = page(120, &(1..=120).collect::<Vec<_>>()).items;
    for (index, track) in tracks.iter_mut().enumerate() {
        track.title = format!("Song {index}");
        track.artist = if index % 7 == 0 { "Band" } else { "Choir" }.into();
    }
    let found = page(3, &[501, 502, 503]).items;
    for library in [Vec::new(), tracks] {
        app.library.tracks = library;
        for found in [Vec::new(), found.clone()] {
            let (mut dialog, _work, _reply) = dialog_for(found);
            for state in 0..3 {
                dialog.search_error = (state == 1).then_some(ApiError::Network);
                dialog.search_due = (state == 2).then(Instant::now);
                for query in ["", "song", "band", "song 11", "missing"] {
                    let listed: Vec<_> = app
                        .add_tracks_entries(&dialog, query)
                        .into_iter()
                        .map(|entry| match entry {
                            Entry::Heading(text) => Line::Heading(text.into()),
                            Entry::Note(text) => Line::Note(text),
                            Entry::Track(place) => {
                                let track = app.add_tracks_track(&dialog.found, place).unwrap();
                                let from_vk = matches!(place, Place::Found(_));
                                Line::Track(track.key(), track.title.clone(), from_vk)
                            }
                        })
                        .collect();
                    assert_eq!(listed, copied(&app, &dialog, query), "{query}, {state}");
                }
            }
        }
    }
}

#[test]
fn rows_far_down_my_music_and_in_the_search_play_and_add_their_own_track() {
    let ctx = egui::Context::default();
    let mut app = search_test_app(&ctx);
    app.demo = false;
    app.double_click_to_play = false;
    let mut tracks = page(400, &(1..=400).collect::<Vec<_>>()).items;
    for (index, track) in tracks.iter_mut().enumerate() {
        track.title = format!("Song {index}");
    }
    app.library.tracks = tracks.clone();
    let mut found = page(2, &[501, 502]).items;
    for (track, title) in found.iter_mut().zip(["Found 0", "Found 1"]) {
        track.title = title.into();
    }
    let (dialog, work, _reply) = dialog_for(found.clone());
    app.add_tracks = Some(dialog);
    let mut tick = 0;
    let rows = |output: &egui::FullOutput, prefix: &str| {
        let mut rows: Vec<_> = output
            .shapes
            .iter()
            .filter_map(|shape| match &shape.shape {
                egui::Shape::Text(text) => {
                    let index = text.galley.text().strip_prefix(prefix)?.parse().ok()?;
                    Some((index, text.visual_bounding_rect().center()))
                }
                _ => None,
            })
            .collect::<Vec<(usize, egui::Pos2)>>();
        rows.sort_by(|a, b| a.1.y.total_cmp(&b.1.y));
        rows
    };
    let click = |app: &mut MusicApp, tick: &mut u32, pos: egui::Pos2| {
        for pressed in [true, false] {
            frame(
                &ctx,
                app,
                tick,
                vec![
                    egui::Event::PointerMoved(pos),
                    egui::Event::PointerButton {
                        pos,
                        button: egui::PointerButton::Primary,
                        pressed,
                        modifiers: egui::Modifiers::NONE,
                    },
                ],
            );
        }
    };
    for _ in 0..3 {
        frame(&ctx, &mut app, &mut tick, Vec::new());
    }
    frame(
        &ctx,
        &mut app,
        &mut tick,
        vec![
            egui::Event::PointerMoved(egui::pos2(520.0, 400.0)),
            egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: egui::vec2(0.0, -9000.0),
                phase: egui::TouchPhase::Move,
                modifiers: egui::Modifiers::NONE,
            },
        ],
    );
    for _ in 0..30 {
        frame(&ctx, &mut app, &mut tick, Vec::new());
    }
    let output = frame(&ctx, &mut app, &mut tick, Vec::new());
    let songs = rows(&output, "Song ");
    assert!(
        songs.len() > 3 && songs[0].0 > 50,
        "not scrolled: {songs:?}"
    );
    assert!(
        songs
            .windows(2)
            .all(|pair| pair[1].0 == pair[0].0 + 1 && pair[1].1.y - pair[0].1.y > 57.0),
        "{songs:?}"
    );
    let (index, place) = songs[2];
    click(&mut app, &mut tick, place);
    assert_eq!(
        app.playing.as_ref().map(Track::key),
        Some(tracks[index].key())
    );
    assert!(app.play_queue.is_none(), "My music itself plays on");
    let (index, place) = songs[3];
    let output = frame(&ctx, &mut app, &mut tick, Vec::new());
    let duration = output
        .shapes
        .iter()
        .find_map(|shape| match &shape.shape {
            egui::Shape::Text(text)
                if text.galley.text() == tracks[index].duration_label()
                    && (text.visual_bounding_rect().center().y - place.y).abs() < 16.0 =>
            {
                Some(text.visual_bounding_rect())
            }
            _ => None,
        })
        .unwrap();
    let plus = egui::pos2(duration.right() + 21.0, duration.center().y);
    click(&mut app, &mut tick, plus);
    assert_eq!(work.try_recv().unwrap().key(), tracks[index].key());
    assert!(work.try_recv().is_err());

    // VK's results under a query: theirs is the list that plays.
    let dialog = app.add_tracks.as_mut().unwrap();
    dialog.query = "found".into();
    dialog.searched = "found".into();
    for _ in 0..30 {
        frame(&ctx, &mut app, &mut tick, Vec::new());
    }
    let output = frame(&ctx, &mut app, &mut tick, Vec::new());
    assert!(text(&output, "Nothing found.").is_some());
    let listed = rows(&output, "Found ");
    assert_eq!(listed.len(), 2);
    click(&mut app, &mut tick, listed[1].1);
    assert_eq!(app.playing.as_ref().map(Track::key), Some(found[1].key()));
    let queue: Vec<_> = app.play_queue.iter().flatten().map(Track::key).collect();
    assert_eq!(queue, found.iter().map(Track::key).collect::<Vec<_>>());
    assert_eq!(app.queue_origin.as_deref(), Some("search:found"));
}

/// The worker waits for the next track to add: leaving with the window open
/// must let it go, or the exit waits for it for ever.
#[test]
fn the_application_exits_with_the_window_still_open() {
    let ctx = egui::Context::default();
    let mut app = search_test_app(&ctx);
    let (dialog, work, reply) = dialog_for(Vec::new());
    let (ended, end) = mpsc::channel();
    app.workers.push(
        thread::Builder::new()
            .name("vk-playlist-add-many".into())
            .spawn(move || {
                let _reply = reply;
                let closed = work.recv_timeout(Duration::from_secs(20));
                let _ = ended.send(matches!(closed, Err(mpsc::RecvTimeoutError::Disconnected)));
            })
            .unwrap(),
    );
    app.add_tracks = Some(dialog);
    drop(app);
    assert!(end.recv().unwrap(), "exit waited for the window's worker");
}
