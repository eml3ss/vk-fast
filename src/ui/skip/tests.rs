use super::*;
use eframe::egui::Context;

const RECT: Rect = Rect {
    min: Pos2::new(9.0, 9.0),
    max: Pos2::new(29.0, 29.0),
};

struct Button {
    ctx: Context,
    time: f64,
    forward: bool,
}

/// The triangles' bounds as they are seen, the old one first, and the bar's.
type Seen = (Vec<Rect>, Rect);

impl Button {
    fn new(forward: bool) -> Self {
        Self {
            ctx: Context::default(),
            time: 1.0,
            forward,
        }
    }

    fn frame(&mut self, pressed: bool) -> Seen {
        self.time += 1.0 / 120.0;
        let input = egui::RawInput {
            time: Some(self.time),
            ..Default::default()
        };
        let forward = self.forward;
        let mut output = self.ctx.run_ui(input, |ui| {
            let color = Color32::WHITE;
            paint(ui.painter(), Id::new("skip"), RECT, forward, pressed, color);
        });
        output.textures_delta.clear();
        let (mut triangles, mut bar) = (Vec::new(), Rect::NOTHING);
        for shape in &output.shapes {
            match &shape.shape {
                egui::Shape::Path(path) => {
                    let bounds = Rect::from_points(&path.points);
                    triangles.push(bounds.intersect(shape.clip_rect));
                }
                egui::Shape::Rect(rect) => bar = rect.rect,
                _ => {}
            }
        }
        (triangles, bar)
    }
}

#[test]
fn a_press_pushes_the_triangle_into_the_bar_and_ends_as_it_began() {
    for forward in [true, false] {
        let mut button = Button::new(forward);
        let rest = button.frame(false);
        assert_eq!(rest.0.len(), 1);
        // The frame of the press does not move.
        assert_eq!(button.frame(true), rest);
        let toward = |rect: &Rect| if forward { rect.left() } else { -rect.right() };
        let (mut old, mut new) = (toward(&rest.0[0]), 0.0);
        let mut frames = 0;
        loop {
            let (triangles, bar) = button.frame(false);
            let moved = (bar.min - rest.1.min).length() + (bar.max - rest.1.max).length();
            assert!(moved < 0.01, "the bar stands still");
            for triangle in &triangles {
                // Nothing comes out of the icon or past the bar.
                assert!(RECT.expand(0.1).contains_rect(*triangle), "{triangle:?}");
            }
            if (triangles.clone(), bar) == rest {
                break;
            }
            assert!(toward(&triangles[0]) >= old - 0.01, "never back");
            old = toward(&triangles[0]);
            if let Some(grown) = triangles.get(1) {
                assert!(grown.width() >= new - 0.01, "only grows");
                new = grown.width();
            }
            frames += 1;
            assert!(frames < 60, "it comes to rest");
        }
        assert!(frames > 25, "{frames}");
        assert_eq!(button.frame(false), rest);
    }
}

#[test]
fn quick_presses_go_on_from_where_it_is() {
    let mut button = Button::new(true);
    button.frame(false);
    button.frame(true);
    let mut last = 0.0;
    let mut gone = 0;
    for frame in 0..200 {
        let pressed = frame % 12 == 11 && frame < 80;
        let (triangles, _) = button.frame(pressed);
        // The new triangle's size tells how far it is.
        let at = triangles.get(1).map_or(0.0, |new| new.width()) / 20.0;
        if at < last - 0.3 {
            gone += 1;
        } else {
            assert!(at >= last - 0.03, "{frame}: {last} -> {at}");
            assert!(at - last < 0.3, "{frame}: {last} -> {at}");
        }
        last = at;
    }
    assert!(gone >= 4, "{gone}");
    assert_eq!(button.frame(false).0.len(), 1, "it rests");
}

#[test]
fn a_button_away_for_a_while_stands_at_once() {
    let mut button = Button::new(true);
    let rest = button.frame(false);
    button.frame(true);
    button.frame(false);
    for _ in 0..3 {
        let mut output = button.ctx.run_ui(egui::RawInput::default(), |_| {});
        output.textures_delta.clear();
    }
    assert_eq!(button.frame(false), rest);
}
