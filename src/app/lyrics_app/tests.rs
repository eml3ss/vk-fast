use super::*;
use crate::app::tests::{
    account_ui_click, account_ui_frame, account_ui_shapes, account_ui_text_rect, page,
    search_test_app,
};

fn prepared(ctx: &egui::Context, language: Language) -> MusicApp {
    let mut app = search_test_app(ctx);
    app.demo = false;
    app.language = language;
    let mut track = page(1, &[7]).items.remove(0);
    track.duration = 180;
    track.title = "LYRICS_TRACK".into();
    track.artist = "Synthetic artist".into();
    app.library.tracks = vec![track.clone()];
    app.library.exhausted = true;
    app.playing = Some(track.clone());
    app.selected = Some(track.key());
    app.resume_position = Some(20.0);
    app.lyrics.query = Some(Query::from_track(&track));
    app.lyrics.data = Some(Arc::new(lyrics::test_data(18, true)));
    app
}

#[test]
fn right_panel_layout_survives_reopening_and_restoring_the_last_track() {
    for lyrics_open in [false, true] {
        for queue_open in [false, true] {
            let ctx = egui::Context::default();
            let mut app = prepared(&ctx, Language::English);
            let state = crate::platform::window_state::RightPanel {
                lyrics_open,
                queue_open,
                split: 0.37,
            };
            app.restore_right_panel_state(state);
            let saved = app.right_panel_state();
            assert_eq!(saved, state);

            let mut reopened = prepared(&ctx, Language::English);
            reopened.restore_right_panel_state(saved);
            let snapshot = playback_resume::Snapshot {
                queue: None,
                track: reopened.playing.clone().unwrap(),
                position: 25.0,
            };
            reopened.restore_playback_resume(42, Some(snapshot));
            assert_eq!(reopened.right_panel_state(), saved);
            assert_eq!(reopened.resume_position, Some(25.0));
            assert!(!reopened.lyrics.fullscreen);
        }
    }
}

fn resizes_the_window(output: &egui::FullOutput) -> bool {
    output.viewport_output[&egui::ViewportId::ROOT]
        .commands
        .iter()
        .any(|command| {
            matches!(
                command,
                egui::ViewportCommand::Fullscreen(_) | egui::ViewportCommand::Maximized(_)
            )
        })
}

#[test]
fn lyrics_open_below_the_queue_and_fullscreen_restores_the_drawer_on_escape() {
    for language in [Language::Russian, Language::English] {
        let ctx = egui::Context::default();
        let mut app = prepared(&ctx, language);
        app.queue_ui.open = true;
        app.toggle_lyrics(&ctx);
        assert!(app.lyrics.open && app.lyrics.active && app.queue_ui.open);
        let size = egui::vec2(1040.0, 720.0);
        let mut frame = 0;
        let mut output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
        for _ in 0..4 {
            output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
        }
        let heading = account_ui_text_rect(&output, language.text("Текст", "Lyrics")).unwrap();
        assert!(heading.left() > size.x * 0.5);
        // Both share the right panel: the queue on top, the lyrics below.
        let queue = account_ui_text_rect(&output, language.text("Очередь", "Queue")).unwrap();
        assert!(queue.left() > size.x * 0.5 && queue.bottom() < heading.top());
        app.set_lyrics_fullscreen(&ctx, true);
        let command = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
        // By default the window goes fullscreen (maximized on Windows).
        assert!(
            command.viewport_output[&egui::ViewportId::ROOT]
                .commands
                .iter()
                .any(|command| if cfg!(windows) {
                    matches!(command, egui::ViewportCommand::Maximized(true))
                } else {
                    matches!(command, egui::ViewportCommand::Fullscreen(true))
                })
        );
        for _ in 0..4 {
            output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
        }
        assert!(app.lyrics.fullscreen);
        assert!(account_ui_text_rect(&output, language.text("Главная", "Home")).is_none());
        assert!(account_ui_text_rect(&output, language.text("Моя музыка", "My music")).is_none());
        let heading = account_ui_text_rect(&output, language.text("Текст", "Lyrics")).unwrap();
        assert!(heading.left() < 60.0 && heading.top() < 60.0);
        let text = account_ui_text_rect(&output, "Synthetic lyric line 2").unwrap();
        assert!(text.left() > size.x * 0.4 && text.bottom() < size.y - 96.0);
        let command = account_ui_frame(
            &ctx,
            &mut app,
            size,
            &mut frame,
            vec![egui::Event::Key {
                key: egui::Key::Escape,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            }],
        );
        assert!(
            command.viewport_output[&egui::ViewportId::ROOT]
                .commands
                .iter()
                .any(|command| if cfg!(windows) {
                    matches!(command, egui::ViewportCommand::Maximized(false))
                } else {
                    matches!(command, egui::ViewportCommand::Fullscreen(false))
                })
        );
        assert!(!app.lyrics.fullscreen && app.lyrics.open);
        app.toggle_queue(&ctx);
        assert!(!app.queue_ui.open && app.lyrics.open && app.lyrics.active);
    }
}

