use super::*;
use crate::ui::theme;
use eframe::egui::{Color32, RawInput, Sense, pos2, vec2};

const BACKDROP: Color32 = Color32::from_black_alpha(150);
const FRAMES: usize = 18; // Of 0.15 seconds, at 120 a second.

struct Window {
    ctx: Context,
    time: f64,
    /// Clicks that the page under the dialog got.
    clicks: usize,
}

impl Window {
    fn new() -> Self {
        let ctx = Context::default();
        theme::install(&ctx);
        Self {
            ctx,
            time: 1.0,
            clicks: 0,
        }
    }

    fn frame(
        &mut self,
        events: Vec<egui::Event>,
        dialog: Option<&dyn Fn(&mut Ui)>,
    ) -> Vec<ClippedShape> {
        self.time += 1.0 / 120.0;
        let screen = Rect::from_min_size(egui::Pos2::ZERO, vec2(600.0, 400.0));
        let input = RawInput {
            screen_rect: Some(screen),
            time: Some(self.time),
            events,
            ..Default::default()
        };
        let mut output = self.ctx.run_ui(input, |ui| {
            let page = ui.interact(screen, ui.id().with("page"), Sense::click());
            self.clicks += usize::from(page.clicked());
            if let Some(dialog) = dialog {
                egui::Modal::new(Id::new("dialog"))
                    .backdrop_color(BACKDROP)
                    .show_fading(ui.ctx(), |ui| dialog(ui));
            }
            paint_closing(ui.ctx());
        });
        output.textures_delta.clear();
        output.shapes
    }

    /// Open for longer than egui takes to fade it in.
    fn open(&mut self, dialog: &dyn Fn(&mut Ui)) -> Vec<ClippedShape> {
        for _ in 0..30 {
            self.frame(Vec::new(), Some(dialog));
        }
        self.frame(Vec::new(), Some(dialog))
    }

    fn pictures(&self) -> (usize, usize) {
        with_dialogs(&self.ctx, |dialogs| {
            (dialogs.open.len(), dialogs.closing.len())
        })
    }
}

/// How dark the page is under the dialog.
fn backdrop(shapes: &[ClippedShape]) -> u8 {
    shapes
        .iter()
        .filter_map(|shape| match &shape.shape {
            Shape::Rect(rect) if rect.rect.width() >= 600.0 => Some(rect.fill.a()),
            _ => None,
        })
        .max()
        .unwrap_or(0)
}

fn says(shapes: &[ClippedShape], wanted: &str) -> bool {
    shapes
        .iter()
        .any(|shape| matches!(&shape.shape, Shape::Text(text) if text.galley.text() == wanted))
}

#[test]
fn a_closed_dialog_fades_out_and_the_page_is_free_at_once() {
    let mut window = Window::new();
    let dialog = |ui: &mut Ui| {
        ui.label("Question");
    };
    let open = window.open(&dialog);
    assert_eq!(backdrop(&open), BACKDROP.a());
    let click = |pressed| egui::Event::PointerButton {
        pos: pos2(300.0, 200.0),
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    // Its first frame without a form looks like the last one with it.
    let first = window.frame(vec![egui::Event::PointerMoved(pos2(300.0, 200.0))], None);
    assert_eq!(backdrop(&first), BACKDROP.a());
    assert!(says(&first, "Question"));
    let mut before = BACKDROP.a();
    for frame in 1..FRAMES {
        let events = match frame {
            1 => vec![click(true)],
            2 => vec![click(false)],
            _ => Vec::new(),
        };
        let shapes = window.frame(events, None);
        let now = backdrop(&shapes);
        assert!(now < before && before - now < 12, "{now} after {before}");
        assert!(says(&shapes, "Question"));
        before = now;
    }
    assert_eq!(window.clicks, 1, "the click went to the page");
    window.frame(Vec::new(), None);
    let after = window.frame(Vec::new(), None);
    assert!(backdrop(&after) == 0 && !says(&after, "Question"));
    assert_eq!(window.pictures(), (0, 0), "nothing of it is kept");
}

#[test]
fn a_dialog_opened_again_does_not_fade_over_itself() {
    let mut window = Window::new();
    let dialog = |ui: &mut Ui| {
        ui.label("Question");
    };
    window.open(&dialog);
    for _ in 0..4 {
        window.frame(Vec::new(), None);
    }
    assert_eq!(window.pictures(), (0, 1));
    window.frame(Vec::new(), Some(&dialog));
    assert_eq!(window.pictures(), (1, 0));
    // Nothing fades that was not on screen in the frame before.
    window
        .ctx
        .clone()
        .run_ui(RawInput::default(), |_| {})
        .textures_delta
        .clear();
    let shapes = window.frame(Vec::new(), None);
    assert!(!says(&shapes, "Question"));
    assert_eq!(window.pictures(), (0, 0));
}

#[test]
fn a_cover_of_the_dialog_stays_until_it_has_faded() {
    let mut window = Window::new();
    let image = egui::ColorImage::filled([4, 4], Color32::RED);
    let cover = window
        .ctx
        .load_texture("cover", image, egui::TextureOptions::LINEAR);
    let id = cover.id();
    let there = |window: &Window| window.ctx.tex_manager().read().meta(id).is_some();
    window.open(&|ui: &mut Ui| {
        ui.add(egui::Image::from_texture(&cover).corner_radius(6));
    });
    drop(cover);
    let shapes = window.frame(Vec::new(), None);
    let mut used = Vec::new();
    for shape in &shapes {
        textures(&shape.shape, &mut used);
    }
    assert!(there(&window) && used.contains(&id));
    for _ in 0..FRAMES + 1 {
        window.frame(Vec::new(), None);
    }
    assert!(!there(&window), "and not longer");
}

#[test]
fn what_is_private_in_a_dialog_is_gone_with_it() {
    let mut window = Window::new();
    let dialog = |ui: &mut Ui| {
        ui.label("Code");
        let mut code = "481516".to_owned();
        let field = ui.add(egui::TextEdit::singleline(&mut code));
        keep_private(ui, field.rect);
    };
    let open = window.open(&dialog);
    assert!(says(&open, "481516"));
    let kept = with_dialogs(&window.ctx, |dialogs| dialogs.open[0].shapes.clone());
    assert!(says(&kept, "Code") && !says(&kept, "481516"));
    let shapes = window.frame(Vec::new(), None);
    assert!(says(&shapes, "Code") && !says(&shapes, "481516"));
    // The next dialog has no such place.
    window.open(&|ui: &mut Ui| {
        ui.label("481516");
    });
    assert!(says(&window.frame(Vec::new(), None), "481516"));
}

/// A dialog shown by egui's own `show` would vanish at once.
#[test]
fn every_dialog_of_the_app_fades() {
    fn sources(folder: &std::path::Path, found: &mut Vec<std::path::PathBuf>) {
        for entry in std::fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                sources(&path, found);
            } else if path.extension().is_some_and(|end| end == "rs")
                && !path.ends_with("dialog/tests.rs")
            {
                found.push(path);
            }
        }
    }
    let mut found = Vec::new();
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    sources(&root, &mut found);
    let mut dialogs = 0;
    for path in found {
        let source = std::fs::read_to_string(&path).unwrap();
        for part in source.split("egui::Modal::new(").skip(1) {
            let shown = part.find(".show").map(|at| &part[at..]);
            assert!(
                shown.is_some_and(|shown| shown.starts_with(".show_fading(")),
                "{}",
                path.display()
            );
            dialogs += 1;
        }
    }
    assert!(dialogs >= 12, "{dialogs}");
}
