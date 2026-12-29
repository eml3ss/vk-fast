//! The tabs of a page (search results, a community's or an artist's music):
//! names in a row, a round pill under the open one that moves to the one
//! clicked, and an outline around the one under the pointer.
use eframe::egui::{self, Color32, FontId, Sense};

use crate::ui::{nav_pill, theme};

const HEIGHT: f32 = 32.0;
/// On each side of a name, and the least there is in a narrow window: the row
/// never wraps, which would throw the page under it down as a panel opens.
const PADDING: f32 = 14.0;
const TIGHT: f32 = 5.0;
const GAP: f32 = 4.0;
/// How long the outline takes to show or go, in seconds.
const OUTLINE: f32 = 0.12;

/// The tabs in a row of their own.
/// Returns whether another one was opened.
pub fn row<T: Copy + PartialEq>(
    ui: &mut egui::Ui,
    salt: &'static str,
    open: &mut T,
    tabs: &[(T, &str)],
) -> bool {
    ui.horizontal(|ui| items(ui, salt, open, tabs)).inner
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
            let font = FontId::new(15.0, theme::semibold());
            ui.painter()
                .layout_no_wrap((*name).to_owned(), font, Color32::PLACEHOLDER)
        })
        .collect();
    let count = tabs.len().max(1) as f32;
    let text: f32 = names.iter().map(|name| name.size().x).sum();
    let room = ui.available_width() - text - GAP * (count - 1.0);
    let padding = (room / (count * 2.0)).clamp(TIGHT, PADDING);
    for (&(tab, name), galley) in tabs.iter().zip(names) {
        let size = egui::vec2(galley.size().x + padding * 2.0, HEIGHT);
        let (rect, response) = ui.allocate_exact_size(size, Sense::click());
        let selected = tab == before;
        let radius = HEIGHT * 0.5;
        let pointed = response.hovered() || response.has_focus();
        if selected {
            nav_pill::select(ui, group, group.with(name), rect, radius);
        } else if pointed {
            nav_pill::hover(ui, group, rect, radius, theme::panel_hover());
        }
        let covered = nav_pill::coverage(ui.ctx(), group, rect, selected);
        let text = ui.visuals().text_color();
        let color = nav_pill::blend(theme::muted(), theme::on_active(text), covered);
        let outline =
            ui.ctx()
                .animate_bool_with_time(response.id.with("outline"), pointed, OUTLINE);
        if outline > 0.0 {
            // The usual one of a hovered control; on the pill, one that reads
            // on whatever fill the theme gives it.
            let usual = ui.visuals().widgets.hovered.bg_stroke.color;
            let on_pill = theme::on_active(text).gamma_multiply(0.4);
            let line = nav_pill::blend(usual, on_pill, covered).gamma_multiply(outline);
            ui.painter().rect_stroke(
                rect,
                radius,
                egui::Stroke::new(1.0, line),
                egui::StrokeKind::Inside,
            );
        }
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
    fn the_tab_under_the_pointer_is_outlined_and_only_it() {
        let ctx = egui::Context::default();
        theme::install(&ctx);
        let mut tick = 0;
        // The outlines and the names' places once everything has settled.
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
                            row(ui, "test", &mut 0, &[(0, "First"), (1, "Second")]);
                        },
                    );
                output.textures_delta.clear();
                seen = (Vec::new(), Vec::new());
                for shape in &output.shapes {
                    match &shape.shape {
                        egui::Shape::Rect(rect) if rect.stroke.width > 0.0 => {
                            seen.0.push(rect.rect)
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
        let (outlines, names) = settle(None);
        assert!(outlines.is_empty());
        for name in names {
            let (outlines, _) = settle(Some(name));
            assert!(outlines.len() == 1 && outlines[0].contains(name));
        }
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
                    )
                },
            );
            output.textures_delta.clear();
            let pill = output.shapes.iter().find_map(|shape| match &shape.shape {
                egui::Shape::Rect(rect) if (rect.rect.height() - HEIGHT).abs() < 0.1 => {
                    Some(rect.rect)
                }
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