#[test]
fn fullscreen_lyrics_within_the_window_keep_it_and_its_buttons_beside_their_exit() {
    let ctx = egui::Context::default();
    let mut app = prepared(&ctx, Language::English);
    app.system_titlebar = false;
    app.fullscreen_in_window = true;
    let size = egui::vec2(1200.0, 760.0);
    let mut frame = 0;
    // The window's Minimize bar: 12 by 1.8 points, at the top right.
    let minimize = |output: &egui::FullOutput| {
        account_ui_shapes(output)
            .into_iter()
            .find_map(|shape| match shape {
                egui::Shape::Rect(rect)
                    if (rect.rect.width() - 12.0).abs() < 0.01
                        && (rect.rect.height() - 1.8).abs() < 0.01
                        && rect.rect.top() < 60.0 =>
                {
                    Some(rect.rect)
                }
                _ => None,
            })
            .expect("the Minimize button")
    };
    let mut output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
    for _ in 0..3 {
        output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
    }
    let in_window = minimize(&output);
    app.set_lyrics_fullscreen(&ctx, true);
    for _ in 0..4 {
        assert!(!resizes_the_window(&output));
        output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
    }
    // The same buttons in the same place as above the pages.
    assert_eq!(minimize(&output), in_window);
    let click = |app: &mut MusicApp, frame: &mut u32, point: egui::Pos2| {
        let mut last = None;
        for events in [
            vec![egui::Event::PointerMoved(point)],
            vec![egui::Event::PointerButton {
                pos: point,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            }],
            vec![egui::Event::PointerButton {
                pos: point,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            }],
        ] {
            last = Some(account_ui_frame(&ctx, app, size, frame, events));
        }
        last.unwrap()
    };
    // Close, the last of the window's buttons, where the header has it.
    let close = egui::pos2(
        size.x - f32::from(HEADER_MARGIN.right) - titlebar::CONTROLS_WIDTH / 6.0,
        f32::from(HEADER_MARGIN.top) + titlebar::CONTROL_HEIGHT * 0.5,
    );
    let output = click(&mut app, &mut frame, close);
    assert!(
        output.viewport_output[&egui::ViewportId::ROOT]
            .commands
            .iter()
            .any(|command| matches!(command, egui::ViewportCommand::Close))
    );
    assert!(
        app.lyrics.fullscreen,
        "Close is the window's, not the lyrics'"
    );
    // The lyrics' own exit stands in one row with the window's buttons, on
    // their left.
    let row = f32::from(HEADER_MARGIN.top) + titlebar::CONTROL_HEIGHT * 0.5;
    let exit = egui::pos2(
        size.x - f32::from(HEADER_MARGIN.right) - titlebar::CONTROLS_WIDTH - 16.0,
        row,
    );
    let output = click(&mut app, &mut frame, exit);
    assert!(!app.lyrics.fullscreen);
    assert!(!resizes_the_window(&output));
    // Turned off while the lyrics fill the window: leaving them still
    // restores nothing they did not change.
    app.set_lyrics_fullscreen(&ctx, true);
    app.fullscreen_in_window = false;
    let output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
    assert!(!resizes_the_window(&output));
    app.set_lyrics_fullscreen(&ctx, false);
    let output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
    assert!(!resizes_the_window(&output));
}

#[test]
fn the_player_hides_under_fullscreen_lyrics_only_once_its_setting_is_on() {
    let ctx = egui::Context::default();
    let mut app = prepared(&ctx, Language::English);
    let size = egui::vec2(1200.0, 760.0);
    let mut frame = 0;
    // The seek bar and volume capsules: drawn only by the player.
    let capsules = |output: &egui::FullOutput| {
        account_ui_shapes(output)
            .iter()
            .filter(|shape| crate::ui::seek_bar::painted_capsule(shape).is_some())
            .count()
    };
    let warm = |app: &mut MusicApp, frame: &mut u32| {
        let mut output = account_ui_frame(&ctx, app, size, frame, Vec::new());
        for _ in 0..3 {
            output = account_ui_frame(&ctx, app, size, frame, Vec::new());
        }
        output
    };
    app.set_lyrics_fullscreen(&ctx, true);
    assert!(!app.hide_player_in_fullscreen);
    assert!(capsules(&warm(&mut app, &mut frame)) > 0, "off by default");
    app.hide_player_in_fullscreen = true;
    let output = warm(&mut app, &mut frame);
    assert_eq!(capsules(&output), 0);
    // The lyrics take the room the player left.
    let text = account_ui_text_rect(&output, "Synthetic lyric line 2").unwrap();
    assert!(text.bottom() < size.y);
    // Outside fullscreen lyrics the player stays.
    app.set_lyrics_fullscreen(&ctx, false);
    assert!(capsules(&warm(&mut app, &mut frame)) > 0);
}

#[test]
fn the_hidden_fullscreen_player_slides_up_on_bottom_hover_and_hides_again() {
    let ctx = egui::Context::default();
    let mut app = prepared(&ctx, Language::English);
    let size = egui::vec2(1200.0, 760.0);
    let mut frame = 0;
    let capsules = |output: &egui::FullOutput| {
        account_ui_shapes(output)
            .iter()
            .filter(|shape| crate::ui::seek_bar::painted_capsule(shape).is_some())
            .count()
    };
    let step = |app: &mut MusicApp, frame: &mut u32, pos: egui::Pos2| {
        account_ui_frame(&ctx, app, size, frame, vec![egui::Event::PointerMoved(pos)])
    };
    app.hide_player_in_fullscreen = true;
    app.set_lyrics_fullscreen(&ctx, true);
    let middle = egui::pos2(size.x * 0.5, size.y * 0.4);
    let output = step(&mut app, &mut frame, middle);
    assert_eq!(capsules(&output), 0, "hidden while pointer is away");

    // Slowly entering the player bar's height after a long idle gap (time
    // jumps by >1 s in a single frame) must start smoothly from 0 rather than
    // snapping straight to 1.
    frame += 10;
    let upper_bar = egui::pos2(size.x * 0.5, size.y - 80.0);
    let _ = step(&mut app, &mut frame, upper_bar);
    let start_pos = app.lyrics.player_reveal.as_ref().unwrap().position;
    assert_eq!(
        start_pos, 0.0,
        "idle gap before hover must not snap the player open"
    );
    // Next frame advances by 0.1 s out of the default 0.20 s animation.
    let mid_output = step(&mut app, &mut frame, upper_bar);
    let mid_pos = app.lyrics.player_reveal.as_ref().unwrap().position;
    assert!(
        mid_pos > 0.0 && mid_pos < 1.0,
        "player should animate smoothly (position={mid_pos})"
    );
    let full_output = step(&mut app, &mut frame, upper_bar);
    assert_eq!(app.lyrics.player_reveal.as_ref().unwrap().position, 1.0);
    assert!(capsules(&full_output) > 0);
    let _ = mid_output;

    // Leaving the bar slides it back out of view.
    let hidden_output = (0..4)
        .map(|_| step(&mut app, &mut frame, middle))
        .last()
        .unwrap();
    assert_eq!(app.lyrics.player_reveal.as_ref().unwrap().position, 0.0);
    assert_eq!(capsules(&hidden_output), 0);

    // Turning off the `FullscreenPlayer` animation snaps it open immediately.
    let mut settings = crate::ui::animations::Settings::default();
    settings.set(
        crate::ui::animations::Kind::FullscreenPlayer,
        crate::ui::animations::Setting { on: false, ms: 200 },
    );
    crate::ui::animations::apply(settings);
    let snapped = step(&mut app, &mut frame, upper_bar);
    assert_eq!(app.lyrics.player_reveal.as_ref().unwrap().position, 1.0);
    assert!(capsules(&snapped) > 0);
    crate::ui::animations::apply(crate::ui::animations::Settings::default());
}

