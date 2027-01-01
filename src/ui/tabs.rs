//! The tabs of a page (search results, a community's or an artist's music):
//! names in a row, a round pill under the open one that moves to the one
//! clicked, and a grey plate under the one the pointer is on.
use eframe::egui::{self, Color32, FontId, Sense};

use crate::ui::{flow, nav_pill, spinner, theme};

const HEIGHT: f32 = 32.0;
/// On each side of a name, and the least there is in a narrow window: the row
/// never wraps, which would throw the page under it down as a panel opens.
const PADDING: f32 = 14.0;
const TIGHT: f32 = 5.0;
const GAP: f32 = 4.0;
/// How long the plate takes to show or go, in seconds.
const FADE: f32 = 0.12;

/// What the names are set in.
fn font() -> FontId {
    FontId::new(15.0, theme::semibold())
}

/// The tabs in a row of their own, with the sign of loading after the last one
/// while `busy`. Returns whether another one was opened.
pub fn row<T: Copy + PartialEq>(
    ui: &mut egui::Ui,
    salt: &'static str,
    open: &mut T,
    tabs: &[(T, &str)],
    busy: bool,
) -> bool {
    let shown = spinner::late(ui, salt, busy);
    ui.horizontal(|ui| {
        let another = items(ui, salt, open, tabs);
        let after = ui.min_rect().right_center() + egui::vec2(12.0, 0.0);
        spinner::beside_title(ui, after, font(), shown);
        another
    })
    .inner
}

