//! Back and forward through the pages, in one plate with a divider between
//! them, left of the search field.
use eframe::egui::{self, Sense, Stroke, emath::GuiRounding};

use crate::{
    i18n::Language,
    ui::{
        icons::{self, Icon},
        theme,
    },
};

/// As tall and as rounded as the search field beside it.
const HEIGHT: f32 = 38.0;
const RADIUS: u8 = 8;
/// Around the buttons' highlights.
const PADDING: f32 = 3.0;
const BUTTON: egui::Vec2 = egui::vec2(34.0, HEIGHT - 2.0 * PADDING);
const ICON: f32 = 24.0;
const DIVIDER_HEIGHT: f32 = 18.0;
pub const WIDTH: f32 = 2.0 * BUTTON.x + 4.0 * PADDING + 1.0;
/// How far from the plate to a usable arrow the divider and an arrow with
/// nowhere to go are: the divider is the fainter one.
const DIVIDER: f32 = 0.19;
const DIMMED: f32 = 0.32;
/// How long a button takes to light up under the pointer or to dim once
/// there is nowhere to go, in seconds.
const FADE: f32 = 0.12;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    Back,
    Forward,
}

/// `back` and `forward`: whether there is a page to go to.
pub fn show(ui: &mut egui::Ui, language: Language, back: bool, forward: bool) -> Option<Step> {
    let (plate, _) = ui.allocate_exact_size(egui::vec2(WIDTH, HEIGHT), Sense::hover());
    ui.painter().rect_filled(plate, RADIUS, theme::surface());
    let icon = ui.visuals().widgets.inactive.fg_stroke.color;
    let middle = plate.center().round_to_pixel_center(ui.pixels_per_point());
    ui.painter().vline(
        middle.x,
        egui::Rangef::point(plate.center().y).expand(DIVIDER_HEIGHT * 0.5),
        Stroke::new(1.0, theme::surface().lerp_to_gamma(icon, DIVIDER)),
    );
    let back_half = plate.with_max_x(plate.center().x);
    let forward_half = plate.with_min_x(plate.center().x);
    let mut chosen = None;
    for (step, enabled, half, left, chevron, label) in [
        (
            Step::Back,
            back,
            back_half,
            plate.left() + PADDING,
            Icon::ChevronLeft,
            language.text("Назад", "Back"),
        ),
        (
            Step::Forward,
            forward,
            forward_half,
            plate.right() - PADDING - BUTTON.x,
            Icon::ChevronRight,
            language.text("Вперёд", "Forward"),
        ),
    ] {
        // With nowhere to go it still takes the click: one more of a quick
        // row of them would otherwise be a double click on the title bar.
        let sense = if enabled {
            Sense::click()
        } else {
            Sense::CLICK
        };
        let id = ui.id().with(("history", label));
        let response = ui.interact(half, id, sense);
        response.widget_info(|| {
            egui::WidgetInfo::labeled(egui::WidgetType::Button, enabled && ui.is_enabled(), label)
        });
        let place = egui::Rect::from_min_size(egui::pos2(left, plate.top() + PADDING), BUTTON);
        let pointed = enabled && (response.hovered() || response.has_focus());
        let ctx = ui.ctx();
        let lit = ctx.animate_bool_with_time(id.with("lit"), pointed, FADE);
        let usable = ctx.animate_bool_with_time(id.with("usable"), enabled, FADE);
        let widgets = &ui.visuals().widgets;
        ui.painter().rect_filled(
            place,
            f32::from(RADIUS) - 2.0,
            widgets.hovered.bg_fill.gamma_multiply(lit),
        );
        let bright = icon.lerp_to_gamma(widgets.hovered.fg_stroke.color, lit);
        let color = theme::surface().lerp_to_gamma(bright, egui::lerp(DIMMED..=1.0, usable));
        let picture = egui::Rect::from_center_size(place.center(), egui::Vec2::splat(ICON));
        icons::paint(ui.painter(), picture, chevron, color);
        if enabled
            && response
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .on_hover_text(label)
                .clicked()
        {
            chosen = Some(step);
        }
    }
    chosen
}
