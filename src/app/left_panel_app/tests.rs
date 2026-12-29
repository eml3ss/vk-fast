//! The left sidebar folding to its icons and unfolding.
use super::*;
use crate::app::right_panel_app::tests::page_rect;
use crate::app::tests::{account_ui_shapes, page, search_test_app};
use crate::ui::playlist_ui::PlaylistItem;

const SIZE: egui::Vec2 = egui::vec2(1040.0, 720.0);
const FRAME: f64 = 1.0 / 120.0;
/// Longer than the sidebar slides.
const SLIDE: usize = 50;
const NAME: &str = "Some playlist";

struct Window {
    ctx: egui::Context,
    app: MusicApp,
    time: f64,
}

/// What of the sidebar is told apart in a frame.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Seen {
    /// Its edge, where the page begins.
    edge: f32,
    /// The local files' cover.
    cover: egui::Rect,
    /// The selected page's pill.
    pill: egui::Rect,
    /// How strongly a playlist's name shows, and where it is cut off.
    name: Option<(f32, f32)>,
}

impl Window {
    fn new() -> Self {
        let ctx = egui::Context::default();
        let mut app = search_test_app(&ctx);
        app.library.tracks = page(3, &[1, 2, 3]).items;
        app.library.exhausted = true;
        app.playlists_requested = true;
        app.local.enabled = true;
        app.session.as_mut().unwrap().music = Some(crate::vk::api::ApiClient::synthetic());
        app.playlist_items = vec![PlaylistItem {
            release: Default::default(),
            kind: crate::vk::api::CollectionKind::Playlist,
            reference: AlbumRef {
                id: 1,
                owner_id: -42,
                title: NAME.into(),
                access_key: None,
                cover_url: None,
            },
            subtitle: "3 tracks".into(),
            can_edit: false,
            pinned: false,
        }];
        app.page = MusicPage::Library;
        let mut window = Self {
            ctx,
            app,
            time: 1.0,
        };
        window.settle();
        window
    }

    fn frame(&mut self, events: Vec<egui::Event>) -> egui::FullOutput {
        self.time += FRAME;
        let mut output = self.ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, SIZE)),
                time: Some(self.time),
                events,
                ..Default::default()
            },
            |ui| self.app.render(ui),
        );
        output.textures_delta.clear();
        assert!(self.app.workers.is_empty(), "nothing is asked of VK");
        output
    }

    fn see(&mut self, events: Vec<egui::Event>) -> Seen {
        let output = self.frame(events);
        let edge = page_rect(&output).left();
        let mut rects = Vec::new();
        for shape in account_ui_shapes(&output) {
            if let egui::Shape::Rect(rect) = shape
                && rect.rect.right() <= edge
            {
                rects.push((rect.fill, rect.rect));
            }
        }
        // The folded pill is nearly as high as a cover, but not square.
        let find = |fill, size: std::ops::RangeInclusive<f32>, square: bool| {
            rects
                .iter()
                .find(|(color, rect)| {
                    *color == fill
                        && size.contains(&rect.height())
                        && square == ((rect.width() - rect.height()).abs() < 0.1)
                })
                .unwrap_or_else(|| panic!("{size:?} high of {rects:?}"))
                .1
        };
        Seen {
            edge,
            cover: find(theme::selected(), 31.9..=36.1, true),
            pill: find(theme::active(), 33.9..=34.1, false),
            name: output
                .shapes
                .iter()
                .find_map(|clipped| match &clipped.shape {
                    egui::Shape::Text(text) if text.galley.text() == NAME => {
                        let color = text
                            .override_text_color
                            .unwrap_or(text.galley.job.sections[0].format.color);
                        Some((
                            text.opacity_factor * f32::from(color.a()) / 255.0,
                            clipped.clip_rect.right(),
                        ))
                    }
                    _ => None,
                }),
        }
    }

    fn settle(&mut self) {
        for _ in 0..SLIDE {
            self.frame(Vec::new());
        }
    }

    fn toggle(&mut self) {
        self.app.left_sidebar_collapsed = !self.app.left_sidebar_collapsed;
    }
}

/// `path` goes one way, in steps no longer than `most`.
fn glides(what: &str, path: &[f32], most: f32) {
    let way = path[path.len() - 1] - path[0];
    for (tick, pair) in path.windows(2).enumerate() {
        let step = pair[1] - pair[0];
        assert!(
            step * way.signum() > -0.05 && step.abs() < most,
            "{what} makes a step of {step} on frame {tick}, going {way}"
        );
    }
}