#[test]
fn late_lyrics_replies_never_replace_the_current_track_or_restart_after_close() {
    let ctx = egui::Context::default();
    let mut app = prepared(&ctx, Language::English);
    let query = app.lyrics.query.clone().unwrap();
    app.lyrics.data = None;
    app.lyrics.pending = Some(8);
    app.apply_lyrics_event(Event::Lyrics {
        id: 7,
        query: query.clone(),
        result: Ok(Arc::new(lyrics::test_data(2, true))),
    });
    assert!(app.lyrics.data.is_none() && app.lyrics.pending == Some(8));
    let mut other = query.clone();
    other.key = (42, 9);
    app.apply_lyrics_event(Event::Lyrics {
        id: 8,
        query: other,
        result: Ok(Arc::new(lyrics::test_data(2, true))),
    });
    assert!(app.lyrics.data.is_none());
    app.apply_lyrics_event(Event::Lyrics {
        id: 8,
        query,
        result: Ok(Arc::new(lyrics::test_data(2, true))),
    });
    assert_eq!(app.lyrics.data.as_ref().unwrap().lines.len(), 2);
    app.handle_lyrics_action(&ctx, lyrics_ui::Action::Close);
    app.poll_lyrics(&ctx);
    assert!(!app.lyrics.open && app.lyrics.pending.is_none() && app.lyrics.service.is_none());
}

