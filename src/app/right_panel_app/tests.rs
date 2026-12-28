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

/// The right edge of the page: where its background ends.
fn page_right(output: &egui::FullOutput) -> f32 {
    account_ui_shapes(output)
        .into_iter()
        .filter_map(|shape| match shape {
            egui::Shape::Rect(rect)
                if rect.fill == theme::background()
                    && rect.rect.top() > 20.0
                    && rect.rect.height() > SIZE.y * 0.5 =>
            {
                Some(rect.rect.right())
            }
            _ => None,
        })
        .fold(f32::NEG_INFINITY, f32::max)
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
    assert!(output_text("Loading lyrics…"));
    assert!(!output_text("Play a track to see its lyrics."));
}
