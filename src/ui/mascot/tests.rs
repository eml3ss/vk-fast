use super::*;
use eframe::egui::{Event, PointerButton, pos2};

const WINDOW: Rect = Rect::from_min_max(Pos2::ZERO, pos2(1000.0, 700.0));

fn frame(ctx: &Context, time: f64, events: Vec<Event>) -> bool {
    let input = egui::RawInput {
        screen_rect: Some(WINDOW),
        time: Some(time),
        events,
        ..Default::default()
    };
    let mut output = ctx.run_ui(input, |ui| logo(ui, 56.0));
    output.textures_delta.clear();
    output
        .viewport_output
        .values()
        .any(|viewport| viewport.repaint_delay.is_zero())
}

fn click(ctx: &Context, time: f64, pos: Pos2) {
    for pressed in [true, false] {
        let button = Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        frame(ctx, time, vec![Event::PointerMoved(pos), button]);
    }
}

fn visit(ctx: &Context) -> Option<Visit> {
    ctx.data(|data| data.get_temp::<Visit>(visit_id()))
}

/// Clicks the logo and waits for the picture.
fn invite(ctx: &Context, time: f64) {
    click(ctx, time, pos2(28.0, 28.0));
    assert!(visit(ctx).is_some(), "the logo did not answer");
    let started = std::time::Instant::now();
    while visit(ctx).unwrap().came.is_none() {
        assert!(started.elapsed().as_secs() < 20, "no picture");
        std::thread::sleep(std::time::Duration::from_millis(5));
        frame(ctx, time, Vec::new());
    }
}

#[test]
fn it_comes_on_a_click_rests_and_leaves_on_the_next_one_or_escape() {
    let ctx = Context::default();
    frame(&ctx, 0.0, Vec::new());
    frame(&ctx, 0.1, Vec::new());
    assert!(visit(&ctx).is_none());
    let escape = Event::Key {
        key: egui::Key::Escape,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    };
    for (start, by_key) in [(1.0, false), (11.0, true)] {
        invite(&ctx, start);
        assert!(frame(&ctx, start + 0.3, Vec::new()), "it does not move");
        // Standing still, it wakes nothing.
        for step in 0..3 {
            frame(&ctx, start + 3.0 + f64::from(step), Vec::new());
        }
        assert!(!frame(&ctx, start + 6.0, Vec::new()));
        if by_key {
            frame(&ctx, start + 7.0, vec![escape.clone()]);
        } else {
            // Over the logo too: it leaves instead of coming anew.
            click(&ctx, start + 7.0, pos2(28.0, 28.0));
        }
        assert!(visit(&ctx).unwrap().leaves.is_some());
        frame(&ctx, start + 7.5, Vec::new());
        assert!(visit(&ctx).is_none());
    }
}

#[test]
fn it_does_not_wait_on_a_page_that_was_left() {
    let ctx = Context::default();
    frame(&ctx, 0.0, Vec::new());
    invite(&ctx, 1.0);
    for _ in 0..3 {
        let mut output = ctx.run_ui(egui::RawInput::default(), |_| {});
        output.textures_delta.clear();
    }
    frame(&ctx, 5.0, Vec::new());
    assert!(visit(&ctx).is_none());
}

#[test]
fn it_jumps_out_of_the_logo_past_its_size_and_returns_there() {
    let logo = Rect::from_min_size(pos2(20.0, 600.0), Vec2::splat(56.0));
    let start = arriving(logo, WINDOW, 0.0);
    assert_eq!((start.center, start.side), (logo.center(), 56.0));
    let rest = arriving(logo, WINDOW, SETTLED);
    assert_eq!((rest.center, rest.side), (WINDOW.center(), 420.0));
    let widest = (0..150)
        .map(|step| arriving(logo, WINDOW, step as f32 / 100.0).side)
        .fold(0.0, f32::max);
    assert!((430.0..500.0).contains(&widest), "{widest}");
    // It comes to rest without a jerk.
    let last = arriving(logo, WINDOW, SETTLED - 0.001);
    assert!((last.side - rest.side).abs() < 0.5 && last.angle.abs() < 0.002);
    let end = leaving(rest, logo, 1.0);
    assert_eq!((end.center, end.side), (logo.center(), 56.0));
    assert_eq!(end.opacity, 0.0);
}
