use super::*;
use crate::app::tests::{
    account_ui_click, account_ui_frame, account_ui_shapes, account_ui_text_rect, page,
    search_test_app,
};
use crate::platform::system_media::Command;

fn prepared(ctx: &egui::Context) -> MusicApp {
    let mut app = search_test_app(ctx);
    app.demo = false;
    app.library.tracks = page(3, &[1, 2, 3]).items;
    app.library.exhausted = true;
    app.play_queue = Some(app.library.tracks.clone());
    app.queue_origin = Some("playlist:42_9".into());
    app.playing = Some(app.library.tracks[0].clone());
    app.selected = app.playing.as_ref().map(Track::key);
    app.resume_position = Some(12.0);
    app.synchronize_order();
    app
}

fn external() -> Track {
    let mut track = page(1, &[7]).items.remove(0);
    track.owner_id = 99;
    track.title = "Queued entry".into();
    track.artist = "Queue artist".into();
    track
}

#[test]
fn add_to_queue_goes_after_the_source_and_play_next_before_it() {
    let ctx = egui::Context::default();
    let mut app = prepared(&ctx);
    let source: Vec<_> = app.library.tracks.iter().map(Track::key).collect();
    let mut at_end = external();
    at_end.id = 70;
    let mut next = external();
    next.id = 71;
    app.handle_track_menu_action(&ctx, &at_end, track_menu::Action::AddToQueue);
    assert_eq!(
        app.track_menu_notice.as_ref().unwrap().0,
        "Added to the end of the queue"
    );
    app.handle_track_menu_action(&ctx, &next, track_menu::Action::PlayNext);
    assert_eq!(app.track_menu_notice.as_ref().unwrap().0, "Playing next");
    assert_eq!(app.play_order.queued().len(), 1);
    assert_eq!(app.play_order.tail().len(), 1);
    let upcoming = app
        .play_order
        .upcoming(Some(source[0]), app.allow_queue_wrap());
    assert_eq!(upcoming.first().map(|entry| entry.key), Some(next.key()));
    assert_eq!(
        upcoming.last().map(|entry| (entry.key, entry.at_end)),
        Some((at_end.key(), true))
    );
    // Media Next walks: the track to play next, the source, then the end.
    let mut played = vec![app.playing.as_ref().unwrap().key()];
    for _ in 0..source.len() + 1 {
        app.handle_system_media_command(&ctx, Command::Next);
        played.push(app.playing.as_ref().unwrap().key());
    }
    assert_eq!(played[1], next.key());
    assert_eq!(&played[2..played.len() - 1], &source[1..]);
    assert_eq!(played.last(), Some(&at_end.key()));
}

#[test]
fn queue_actions_and_media_navigation_work_without_ui_frames_or_changing_the_source() {
    let ctx = egui::Context::default();
    let mut app = prepared(&ctx);
    let source = app.library.tracks[0].key();
    let next_source = app.library.tracks[1].key();
    let queued = external();
    let key = queued.key();
    for _ in 0..2 {
        app.handle_track_menu_action(&ctx, &queued, track_menu::Action::PlayNext);
    }
    assert_eq!(app.playing.as_ref().unwrap().key(), source);
    assert_eq!(app.play_order.queued().len(), 2);
    for expected in [key, key, next_source] {
        app.handle_system_media_command(&ctx, Command::Next);
        assert_eq!(app.playing.as_ref().unwrap().key(), expected);
        assert_eq!(app.resume_position, Some(0.0));
        assert_eq!(app.playback_snapshot().state, PlaybackState::Loading);
        assert_eq!(app.queue_origin.as_deref(), Some("playlist:42_9"));
    }
    app.handle_system_media_command(&ctx, Command::Previous);
    assert_eq!(app.playing.as_ref().unwrap().key(), key);
    app.handle_system_media_command(&ctx, Command::Next);
    assert_eq!(app.playing.as_ref().unwrap().key(), next_source);
    app.stop_playback();
    assert!(app.play_order.queued().is_empty() && app.queued_tracks.is_empty());
    app.selected = None;
    app.add_to_queue(&ctx, external(), false);
    app.handle_system_media_command(&ctx, Command::Next);
    assert_eq!(app.playing.as_ref().unwrap().key(), key);
    assert!(app.play_order.queued().is_empty());
    assert_eq!(app.player.decoder_starts(), 0);
}

#[test]
fn next_and_previous_leave_repeat_one_for_the_whole_list() {
    let ctx = egui::Context::default();
    let prepare = |current: usize| {
        let mut app = prepared(&ctx);
        app.playing = Some(app.library.tracks[current].clone());
        app.selected = app.playing.as_ref().map(Track::key);
        app.synchronize_order();
        app.play_order.set_repeat(RepeatMode::One);
        // Past the third second Previous goes back to the track's start.
        app.resume_position = Some(0.0);
        app
    };
    let current = |app: &MusicApp| app.playing.as_ref().unwrap().key();
    let source: Vec<_> = prepare(0).library.tracks.iter().map(Track::key).collect();
    let last = source.len() - 1;
    // The player's buttons and the system's, both ways round the ends.
    for system in [false, true] {
        for (from, next, to) in [
            (0, true, 1),
            (1, false, 0),
            (last, true, 0),
            (0, false, last),
        ] {
            let mut app = prepare(from);
            assert!(app.next_available());
            match (system, next) {
                (true, true) => app.handle_system_media_command(&ctx, Command::Next),
                (true, false) => app.handle_system_media_command(&ctx, Command::Previous),
                (false, true) => app.next_track(&ctx),
                (false, false) => app.previous_track(&ctx),
            }
            assert_eq!(current(&app), source[to], "from {from}, next {next}");
            assert_eq!(app.play_order.repeat(), RepeatMode::All);
        }
    }
    // The track's own end still plays it again.
    let mut app = prepare(1);
    app.advance_track(&ctx, true);
    assert_eq!(current(&app), source[1]);
    assert_eq!(app.play_order.repeat(), RepeatMode::One);
    app.handle_system_media_command(&ctx, Command::SeekBy(10_000.0));
    assert_eq!(current(&app), source[1]);
    assert_eq!(app.play_order.repeat(), RepeatMode::One);
    app.resume_position = Some(42.0);
    app.handle_system_media_command(&ctx, Command::Previous);
    assert_eq!(current(&app), source[1]);
    assert_eq!(app.play_order.repeat(), RepeatMode::One);
    // With nowhere to go back to, nothing changes.
    let mut app = prepare(0);
    app.play_order.set_shuffle(true, &source, Some(source[0]));
    app.previous_track(&ctx);
    assert_eq!(current(&app), source[0]);
    assert_eq!(app.play_order.repeat(), RepeatMode::One);
}

#[test]
fn natural_end_uses_the_manual_queue_and_a_restricted_queued_track_is_skipped() {
    let ctx = egui::Context::default();
    let mut app = prepared(&ctx);
    let queued = external();
    let key = queued.key();
    app.add_to_queue(&ctx, queued.clone(), false);
    app.add_to_queue(&ctx, queued, false);
    app.advance_track(&ctx, true);
    assert_eq!(app.playing.as_ref().unwrap().key(), key);
    assert_eq!(app.play_order.queued().len(), 1);
    app.reject_unavailable_track(&ctx, key, true);
    assert_eq!(
        app.playing.as_ref().unwrap().key(),
        app.library.tracks[1].key()
    );
    assert!(app.play_order.queued().is_empty());
    assert_eq!(app.adjacent_track(false), Some(app.library.tracks[0].key()));
    assert_eq!(app.queue_origin.as_deref(), Some("playlist:42_9"));
}