#[test]
fn the_sidebar_slides_with_its_icons_and_the_labels_come_and_go() {
    let mut window = Window::new();
    let full = window.see(Vec::new());
    assert_eq!(full.edge, crate::app::DEFAULT_PANEL_WIDTHS[0]);
    assert_eq!(full.name.map(|name| name.0), Some(1.0));
    let mut folded = None;
    for fold in [true, false] {
        let before = window.see(Vec::new());
        window.toggle();
        assert_eq!(
            window.see(Vec::new()),
            before,
            "the frame of the click stands"
        );
        let mut seen = vec![before];
        for _ in 0..SLIDE {
            seen.push(window.see(Vec::new()));
        }
        let path = |of: fn(&Seen) -> f32| seen.iter().map(of).collect::<Vec<_>>();
        glides("the edge", &path(|seen| seen.edge), 14.0);
        glides("the cover", &path(|seen| seen.cover.center().x), 1.0);
        glides("the cover's row", &path(|seen| seen.cover.center().y), 6.0);
        glides("the cover's size", &path(|seen| seen.cover.width()), 1.0);
        glides("the pill's left", &path(|seen| seen.pill.left()), 1.0);
        glides("the pill's right", &path(|seen| seen.pill.right()), 14.0);
        glides(
            "the name",
            &path(|seen| seen.name.map_or(0.0, |name| name.0)),
            0.15,
        );
        for seen in &seen {
            assert!(
                seen.name.is_none_or(|name| name.1 <= seen.edge),
                "the name stays in the sidebar: {seen:?}"
            );
        }
        let last = seen[seen.len() - 1];
        if fold {
            assert_eq!(last.edge, LEFT_PANEL_COLLAPSED_WIDTH);
            assert_eq!(last.cover.center().x, LEFT_PANEL_COLLAPSED_WIDTH * 0.5);
            assert!(last.name.is_none());
            folded = Some(last);
        } else {
            assert_eq!(last, full);
        }
    }
    // Turned back mid-way, it goes on from where it is.
    window.toggle();
    for _ in 0..6 {
        window.see(Vec::new());
    }
    let midway = window.see(Vec::new());
    assert!(midway.edge < full.edge && midway.edge > folded.unwrap().edge);
    window.toggle();
    assert_eq!(window.see(Vec::new()), midway);
    let mut edges = vec![midway.edge];
    for _ in 0..SLIDE {
        edges.push(window.see(Vec::new()).edge);
    }
    glides("the edge turned back", &edges, 14.0);
    assert_eq!(window.see(Vec::new()), full);
}

