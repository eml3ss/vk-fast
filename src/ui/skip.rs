//! The player's Previous and Next, moving when they are pressed: the triangle
//! goes into its bar and is gone behind it, pushed by a new one that grows in
//! its place. Pressed again on the way, it goes on from where it is, so quick
//! presses run into each other. At rest it is the plain icon.
use crate::ui::{
    icons::{self, Icon},
    laps,
};
use eframe::egui::{self, Color32, Id, Painter, Pos2, Rect, Stroke, emath::easing};

/// How long one triangle takes to give way to the next, in seconds.
const PACE: laps::Pace = (0.3, easing::cubic_out);
/// Next's triangle and the middle of its bar, in the icon's 24 units;
/// Previous is its reflection.
const TRIANGLE: [(f32, f32); 3] = [(3.5, 3.5), (17.5, 12.0), (3.5, 20.5)];
const ROUNDING: f32 = 2.5;
const BAR: (f32, f32) = (16.5, 20.0);
const BAR_MIDDLE: f32 = (BAR.0 + BAR.1) * 0.5;
/// How far the old triangle goes: all of it behind the bar.
const WAY: f32 = BAR_MIDDLE - TRIANGLE[0].0;

/// Previous or Next in `rect`; `pressed` in the frame of a press.
pub fn paint(painter: &Painter, id: Id, rect: Rect, forward: bool, pressed: bool, color: Color32) {
    let share = laps::on_press(painter.ctx(), id, PACE, pressed);
    if share <= 0.0 {
        let icon = if forward { Icon::Next } else { Icon::Previous };
        icons::paint(painter, rect, icon, color);
        return;
    }
    let scale = rect.width() / 24.0;
    let point = |x: f32, y: f32| -> Pos2 {
        let x = if forward { x } else { 24.0 - x };
        rect.min + egui::vec2(x, y) * scale
    };
    // Behind the middle of the bar there is nothing to see.
    let bar_middle = point(BAR_MIDDLE, 0.0).x;
    let mut clip = painter.clip_rect();
    if forward {
        clip.max.x = clip.max.x.min(bar_middle);
    } else {
        clip.min.x = clip.min.x.max(bar_middle);
    }
    let behind = painter.with_clip_rect(clip);
    let triangle = |painter: &Painter, size: f32, moved: f32| {
        let (left, middle) = (TRIANGLE[0].0, TRIANGLE[1].1);
        let corners = TRIANGLE.map(|(x, y)| {
            point(
                left + (x - left) * size + moved,
                middle + (y - middle) * size,
            )
        });
        painter.add(egui::Shape::convex_polygon(
            icons::rounded_path(&corners, ROUNDING * scale * size, true),
            color,
            Stroke::NONE,
        ));
    };
    triangle(&behind, 1.0, WAY * share);
    if share > 0.03 {
        triangle(painter, share, 0.0);
    }
    painter.rect_filled(
        Rect::from_two_pos(point(BAR.0, 4.0), point(BAR.1, 20.0)),
        1.75 * scale,
        color,
    );
}

#[cfg(test)]
mod tests;
