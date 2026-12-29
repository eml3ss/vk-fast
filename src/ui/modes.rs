//! The player's Shuffle and Repeat, moving when their mode changes. A twist
//! runs along Shuffle's two lines from left to right: they turn over, as two
//! strands of a rope, and the arrowheads with them. Repeat's two arrows run half a lap along their track,
//! each to the other's place, and its "1" comes and goes. At rest both are the
//! plain icons.
use crate::ui::{
    icons::{self, Icon},
    laps,
};
use eframe::egui::{
    self, Color32, Id, Painter, Pos2, Rect, Stroke, Vec2, emath::easing, pos2, vec2,
};

const SHUFFLE: laps::Pace = (0.45, easing::quadratic_out);
const REPEAT: laps::Pace = (0.45, easing::cubic_out);
/// How long the "1" takes to come or go, in seconds.
const ONE_SECONDS: f32 = 0.2;
/// Where Shuffle's lines begin and where they reach their arrowheads, in the
/// icon's 24 units.
const LINES: (f32, f32) = (2.5, 18.0);
/// How much later the twist comes to the arrowheads than to the beginnings, in
/// the time one place takes to turn.
const LATER: f32 = 0.6;

/// Shuffle, Repeat or Repeat one in `rect`; `on` when the mode is.
pub fn paint(painter: &Painter, id: Id, rect: Rect, icon: Icon, on: bool, color: Color32) {
    if matches!(icon, Icon::Shuffle) {
        let share = laps::on_change(painter.ctx(), id, SHUFFLE, u8::from(on));
        shuffle(painter, rect, color, share);
        return;
    }
    let one = matches!(icon, Icon::LoopOne);
    let value = u8::from(on) + u8::from(one);
    let share = laps::on_change(painter.ctx(), id, REPEAT, value);
    let shown = painter
        .ctx()
        .animate_bool_with_time(id.with("repeat-one"), one, ONE_SECONDS);
    if share <= 0.0 && (shown <= 0.0 || shown >= 1.0) {
        let icon = if shown > 0.0 {
            Icon::LoopOne
        } else {
            Icon::Loop
        };
        icons::paint(painter, rect, icon, color);
        return;
    }
    repeat(painter, rect, color, share);
    if shown > 0.0 {
        let scale = rect.width() / 24.0;
        let middle = vec2(12.0, 12.0);
        let size = 0.5 + 0.5 * shown;
        let one = ONE.map(|at| rect.min + (middle + (at.to_vec2() - middle) * size) * scale);
        let pen = Stroke::new(pen(scale), color.gamma_multiply(shown));
        icons::rounded_stroke(painter, one.to_vec(), pen, 0.5 * scale);
    }
}

/// The Shuffle of a list, which is a button and no mode: it moves when it is
/// `pressed`.
pub fn paint_list_shuffle(painter: &Painter, id: Id, rect: Rect, pressed: bool, color: Color32) {
    let share = laps::on_press(painter.ctx(), id, SHUFFLE, pressed);
    shuffle(painter, rect, color, share);
}

/// The "1" of Repeat one.
pub(super) const ONE: [Pos2; 3] = [pos2(11.2, 10.7), pos2(12.6, 9.8), pos2(12.6, 14.3)];

/// How thick both icons' lines are.
pub(super) fn pen(scale: f32) -> f32 {
    (2.1 * scale).max(1.6)
}

fn head(painter: &Painter, corners: [Pos2; 3], rounding: f32, color: Color32) {
    painter.add(egui::Shape::convex_polygon(
        icons::rounded_path(&corners, rounding, true),
        color,
        Stroke::NONE,
    ));
}

/// How far from the middle Shuffle is at `x`, of how far it stands, with this
/// share of its twist behind.
fn spread(share: f32, x: f32) -> f32 {
    // The lines all but meet: a bend stays there, where a corner would be.
    const BEND: f32 = 0.06;
    let along = (x - LINES.0) / (LINES.1 - LINES.0);
    let turned = (share * (1.0 + LATER) - LATER * along).clamp(0.0, 1.0);
    let across = (std::f32::consts::PI * turned).cos();
    ((across * across + BEND * BEND) / (1.0 + BEND * BEND)).sqrt()
}

