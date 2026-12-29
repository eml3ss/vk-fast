use super::*;
use eframe::egui::Context;

const RECT: Rect = Rect {
    min: pos2(9.0, 9.0),
    max: pos2(29.0, 29.0),
};

/// The outlines of the arrowheads and the bounds of the lines, in order.
type Seen = (Vec<Vec<Pos2>>, Vec<Rect>);

fn seen(output: &egui::FullOutput) -> Seen {
    let (mut heads, mut lines) = (Vec::new(), Vec::new());
    for shape in &output.shapes {
        match &shape.shape {
            egui::Shape::Path(path) => heads.push(path.points.clone()),
            egui::Shape::Mesh(mesh) => lines.push(mesh.calc_bounds()),
            _ => {}
        }
    }
    (heads, lines)
}

fn draw(ctx: &Context, time: f64, add: impl Fn(&Painter)) -> Seen {
    let input = egui::RawInput {
        time: Some(time),
        ..Default::default()
    };
    let mut output = ctx.run_ui(input, |ui| add(ui.painter()));
    output.textures_delta.clear();
    seen(&output)
}

/// How far the two drawings are from each other, the farthest points.
fn apart(one: &Seen, other: &Seen) -> f32 {
    assert_eq!((one.0.len(), one.1.len()), (other.0.len(), other.1.len()));
    let nearest = |at: Pos2| {
        let points = other.0.iter().flatten();
        points.map(|to| to.distance(at)).fold(f32::MAX, f32::min)
    };
    let heads = one.0.iter().flatten().map(|at| nearest(*at));
    let lines = one.1.iter().map(|line| {
        let ends = |to: &Rect| line.min.distance(to.min).max(line.max.distance(to.max));
        other.1.iter().map(ends).fold(f32::MAX, f32::min)
    });
    heads.chain(lines).fold(0.0, f32::max)
}

#[test]
fn repeats_arrows_begin_and_end_as_the_icon_and_stay_near_it() {
    let ctx = Context::default();
    let white = Color32::WHITE;
    let icon = draw(&ctx, 1.0, |painter| {
        icons::paint(painter, RECT, Icon::Loop, white);
    });
    for share in [0.0, 0.9999] {
        let moved = draw(&ctx, 1.1, |painter| repeat(painter, RECT, white, share));
        assert!(apart(&icon, &moved) < 0.1, "{share}");
    }
    let mut last = icon;
    for step in 0..=100 {
        let share = step as f32 / 100.0 * 0.9999;
        let moved = draw(&ctx, 1.2, |painter| repeat(painter, RECT, white, share));
        assert!(apart(&last, &moved) < 1.2, "a jump at {share}");
        for head in &moved.0 {
            // Clockwise, or its edge would not be smoothed.
            let turn: f32 = (0..head.len())
                .map(|index| {
                    let (from, to) = (head[index], head[(index + 1) % head.len()]);
                    from.x * to.y - to.x * from.y
                })
                .sum();
            assert!(turn > 0.0, "{share}");
            assert!(head.iter().all(|at| RECT.expand(1.5).contains(*at)));
        }
        last = moved;
    }
}

#[test]
fn a_twist_runs_along_shuffle_and_leaves_it_as_it_was() {
    let ctx = Context::default();
    let at = |share: f32| {
        draw(&ctx, 1.0, |painter| {
            shuffle(painter, RECT, Color32::WHITE, share);
        })
    };
    let icon = at(0.0);
    assert!(apart(&icon, &at(0.0001)) < 0.1);
    assert!(apart(&icon, &at(0.9999)) < 0.1);
    let mut last = icon.clone();
    for step in 1..=100 {
        let now = at(step as f32 / 100.0 * 0.9999);
        assert!(apart(&last, &now) < 0.8, "a jump at {step}");
        for (head, still) in now.0.iter().zip(&icon.0) {
            let (head, still) = (Rect::from_points(head), Rect::from_points(still));
            assert!((head.size() - still.size()).length() < 0.01);
            assert!(
                (head.left() - still.left()).abs() < 0.01,
                "only up and down"
            );
        }
        last = now;
    }
    // The beginnings turn first, the arrowheads after them.
    let first = |x: f32| {
        (0..=1000)
            .map(|step| step as f32 / 1000.0)
            .find(|share| spread(*share, x) < 0.1)
            .unwrap()
    };
    assert!(first(2.5) + 0.1 < first(10.0) && first(10.0) + 0.1 < first(18.0));
}

#[test]
fn a_changed_mode_moves_its_icon_once_and_the_first_look_does_not() {
    let ctx = Context::default();
    let mut time = 1.0;
    let mut frame = |icon: Icon, on: bool| {
        time += 1.0 / 60.0;
        draw(&ctx, time, |painter| {
            paint(painter, Id::new("mode"), RECT, icon, on, Color32::WHITE);
        })
    };
    for (from, to) in [
        ((Icon::Shuffle, false), (Icon::Shuffle, true)),
        ((Icon::Loop, true), (Icon::LoopOne, true)),
        ((Icon::LoopOne, true), (Icon::Loop, false)),
    ] {
        // Away for a while, then there as it is.
        let mut output = ctx.run_ui(egui::RawInput::default(), |_| {});
        output.textures_delta.clear();
        let mut output = ctx.run_ui(egui::RawInput::default(), |_| {});
        output.textures_delta.clear();
        for _ in 0..30 {
            frame(from.0, from.1);
        }
        let rest = frame(from.0, from.1);
        assert_eq!(frame(from.0, from.1), rest, "it rests");
        frame(to.0, to.1);
        let mut moving = 0;
        let mut last = frame(to.0, to.1);
        for _ in 0..60 {
            let now = frame(to.0, to.1);
            moving += u32::from(now != last);
            last = now;
        }
        assert!((15..32).contains(&moving), "{moving}");
        let plain = draw(&Context::default(), 1.0, |painter| {
            icons::paint(painter, RECT, to.0, Color32::WHITE);
        });
        assert_eq!(last, plain, "it ends as the plain icon");
    }
}