/// The same in a row that has something else too.
pub fn items<T: Copy + PartialEq>(
    ui: &mut egui::Ui,
    salt: &'static str,
    open: &mut T,
    tabs: &[(T, &str)],
) -> bool {
    let group = ui.id().with(("tabs", salt));
    let before = *open;
    let spacing = std::mem::replace(&mut ui.spacing_mut().item_spacing, egui::vec2(GAP, GAP));
    nav_pill::begin(ui, group);
    let names: Vec<_> = tabs
        .iter()
        .map(|(_, name)| {
            ui.painter()
                .layout_no_wrap((*name).to_owned(), font(), Color32::PLACEHOLDER)
        })
        .collect();
    let count = tabs.len().max(1) as f32;
    let text: f32 = names.iter().map(|name| name.size().x).sum();
    let padding = |width: f32| {
        let room = width - text - GAP * (count - 1.0);
        (room / (count * 2.0)).clamp(TIGHT, PADDING)
    };
    let width = ui.available_width();
    // Beside a sliding panel the names draw together all the way, not only
    // once the room has run out.
    let padding = match flow::slide(ui.ctx()) {
        Some(slide) => egui::lerp(
            padding(width + slide.wider)..=padding(width - slide.narrower),
            slide.share,
        ),
        None => padding(width),
    };
    for (&(tab, name), galley) in tabs.iter().zip(names) {
        let size = egui::vec2(galley.size().x + padding * 2.0, HEIGHT);
        let (rect, response) = ui.allocate_exact_size(size, Sense::click());
        let selected = tab == before;
        let radius = HEIGHT * 0.5;
        let pointed = response.hovered() || response.has_focus();
        if selected {
            nav_pill::select(ui, group, group.with(name), rect, radius);
        }
        let covered = nav_pill::coverage(ui.ctx(), group, rect, selected);
        let lit = ui
            .ctx()
            .animate_bool_with_time(response.id.with("lit"), pointed, FADE);
        // The grey of the page's other buttons, until the pill is over it.
        if lit > 0.0 && covered < 1.0 {
            let grey = ui.visuals().widgets.hovered.bg_fill.gamma_multiply(lit);
            nav_pill::hover(ui, group, rect, radius, grey);
        }
        let text = ui.visuals().text_color();
        let color = nav_pill::blend(theme::muted(), theme::on_active(text), covered);
        ui.painter()
            .galley(rect.center() - galley.size() * 0.5, galley, color);
        response.widget_info(|| {
            egui::WidgetInfo::selected(egui::WidgetType::Button, ui.is_enabled(), selected, name)
        });
        if response
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .clicked()
        {
            *open = tab;
        }
    }
    nav_pill::finish(ui, group, theme::active());
    ui.spacing_mut().item_spacing = spacing;
    if *open != before {
        ui.ctx().request_repaint();
    }
    *open != before
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_tab_under_the_pointer_has_the_plate_and_the_open_one_keeps_its_pill() {
        let ctx = egui::Context::default();
        theme::install(&ctx);
        let grey = ctx.global_style().visuals.widgets.hovered.bg_fill;
        assert_ne!(grey, theme::background(), "seen on the page");
        let mut tick = 0;
        // The plates and the names' places once everything has settled.
        let mut settle = |pointer: Option<egui::Pos2>| {
            let mut seen = (Vec::new(), Vec::new());
            for _ in 0..30 {
                tick += 1;
                let mut output =
                    ctx.run_ui(
                        egui::RawInput {
                            screen_rect: Some(egui::Rect::from_min_size(
                                egui::Pos2::ZERO,
                                egui::vec2(500.0, 100.0),
                            )),
                            time: Some(f64::from(tick) / 60.0),
                            events: vec![pointer.map_or(egui::Event::PointerGone, |at| {
                                egui::Event::PointerMoved(at)
                            })],
                            ..Default::default()
                        },
                        |ui| {
                            row(ui, "test", &mut 0, &[(0, "First"), (1, "Second")], false);
                        },
                    );
                output.textures_delta.clear();
                seen = (Vec::new(), Vec::new());
                for shape in &output.shapes {
                    match &shape.shape {
                        egui::Shape::Rect(rect) => {
                            assert_eq!(rect.stroke.width, 0.0, "no outline");
                            if rect.fill == grey {
                                seen.0.push(rect.rect)
                            }
                        }
                        egui::Shape::Text(text) => {
                            seen.1.push(text.visual_bounding_rect().center())
                        }
                        _ => {}
                    }
                }
            }
            seen
        };
        let (plates, names) = settle(None);
        assert!(plates.is_empty());
        assert!(settle(Some(names[0])).0.is_empty(), "the pill is there");
        let (plates, _) = settle(Some(names[1]));
        assert!(plates.len() == 1 && plates[0].contains(names[1]));
        assert!(settle(None).0.is_empty());
    }

    #[test]
    fn a_click_opens_the_tab_and_the_pill_goes_there_without_a_jump() {
        let ctx = egui::Context::default();
        theme::install(&ctx);
        let mut open = 0;
        let mut tick = 0;
        let mut frame = |open: &mut usize, events: Vec<egui::Event>| {
            tick += 1;
            let mut changed = false;
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(500.0, 100.0),
                    )),
                    time: Some(f64::from(tick) / 60.0),
                    events,
                    ..Default::default()
                },
                |ui| {
                    changed = row(
                        ui,
                        "test",
                        open,
                        &[(0, "First"), (1, "Second"), (2, "Third")],
                        false,
                    )
                },
            );
            output.textures_delta.clear();
            let pill = output.shapes.iter().find_map(|shape| match &shape.shape {
                egui::Shape::Rect(rect) if rect.fill == theme::active() => Some(rect.rect),
                _ => None,
            });
            let third = output.shapes.iter().find_map(|shape| match &shape.shape {
                egui::Shape::Text(text) if text.galley.text() == "Third" => {
                    Some(text.visual_bounding_rect().center())
                }
                _ => None,
            });
            (pill.expect("the pill"), third.expect("the tab"), changed)
        };
        frame(&mut open, Vec::new());
        let (start, third, _) = frame(&mut open, Vec::new());
        let press = |pressed| {
            let button = egui::PointerButton::Primary;
            let modifiers = egui::Modifiers::NONE;
            vec![
                egui::Event::PointerMoved(third),
                egui::Event::PointerButton {
                    pos: third,
                    button,
                    pressed,
                    modifiers,
                },
            ]
        };
        frame(&mut open, press(true));
        assert!(frame(&mut open, press(false)).2);
        assert_eq!(open, 2);
        let mut last = start.left();
        for _ in 0..40 {
            let (pill, _, changed) = frame(&mut open, Vec::new());
            assert!(!changed && pill.left() >= last - 0.01);
            assert!(pill.left() - last < 60.0, "{last} -> {}", pill.left());
            last = pill.left();
        }
        assert!(last < third.x && third.x < last + 100.0);
    }
}