/// Shuffle with this share of its twist behind, 0 at rest.
pub(super) fn shuffle(painter: &Painter, rect: Rect, color: Color32, share: f32) {
    let scale = rect.width().min(rect.height()) / 24.0;
    let pen = Stroke::new(pen(scale), color);
    let moving = share > 0.0;
    let place = |at: Pos2| {
        let y = if moving {
            12.0 + (at.y - 12.0) * spread(share, at.x)
        } else {
            at.y
        };
        rect.min + vec2(at.x, y) * scale
    };
    // Each a straight start and then the curves' two handles and end.
    let strand = |start: &[(f32, f32)], curves: &[[(f32, f32); 3]]| {
        let mut path: Vec<_> = start.iter().map(|(x, y)| pos2(*x, *y)).collect();
        if moving && let [from, to] = path[..] {
            // The straight start bends too.
            path = (0..=6).map(|at| from.lerp(to, at as f32 / 6.0)).collect();
        }
        let steps = if moving { 24 } else { 12 };
        for curve in curves {
            let from = path[path.len() - 1].to_vec2();
            let [a, b, to] = curve.map(|(x, y)| vec2(x, y));
            path.extend((1..=steps).map(|index| {
                let t = index as f32 / steps as f32;
                let rest = 1.0 - t;
                (from * rest.powi(3)
                    + a * (3.0 * rest * rest * t)
                    + b * (3.0 * rest * t * t)
                    + to * t.powi(3))
                .to_pos2()
            }));
        }
        icons::rounded_stroke(painter, path.into_iter().map(place).collect(), pen, 0.0);
    };
    strand(
        &[(2.5, 6.0), (4.8, 6.0)],
        &[
            [(8.8, 6.0), (10.0, 8.8), (11.5, 12.0)],
            [(13.0, 15.2), (14.4, 18.0), (18.0, 18.0)],
        ],
    );
    // The other strand passes under it.
    strand(
        &[(2.5, 18.0), (4.8, 18.0)],
        &[[(6.7, 18.0), (8.0, 17.3), (9.0, 16.0)]],
    );
    strand(&[(14.0, 8.0)], &[[(15.0, 6.7), (16.2, 6.0), (18.0, 6.0)]]);
    for y in [6.0, 18.0] {
        // They keep their shape and follow the ends of the lines.
        let end = place(pos2(LINES.1, y));
        let corners = [(17.3, -4.0), (22.7, 0.0), (17.3, 4.0)]
            .map(|(x, aside)| end + vec2(x - LINES.1, aside) * scale);
        head(painter, corners, 1.2 * scale, color);
    }
}

/// Half of Repeat's track, clockwise from the middle of its left side to the
/// middle of the right one; the other half is this one turned half round. And
/// how long its arrow is, up to the head.
fn half_track() -> (Vec<Pos2>, f32) {
    let arc = |middle: Pos2, radius: f32, from: f32| {
        (0..=24).map(move |index| {
            let angle = std::f32::consts::FRAC_PI_2 * (from + index as f32 / 24.0);
            middle + Vec2::angled(angle) * radius
        })
    };
    let mut track = vec![pos2(3.2, 12.0)];
    track.extend(arc(pos2(7.0, 9.8), 3.8, 2.0));
    track.push(pos2(18.0, 6.0));
    let arrow = length(&track);
    track.extend(arc(pos2(18.0, 8.8), 2.8, 3.0).skip(1));
    track.push(pos2(20.8, 12.0));
    (track, arrow)
}

fn length(path: &[Pos2]) -> f32 {
    path.windows(2)
        .map(|ends| ends[0].distance(ends[1]))
        .sum::<f32>()
}

/// Repeat's arrows, this share of half a lap from their places.
fn repeat(painter: &Painter, rect: Rect, color: Color32, share: f32) {
    let scale = rect.width().min(rect.height()) / 24.0;
    let (half, arrow) = half_track();
    let turned = |at: Pos2| pos2(24.0 - at.x, 24.0 - at.y);
    let start = length(&half) * share;
    let end = start + arrow;
    // The track an arrow can reach within half a lap: once round.
    let track: Vec<_> = half
        .iter()
        .copied()
        .chain(half.iter().skip(1).copied().map(turned))
        .collect();
    let mut body = Vec::new();
    let mut heading = Vec2::X;
    let mut gone = 0.0;
    for ends in track.windows(2) {
        let long = ends[0].distance(ends[1]);
        let at = |far: f32| ends[0].lerp(ends[1], ((far - gone) / long).clamp(0.0, 1.0));
        if long > 0.0 && gone + long > start && gone < end {
            if body.is_empty() {
                body.push(at(start));
            }
            let to = at(end);
            if body.last().is_some_and(|last| last.distance(to) > 0.001) {
                body.push(to);
            }
            heading = (ends[1] - ends[0]) / long;
        }
        gone += long;
    }
    let Some(front) = body.last().copied() else {
        return;
    };
    let across = vec2(-heading.y, heading.x);
    // As in the icon: a little back over the line, and its tip ahead.
    let corners = [(-0.75, -4.0), (4.65, 0.0), (-0.75, 4.0)]
        .map(|(ahead, aside)| front + heading * ahead + across * aside);
    let pen = Stroke::new(pen(scale), color);
    for turn in [false, true] {
        let place = |at: Pos2| {
            let at = if turn { turned(at) } else { at };
            rect.min + at.to_vec2() * scale
        };
        icons::rounded_stroke(painter, body.iter().copied().map(place).collect(), pen, 0.0);
        head(painter, corners.map(place), 1.2 * scale, color);
    }
}

#[cfg(test)]
mod tests;