#[test]
fn dragged_by_its_edge_the_sidebar_slides_too_and_keeps_the_width_it_is_left_at() {
    let mut window = Window::new();
    let button = |x: f32, pressed| egui::Event::PointerButton {
        pos: egui::pos2(x, 400.0),
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    let to = |x: f32| vec![egui::Event::PointerMoved(egui::pos2(x, 400.0))];
    let start = window.app.panel_widths()[0];
    window.see(to(start));
    window.see(vec![button(start, true)]);
    // Past the least width it folds under the pointer, without a jump.
    let mut edges = Vec::new();
    for x in [240.0, 239.0, 160.0] {
        edges.push(window.see(to(x)).edge);
    }
    assert!(!window.app.left_panel_collapsed() || edges[2] > 230.0);
    for _ in 0..SLIDE {
        edges.push(window.see(Vec::new()).edge);
    }
    assert!(window.app.left_panel_collapsed());
    glides("the edge", &edges, 14.0);
    assert_eq!(edges[edges.len() - 1], LEFT_PANEL_COLLAPSED_WIDTH);
    assert_eq!(window.app.panel_widths()[0], start, "remembered");
    // Pulled back out by the same press, and let go before it is there.
    let mut edges = vec![edges[edges.len() - 1]];
    for _ in 0..8 {
        edges.push(window.see(to(300.0)).edge);
    }
    assert!(!window.app.left_panel_collapsed());
    edges.push(window.see(vec![button(300.0, false)]).edge);
    for _ in 0..SLIDE {
        edges.push(window.see(Vec::new()).edge);
    }
    glides("the edge pulled out", &edges, 18.0);
    assert_eq!(edges[edges.len() - 1], 300.0);
    assert_eq!(window.app.panel_widths()[0], 300.0);
}

#[test]
fn the_settings_sections_slide_like_the_music() {
    let mut window = Window::new();
    window.app.settings_open = true;
    window.settle();
    let label = |output: &egui::FullOutput| {
        output.shapes.iter().any(|clipped| {
            matches!(&clipped.shape, egui::Shape::Text(text)
                if text.galley.text() == "Back to music")
        })
    };
    assert!(label(&window.frame(Vec::new())));
    window.toggle();
    let mut edges = Vec::new();
    for _ in 0..SLIDE {
        edges.push(page_rect(&window.frame(Vec::new())).left());
    }
    glides("the edge", &edges, 14.0);
    let output = window.frame(Vec::new());
    assert_eq!(page_rect(&output).left(), LEFT_PANEL_COLLAPSED_WIDTH);
    assert!(!label(&output));
    // Opened folded, as it was left, it does not slide.
    let ctx = egui::Context::default();
    let mut restored = search_test_app(&ctx);
    restored.restore_left_panel_collapsed(true);
    let mut window = Window {
        ctx,
        app: restored,
        time: 1.0,
    };
    let output = window.frame(Vec::new());
    assert_eq!(page_rect(&output).left(), LEFT_PANEL_COLLAPSED_WIDTH);
}

/// Where a page's name in the sidebar begins, how wide it is and its weight.
fn page_name(output: &egui::FullOutput, name: &str) -> (egui::Pos2, f32, f32) {
    output
        .shapes
        .iter()
        .find_map(|clipped| match &clipped.shape {
            egui::Shape::Text(text) if text.galley.text() == name && text.pos.x < 100.0 => {
                let format = &text.galley.job.sections[0].format;
                let weight = match format.coords.as_ref() {
                    [(_, weight)] => *weight,
                    _ if format.font_id.family == theme::semibold() => 600.0,
                    _ => 400.0,
                };
                Some((text.pos, text.galley.size().x, weight))
            }
            _ => None,
        })
        .unwrap_or_else(|| panic!("no {name}"))
}

#[test]
fn the_pages_are_slim_rows_close_together_above_the_library() {
    let mut window = Window::new();
    let output = window.frame(Vec::new());
    let middle = |name: &str| {
        let shapes = account_ui_shapes(&output);
        shapes
            .iter()
            .find_map(|shape| match shape {
                egui::Shape::Text(text) if text.galley.text() == name && text.pos.x < 100.0 => {
                    Some(text.pos.y + text.galley.size().y * 0.5)
                }
                _ => None,
            })
            .unwrap_or_else(|| panic!("no {name}"))
    };
    let rows = ["Home", "Explore", "Search", "My music"].map(middle);
    assert!(
        rows.windows(2)
            .all(|pair| (pair[1] - pair[0] - 36.0).abs() < 0.6)
    );
    let music = rows[3];
    let pill = window.see(Vec::new()).pill;
    assert!((pill.center().y - music).abs() < 0.6);
    let divider = account_ui_shapes(&output)
        .iter()
        .find_map(|shape| match shape {
            egui::Shape::LineSegment { points, .. }
                if points[0].x < 100.0 && points[0].y > music && points[0].y < music + 60.0 =>
            {
                Some(points[0].y)
            }
            _ => None,
        })
        .expect("the divider");
    assert!((divider - pill.bottom() - 12.5).abs() < 0.6, "{divider}");
}

#[test]
fn only_the_open_page_has_a_semibold_name_and_it_turns_so_with_the_pill() {
    let mut window = Window::new();
    let output = window.frame(Vec::new());
    let weight = |output: &egui::FullOutput, name: &str| page_name(output, name).2;
    assert_eq!(weight(&output, "My music"), 600.0);
    assert_eq!(weight(&output, "Home"), 400.0);
    assert_eq!(weight(&output, "Search"), 400.0);
    let home = page_name(&output, "Home").0;
    window.app.page = MusicPage::Home;
    let frames: Vec<_> = (0..SLIDE).map(|_| window.frame(Vec::new())).collect();
    // The frame of the change does not move.
    assert_eq!(weight(&frames[0], "My music"), 600.0);
    assert_eq!(weight(&frames[0], "Home"), 400.0);
    for pair in frames.windows(2) {
        let (before, after) = (page_name(&pair[0], "Home"), page_name(&pair[1], "Home"));
        assert_eq!(after.0, home, "it begins where it did");
        assert!(after.2 >= before.2 && after.2 - before.2 <= 30.0);
        assert!(after.1 >= before.1 - 0.01 && after.1 - before.1 < 1.0);
        assert!(weight(&pair[1], "My music") <= weight(&pair[0], "My music"));
        // The pill passes over it: that is not a choice.
        assert_eq!(weight(&pair[1], "Search"), 400.0);
    }
    let last = frames.last().unwrap();
    assert_eq!(weight(last, "Home"), 600.0);
    assert_eq!(weight(last, "My music"), 400.0);
    // Asked back on the way, it turns from where it is.
    window.app.page = MusicPage::Library;
    let mut before = 400.0;
    for _ in 0..12 {
        before = weight(&window.frame(Vec::new()), "My music");
    }
    assert!(before > 420.0 && before < 580.0, "{before}");
    window.app.page = MusicPage::Home;
    assert_eq!(weight(&window.frame(Vec::new()), "My music"), before);
    let after = weight(&window.frame(Vec::new()), "My music");
    assert!(after <= before && before - after <= 30.0);
}