#[test]
fn known_restrictions_in_a_long_manual_queue_skip_without_exhausting_network_recovery() {
    let ctx = egui::Context::default();
    let mut app = prepared(&ctx);
    for index in 0..40 {
        let mut track = external();
        track.id += index;
        app.add_to_queue(&ctx, track, false);
    }
    for track in app.queued_tracks.values_mut() {
        track.unavailable = Some(true);
    }
    app.advance_track(&ctx, true);
    assert_eq!(
        app.playing.as_ref().unwrap().key(),
        app.library.tracks[1].key()
    );
    assert!(app.play_order.queued().is_empty());
    assert!(!app.unavailable_playback.halted());
    assert_eq!(app.player.decoder_starts(), 0);
}

#[test]
fn queued_track_can_start_without_a_current_track_and_selecting_a_row_skips_without_spawning_each_track()
 {
    let ctx = egui::Context::default();
    let mut app = prepared(&ctx);
    app.stop_playback();
    app.selected = None;
    app.add_to_queue(&ctx, external(), false);
    app.toggle_playback(&ctx);
    assert_eq!(app.playing.as_ref().unwrap().key(), external().key());
    assert!(app.play_order.queued().is_empty());
    let mut later = external();
    later.id = 8;
    app.add_to_queue(&ctx, later.clone(), false);
    let mut last = later.clone();
    last.id = 9;
    app.add_to_queue(&ctx, last.clone(), false);
    app.play_queue_position(&ctx, 1);
    assert_eq!(app.playing.as_ref().unwrap().key(), last.key());
    assert!(app.play_order.queued().is_empty());
    assert_eq!(app.adjacent_track(false), Some(external().key()));
}

#[test]
fn drawer_is_on_the_right_above_the_player_and_large_queues_only_render_visible_rows() {
    for language in [Language::Russian, Language::English] {
        for size in [egui::vec2(800.0, 540.0), egui::vec2(1280.0, 800.0)] {
            let ctx = egui::Context::default();
            let mut app = prepared(&ctx);
            app.language = language;
            app.page = MusicPage::Library;
            for index in 0..2000 {
                let mut track = external();
                track.id = index + 10;
                track.title = format!("Queued entry {index}");
                app.play_order.enqueue(track.key());
                app.queued_tracks.insert(track.key(), track);
            }
            app.queue_ui.open = true;
            let mut frame = 0;
            let mut output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
            for _ in 0..5 {
                output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
            }
            let title = account_ui_text_rect(&output, language.text("Очередь", "Queue")).unwrap();
            assert!(title.left() > size.x * 0.5 && title.right() < size.x - 8.0);
            assert!(title.top() < 150.0);
            let manual: Vec<_> = account_ui_shapes(&output)
                .into_iter()
                .filter_map(|shape| match shape {
                    egui::Shape::Text(text) if text.galley.text().starts_with("Queued entry") => {
                        Some(text.visual_bounding_rect())
                    }
                    _ => None,
                })
                .collect();
            assert!(!manual.is_empty() && manual.len() < 18);
            for rect in &manual {
                assert!(rect.left() >= title.left() - 1.0);
                assert!(rect.right() < size.x - 8.0);
                assert!(rect.bottom() < size.y - 95.0);
            }
            let stamp = app.queue_ui.stamp;
            let remaining = app.play_order.queued().len();
            account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
            assert_eq!(app.queue_ui.stamp, stamp);
            assert_eq!(app.play_order.queued().len(), remaining);
            app.queue_ui.open = false;
            for _ in 0..6 {
                output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
            }
            assert!(account_ui_text_rect(&output, language.text("Очередь", "Queue")).is_none());
        }
    }
}

#[test]
fn the_button_left_of_volume_toggles_the_right_drawer_and_clear_only_removes_manual_entries() {
    for compact in [false, true] {
        let ctx = egui::Context::default();
        let mut app = prepared(&ctx);
        app.page = MusicPage::Library;
        app.compact_seek_bar = compact;
        let track = external();
        app.play_order.enqueue(track.key());
        app.queued_tracks.insert(track.key(), track);
        let size = egui::vec2(800.0, 540.0);
        let mut frame = 0;
        for _ in 0..3 {
            account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
        }
        let button = egui::pos2(size.x - if compact { 136.0 } else { 165.0 }, size.y - 50.0);
        account_ui_click(&ctx, &mut app, size, &mut frame, button);
        assert!(app.queue_ui.open);
        let mut output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
        for _ in 0..4 {
            output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
        }
        let heading = account_ui_text_rect(&output, "Queue").unwrap();
        assert!(heading.left() > 400.0 && heading.top() < 150.0);
        let clear = account_ui_text_rect(&output, "Clear added")
            .unwrap()
            .center();
        account_ui_click(&ctx, &mut app, size, &mut frame, clear);
        assert!(app.play_order.queued().is_empty());
        assert_eq!(app.play_queue.as_ref().unwrap().len(), 3);
        assert_eq!(
            app.playing.as_ref().unwrap().key(),
            app.library.tracks[0].key()
        );
        account_ui_click(&ctx, &mut app, size, &mut frame, button);
        assert!(!app.queue_ui.open);
    }
}

fn drag_panel_edge(
    ctx: &egui::Context,
    app: &mut MusicApp,
    size: egui::Vec2,
    frame: &mut u32,
    from: egui::Pos2,
    to: egui::Pos2,
) {
    let button = |pos, pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    account_ui_frame(ctx, app, size, frame, vec![egui::Event::PointerMoved(from)]);
    account_ui_frame(ctx, app, size, frame, vec![button(from, true)]);
    for step in 1..=4 {
        let at = from.lerp(to, step as f32 / 4.0);
        account_ui_frame(ctx, app, size, frame, vec![egui::Event::PointerMoved(at)]);
    }
    account_ui_frame(ctx, app, size, frame, vec![button(to, false)]);
    // The left sidebar takes a while to fold or unfold.
    for _ in 0..6 {
        account_ui_frame(ctx, app, size, frame, Vec::new());
    }
}

#[test]
fn navigation_and_queue_panels_resize_by_dragging_their_edges_and_stay_open() {
    let drag = drag_panel_edge;
    fn queue_left(output: &egui::FullOutput) -> f32 {
        account_ui_text_rect(output, "Queue").unwrap().left()
    }
    let ctx = egui::Context::default();
    let mut app = prepared(&ctx);
    app.language = Language::English;
    app.page = MusicPage::Library;
    app.queue_ui.open = true;
    let size = egui::vec2(1280.0, 800.0);
    let mut frame = 0;
    let mut output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
    for _ in 0..5 {
        output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
    }
    assert_eq!(app.panel_widths(), crate::app::DEFAULT_PANEL_WIDTHS);
    let before = queue_left(&output);

    let edge = size.x - crate::app::DEFAULT_PANEL_WIDTHS[1];
    drag(
        &ctx,
        &mut app,
        size,
        &mut frame,
        egui::pos2(edge, 400.0),
        egui::pos2(edge - 100.0, 400.0),
    );
    output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
    assert!(
        (app.panel_widths()[1] - 440.0).abs() < 2.0,
        "{:?}",
        app.panel_widths()
    );
    assert!((queue_left(&output) - (before - 100.0)).abs() < 2.0);

    // Dragging past the minimum width only narrows the panel; it stays open.
    let edge = size.x - app.panel_widths()[1];
    drag(
        &ctx,
        &mut app,
        size,
        &mut frame,
        egui::pos2(edge, 400.0),
        egui::pos2(size.x - 20.0, 400.0),
    );
    output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
    assert!(app.queue_ui.open);
    assert_eq!(app.panel_widths()[1], crate::app::RIGHT_PANEL_WIDTHS.0);
    assert!(account_ui_text_rect(&output, "Queue").is_some());

    let edge = crate::app::DEFAULT_PANEL_WIDTHS[0];
    drag(
        &ctx,
        &mut app,
        size,
        &mut frame,
        egui::pos2(edge, 400.0),
        egui::pos2(edge + 80.0, 400.0),
    );
    output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
    assert!(
        (app.panel_widths()[0] - 332.0).abs() < 2.0,
        "{:?}",
        app.panel_widths()
    );
    let header = account_ui_shapes(&output)
        .into_iter()
        .find_map(|shape| match shape {
            egui::Shape::Rect(rect)
                if rect.fill == theme::background()
                    && rect.rect.top() == 0.0
                    && rect.rect.width() > 300.0 =>
            {
                Some(rect.rect)
            }
            _ => None,
        })
        .unwrap();
    assert!((header.left() - app.panel_widths()[0]).abs() < 1.5);

    // A narrow window squeezes the panels without forgetting the chosen widths.
    let narrow = egui::vec2(800.0, 540.0);
    for _ in 0..3 {
        account_ui_frame(&ctx, &mut app, narrow, &mut frame, Vec::new());
    }
    assert!((app.panel_widths()[0] - 332.0).abs() < 2.0);
    output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
    let header = account_ui_shapes(&output)
        .into_iter()
        .find_map(|shape| match shape {
            egui::Shape::Rect(rect)
                if rect.fill == theme::background()
                    && rect.rect.top() == 0.0
                    && rect.rect.width() > 300.0 =>
            {
                Some(rect.rect)
            }
            _ => None,
        })
        .unwrap();
    assert!((header.left() - 332.0).abs() < 2.0, "{header:?}");
    let mut restored = prepared(&ctx);
    restored.restore_panel_widths([9999.0, f32::MIN]);
    assert_eq!(
        restored.panel_widths(),
        [
            crate::app::LEFT_PANEL_WIDTHS.1,
            crate::app::RIGHT_PANEL_WIDTHS.0
        ]
    );
}

