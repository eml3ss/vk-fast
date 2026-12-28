use super::*;
use crate::app::tests::{
    account_ui_frame, account_ui_shapes, account_ui_text_rect, page, search_test_app,
};

const WINDOW: egui::Vec2 = egui::vec2(SIDE, SIDE);

/// A paused track with two more after it, shown in the mini player.
fn mini(ctx: &egui::Context) -> (MusicApp, impl Sized) {
    let mut app = search_test_app(ctx);
    app.demo = false;
    let (player, commands) = Player::test_paused(200, 73.0);
    app.player = player;
    let mut tracks = page(3, &[1, 2, 3]).items;
    for (track, title) in tracks.iter_mut().zip(["First", "Second", "Third"]) {
        track.title = title.into();
        track.duration = 200;
        track.artist = format!("{title} artist");
    }
    app.library.tracks = tracks.clone();
    app.library.exhausted = true;
    app.playing = Some(tracks[0].clone());
    app.selected = Some(tracks[0].key());
    app.play_queue = Some(tracks);
    app.synchronize_order();
    app.set_mini_player(ctx, true);
    app.window_reopen = false;
    app.mini.window_made(ctx);
    (app, commands)
}

fn moved(position: egui::Pos2) -> Vec<egui::Event> {
    vec![egui::Event::PointerMoved(position)]
}

fn button(position: egui::Pos2, pressed: bool) -> Vec<egui::Event> {
    vec![
        egui::Event::PointerMoved(position),
        egui::Event::PointerButton {
            pos: position,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        },
    ]
}

fn commands(output: &egui::FullOutput) -> &[egui::ViewportCommand] {
    &output.viewport_output[&egui::ViewportId::ROOT].commands
}

/// Moves over `position`, then presses and lets go; the frames' commands.
fn click(
    ctx: &egui::Context,
    app: &mut MusicApp,
    size: egui::Vec2,
    tick: &mut u32,
    position: egui::Pos2,
) -> Vec<egui::ViewportCommand> {
    account_ui_frame(ctx, app, size, tick, moved(position));
    let mut sent = Vec::new();
    for pressed in [true, false] {
        let output = account_ui_frame(ctx, app, size, tick, button(position, pressed));
        sent.extend_from_slice(commands(&output));
    }
    sent
}

/// The middle of one of the seven buttons under the seek bar.
fn control(size: egui::Vec2, panel: bool, index: u8) -> egui::Pos2 {
    let window = egui::Rect::from_min_size(egui::Pos2::ZERO, size);
    let controls = places(window, panel).controls;
    let ends = (controls.left() + 9.0)..=(controls.right() - 9.0);
    let x = egui::lerp(ends, f32::from(index) / 6.0);
    egui::pos2(x, controls.top() + 103.0)
}

#[test]
fn the_mini_player_replaces_the_window_and_gives_it_back_with_playback_kept() {
    let ctx = egui::Context::default();
    let (mut app, _commands) = mini(&ctx);
    let key = app.playing.as_ref().unwrap().key();
    let made = app.mini_window().unwrap();
    assert_eq!(made.size, WINDOW * ctx.zoom_factor());
    assert!(made.on_top);
    let mut tick = 0;
    let close = egui::pos2(SIDE - 22.0, 22.0);
    let sent = click(&ctx, &mut app, WINDOW, &mut tick, close);
    assert_eq!(sent, [egui::ViewportCommand::Close]);
    assert!(app.window_reopen_requested());
    assert_eq!(app.mini_window(), None);
    assert_eq!(app.playing.as_ref().unwrap().key(), key);
    assert_eq!(app.player.snapshot().state, PlaybackState::Paused);
}

#[test]
fn at_rest_only_the_cover_shows_and_the_pointer_brings_the_controls() {
    let ctx = egui::Context::default();
    let (mut app, _commands) = mini(&ctx);
    let mut tick = 0;
    let output = account_ui_frame(&ctx, &mut app, WINDOW, &mut tick, Vec::new());
    assert!(account_ui_text_rect(&output, "First").is_none());
    let over = moved(egui::pos2(150.0, 60.0));
    let mut output = account_ui_frame(&ctx, &mut app, WINDOW, &mut tick, over);
    for _ in 0..4 {
        output = account_ui_frame(&ctx, &mut app, WINDOW, &mut tick, Vec::new());
    }
    let title = account_ui_text_rect(&output, "First").unwrap();
    let artist = account_ui_text_rect(&output, "First artist").unwrap();
    let elapsed = account_ui_text_rect(&output, "1:13").unwrap();
    // One edge for the title, the artist and the time, all in the window.
    assert!((title.left() - artist.left()).abs() < 2.0);
    assert!((title.left() - elapsed.left()).abs() < 2.0);
    assert!(title.bottom() < artist.bottom() && artist.bottom() < elapsed.top());
    assert!(title.top() > SIDE * 0.5);
    for _ in 0..8 {
        let left = vec![egui::Event::PointerGone];
        output = account_ui_frame(&ctx, &mut app, WINDOW, &mut tick, left);
    }
    assert!(account_ui_text_rect(&output, "First").is_none());
}