#[test]
fn lyric_seek_uses_the_shared_player_position_and_fallbacks_are_plain_source_names() {
    let ctx = egui::Context::default();
    let mut app = prepared(&ctx, Language::English);
    app.handle_lyrics_action(&ctx, lyrics_ui::Action::Seek(42.5));
    assert_eq!(app.resume_position, Some(42.5));
    app.settings_open = true;
    app.settings_section = SettingsSection::Playback;
    app.settings_query = "musixmatch".into();
    let mut frame = 0;
    let size = egui::vec2(1040.0, 720.0);
    account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
    // Musixmatch chosen as in Settings: the service answers with it (a new
    // install starts on LRCLIB).
    app.configure_lyrics(&ctx, ConfigAction::Source(lyrics::Source::Musixmatch));
    for _ in 0..200 {
        account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
        if !app.lyrics.settings_busy
            && app
                .lyrics
                .status
                .is_some_and(|status| status.source == lyrics::Source::Musixmatch)
        {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    let output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
    let title = account_ui_text_rect(&output, "Fallback lyrics sources").unwrap();
    for retired in [
        "Renew Musixmatch token",
        "The Musixmatch token is ready.",
        "A Musixmatch token will be created when you first open lyrics.",
        "Fallback to VK",
        "Personal API key",
        "Anonymous access",
        "Musixmatch API key",
        "Save key",
    ] {
        assert!(
            account_ui_text_rect(&output, retired).is_none(),
            "{retired}"
        );
    }
    assert!(account_ui_text_rect(&output, "Normalize volume").is_none());
    // The fallbacks are the app's own check boxes, not egui's or switches:
    // a rounded 22-point square next to each label.
    let shapes = account_ui_shapes(&output);
    // Every source but the chosen one, none greyed out.
    // The chosen one is named once, in its own list above.
    let chosen = account_ui_text_rect(&output, "Musixmatch").unwrap();
    assert!(chosen.bottom() < title.top());
    for label in ["VK", "LRCLIB", "NetEase", "Genius"] {
        let text = account_ui_text_rect(&output, label).unwrap();
        assert!(text.top() > title.bottom(), "{label} is under the title");
        assert!(
            shapes
                .iter()
                .any(|shape| matches!(shape, egui::Shape::Rect(rect)
                if rect.rect.width() == 22.0 && rect.rect.height() == 22.0
                    && rect.corner_radius == 7.0.into()
                    && (rect.rect.center().y - text.center().y).abs() < 4.0
                    && rect.rect.right() < text.left())),
            "{label} has a check box"
        );
    }
}

#[test]
fn long_lyrics_only_paint_visible_lines_in_the_drawer_and_fullscreen() {
    for fullscreen in [false, true] {
        let ctx = egui::Context::default();
        let mut app = prepared(&ctx, Language::English);
        app.lyrics.data = Some(Arc::new(lyrics::test_data(1000, true)));
        app.lyrics.active = true;
        app.lyrics.open = true;
        app.lyrics.fullscreen = fullscreen;
        let size = egui::vec2(800.0, 540.0);
        let mut frame = 0;
        let mut output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
        for _ in 0..4 {
            output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
        }
        let rows: Vec<_> = account_ui_shapes(&output)
            .into_iter()
            .filter_map(|shape| match shape {
                egui::Shape::Text(text)
                    if text.galley.text().starts_with("Synthetic lyric line") =>
                {
                    Some(text)
                }
                _ => None,
            })
            .collect();
        assert!(!rows.is_empty() && rows.len() < 24);
        for row in rows {
            assert!(row.visual_bounding_rect().right() <= size.x + 1.0);
        }
    }
}

#[test]
fn lyric_button_sits_to_the_left_of_queue_in_both_player_layouts() {
    for compact in [false, true] {
        let ctx = egui::Context::default();
        let mut app = prepared(&ctx, Language::English);
        app.compact_seek_bar = compact;
        app.queue_ui.open = true;
        let size = egui::vec2(800.0, 540.0);
        let mut frame = 0;
        for _ in 0..4 {
            account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
        }
        let lyrics = egui::pos2(size.x - if compact { 184.0 } else { 213.0 }, size.y - 50.0);
        account_ui_click(&ctx, &mut app, size, &mut frame, lyrics);
        assert!(app.lyrics.open && app.lyrics.active && app.queue_ui.open);
        let queue = egui::pos2(size.x - if compact { 136.0 } else { 165.0 }, size.y - 50.0);
        account_ui_click(&ctx, &mut app, size, &mut frame, queue);
        assert!(!app.queue_ui.open && app.lyrics.open && app.lyrics.active);
        // The mini player's is left of both.
        let mini = lyrics - egui::vec2(36.0, 0.0);
        account_ui_click(&ctx, &mut app, size, &mut frame, mini);
        assert!(app.mini.open && app.window_reopen_requested());
    }
}

#[test]
fn fullscreen_draws_the_blurred_cover_backdrop_unless_settings_turn_it_off() {
    for animated in [true, false] {
        let ctx = egui::Context::default();
        let mut app = prepared(&ctx, Language::English);
        let url = "https://images.example.test/backdrop.jpg";
        app.playing.as_mut().unwrap().cover_url = Some(url.into());
        app.covers.seed_image_for_test(
            &ctx,
            url,
            512.0,
            egui::ColorImage::new(
                [32, 32],
                vec![egui::Color32::from_rgb(200, 40, 90); 32 * 32],
            ),
        );
        app.animated_backdrop = animated;
        app.lyrics.open = true;
        app.set_lyrics_fullscreen(&ctx, true);
        let size = egui::vec2(1200.0, 760.0);
        let mut frame = 0;
        for _ in 0..3 {
            let output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
            // Under it no colour of the theme, which would flash through.
            let grounds = account_ui_shapes(&output)
                .into_iter()
                .filter(|shape| {
                    matches!(shape, egui::Shape::Rect(rect)
                        if rect.fill == egui::Color32::from_gray(18) && rect.rect.width() == size.x)
                })
                .count();
            assert_eq!(grounds, usize::from(animated));
        }
        assert_eq!(
            app.lyrics.backdrop.cover(),
            animated.then_some(url),
            "animated={animated}"
        );
    }
}

#[test]
fn player_bar_shows_a_hand_only_on_its_cover_title_and_artists() {
    let ctx = egui::Context::default();
    let mut app = prepared(&ctx, Language::English);
    let size = egui::vec2(1200.0, 760.0);
    let mut frame = 0;
    let hover = |app: &mut MusicApp, frame: &mut u32, point: egui::Pos2| {
        account_ui_frame(
            &ctx,
            app,
            size,
            frame,
            vec![egui::Event::PointerMoved(point)],
        );
        account_ui_frame(
            &ctx,
            app,
            size,
            frame,
            vec![egui::Event::PointerMoved(point)],
        )
        .platform_output
        .cursor_icon
    };
    let mut output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
    for _ in 0..3 {
        output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
    }
    // The same title also shows in the track list: the player's is lowest.
    let title = account_ui_shapes(&output)
        .into_iter()
        .filter_map(|shape| match shape {
            egui::Shape::Text(text) if text.galley.text() == "LYRICS_TRACK" => {
                Some(text.visual_bounding_rect())
            }
            _ => None,
        })
        .max_by(|a, b| a.center().y.total_cmp(&b.center().y))
        .expect("the player's title");
    assert_eq!(
        hover(&mut app, &mut frame, title.center()),
        egui::CursorIcon::PointingHand
    );
    // The play button sits in the middle of the bar, level with the title.
    let play = egui::pos2(size.x * 0.5, title.center().y);
    assert_eq!(hover(&mut app, &mut frame, play), egui::CursorIcon::Default);
    // egui takes the seek bar as hovered a few points past its edge, into
    // the bar's bottom padding: the arrow there too.
    let bottom = egui::pos2(size.x * 0.5, size.y - 5.0);
    assert_eq!(
        hover(&mut app, &mut frame, bottom),
        egui::CursorIcon::Default
    );
}

#[test]
fn the_player_cover_toggles_fullscreen_lyrics_once_its_setting_is_on() {
    let ctx = egui::Context::default();
    let mut app = prepared(&ctx, Language::English);
    let size = egui::vec2(1200.0, 760.0);
    let mut frame = 0;
    // The player's cover: the 40-point square at the bottom of the window.
    let cover = |output: &egui::FullOutput| {
        account_ui_shapes(output)
            .into_iter()
            .filter_map(|shape| match shape {
                egui::Shape::Rect(rect)
                    if (rect.rect.width() - 40.0).abs() < 0.5
                        && (rect.rect.height() - 40.0).abs() < 0.5 =>
                {
                    Some(rect.rect)
                }
                _ => None,
            })
            .max_by(|a, b| a.center().y.total_cmp(&b.center().y))
            .expect("the player's cover")
    };
    let overlays = |output: &egui::FullOutput, cover: egui::Rect| {
        account_ui_shapes(output)
            .into_iter()
            .filter(|shape| {
                matches!(shape, egui::Shape::Rect(rect)
                    if rect.rect == cover && rect.fill == egui::Color32::from_black_alpha(165))
            })
            .count()
    };
    let mut output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
    for _ in 0..3 {
        output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
    }
    let rect = cover(&output);
    let point = rect.center();
    let click = |app: &mut MusicApp, frame: &mut u32| {
        for events in [
            vec![egui::Event::PointerMoved(point)],
            vec![egui::Event::PointerButton {
                pos: point,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            }],
            vec![egui::Event::PointerButton {
                pos: point,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            }],
        ] {
            account_ui_frame(&ctx, app, size, frame, events);
        }
    };
    // Turned off: the cover keeps opening the album, without the icon.
    assert!(!app.cover_opens_fullscreen);
    let hovered = account_ui_frame(
        &ctx,
        &mut app,
        size,
        &mut frame,
        vec![egui::Event::PointerMoved(point)],
    );
    assert_eq!(overlays(&hovered, rect), 0);
    click(&mut app, &mut frame);
    assert!(!app.lyrics.fullscreen);

    app.cover_opens_fullscreen = true;
    account_ui_frame(
        &ctx,
        &mut app,
        size,
        &mut frame,
        vec![egui::Event::PointerMoved(point)],
    );
    let hovered = account_ui_frame(
        &ctx,
        &mut app,
        size,
        &mut frame,
        vec![egui::Event::PointerMoved(point)],
    );
    assert_eq!(
        overlays(&hovered, rect),
        1,
        "the darkened cover under its icon"
    );
    assert_eq!(
        hovered.platform_output.cursor_icon,
        egui::CursorIcon::PointingHand
    );
    click(&mut app, &mut frame);
    assert!(app.lyrics.fullscreen && app.lyrics.open);
    // The same cover, under the fullscreen lyrics, goes back.
    let output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
    assert_eq!(cover(&output), rect);
    click(&mut app, &mut frame);
    assert!(!app.lyrics.fullscreen);
}

#[test]
fn richer_metadata_for_the_same_track_keeps_its_lyrics_and_their_search() {
    let ctx = egui::Context::default();
    let mut app = prepared(&ctx, Language::English);
    app.lyrics.open = true;
    app.lyrics.active = true;
    // Opening fullscreen fills in the album: the lyrics found stay.
    if let Some(track) = &mut app.playing {
        track.album = Some(crate::model::AlbumRef {
            owner_id: -1,
            id: 5,
            title: "Filled in later".into(),
            access_key: None,
            cover_url: None,
        });
    }
    app.poll_lyrics(&ctx);
    assert_eq!(app.lyrics.data.as_ref().unwrap().lines.len(), 18);
    assert!(app.lyrics.pending.is_none());
    assert_eq!(app.lyrics.query.as_ref().unwrap().album, "Filled in later");
    // A search under way is not restarted either, and its reply lands.
    let asked = app.lyrics.query.clone().unwrap();
    app.lyrics.data = None;
    app.lyrics.pending = Some(3);
    if let Some(track) = &mut app.playing {
        track.artist = "Synthetic artist, credited".into();
    }
    app.poll_lyrics(&ctx);
    assert_eq!(app.lyrics.pending, Some(3));
    app.apply_lyrics_event(Event::Lyrics {
        id: 3,
        query: asked,
        result: Ok(Arc::new(lyrics::test_data(4, true))),
    });
    assert_eq!(app.lyrics.data.as_ref().unwrap().lines.len(), 4);
    // Another track still starts over (no search is started here: tests
    // never run the lyrics service).
    app.lyrics.settings_busy = true;
    if let Some(track) = &mut app.playing {
        track.id += 1;
    }
    app.poll_lyrics(&ctx);
    assert!(app.lyrics.data.is_none() && app.lyrics.service.is_none());
}

fn searching(ctx: &egui::Context) -> (MusicApp, Query) {
    let mut app = prepared(ctx, Language::English);
    app.lyrics.open = true;
    app.lyrics.active = true;
    app.lyrics.data = None;
    app.lyrics.pending = Some(8);
    let query = app.lyrics.query.clone().unwrap();
    (app, query)
}

fn plain(query: &Query, lyrics: &Arc<lyrics::Lyrics>) -> Event {
    Event::Provisional {
        id: 8,
        query: query.clone(),
        lyrics: lyrics.clone(),
    }
}

fn answered(query: &Query, lyrics: &Arc<lyrics::Lyrics>) -> Event {
    Event::Lyrics {
        id: 8,
        query: query.clone(),
        result: Ok(lyrics.clone()),
    }
}

#[test]
fn plain_lyrics_show_while_timed_ones_are_looked_for_and_give_way_to_them() {
    for fullscreen in [false, true] {
        let ctx = egui::Context::default();
        let (mut app, query) = searching(&ctx);
        app.lyrics.fullscreen = fullscreen;
        app.resume_position = Some(300.0);
        let size = egui::vec2(1200.0, 760.0);
        let mut frame = 0;
        let mut frames = |app: &mut MusicApp, count: u32| {
            let mut output = account_ui_frame(&ctx, app, size, &mut frame, Vec::new());
            for _ in 1..count {
                output = account_ui_frame(&ctx, app, size, &mut frame, Vec::new());
            }
            output
        };
        let output = frames(&mut app, 3);
        let rings: Vec<_> = account_ui_shapes(&output)
            .into_iter()
            .filter_map(crate::ui::spinner::painted_ring)
            .collect();
        assert!(
            crate::app::tests::loading_ring(&output).is_some(),
            "{fullscreen} {rings:?}"
        );
        app.receive_lyrics_event(&ctx, plain(&query, &Arc::new(lyrics::test_data(80, false))));
        assert_eq!(app.lyrics.pending, Some(8), "still searching");
        let output = frames(&mut app, 3);
        // From the top, with no sign of the search left.
        assert!(crate::app::tests::loading_ring(&output).is_none());
        assert!(account_ui_text_rect(&output, "Synthetic lyric line 0").is_some());
        // Metadata filled in meanwhile does not lose the final answer.
        app.playing.as_mut().unwrap().artist = "Synthetic artist, credited".into();
        frames(&mut app, 1);
        app.receive_lyrics_event(
            &ctx,
            answered(&query, &Arc::new(lyrics::test_data(80, true))),
        );
        assert!(app.lyrics.pending.is_none() && !app.lyrics.provisional);
        assert!(app.lyrics.data.as_ref().unwrap().synced);
        // The usual timed view: at the current line, which it follows.
        let output = frames(&mut app, 12);
        let line = account_ui_text_rect(&output, "Synthetic lyric line 30").unwrap();
        assert!(
            (200.0..560.0).contains(&line.center().y),
            "fullscreen {fullscreen}: {line:?}"
        );
        assert!(account_ui_text_rect(&output, "Follow current line").is_none());
        assert_eq!(
            app.lyrics.query.as_ref().unwrap().artists,
            "Synthetic artist, credited"
        );
    }
}

#[test]
fn nothing_moves_when_no_better_lyrics_are_found() {
    let ctx = egui::Context::default();
    let (mut app, query) = searching(&ctx);
    let found = Arc::new(lyrics::test_data(80, false));
    app.receive_lyrics_event(&ctx, plain(&query, &found));
    let size = egui::vec2(1200.0, 760.0);
    let mut frame = 0;
    account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
    // Read further down meanwhile.
    let over = egui::pos2(size.x - 120.0, size.y * 0.5);
    account_ui_frame(
        &ctx,
        &mut app,
        size,
        &mut frame,
        vec![
            egui::Event::PointerMoved(over),
            egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: egui::vec2(0.0, -600.0),
                phase: egui::TouchPhase::Move,
                modifiers: egui::Modifiers::NONE,
            },
        ],
    );
    let mut output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
    for _ in 0..20 {
        output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
    }
    assert!(account_ui_text_rect(&output, "Synthetic lyric line 0").is_none());
    let label = (1..80)
        .map(|index| format!("Synthetic lyric line {index}"))
        .find(|label| {
            account_ui_text_rect(&output, label).is_some_and(|rect| rect.top() > size.y * 0.3)
        })
        .expect("scrolled further down");
    let line = account_ui_text_rect(&output, &label);
    // The same lyrics end the search, or the same found anew by a search
    // started again.
    for result in [found.clone(), Arc::new(lyrics::test_data(80, false))] {
        app.lyrics.pending = Some(8);
        app.lyrics.provisional = true;
        app.receive_lyrics_event(&ctx, answered(&query, &result));
        assert!(app.lyrics.pending.is_none() && !app.lyrics.provisional);
        for _ in 0..3 {
            output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
            assert_eq!(account_ui_text_rect(&output, &label), line);
        }
    }
}

#[test]
fn provisional_lyrics_never_outlive_their_track_nor_replace_lyrics_on_screen() {
    let ctx = egui::Context::default();
    let (mut app, query) = searching(&ctx);
    let found = Arc::new(lyrics::test_data(5, false));
    // An older search, or another track's.
    app.lyrics.pending = Some(9);
    app.receive_lyrics_event(&ctx, plain(&query, &found));
    assert!(app.lyrics.data.is_none());
    app.lyrics.pending = Some(8);
    app.receive_lyrics_event(&ctx, plain(&query, &found));
    assert!(app.lyrics.provisional);
    // The track changes: neither these nor their final answer stay.
    app.lyrics.settings_busy = true;
    app.playing.as_mut().unwrap().id += 1;
    app.poll_lyrics(&ctx);
    assert!(app.lyrics.data.is_none() && !app.lyrics.provisional);
    app.receive_lyrics_event(&ctx, plain(&query, &found));
    app.receive_lyrics_event(&ctx, answered(&query, &found));
    assert!(app.lyrics.data.is_none());

    // Reloading timed lyrics: they stay until the final answer.
    let (mut app, query) = searching(&ctx);
    app.lyrics.data = Some(Arc::new(lyrics::test_data(18, true)));
    app.receive_lyrics_event(&ctx, plain(&query, &found));
    assert!(app.lyrics.data.as_ref().unwrap().synced && !app.lyrics.provisional);
    app.receive_lyrics_event(&ctx, answered(&query, &found));
    assert!(!app.lyrics.data.as_ref().unwrap().synced);
}

#[test]
fn a_search_canceled_after_plain_lyrics_starts_again() {
    let ctx = egui::Context::default();
    let (mut app, query) = searching(&ctx);
    app.receive_lyrics_event(&ctx, plain(&query, &Arc::new(lyrics::test_data(5, false))));
    app.handle_lyrics_action(&ctx, lyrics_ui::Action::Close);
    assert!(app.lyrics.pending.is_none());
    // Opened again: the plain lyrics still show, timed ones are looked for.
    app.toggle_lyrics(&ctx);
    assert!(app.lyrics.open && app.lyrics.pending.is_some());
    assert_eq!(app.lyrics.data.as_ref().unwrap().lines.len(), 5);
    // Once it has ended, reopening asks nothing.
    app.lyrics.pending = Some(8);
    app.receive_lyrics_event(
        &ctx,
        answered(&query, &Arc::new(lyrics::test_data(5, false))),
    );
    app.toggle_lyrics(&ctx);
    app.toggle_lyrics(&ctx);
    assert!(app.lyrics.open && app.lyrics.pending.is_none());
}

#[test]
fn timed_lyrics_wait_for_the_selection_in_the_plain_ones_to_end() {
    let ctx = egui::Context::default();
    let (mut app, query) = searching(&ctx);
    app.receive_lyrics_event(&ctx, plain(&query, &Arc::new(lyrics::test_data(18, false))));
    let size = egui::vec2(1200.0, 760.0);
    let mut frame = 0;
    let mut output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
    for _ in 0..3 {
        output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
    }
    let line = |index: usize| {
        account_ui_text_rect(&output, &format!("Synthetic lyric line {index}")).unwrap()
    };
    let (start, end) = (line(2).left_center(), line(4).right_center());
    let button = |pos, pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    let press = vec![egui::Event::PointerMoved(start), button(start, true)];
    account_ui_frame(&ctx, &mut app, size, &mut frame, press);
    let timed = Arc::new(lyrics::test_data(12, true));
    app.receive_lyrics_event(&ctx, answered(&query, &timed));
    let drag = vec![egui::Event::PointerMoved(end)];
    account_ui_frame(&ctx, &mut app, size, &mut frame, drag);
    assert!(
        !app.lyrics.data.as_ref().unwrap().synced,
        "not mid-selection"
    );
    let released = vec![button(end, false)];
    let output = account_ui_frame(&ctx, &mut app, size, &mut frame, released);
    let copied = output.platform_output.commands.iter().any(|command| {
        matches!(command, egui::OutputCommand::CopyText(text) if text.lines().count() == 3)
    });
    assert!(copied, "the selection is copied whole");
    assert!(!app.lyrics.data.as_ref().unwrap().synced);
    // Copied and faded: the timed ones come by themselves, the window woken
    // for each frame until then.
    for _ in 0..12 {
        if app.lyrics.held.is_none() {
            break;
        }
        let output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
        let delay = output.viewport_output[&egui::ViewportId::ROOT].repaint_delay;
        assert!(app.lyrics.held.is_none() || delay.is_zero());
    }
    assert!(Arc::ptr_eq(app.lyrics.data.as_ref().unwrap(), &timed));
    assert!(app.lyrics.held.is_none() && app.lyrics.pending.is_none());

    // Waiting for a selection, they are still dropped with their track.
    let (mut app, query) = searching(&ctx);
    app.lyrics.provisional = true;
    app.lyrics.data = Some(Arc::new(lyrics::test_data(18, false)));
    app.lyrics.held = Some(answered(&query, &timed));
    app.lyrics.clear_track();
    assert!(app.lyrics.held.is_none());
}

#[test]
fn every_track_playing_in_fullscreen_fetches_its_large_cover_once_even_if_fetched_before() {
    let ctx = egui::Context::default();
    let mut app = prepared(&ctx, Language::English);
    let first = app.playing.as_ref().unwrap().key();
    // Fetched long ago for another copy of the track (My music dates).
    app.metadata_attempted.insert(first);
    assert_eq!(app.fullscreen_metadata_key(), None, "only in fullscreen");
    app.lyrics.fullscreen = true;
    assert_eq!(app.fullscreen_metadata_key(), Some(first));
    assert!(!app.metadata_attempted.contains(&first), "fetched afresh");
    // Sent: not again for the same track.
    app.metadata_attempted.insert(first);
    app.fullscreen_metadata = Some(first);
    assert_eq!(app.fullscreen_metadata_key(), None);
    // The next track starts on its own: it is fetched too.
    let mut next = page(1, &[8]).items.remove(0);
    next.title = "NEXT".into();
    app.metadata_attempted.insert(next.key());
    app.playing = Some(next.clone());
    assert_eq!(app.fullscreen_metadata_key(), Some(next.key()));
    // Leaving fullscreen forgets it, so opening it again fetches once more.
    app.fullscreen_metadata = Some(next.key());
    app.lyrics.fullscreen = false;
    assert_eq!(app.fullscreen_metadata_key(), None);
    assert_eq!(app.fullscreen_metadata, None);
}

#[test]
fn late_playback_resolve_keeps_the_large_album_cover_fetched_meanwhile() {
    let ctx = egui::Context::default();
    let mut app = prepared(&ctx, Language::English);
    let mut stale = app.playing.clone().unwrap();
    stale.album = Some(crate::model::AlbumRef {
        id: 11,
        owner_id: -5,
        title: "Album".into(),
        access_key: None,
        cover_url: Some("https://sun9-1.vkuserphoto.ru/impg/AAAA/small.jpg".into()),
    });
    let large_url = "https://sun9-1.vkuserphoto.ru/impg/BBBB/large.jpg";
    let mut enriched = stale.clone();
    enriched.album.as_mut().unwrap().cover_url = Some(large_url.into());
    app.playing = Some(enriched);

    let (sender, receiver) = mpsc::sync_channel(1);
    sender
        .send(Ok(ResolvedTrack {
            stand_in: false,
            cache_key: CacheKey {
                account_id: 42,
                owner_id: stale.owner_id,
                track_id: stale.id,
                duration: stale.duration,
                format: crate::audio::quality::Format::Mp3,
            },
            track: stale,
            link: None.into(),
        }))
        .unwrap();
    app.playback_pending = Some(receiver);
    app.poll_playback(&ctx);

    assert_eq!(
        app.playing
            .as_ref()
            .and_then(|t| t.album.as_ref())
            .and_then(|a| a.cover_url.as_deref()),
        Some(large_url),
    );
    assert_eq!(
        app.recent
            .first()
            .and_then(|t| t.album.as_ref())
            .and_then(|a| a.cover_url.as_deref()),
        Some(large_url),
    );
}

#[test]
fn the_panels_track_title_and_artists_are_centred_on_its_cover() {
    for explicit in [false, true] {
        let ctx = egui::Context::default();
        let mut app = prepared(&ctx, Language::English);
        app.lyrics.active = true;
        app.lyrics.open = true;
        if let Some(track) = &mut app.playing {
            // No descenders: their tails would move the measured edge.
            track.title = "Little title".into();
            track.artist = "Hello".into();
            track.explicit = explicit;
        }
        let size = egui::vec2(1280.0, 800.0);
        let mut frame = 0;
        let mut output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
        for _ in 0..5 {
            output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
        }
        let in_panel = |caption: &str| {
            account_ui_shapes(&output)
                .into_iter()
                .find_map(|shape| match shape {
                    egui::Shape::Text(text)
                        if text.galley.text() == caption
                            && text.visual_bounding_rect().left() > size.x * 0.6
                            && text.visual_bounding_rect().top() < 300.0 =>
                    {
                        Some(text.visual_bounding_rect())
                    }
                    _ => None,
                })
                .unwrap_or_else(|| panic!("{caption} in the lyrics panel"))
        };
        let title = in_panel("Little title");
        let artist = in_panel("Hello");
        let cover = account_ui_shapes(&output)
            .into_iter()
            .map(|shape| shape.visual_bounding_rect())
            .find(|rect| {
                (rect.width() - 40.0).abs() < 0.6
                    && (rect.height() - 40.0).abs() < 0.6
                    && rect.right() < title.left()
                    && (rect.center().y - title.center().y).abs() < 25.0
            })
            .expect("the panel's cover");
        let top = title.top() - cover.top();
        let bottom = cover.bottom() - artist.bottom();
        assert!(
            (top - bottom).abs() <= 1.0,
            "explicit {explicit}: top {top}, bottom {bottom}"
        );
    }
}

/// The painted name of a source beside the title: its rect and the text,
/// which may be cut short.
fn source_beside_title(output: &egui::FullOutput, name: &str) -> Option<egui::Rect> {
    account_ui_shapes(output)
        .into_iter()
        .find_map(|shape| match shape {
            egui::Shape::Text(text)
                if text.galley.text() == name && text.pos.y < 200.0 && text.pos.x > 0.0 =>
            {
                Some(text.galley.mesh_bounds.translate(text.pos.to_vec2()))
            }
            _ => None,
        })
}

#[test]
fn the_source_beside_the_title_opens_the_list_and_picks_another_in_both_places() {
    for fullscreen in [false, true] {
        let ctx = egui::Context::default();
        let mut app = prepared(&ctx, Language::Russian);
        app.lyrics.open = true;
        app.lyrics.active = true;
        app.lyrics.fullscreen = fullscreen;
        let size = egui::vec2(1200.0, 760.0);
        let mut frame = 0;
        let output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
        assert!(
            source_beside_title(&output, "LRCLIB").is_none(),
            "nothing to say until the settings are read"
        );
        // Chosen in Settings is one source, the lyrics came from another.
        app.lyrics.status = Some(Status {
            source: Source::NetEase,
            ..Default::default()
        });
        let mut found = lyrics::test_data(18, true);
        found.source = Some(Source::Lrclib);
        app.lyrics.data = Some(Arc::new(found));
        let mut output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
        for _ in 0..8 {
            output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
        }
        let name = source_beside_title(&output, "LRCLIB").expect("where they are from");
        let title = source_beside_title(&output, "Текст").expect("the title");
        assert!(name.left() > title.right() && name.left() < title.right() + 16.0);
        assert!(
            (name.center().y - title.center().y).abs() <= 1.0,
            "{name:?} beside {title:?}"
        );
        account_ui_click(&ctx, &mut app, size, &mut frame, name.center());
        let mut listed = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
        for _ in 0..3 {
            listed = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
        }
        let rows: Vec<_> = ["NetEase", "VK", "Musixmatch", "Genius"]
            .map(|name| account_ui_text_rect(&listed, name).expect(name))
            .into();
        assert!(rows.windows(2).all(|pair| pair[0].top() < pair[1].top()));
        assert!(rows[0].top() > name.bottom(), "the list is under the name");
        account_ui_click(&ctx, &mut app, size, &mut frame, rows[3].center());
        assert_eq!(app.lyrics.picked, Some(Source::Genius));
        assert!(app.lyrics.data.is_none() && !app.lyrics.settings_busy);
        assert_eq!(app.lyrics.fullscreen, fullscreen);
        assert_eq!(app.lyrics.source(), Some(Source::Genius));
        assert_eq!(
            app.lyrics.status.unwrap().source,
            Source::NetEase,
            "the settings stay"
        );
    }
}

#[test]
fn a_picked_source_with_nothing_says_so_and_holds_only_for_its_track() {
    let ctx = egui::Context::default();
    let (mut app, query) = searching(&ctx);
    app.lyrics.status = Some(Status {
        source: Source::Lrclib,
        ..Default::default()
    });
    app.lyrics.picked = Some(Source::Genius);
    app.receive_lyrics_event(
        &ctx,
        Event::Lyrics {
            id: 8,
            query,
            result: Err(Error::NotFound),
        },
    );
    let size = egui::vec2(1200.0, 760.0);
    let mut frame = 0;
    let mut output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
    for _ in 0..8 {
        output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
    }
    assert!(source_beside_title(&output, "Genius").is_some());
    let reason = Error::NotFound.message(Language::English);
    assert!(account_ui_text_rect(&output, reason).is_some());
    // The next track has the one from the settings again.
    app.lyrics.clear_track();
    assert_eq!(app.lyrics.source(), Some(Source::Lrclib));
}

#[test]
fn a_long_source_name_never_reaches_the_buttons_of_the_narrowest_panel() {
    let ctx = egui::Context::default();
    let mut app = prepared(&ctx, Language::English);
    app.lyrics.open = true;
    app.lyrics.active = true;
    app.panel_widths[1] = RIGHT_PANEL_WIDTHS.0;
    app.lyrics.status = Some(Status {
        source: Source::Musixmatch,
        ..Default::default()
    });
    let size = egui::vec2(1200.0, 760.0);
    let mut frame = 0;
    let mut output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
    for _ in 0..8 {
        output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
    }
    let title = source_beside_title(&output, "Lyrics").unwrap();
    let name = source_beside_title(&output, "Musixmatch").unwrap();
    // The card's margins, then its three buttons.
    let buttons = size.x - 8.0 - 12.0 - 28.0 - 68.0;
    assert!(
        name.left() > title.right() && name.right() + 16.0 < buttons + 4.0,
        "{name:?}"
    );
}

#[test]
fn a_fallback_dragged_to_the_top_of_its_list_is_the_first_one_asked() {
    use lyrics::Source;
    let ctx = egui::Context::default();
    let mut app = prepared(&ctx, Language::English);
    app.settings_open = true;
    app.settings_section = SettingsSection::Playback;
    app.settings_query = "musixmatch".into();
    let size = egui::vec2(1040.0, 720.0);
    let mut frame = 0;
    let mut output = egui::FullOutput::default();
    for _ in 0..60 {
        output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    let order = app.lyrics.status.unwrap().order;
    assert_eq!(order, Source::ALL);
    let centre = |label| account_ui_text_rect(&output, label).unwrap().center();
    let (from, to) = (centre("Genius"), centre("VK") - egui::vec2(0.0, 4.0));
    let press = |pos, pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    for events in [
        vec![egui::Event::PointerMoved(from)],
        vec![press(from, true)],
        vec![egui::Event::PointerMoved(from - egui::vec2(0.0, 20.0))],
        vec![egui::Event::PointerMoved(to)],
        vec![press(to, false)],
    ] {
        account_ui_frame(&ctx, &mut app, size, &mut frame, events);
    }
    let status = app.lyrics.status.unwrap();
    let asked = [
        Source::Genius,
        Source::Vk,
        Source::Musixmatch,
        Source::Lrclib,
        Source::NetEase,
    ];
    assert_eq!(status.order, asked);
    assert!(
        asked.iter().all(|source| status.fallback(*source)),
        "no box changed"
    );
}