#[test]
fn left_sidebar_collapses_to_icons_past_minimum_and_restores_width_when_expanded() {
    let ctx = egui::Context::default();
    let mut app = prepared(&ctx);
    app.language = Language::English;
    app.page = MusicPage::Library;
    let size = egui::vec2(1280.0, 820.0);
    let mut frame = 0;
    let header_left = |output: &egui::FullOutput| {
        account_ui_shapes(output)
            .into_iter()
            .find_map(|shape| match shape {
                egui::Shape::Rect(rect)
                    if rect.fill == theme::background()
                        && rect.rect.top() == 0.0
                        && rect.rect.width() > 300.0 =>
                {
                    Some(rect.rect.left())
                }
                _ => None,
            })
            .unwrap()
    };

    for _ in 0..3 {
        account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
    }
    // Widen first so we can verify collapsing remembers the expanded width.
    let edge = app.panel_widths()[0];
    drag_panel_edge(
        &ctx,
        &mut app,
        size,
        &mut frame,
        egui::pos2(edge, 400.0),
        egui::pos2(320.0, 400.0),
    );
    account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
    assert!((app.panel_widths()[0] - 320.0).abs() < 2.0);
    assert!(!app.left_panel_collapsed());

    // Dragging slightly past the minimum stays expanded at the minimum width.
    let edge = app.panel_widths()[0];
    drag_panel_edge(
        &ctx,
        &mut app,
        size,
        &mut frame,
        egui::pos2(edge, 400.0),
        egui::pos2(205.0, 400.0),
    );
    let output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
    assert!(!app.left_panel_collapsed());
    assert_eq!(app.panel_widths()[0], crate::app::LEFT_PANEL_WIDTHS.0);
    assert!(account_ui_text_rect(&output, "Home").is_some());

    // Widen back to 310, then drag past the collapse threshold into icon-only mode.
    let edge = app.panel_widths()[0];
    drag_panel_edge(
        &ctx,
        &mut app,
        size,
        &mut frame,
        egui::pos2(edge, 400.0),
        egui::pos2(310.0, 400.0),
    );
    account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
    assert!((app.panel_widths()[0] - 310.0).abs() < 2.0);

    let edge = app.panel_widths()[0];
    drag_panel_edge(
        &ctx,
        &mut app,
        size,
        &mut frame,
        egui::pos2(edge, 400.0),
        egui::pos2(120.0, 400.0),
    );
    let output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
    assert!(app.left_panel_collapsed());
    assert!(
        (header_left(&output) - crate::app::LEFT_PANEL_COLLAPSED_WIDTH).abs() < 1.5,
        "header_left={}",
        header_left(&output)
    );
    assert!(account_ui_text_rect(&output, "Home").is_none());
    assert!(account_ui_text_rect(&output, "Search").is_none());
    assert!(
        account_ui_text_rect(&output, "My music")
            .is_none_or(|rect| rect.left() >= crate::app::LEFT_PANEL_COLLAPSED_WIDTH),
        "sidebar must not paint the My music label while collapsed"
    );
    // The pre-drag expanded width is preserved while collapsed.
    assert!(
        (app.panel_widths()[0] - 310.0).abs() < 2.0,
        "{:?}",
        app.panel_widths()
    );

    // Settings sidebar also adapts to icon-only mode without drawing section labels.
    app.settings_open = true;
    let output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
    assert!((header_left(&output) - crate::app::LEFT_PANEL_COLLAPSED_WIDTH).abs() < 1.5);
    assert!(account_ui_text_rect(&output, "SETTINGS").is_none());
    app.settings_open = false;
    account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());

    // Dragging the collapsed edge outward expands the sidebar again.
    drag_panel_edge(
        &ctx,
        &mut app,
        size,
        &mut frame,
        egui::pos2(crate::app::LEFT_PANEL_COLLAPSED_WIDTH, 400.0),
        egui::pos2(150.0, 400.0),
    );
    let output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
    assert!(!app.left_panel_collapsed());
    assert!((header_left(&output) - crate::app::LEFT_PANEL_WIDTHS.0).abs() < 1.5);
    assert!(account_ui_text_rect(&output, "Home").is_some());

    // Double-clicking the resize edge toggles collapsed mode and restores width.
    let edge = egui::pos2(app.panel_widths()[0], 400.0);
    let click_edge = |ctx: &egui::Context, app: &mut MusicApp, frame: &mut u32, pos: egui::Pos2| {
        for pressed in [true, false] {
            account_ui_frame(
                ctx,
                app,
                size,
                frame,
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
    click_edge(&ctx, &mut app, &mut frame, edge);
    click_edge(&ctx, &mut app, &mut frame, edge);
    account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
    assert!(app.left_panel_collapsed());
    // Wait past egui's multi-click window before a second independent double-click.
    for _ in 0..6 {
        account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
    }
    let collapsed_edge = egui::pos2(crate::app::LEFT_PANEL_COLLAPSED_WIDTH, 400.0);
    click_edge(&ctx, &mut app, &mut frame, collapsed_edge);
    click_edge(&ctx, &mut app, &mut frame, collapsed_edge);
    account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
    assert!(!app.left_panel_collapsed());

    // Restoring a persisted collapsed state keeps the remembered expanded width.
    let mut restored = prepared(&ctx);
    restored.restore_panel_widths([310.0, 340.0]);
    restored.restore_left_panel_collapsed(true);
    assert!(restored.left_panel_collapsed());
    assert_eq!(restored.panel_widths()[0], 310.0);
}

#[test]
fn added_tracks_drag_into_a_new_order_with_the_source_rows_fixed() {
    let ctx = egui::Context::default();
    let mut app = prepared(&ctx);
    app.page = MusicPage::Library;
    for index in 0..3 {
        let mut track = external();
        track.id = 20 + index;
        track.title = format!("Added {index}");
        app.play_order.enqueue(track.key());
        app.queued_tracks.insert(track.key(), track);
    }
    let ids: Vec<_> = app
        .play_order
        .queued()
        .iter()
        .map(|entry| entry.id)
        .collect();
    app.queue_ui.open = true;
    let size = egui::vec2(1280.0, 800.0);
    let mut frame = 0;
    let mut output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
    for _ in 0..4 {
        output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
    }
    let first = account_ui_text_rect(&output, "Added 0").unwrap();
    let last = account_ui_text_rect(&output, "Added 2").unwrap();
    let source = account_ui_text_rect(&output, &app.library.tracks[1].title).unwrap();
    assert!(source.top() > last.bottom(), "the source continues below");
    let pointer = |pos, pressed| {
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
    // Press on the first added row and drag it below the last one; a drop
    // past the added tracks stays within them.
    let start = egui::pos2(first.right() + 30.0, first.center().y);
    account_ui_frame(&ctx, &mut app, size, &mut frame, pointer(start, true));
    let mut at = start;
    for _ in 0..12 {
        at.y += 20.0;
        let output = account_ui_frame(
            &ctx,
            &mut app,
            size,
            &mut frame,
            vec![egui::Event::PointerMoved(at)],
        );
        assert!(
            account_ui_text_rect(&output, "Added 0").is_some(),
            "the lifted row stays visible"
        );
    }
    account_ui_frame(&ctx, &mut app, size, &mut frame, pointer(at, false));
    let moved: Vec<_> = app
        .play_order
        .queued()
        .iter()
        .map(|entry| entry.id)
        .collect();
    assert_eq!(moved, [ids[1], ids[2], ids[0]]);
    assert_eq!(
        app.playing.as_ref().unwrap().key(),
        app.library.tracks[0].key(),
        "dragging never plays a row"
    );
    assert_eq!(app.play_queue.as_ref().unwrap().len(), 3);
}

#[test]
fn source_rows_drag_into_a_new_play_order_without_touching_the_list_itself() {
    let ctx = egui::Context::default();
    let mut app = prepared(&ctx);
    app.page = MusicPage::Library;
    app.queue_ui.open = true;
    let library: Vec<_> = app.library.tracks.iter().map(Track::key).collect();
    let size = egui::vec2(1280.0, 800.0);
    let mut frame = 0;
    let mut output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
    for _ in 0..4 {
        output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
    }
    // The drawer lists the two source tracks after the current one; the
    // last is the lower of the two rows with its title.
    let title = app.library.tracks[2].title.clone();
    let row = account_ui_shapes(&output)
        .into_iter()
        .filter_map(|shape| match shape {
            egui::Shape::Text(text) if text.galley.text() == title => {
                Some(text.visual_bounding_rect())
            }
            _ => None,
        })
        .filter(|rect| rect.left() > size.x * 0.5)
        .max_by(|a, b| a.top().total_cmp(&b.top()))
        .unwrap();
    let pointer = |pos, pressed| {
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
    let start = egui::pos2(row.right() + 30.0, row.center().y);
    account_ui_frame(&ctx, &mut app, size, &mut frame, pointer(start, true));
    let mut at = start;
    for _ in 0..5 {
        at.y -= 14.0;
        account_ui_frame(
            &ctx,
            &mut app,
            size,
            &mut frame,
            vec![egui::Event::PointerMoved(at)],
        );
    }
    account_ui_frame(&ctx, &mut app, size, &mut frame, pointer(at, false));
    let order: Vec<_> = app
        .play_queue
        .as_ref()
        .unwrap()
        .iter()
        .map(Track::key)
        .collect();
    assert_eq!(order, [library[0], library[2], library[1]]);
    assert_eq!(
        app.play_order.next(library[0], false),
        Some(library[2]),
        "the dragged track plays next"
    );
    let unchanged: Vec<_> = app.library.tracks.iter().map(Track::key).collect();
    assert_eq!(unchanged, library, "My music keeps its own order");
    assert_eq!(app.playing.as_ref().unwrap().key(), library[0]);
}

#[test]
fn a_track_coming_back_after_being_hidden_appears_in_place_instead_of_flying() {
    let ctx = egui::Context::default();
    let mut app = prepared(&ctx);
    app.library.tracks = page(8, &[1, 2, 3, 4, 5, 6, 7, 8]).items;
    for (index, track) in app.library.tracks.iter_mut().enumerate() {
        track.title = format!("Song {index}");
    }
    app.play_queue = Some(app.library.tracks.clone());
    let play = |app: &mut MusicApp, index: usize| {
        let track = app.library.tracks[index].clone();
        app.selected = Some(track.key());
        app.play_order.select_source(track.key());
        app.playing = Some(track);
        app.synchronize_order();
    };
    play(&mut app, 4);
    app.page = MusicPage::Library;
    app.queue_ui.open = true;
    let size = egui::vec2(1280.0, 800.0);
    let mut frame = 0;
    let row = |output: &egui::FullOutput| {
        account_ui_shapes(output)
            .into_iter()
            .find_map(|shape| match shape {
                egui::Shape::Text(text) if text.galley.text() == "Song 5" => {
                    let rect = text.visual_bounding_rect();
                    (rect.left() > size.x * 0.5).then_some(rect.top())
                }
                _ => None,
            })
    };
    let mut output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
    for _ in 0..4 {
        output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
    }
    let first_place = row(&output).unwrap();
    // Hidden while the queue is closed, Song 5 moves four rows down.
    app.queue_ui.open = false;
    for _ in 0..6 {
        account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
    }
    play(&mut app, 0);
    app.queue_ui.open = true;
    let mut places = Vec::new();
    for _ in 0..6 {
        let output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
        places.extend(row(&output));
    }
    let settled = *places.last().unwrap();
    assert!(settled > first_place + 150.0);
    assert!(
        places.iter().all(|y| (y - settled).abs() < 0.5),
        "Song 5 flew from its old place: {places:?}"
    );
}

#[test]
fn no_two_rows_share_a_place_after_stepping_back_over_a_queued_playlist_track() {
    let ctx = egui::Context::default();
    let mut app = prepared(&ctx);
    // Step through the queue while stopped: this test only renders the rows.
    app.resume_position = None;
    app.library.tracks = page(6, &[1, 2, 3, 4, 5, 6]).items;
    for (index, track) in app.library.tracks.iter_mut().enumerate() {
        track.title = format!("Song {index}");
    }
    app.play_queue = Some(app.library.tracks.clone());
    app.playing = Some(app.library.tracks[0].clone());
    app.selected = app.playing.as_ref().map(Track::key);
    app.synchronize_order();
    // A track of the playlist is also added to the queue, played, and left
    // with Previous: it is listed once, and no rows share a place.
    let queued = app.library.tracks[3].clone();
    app.add_to_queue(&ctx, queued, false);
    app.page = MusicPage::Library;
    app.queue_ui.open = true;
    let size = egui::vec2(1280.0, 900.0);
    let mut frame = 0;
    for _ in 0..3 {
        account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
    }
    for command in [
        Command::Next,
        Command::Next,
        Command::Previous,
        Command::Previous,
    ] {
        app.handle_system_media_command(&ctx, command);
        for _ in 0..4 {
            account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
        }
    }
    let output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
    let mut tops: Vec<_> = account_ui_shapes(&output)
        .into_iter()
        .filter_map(|shape| match shape {
            egui::Shape::Text(text) if text.galley.text().starts_with("Song") => {
                let rect = text.visual_bounding_rect();
                (rect.left() > size.x * 0.5).then_some(rect.top())
            }
            _ => None,
        })
        .collect();
    let upcoming = app
        .play_order
        .upcoming(app.playing.as_ref().map(Track::key), false);
    let mut keys: Vec<_> = upcoming.iter().map(|entry| entry.key).collect();
    keys.sort();
    keys.dedup();
    assert_eq!(
        keys.len(),
        upcoming.len(),
        "a played row is not listed again in the source"
    );
    tops.sort_by(f32::total_cmp);
    assert!(
        tops.windows(2).all(|pair| pair[1] - pair[0] > 30.0),
        "rows overlap: {tops:?}"
    );
}

#[test]
fn a_track_in_both_playlists_does_not_jump_when_playback_moves_to_the_other() {
    let ctx = egui::Context::default();
    let mut app = prepared(&ctx);
    let mut first = page(4, &[1, 2, 3, 4]).items;
    for track in &mut first {
        track.title = format!("Song {}", track.id);
    }
    let shared = first[1].clone();
    let mut second = page(4, &[7, 8, 9, 10]).items;
    for track in &mut second {
        track.title = format!("Song {}", track.id);
    }
    // In the second playlist the shared track sits further down.
    second.insert(3, shared.clone());
    let start = |app: &mut MusicApp, tracks: &[Track], origin: &str| {
        app.play_queue = Some(tracks.to_vec());
        app.queue_origin = Some(origin.into());
        app.playing = Some(tracks[0].clone());
        app.selected = Some(tracks[0].key());
        app.play_order.reset_source(
            &tracks.iter().map(Track::key).collect::<Vec<_>>(),
            Some(tracks[0].key()),
        );
    };
    start(&mut app, &first, "playlist:1_1");
    app.page = MusicPage::Library;
    app.queue_ui.open = true;
    let size = egui::vec2(1280.0, 900.0);
    let mut frame = 0;
    for _ in 0..4 {
        account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
    }
    start(&mut app, &second, "playlist:1_2");
    let place = |output: &egui::FullOutput| {
        account_ui_shapes(output)
            .into_iter()
            .find_map(|shape| match shape {
                egui::Shape::Text(text) if text.galley.text() == shared.title => {
                    let rect = text.visual_bounding_rect();
                    (rect.left() > size.x * 0.5).then_some(rect.top())
                }
                _ => None,
            })
            .unwrap()
    };
    let places: Vec<_> = (0..4)
        .map(|_| {
            place(&account_ui_frame(
                &ctx,
                &mut app,
                size,
                &mut frame,
                Vec::new(),
            ))
        })
        .collect();
    assert!(
        places.iter().all(|y| (y - places[3]).abs() < 0.5),
        "the shared track jumped: {places:?}"
    );
}

#[test]
fn queue_titles_and_artists_are_centred_on_the_cover() {
    for explicit in [true, false] {
        let ctx = egui::Context::default();
        let mut app = prepared(&ctx);
        app.page = MusicPage::Library;
        let mut track = external();
        track.id = 77;
        track.title = "Little title".into();
        track.artist = "Hello".into();
        track.explicit = explicit;
        app.play_order.enqueue(track.key());
        app.queued_tracks.insert(track.key(), track);
        app.queue_ui.open = true;
        let size = egui::vec2(1280.0, 800.0);
        let mut frame = 0;
        let mut output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
        for _ in 0..5 {
            output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
        }
        let title = account_ui_text_rect(&output, "Little title").unwrap();
        let artist = account_ui_text_rect(&output, "Hello").unwrap();
        let cover = account_ui_shapes(&output)
            .into_iter()
            .map(|shape| shape.visual_bounding_rect())
            .find(|rect| {
                (rect.width() - 36.0).abs() < 0.6
                    && (rect.height() - 36.0).abs() < 0.6
                    && rect.right() < title.left()
                    && (rect.center().y - title.center().y).abs() < 20.0
            })
            .expect("the row's cover");
        // From the title's capitals to the artists' baseline, the same
        // space above and below inside the cover.
        let top = title.top() - cover.top();
        let bottom = cover.bottom() - artist.bottom();
        assert!(
            (top - bottom).abs() <= 1.0,
            "explicit {explicit}: top {top}, bottom {bottom}"
        );
        let duration = account_ui_shapes(&output)
            .into_iter()
            .find_map(|shape| match shape {
                egui::Shape::Text(text)
                    if text.galley.text() == "0:01"
                        && text.visual_bounding_rect().left() > title.left()
                        && cover
                            .y_range()
                            .contains(text.visual_bounding_rect().center().y) =>
                {
                    Some(text.visual_bounding_rect())
                }
                _ => None,
            })
            .expect("the row's duration");
        assert!(
            (duration.center().y - cover.center().y).abs() <= 0.5,
            "{duration:?} {cover:?}"
        );
    }
}

#[test]
fn media_controls_set_shuffle_and_repeat_like_the_player_buttons_and_publish_them() {
    let ctx = egui::Context::default();
    let mut app = prepared(&ctx);
    assert!(!app.play_order.shuffle());
    app.handle_system_media_command(&ctx, Command::SetShuffle(true));
    assert!(app.play_order.shuffle());
    assert!(app.system_media_snapshot().shuffle);
    // Asking for the state it already has changes nothing.
    app.handle_system_media_command(&ctx, Command::SetShuffle(true));
    assert!(app.play_order.shuffle());
    for mode in [
        RepeatMode::One,
        RepeatMode::All,
        RepeatMode::Off,
        RepeatMode::One,
    ] {
        app.handle_system_media_command(&ctx, Command::SetRepeat(mode));
        assert_eq!(app.play_order.repeat(), mode);
        assert_eq!(app.system_media_snapshot().repeat, mode);
    }
    app.handle_system_media_command(&ctx, Command::SetShuffle(false));
    assert!(!app.play_order.shuffle());
}

#[test]
fn kept_row_identities_equal_fresh_ones_after_every_change_of_the_queue() {
    /// The identities as every frame once made them.
    fn fresh(app: &MusicApp) -> Vec<u64> {
        let current = app.playing.as_ref().map(Track::key).or(app.selected);
        let upcoming = app.play_order.upcoming(current, app.allow_queue_wrap());
        let mut seen: HashMap<(u8, TrackKey), u64> = HashMap::new();
        let queued_start = app.play_order.history_ahead(current).min(upcoming.len());
        let added = upcoming[queued_start..]
            .iter()
            .take_while(|entry| entry.queued_id.is_some() && !entry.at_end)
            .count();
        upcoming
            .iter()
            .enumerate()
            .map(|(index, entry)| {
                if let Some(id) = entry.queued_id {
                    return row_drag::track_key((1, id as i64));
                }
                let block = u8::from(index >= queued_start + added);
                let repeat = seen.entry((block, entry.key)).or_insert(0);
                *repeat += 1;
                row_drag::track_key((
                    i64::from(block) + 2,
                    row_drag::track_key(entry.key) as i64 ^ (*repeat as i64),
                ))
            })
            .collect()
    }
    let ctx = egui::Context::default();
    let mut app = prepared(&ctx);
    // Stopped, so stepping through the queue only changes its rows.
    app.resume_position = None;
    app.library.tracks = page(6, &[1, 2, 3, 4, 5, 6]).items;
    app.play_queue = Some(app.library.tracks.clone());
    app.synchronize_order();
    app.page = MusicPage::Library;
    app.queue_ui.open = true;
    let size = egui::vec2(1280.0, 900.0);
    let mut frame = 0;
    let source: Vec<_> = app.library.tracks.iter().map(Track::key).collect();
    type Change = (&'static str, fn(&egui::Context, &mut MusicApp));
    let changes: [Change; 17] = [
        ("nothing", |_, _| {}),
        ("a track added twice", |ctx, app| {
            for _ in 0..2 {
                app.add_to_queue(ctx, external(), false);
            }
        }),
        ("a source track added", |ctx, app| {
            let track = app.library.tracks[3].clone();
            app.add_to_queue(ctx, track.clone(), false);
            app.add_to_queue(ctx, track, true);
        }),
        ("added tracks reordered", |_, app| {
            assert!(app.play_order.move_queued(2, 0));
        }),
        ("source tracks reordered", |_, app| {
            app.move_upcoming_source((1, 5), row_drag::Neighbour::Before((1, 2)));
        }),
        ("two steps ahead", |ctx, app| {
            app.handle_system_media_command(ctx, Command::Next);
            app.handle_system_media_command(ctx, Command::Next);
        }),
        // The rows ahead now retrace history, the same track among them.
        ("a step back", |ctx, app| {
            app.handle_system_media_command(ctx, Command::Previous);
        }),
        ("another step back", |ctx, app| {
            app.handle_system_media_command(ctx, Command::Previous);
        }),
        ("repeat all", |_, app| {
            app.play_order.set_repeat(RepeatMode::All);
        }),
        ("repeat one", |_, app| {
            app.play_order.set_repeat(RepeatMode::One);
        }),
        ("repeat off", |_, app| {
            app.play_order.set_repeat(RepeatMode::Off);
        }),
        ("one added track removed", |_, app| {
            let id = app.play_order.queued()[0].id;
            app.play_order.remove_queued(id);
        }),
        ("shuffle", |_, app| {
            let keys = app.playback_keys();
            let current = app.playing.as_ref().map(Track::key);
            app.play_order.set_shuffle(true, &keys, current);
        }),
        ("a shuffled pick moved", |_, app| {
            let rows: Vec<_> = app
                .play_order
                .upcoming(app.playing.as_ref().map(Track::key), false)
                .into_iter()
                .filter(|entry| entry.queued_id.is_none())
                .collect();
            let (first, last) = (rows[rows.len() - 2].key, rows[rows.len() - 1].key);
            app.move_upcoming_source(last, row_drag::Neighbour::Before(first));
        }),
        ("added tracks cleared", |_, app| {
            app.play_order.clear_queued();
        }),
        ("a new source", |_, app| {
            let mut tracks = app.library.tracks.clone();
            tracks.reverse();
            app.replace_play_queue_from(Some(tracks), "playlist:42_10".into());
        }),
        ("the closed and opened drawer", |ctx, app| {
            app.queue_ui.open = false;
            app.add_to_queue(ctx, external(), false);
            app.queue_ui.open = true;
        }),
    ];
    let mut history = 0;
    let mut different = 0;
    for (name, change) in changes {
        let before = app.queue_ui.row_keys.clone();
        change(&ctx, &mut app);
        account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
        let expected = fresh(&app);
        assert_eq!(app.queue_ui.row_keys, expected, "after {name}");
        let distinct: HashSet<_> = expected.iter().collect();
        assert_eq!(distinct.len(), expected.len(), "shared identity: {name}");
        different += usize::from(before != expected);
        let current = app.playing.as_ref().map(Track::key);
        history = history.max(app.play_order.history_ahead(current));
        // Frames without a change keep the very same list.
        let kept = app.queue_ui.row_keys.as_ptr();
        account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
        assert_eq!(app.queue_ui.row_keys.as_ptr(), kept, "after {name}");
        assert_eq!(app.queue_ui.row_keys, expected);
    }
    assert!(history > 0, "no row retraced history");
    assert!(different > 10, "the changes hardly changed the rows");
    let library: Vec<_> = app.library.tracks.iter().map(Track::key).collect();
    assert_eq!(library, source, "My music keeps its own order");
}

/// The list grows shorter under the pointer when the next track starts: a
/// row let go past its new end was looked up there, and VK Fast closed.
#[test]
fn a_row_dropped_at_the_end_of_a_queue_that_got_shorter_stays_in_it() {
    let ctx = egui::Context::default();
    let mut app = prepared(&ctx);
    app.page = MusicPage::Library;
    app.library.tracks = page(6, &[1, 2, 3, 4, 5, 6]).items;
    for track in &mut app.library.tracks {
        track.title = format!("Source {}", track.id);
    }
    app.play_queue = Some(app.library.tracks.clone());
    app.synchronize_order();
    app.queue_ui.open = true;
    let size = egui::vec2(1280.0, 800.0);
    let mut frame = 0;
    let mut output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
    for _ in 0..4 {
        output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
    }
    let title = app.library.tracks[3].title.clone();
    let row = account_ui_shapes(&output)
        .into_iter()
        .filter_map(|shape| match shape {
            egui::Shape::Text(text) if text.galley.text() == title => {
                Some(text.visual_bounding_rect())
            }
            _ => None,
        })
        .find(|rect| rect.left() > size.x * 0.5)
        .unwrap();
    let pointer = |pos, pressed| {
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
    let start = egui::pos2(row.right() + 30.0, row.center().y);
    account_ui_frame(&ctx, &mut app, size, &mut frame, pointer(start, true));
    let mut at = start;
    for _ in 0..12 {
        at.y += 20.0;
        let moved = vec![egui::Event::PointerMoved(at)];
        account_ui_frame(&ctx, &mut app, size, &mut frame, moved);
    }
    // The next track starts by itself, with the row still held.
    let next = app.library.tracks[1].clone();
    app.selected = Some(next.key());
    app.play_order.record_played(next.key());
    app.playing = Some(next);
    account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
    account_ui_frame(&ctx, &mut app, size, &mut frame, pointer(at, false));
    let ids: Vec<_> = app
        .play_queue
        .as_ref()
        .unwrap()
        .iter()
        .map(|track| track.id)
        .collect();
    assert_eq!(ids, [1, 2, 3, 5, 6, 4]);
}

/// The queue panel's text that starts with `start`, right of the pages.
fn panel_text(output: &egui::FullOutput, start: &str) -> Option<(String, egui::Rect)> {
    account_ui_shapes(output)
        .into_iter()
        .find_map(|shape| match shape {
            egui::Shape::Text(text)
                if text.galley.text().starts_with(start) && text.pos.x > 640.0 =>
            {
                Some((
                    text.galley.text().to_owned(),
                    egui::Rect::from_min_size(text.pos, text.galley.size()),
                ))
            }
            _ => None,
        })
}

fn playlist(title: &str) -> AlbumRef {
    AlbumRef {
        id: 9,
        owner_id: 42,
        title: title.into(),
        access_key: None,
        cover_url: None,
    }
}

#[test]
fn the_queue_names_the_playlist_the_track_plays_from_and_opens_it() {
    let ctx = egui::Context::default();
    let mut app = prepared(&ctx);
    app.page = MusicPage::Library;
    app.queue_ui.open = true;
    let size = egui::vec2(1280.0, 800.0);
    let mut frame = 0;
    let draw = |app: &mut MusicApp, frame: &mut u32| {
        for _ in 0..4 {
            account_ui_frame(&ctx, app, size, frame, Vec::new());
        }
        account_ui_frame(&ctx, app, size, frame, Vec::new())
    };
    // Nothing to name it by: the kind of list, never a blank.
    let plain = draw(&mut app, &mut frame);
    let (text, _) = panel_text(&plain, "Playing from:").unwrap();
    assert_eq!(text, "Playing from:Playlist");
    let (_, next) = panel_text(&plain, "Up next").unwrap();
    app.name_queue(
        "playlist:42_9",
        &MusicPage::Playlist(playlist("Road songs")),
    );
    let named = draw(&mut app, &mut frame);
    let (text, from) = panel_text(&named, "Playing from:").unwrap();
    assert_eq!(text, "Playing from:Road songs");
    assert!(panel_text(&named, "Now playing").is_none());
    assert_eq!(panel_text(&named, "Up next").unwrap().1, next);
    // A name too long for the panel is cut, never wider than it.
    app.name_queue(
        "playlist:42_9",
        &MusicPage::Playlist(playlist(&"Long name ".repeat(30))),
    );
    let long = draw(&mut app, &mut frame);
    let (_, cut) = panel_text(&long, "Playing from:").unwrap();
    assert!(cut.right() <= size.x && cut.height() == from.height());
    assert_eq!(panel_text(&long, "Up next").unwrap().1, next);
    // Renamed in the library, it has its new name here too.
    app.playlist_items = vec![crate::ui::playlist_ui::PlaylistItem {
        release: Default::default(),
        kind: crate::vk::api::CollectionKind::Playlist,
        reference: playlist("Renamed"),
        subtitle: String::new(),
        can_edit: true,
        pinned: false,
    }];
    let place = app.playing_place().unwrap();
    assert!(
        place
            == (
                "Renamed".into(),
                Some(MusicPage::Playlist(playlist("Renamed")))
            )
    );
    // The caption is no link, the name is.
    let renamed = draw(&mut app, &mut frame);
    let (_, line) = panel_text(&renamed, "Playing from:").unwrap();
    let left = egui::pos2(line.left() + 4.0, line.center().y);
    account_ui_click(&ctx, &mut app, size, &mut frame, left);
    assert!(app.page == MusicPage::Library);
    let name = egui::pos2(line.right() - 4.0, line.center().y);
    account_ui_click(&ctx, &mut app, size, &mut frame, name);
    assert!(app.page == MusicPage::Playlist(playlist("Renamed")));
    // Open already: another click does not open it over itself.
    let steps = app.back_history.len();
    app.open_playing_place(&ctx, MusicPage::Playlist(playlist("Road songs")));
    assert_eq!(app.back_history.len(), steps);
}

/// The labels of what plays from `origin`, in both languages, and the page.
fn place(app: &mut MusicApp, origin: &str) -> (String, String, Option<MusicPage>) {
    app.queue_origin = Some(origin.into());
    app.language = Language::Russian;
    let (russian, page) = app.playing_place().unwrap();
    app.language = Language::English;
    let (english, same) = app.playing_place().unwrap();
    assert!(page == same);
    (russian, english, page)
}

fn artist() -> ArtistRef {
    ArtistRef {
        id: "77".into(),
        name: "Synthetic Artist".into(),
    }
}

#[test]
fn every_source_of_the_queue_is_named_and_opens_its_page() {
    let ctx = egui::Context::default();
    let mut app = prepared(&ctx);
    let owner = crate::vk::api::PlaylistCreator {
        owner_id: -5,
        name: "Synthetic group".into(),
    };
    // Named as they start, by the page they start from.
    for (page, russian, english) in [
        (MusicPage::Playlist(playlist("Road")), "Road", "Road"),
        (MusicPage::Album(playlist("Disc")), "Disc", "Disc"),
        (
            MusicPage::Artist(artist()),
            "Synthetic Artist",
            "Synthetic Artist",
        ),
        (
            MusicPage::ArtistPopular(artist()),
            "Популярное · Synthetic Artist",
            "Popular · Synthetic Artist",
        ),
        (
            MusicPage::ArtistLibrary(artist()),
            "Вам понравилось · Synthetic Artist",
            "You liked · Synthetic Artist",
        ),
        (
            MusicPage::Owner(owner),
            "Synthetic group",
            "Synthetic group",
        ),
        (MusicPage::Library, "Моя музыка", "My music"),
        (MusicPage::Recent, "Недавнее", "Recent"),
        (MusicPage::LocalFiles, "Локальные треки", "Local tracks"),
        (
            MusicPage::Search("two: words".into()),
            "Поиск «two: words»",
            "Search “two: words”",
        ),
    ] {
        app.page = page.clone();
        let origin = app.view_queue_origin();
        app.replace_play_queue_from(Some(app.library.tracks.clone()), origin.clone());
        assert!(
            place(&mut app, &origin) == (russian.into(), english.into(), Some(page)),
            "{origin}"
        );
    }
    // Those without a page of their own.
    assert!(place(&mut app, "mix") == ("VK Микс".into(), "VK Mix".into(), Some(MusicPage::Home)));
    assert!(place(&mut app, "link:-2001_7") == ("Ссылка VK".into(), "VK link".into(), None));
    assert!(place(&mut app, "resume") == ("Очередь".into(), "Queue".into(), None));
    // Without a saved name, the track tells its album and its artist.
    let track = app.playing.as_mut().unwrap();
    track.album = Some(playlist("Own album"));
    track.artists = vec![artist()];
    assert_eq!(place(&mut app, "album:42_9").1, "Own album");
    assert_eq!(place(&mut app, "album:42_10").1, "Album");
    assert_eq!(place(&mut app, "artist:77").1, "Synthetic Artist");
    assert_eq!(place(&mut app, "artist-popular:78").1, "Popular");
    assert_eq!(place(&mut app, "artist-name:Nobody").1, "Nobody");
    // A track added by hand plays from the queue; the next one does not.
    app.queue_origin = Some("library".into());
    app.play_queue = Some(app.library.tracks.clone());
    app.synchronize_order();
    app.add_to_queue(&ctx, external(), false);
    app.handle_system_media_command(&ctx, Command::Next);
    assert_eq!(app.playing.as_ref().unwrap().key(), external().key());
    assert!(app.playing_place().unwrap() == ("Queue".into(), None));
    app.handle_system_media_command(&ctx, Command::Next);
    assert!(app.playing_place().unwrap() == ("My music".into(), Some(MusicPage::Library)));
    app.stop_playback();
    assert!(app.playing_place().is_none());
}

#[test]
fn mixes_are_named_by_what_they_are_made_from_and_keep_it_after_a_restart() {
    let ctx = egui::Context::default();
    let mut app = prepared(&ctx);
    let tracks = page(3, &[21, 22, 23]).items;
    let album = MusicPage::Album(playlist("Disc"));
    let list = MusicPage::Playlist(playlist("Road"));
    let start = |app: &mut MusicApp, seed: MixSeed| {
        app.begin_mix(&ctx, Some(seed), tracks.clone(), false, None);
        let origin = app.queue_origin.clone().unwrap();
        let (russian, english, page) = place(app, &origin);
        // The same after a restart, though for the album's mix the page is
        // told by its ID alone.
        let (_, saved) = app.playback_resume_snapshot().unwrap();
        app.stop_playback();
        app.resume_saved(saved);
        let again = place(app, &origin);
        assert_eq!((&again.0, &again.1), (&russian, &english));
        assert!(again.2.is_some());
        (russian, english, page)
    };
    let seed = MixSeed::Playlist((42, 9));
    app.name_mix(seed, &album);
    // Until its tracks come, the old queue keeps its own name.
    assert_eq!(app.playing_place().unwrap().0, "Playlist");
    assert!(
        start(&mut app, seed)
            == (
                "Микс по альбому «Disc»".into(),
                "Album mix “Disc”".into(),
                Some(album)
            )
    );
    app.name_mix(seed, &list);
    assert!(
        start(&mut app, seed)
            == (
                "Микс по плейлисту «Road»".into(),
                "Playlist mix “Road”".into(),
                Some(list)
            )
    );
    // The track's own menu, from a list the app does not keep.
    let mut track = external();
    track.album = Some(playlist("Disc"));
    app.name_track_mix((99, 700), &track);
    assert!(
        start(&mut app, MixSeed::Track((99, 700)))
            == (
                "Микс по треку «Queued entry»".into(),
                "Track mix “Queued entry”".into(),
                Some(MusicPage::Album(playlist("Disc")))
            )
    );
    // Without an album, its name is searched for, with no page in between.
    track.album = None;
    app.name_track_mix((99, 700), &track);
    let (.., page) = start(&mut app, MixSeed::Track((99, 700)));
    let before = app.page.clone();
    app.open_playing_place(&ctx, page.unwrap());
    assert!(matches!(&app.page, MusicPage::Search(query) if query == "Queued entry"));
    app.go_back(&ctx);
    assert!(app.page == before);
    // The mix after the queue is named by the last track by itself.
    let last = app.library.tracks[2].clone();
    let named = start(&mut app, MixSeed::Track(last.key()));
    assert_eq!(named.1, format!("Track mix “{}”", last.display_title()));
    // An artist's mix opens the artist, a genre's opens Home.
    for (session, name, page, russian, english) in [
        (
            5,
            "Synthetic Artist",
            MusicPage::Artist(artist()),
            "Микс по исполнителю «Synthetic Artist»",
            "Artist mix “Synthetic Artist”",
        ),
        (6, "Rock", MusicPage::Home, "Микс «Rock»", "Mix “Rock”"),
    ] {
        let seed = MixSeed::Catalog(session);
        app.mix_place = Some(Place::new(
            mix_app::mix_origin(Some(seed)),
            name.into(),
            Some(page.clone()),
        ));
        assert!(start(&mut app, seed) == (russian.into(), english.into(), Some(page)));
    }
    assert!(app.mix_place.is_none());
}

#[test]
fn a_page_names_its_queue_by_its_loaded_title_and_a_restart_keeps_it() {
    let ctx = egui::Context::default();
    let mut app = prepared(&ctx);
    // Opened by a link: only the loaded page knows its name.
    app.page = MusicPage::Album(playlist(""));
    app.details.insert(
        "album:42_9".into(),
        Arc::new(DetailPage::Album(crate::vk::api::AlbumPage {
            unfinished: false,
            next_track: None,
            kind: Default::default(),
            album: playlist("Loaded name"),
            artists: Vec::new(),
            year: None,
            description: None,
            creator: None,
            tracks: app.library.tracks.clone(),
            total_tracks: Some(3),
            stats: Default::default(),
        })),
    );
    let key = app.library.tracks[1].key();
    app.play_from_view(&ctx, key);
    assert_eq!(app.queue_origin.as_deref(), Some("album:42_9"));
    let named = (
        "Loaded name".to_owned(),
        Some(MusicPage::Album(playlist("Loaded name"))),
    );
    assert!(app.playing_place().unwrap() == named);
    let (_, saved) = app.playback_resume_snapshot().unwrap();
    app.stop_playback();
    app.resume_saved(saved);
    let (name, page) = app.playing_place().unwrap();
    assert_eq!(name, "Loaded name");
    assert_eq!(page.unwrap().detail_key().as_deref(), Some("album:42_9"));
}

#[test]
fn a_queue_saved_from_a_home_collection_opens_it_as_the_playlist_it_is() {
    let ctx = egui::Context::default();
    let mut app = prepared(&ctx);
    // As versions with a page of their own for the collections saved it.
    let old = "collection:42_-21".to_owned();
    app.queue_place = Some(Place::new(old.clone(), "For you".into(), None));
    app.replace_play_queue_from(Some(app.library.tracks.clone()), old);
    let (_, saved) = app.playback_resume_snapshot().unwrap();
    app.stop_playback();
    app.resume_saved(saved);
    assert_eq!(app.queue_origin.as_deref(), Some("playlist:42_-21"));
    let (name, page) = app.playing_place().unwrap();
    assert_eq!(name, "For you");
    assert!(matches!(page, Some(MusicPage::Playlist(open)) if open.id == -21));
}

/// "Up next" stands in the middle between the covers above and below it, and
/// near them, also with the button beside it.
#[test]
fn the_next_heading_is_as_far_from_the_cover_above_as_from_the_one_below() {
    for added in [false, true] {
        let ctx = egui::Context::default();
        let mut app = prepared(&ctx);
        app.language = Language::English;
        app.page = MusicPage::Library;
        if added {
            let mut track = external();
            track.id = 20;
            app.play_order.enqueue(track.key());
            app.queued_tracks.insert(track.key(), track);
        }
        app.queue_ui.open = true;
        let size = egui::vec2(1280.0, 800.0);
        let mut frame = 0;
        let mut output = egui::FullOutput::default();
        for _ in 0..4 {
            output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
        }
        assert_eq!(
            account_ui_text_rect(&output, "Clear added").is_some(),
            added
        );
        let heading = account_ui_text_rect(&output, "Up next").unwrap();
        let covers: Vec<egui::Rect> = account_ui_shapes(&output)
            .into_iter()
            .map(egui::Shape::visual_bounding_rect)
            .filter(|rect| {
                (rect.width() - 36.0).abs() < 1.5
                    && (rect.height() - 36.0).abs() < 1.5
                    && (rect.left() - heading.left()).abs() < 12.0
            })
            .collect();
        let middle = heading.center().y;
        let above = covers.iter().map(|rect| middle - rect.bottom());
        let above = above.filter(|gap| *gap > 0.0).fold(f32::MAX, f32::min);
        let below = covers.iter().map(|rect| rect.top() - middle);
        let below = below.filter(|gap| *gap > 0.0).fold(f32::MAX, f32::min);
        assert!((above - below).abs() < 2.5, "{above} {below}");
        assert!((26.0..34.0).contains(&above), "{above} {below}");
    }
}

/// Every time in the panel stands in one column, and the cross of an added
/// track takes its place under the pointer.
#[test]
fn the_times_stand_under_the_playing_tracks_and_give_way_to_the_cross() {
    let ctx = egui::Context::default();
    let mut app = prepared(&ctx);
    app.language = Language::English;
    app.page = MusicPage::Library;
    app.double_click_to_play = true;
    let mut track = external();
    track.id = 20;
    track.duration = 125;
    app.play_order.enqueue(track.key());
    app.queued_tracks.insert(track.key(), track);
    for track in &mut app.library.tracks {
        track.duration = 245;
    }
    app.play_queue = Some(app.library.tracks.clone());
    if let Some(playing) = &mut app.playing {
        playing.duration = 185;
    }
    app.queue_ui.open = true;
    let size = egui::vec2(1280.0, 800.0);
    let mut frame = 0;
    // The times of the panel: what they say, where and whether they are seen.
    let mut times = |app: &mut MusicApp, events: Vec<egui::Event>| {
        account_ui_frame(&ctx, app, size, &mut frame, events);
        let output = account_ui_frame(&ctx, app, size, &mut frame, Vec::new());
        let panel = account_ui_text_rect(&output, "Queue").unwrap().left();
        let player = output.shapes.iter().map(|shape| shape.clip_rect.bottom());
        let bottom = player.fold(0.0, f32::max) - 110.0;
        account_ui_shapes(&output)
            .into_iter()
            .filter_map(|shape| match shape {
                egui::Shape::Text(text) if text.pos.x > panel && text.pos.y < bottom => {
                    let color = text.galley.job.sections.first()?.format.color;
                    let says = text.galley.text().to_owned();
                    let place = shape.visual_bounding_rect();
                    ["3:05", "2:05", "4:05"]
                        .contains(&says.as_str())
                        .then_some((says, place, color != Color32::TRANSPARENT))
                }
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    times(&mut app, Vec::new());
    let shown = times(&mut app, Vec::new());
    for says in ["3:05", "2:05", "4:05"] {
        assert!(shown.iter().any(|(time, ..)| time == says), "{says}");
    }
    let column = shown[0].1.center().x;
    for (says, place, seen) in &shown {
        assert!((place.center().x - column).abs() < 1.0, "{says} {place:?}");
        assert!(seen);
    }
    let added = shown.iter().find(|(time, ..)| time == "2:05").unwrap().1;
    let over = |x: f32, y: f32| vec![egui::Event::PointerMoved(egui::pos2(x, y))];
    for (says, _, seen) in times(&mut app, over(added.left() - 60.0, added.center().y)) {
        assert_eq!(seen, says != "2:05", "{says}");
    }
    // A source track has no cross: its time stays.
    let source = shown.iter().find(|(time, ..)| time == "4:05").unwrap().1;
    let on_source = times(&mut app, over(source.left() - 60.0, source.center().y));
    assert!(on_source.iter().all(|(.., seen)| *seen));
    account_ui_click(&ctx, &mut app, size, &mut 100, added.center());
    assert!(!app.play_order.has_added(), "the cross removes it");
}