#[test]
fn the_eye_keeps_the_controls_shown_but_the_corner_buttons_still_hide() {
    let ctx = egui::Context::default();
    let (mut app, _commands) = mini(&ctx);
    let mut tick = 0;
    let eye = corner(egui::Rect::from_min_size(egui::Pos2::ZERO, WINDOW), 1);
    let mut title_at_rest = |app: &mut MusicApp| {
        let mut output = None;
        for _ in 0..8 {
            let left = vec![egui::Event::PointerGone];
            output = Some(account_ui_frame(&ctx, app, WINDOW, &mut tick, left));
        }
        let output = output.unwrap();
        let shown = account_ui_text_rect(&output, "First").is_some();
        // The dark circles under the two corner buttons.
        let corners = account_ui_shapes(&output).into_iter().any(|shape| {
            matches!(shape, egui::Shape::Circle(circle)
                if circle.radius == 14.0 && circle.center.y == 22.0)
        });
        assert!(!corners);
        click(&ctx, app, WINDOW, &mut tick, eye);
        shown
    };
    assert!(!title_at_rest(&mut app));
    assert!(app.mini.controls_stay);
    assert!(title_at_rest(&mut app));
    assert!(!app.mini.controls_stay);
    assert!(!title_at_rest(&mut app));
}

#[test]
fn the_pin_lets_the_window_under_others_and_back_and_is_hidden_on_wayland() {
    use crate::platform::volume_keys::{Support, TEST_SUPPORT};
    use egui::{ViewportCommand, WindowLevel};
    let ctx = egui::Context::default();
    let (mut app, _commands) = mini(&ctx);
    let mut tick = 0;
    let pin = corner(egui::Rect::from_min_size(egui::Pos2::ZERO, WINDOW), 2);
    for (level, on_top) in [
        (WindowLevel::Normal, false),
        (WindowLevel::AlwaysOnTop, true),
    ] {
        let sent = click(&ctx, &mut app, WINDOW, &mut tick, pin);
        assert_eq!(sent, [ViewportCommand::WindowLevel(level)]);
        // A window made anew, after the main one, keeps the choice.
        assert_eq!(app.mini_window().unwrap().on_top, on_top);
    }
    // There the sound stands in its place.
    TEST_SUPPORT.with(|support| support.set(Support::Wayland));
    for _ in 0..6 {
        account_ui_frame(&ctx, &mut app, WINDOW, &mut tick, moved(pin));
    }
    let slider = ctx.read_response(volume_id());
    TEST_SUPPORT.with(|support| support.set(Support::Available));
    assert_eq!(slider.unwrap().rect.center().x, pin.x);
}

#[test]
fn the_cover_drags_the_window_and_the_controls_do_not() {
    let ctx = egui::Context::default();
    let (mut app, _commands) = mini(&ctx);
    let mut tick = 0;
    let cover = egui::pos2(150.0, 80.0);
    // A quick second press must not maximize a window of one size.
    for _ in 0..2 {
        let sent = click(&ctx, &mut app, WINDOW, &mut tick, cover);
        assert_eq!(sent, [egui::ViewportCommand::StartDrag]);
    }
    let play = control(WINDOW, false, 3);
    assert!(click(&ctx, &mut app, WINDOW, &mut tick, play).is_empty());
}

#[test]
fn the_queue_opens_below_the_cover_without_moving_it_and_plays_a_row() {
    let ctx = egui::Context::default();
    let (mut app, _commands) = mini(&ctx);
    let mut tick = 0;
    let queue = control(WINDOW, false, 6);
    click(&ctx, &mut app, WINDOW, &mut tick, queue);
    assert_eq!(app.mini.panel, Some(Panel::Queue));
    let size = egui::vec2(SIDE, SIDE + PANEL_HEIGHT);
    // The window is still small in this frame.
    let output = account_ui_frame(&ctx, &mut app, WINDOW, &mut tick, Vec::new());
    assert!(commands(&output).contains(&egui::ViewportCommand::InnerSize(size)));
    let before = account_ui_text_rect(&output, "First").unwrap();
    let output = account_ui_frame(&ctx, &mut app, size, &mut tick, Vec::new());
    assert!(commands(&output).is_empty(), "sized once");
    assert_eq!(account_ui_text_rect(&output, "First").unwrap(), before);
    let second = account_ui_text_rect(&output, "Second").unwrap();
    assert!(second.top() > SIDE);
    let row = second.center();
    account_ui_frame(&ctx, &mut app, size, &mut tick, moved(row));
    account_ui_frame(&ctx, &mut app, size, &mut tick, button(row, true));
    // Letting go starts the track, which looks for its link on a worker.
    ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
            time: Some(f64::from(tick + 1) * 0.1),
            events: button(row, false),
            ..Default::default()
        },
        |ui| app.render(ui),
    )
    .textures_delta
    .clear();
    let playing = app.playing.as_ref().unwrap();
    assert_eq!(playing.title, "Second");
}

#[test]
fn an_open_panel_stays_while_the_cover_is_left_uncovered() {
    let ctx = egui::Context::default();
    let (mut app, _commands) = mini(&ctx);
    app.mini.panel = Some(Panel::Queue);
    let size = egui::vec2(SIDE, SIDE + PANEL_HEIGHT);
    let mut tick = 0;
    // Reading the queue does not bring the controls over the cover.
    let over = moved(egui::pos2(150.0, SIDE + 100.0));
    let mut output = account_ui_frame(&ctx, &mut app, size, &mut tick, over);
    for _ in 0..4 {
        output = account_ui_frame(&ctx, &mut app, size, &mut tick, Vec::new());
    }
    assert!(account_ui_text_rect(&output, "Second").is_some());
    assert!(account_ui_text_rect(&output, "First").is_none());
}

#[test]
fn the_cover_stays_a_whole_square_above_the_panel_and_fits_any_window() {
    let window = |size: egui::Vec2| egui::Rect::from_min_size(egui::Pos2::ZERO, size);
    let square = places(window(WINDOW), false).cover;
    assert_eq!(square.size(), WINDOW);
    // The same in the frame before the window has grown.
    assert_eq!(places(window(WINDOW), true).cover, square);
    let tall = egui::vec2(SIDE, SIDE + PANEL_HEIGHT);
    assert_eq!(places(window(tall), true).cover, square);
    for size in [tall, WINDOW, egui::vec2(900.0, 700.0)] {
        for panel in [false, true] {
            let places = places(window(size), panel);
            assert!(places.cover.contains_rect(places.controls), "{size:?}");
            assert_eq!(places.cover.bottom(), places.panel.top());
            assert_eq!(places.panel.bottom(), size.y);
        }
    }
}

#[test]
fn shuffle_and_repeat_turn_from_the_mini_player() {
    let ctx = egui::Context::default();
    let (mut app, _commands) = mini(&ctx);
    let mut tick = 0;
    let shuffled = app.play_order.shuffle();
    click(&ctx, &mut app, WINDOW, &mut tick, control(WINDOW, false, 1));
    assert_eq!(app.play_order.shuffle(), !shuffled);
    let repeat = app.play_order.repeat();
    click(&ctx, &mut app, WINDOW, &mut tick, control(WINDOW, false, 5));
    assert_ne!(app.play_order.repeat(), repeat);
}

#[test]
fn the_volume_slides_out_of_the_speaker_under_the_pointer_and_drags() {
    let ctx = egui::Context::default();
    let (mut app, _commands) = mini(&ctx);
    app.player.set_volume(0.5);
    let cover = egui::Rect::from_min_size(egui::Pos2::ZERO, WINDOW);
    let speaker = corner(cover, 3);
    let mut time = 0.0;
    // Not `account_ui_frame`: here the volume is to be saved.
    let mut frame = |app: &mut MusicApp, events: Vec<egui::Event>| {
        time += 0.1;
        let input = egui::RawInput {
            screen_rect: Some(cover),
            time: Some(time),
            events,
            ..Default::default()
        };
        ctx.run_ui(input, |ui| app.render(ui))
            .textures_delta
            .clear();
    };
    let slider = |ctx: &egui::Context| ctx.read_response(volume_id()).map(|response| response.rect);
    // Over the cover, even where the slider would be, nothing slides out.
    let below = speaker + egui::vec2(0.0, 60.0);
    for _ in 0..6 {
        frame(&mut app, moved(below));
    }
    assert_eq!(slider(&ctx), None);
    for _ in 0..6 {
        frame(&mut app, moved(speaker));
    }
    let rect = slider(&ctx).expect("the slider under the speaker");
    // Down onto it: it stays, and its top is loud.
    for _ in 0..6 {
        frame(&mut app, moved(below));
    }
    assert_eq!(slider(&ctx), Some(rect));
    frame(&mut app, button(rect.center_top(), true));
    assert!(app.player.snapshot().volume > 0.99);
    // Dragged past its end, and off it, it still holds.
    for _ in 0..3 {
        frame(
            &mut app,
            moved(rect.center_bottom() + egui::vec2(-60.0, 40.0)),
        );
    }
    assert_eq!(app.player.snapshot().volume, 0.0);
    assert!(app.volume_save_at.is_some());
    frame(&mut app, button(rect.center(), false));
    let wheel = egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Line,
        delta: egui::vec2(0.0, 2.0),
        phase: egui::TouchPhase::Move,
        modifiers: egui::Modifiers::NONE,
    };
    app.player.set_volume(0.5);
    frame(&mut app, vec![wheel]);
    assert!((app.player.snapshot().volume - 0.6).abs() < 1e-4);
    for _ in 0..6 {
        frame(&mut app, moved(egui::pos2(40.0, 100.0)));
    }
    assert_eq!(slider(&ctx), None);
}
