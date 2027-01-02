//! Small icons drawn directly with egui. No icon font or SVG runtime.
use crate::ui::spinner::Spinner;
use crate::ui::{modes, speaker};
use eframe::egui::{self, Color32, Rect, Response, Sense, Stroke, Vec2};

#[derive(Clone, Copy, Debug)]
pub enum Icon {
    /// The handle of a row that is dragged into its place.
    Grip,
    Home,
    /// A compass: VK's music catalog.
    Compass,
    Clock,
    ArrowLeft,
    ArrowRight,
    ChevronLeft,
    ChevronRight,
    Library,
    Search,
    Refresh,
    Plus,
    Headphones,
    Play,
    Pause,
    Previous,
    Next,
    Volume(u8),
    VolumeMuted,
    /// The speaker on its way between the two above ([`speaker::icon`]).
    Speaker(speaker::Pose),
    Settings,
    Interface,
    Palette,
    Storage,
    Info,
    Shuffle,
    Loop,
    LoopOne,
    Close,
    Account,
    Heart,
    HeartFilled,
    /// A thumbs-down: VK's "Не нравится".
    Dislike,
    /// The thumbs-down of a disliked track.
    DislikeFilled,
    /// Two stacked sheets: copy text.
    Copy,
    /// Two horizontal sliders with knobs: tune something.
    Sliders,
    /// Three upright faders set at different heights: the equalizer.
    Equalizer,
    QueueAdd,
    /// "Add to queue" turned over: the plus by the first, shortest bar.
    PlayNext,
    Queue,
    Lyrics,
    Expand,
    Collapse,
    /// A computer and a phone before it: the other devices.
    Devices,
    Computer,
    Phone,
    /// A window with a small one in its corner: the mini player.
    MiniPlayer,
    PlaylistAdd,
    PlaylistRemove,
    Radio,
    Album,
    CopyLink,
    /// Three dots in a row: a menu with more actions.
    More,
    Edit,
    Trash,
    RemoveFromLibrary,
    Pin,
    /// An arrow down into a tray, for saving a file.
    Save,
    /// A check mark: done, or already there.
    Check,
    /// A folder: tracks from this computer.
    Folder,
    /// A circle struck through: block an artist.
    Block,
    /// A ball rushing right with speed lines behind it: animations.
    Motion,
    /// An open eye: show a hidden password.
    Eye,
    /// The eye struck through: hide the password again.
    EyeOff,
}

impl Icon {
    pub fn volume(volume: f32) -> Self {
        if !volume.is_finite() || volume <= 0.0 {
            return Self::VolumeMuted;
        }
        let waves = if volume <= 0.2 {
            0
        } else if volume <= 0.5 {
            1
        } else {
            2
        };
        Self::Volume(waves)
    }
}

/// Symmetric cubic lobes, a smooth cleft and a broad rounded bottom tip.
fn heart_path(rect: Rect) -> Vec<egui::Pos2> {
    let point = |x, y| rect.min + egui::vec2(x, y) * rect.size() / 24.0;
    let mut start = point(12.0, 6.8);
    let mut contour = Vec::with_capacity(84);
    for (first, second, end) in [
        ((13.1, 6.8), (13.0, 3.5), (16.5, 3.5)),
        ((19.3, 3.5), (21.0, 5.4), (21.0, 8.1)),
        ((21.0, 11.9), (16.1, 16.4), (12.9, 19.4)),
        ((12.3, 20.0), (11.7, 20.0), (11.1, 19.4)),
        ((7.9, 16.4), (3.0, 11.9), (3.0, 8.1)),
        ((3.0, 5.4), (4.7, 3.5), (7.5, 3.5)),
        ((11.0, 3.5), (10.9, 6.8), (12.0, 6.8)),
    ] {
        let first = point(first.0, first.1);
        let second = point(second.0, second.1);
        let end = point(end.0, end.1);
        for sample in 0..12 {
            let t = sample as f32 / 12.0;
            let u = 1.0 - t;
            contour.push(
                (start.to_vec2() * u.powi(3)
                    + first.to_vec2() * (3.0 * u * u * t)
                    + second.to_vec2() * (3.0 * u * t * t)
                    + end.to_vec2() * t.powi(3))
                .to_pos2(),
            );
        }
        start = end;
    }
    contour
}

/// True circular fillets soften the entire contour, including acute corners.
pub(super) fn rounded_path(points: &[egui::Pos2], radius: f32, closed: bool) -> Vec<egui::Pos2> {
    if points.len() < 3 || radius <= f32::EPSILON {
        return points.to_vec();
    }
    let mut result = Vec::with_capacity(points.len() * 13);
    if !closed {
        result.push(points[0]);
    }
    let first = usize::from(!closed);
    let end = if closed {
        points.len()
    } else {
        points.len() - 1
    };
    for index in first..end {
        let current = points[index];
        let before = points[(index + points.len() - 1) % points.len()] - current;
        let after = points[(index + 1) % points.len()] - current;
        let incoming = before.normalized();
        let outgoing = after.normalized();
        let bisector = incoming + outgoing;
        if bisector.length_sq() < 0.0001 {
            result.push(current);
            continue;
        }
        let half_angle = incoming.dot(outgoing).clamp(-1.0, 1.0).acos() * 0.5;
        let trim = (radius / half_angle.tan())
            .min(before.length() * 0.45)
            .min(after.length() * 0.45);
        let actual_radius = trim * half_angle.tan();
        let center = current + bisector.normalized() * (actual_radius / half_angle.sin());
        let start = current + incoming * trim - center;
        let finish = current + outgoing * trim - center;
        let start_angle = start.y.atan2(start.x);
        let sweep = (start.x * finish.y - start.y * finish.x).atan2(start.dot(finish));
        for sample in 0..=12 {
            let angle = start_angle + sweep * sample as f32 / 12.0;
            result.push(center + Vec2::angled(angle) * actual_radius);
        }
    }
    if !closed {
        result.push(points[points.len() - 1]);
    }
    result
}

/// One continuous mesh shares its round caps with the stroke. Overdrawing a
/// circle at each endpoint creates darker, wider-looking bulbs at small sizes.
pub(super) fn capped_stroke_mesh(
    points: &[egui::Pos2],
    stroke: Stroke,
    pixels_per_point: f32,
) -> egui::epaint::Mesh {
    let mut mesh = egui::epaint::Mesh::default();
    let radius = stroke.width * 0.5;
    let feather = 0.5 / pixels_per_point;
    let inner = (radius - feather).max(0.0);
    let outer = radius + feather;
    let mut normals = Vec::with_capacity(points.len());
    for index in 0..points.len() {
        let before = if index == 0 {
            points[1] - points[0]
        } else {
            points[index] - points[index - 1]
        }
        .normalized();
        let after = if index + 1 == points.len() {
            before
        } else {
            (points[index + 1] - points[index]).normalized()
        };
        let before_normal = egui::vec2(-before.y, before.x);
        let after_normal = egui::vec2(-after.y, after.x);
        let normal =
            (before_normal + after_normal) / (1.0 + before_normal.dot(after_normal)).max(0.01);
        normals.push(normal);
        for (offset, color) in [
            (outer, Color32::TRANSPARENT),
            (inner, stroke.color),
            (-inner, stroke.color),
            (-outer, Color32::TRANSPARENT),
        ] {
            mesh.colored_vertex(points[index] + normal * offset, color);
        }
        if index > 0 {
            let previous = ((index - 1) * 4) as u32;
            let current = (index * 4) as u32;
            for side in 0..3 {
                mesh.add_triangle(previous + side, current + side, previous + side + 1);
                mesh.add_triangle(previous + side + 1, current + side, current + side + 1);
            }
        }
    }
    for (point, normal) in [
        (points[0], normals[0]),
        (points[points.len() - 1], -normals[normals.len() - 1]),
    ] {
        let center = mesh.vertices.len() as u32;
        mesh.colored_vertex(point, stroke.color);
        let start_angle = normal.y.atan2(normal.x);
        for sample in 0..=12 {
            let angle = start_angle + std::f32::consts::PI * sample as f32 / 12.0;
            let direction = Vec2::angled(angle);
            mesh.colored_vertex(point + direction * inner, stroke.color);
            mesh.colored_vertex(point + direction * outer, Color32::TRANSPARENT);
            if sample > 0 {
                let current = center + 1 + sample * 2;
                let previous = current - 2;
                mesh.add_triangle(center, previous, current);
                mesh.add_triangle(previous, previous + 1, current);
                mesh.add_triangle(current, previous + 1, current + 1);
            }
        }
    }
    mesh
}

pub(super) fn rounded_stroke(
    painter: &egui::Painter,
    mut points: Vec<egui::Pos2>,
    stroke: Stroke,
    radius: f32,
) {
    if points.len() < 2 {
        return;
    }
    let closed = points.first() == points.last();
    if closed {
        points.pop();
    }
    let curve = rounded_path(&points, radius, closed);
    if closed {
        painter.add(egui::Shape::closed_line(curve, stroke));
    } else {
        painter.add(egui::Shape::mesh(capped_stroke_mesh(
            &curve,
            stroke,
            painter.ctx().pixels_per_point(),
        )));
    }
}

/// Fill a simple concave outline with ear-clipped triangles and one AA fringe.
/// The speaker's recessed neck is concave, so a convex triangle fan is unsafe.
fn filled_concave_mesh(
    points: &[egui::Pos2],
    color: Color32,
    pixels_per_point: f32,
) -> egui::epaint::Mesh {
    let cross = |a: Vec2, b: Vec2| a.x * b.y - a.y * b.x;
    let signed_area: f32 = points
        .iter()
        .enumerate()
        .map(|(index, point)| {
            let next = points[(index + 1) % points.len()];
            point.x * next.y - next.x * point.y
        })
        .sum();
    let winding = signed_area.signum();
    let feather = 0.5 / pixels_per_point;
    let mut mesh = egui::epaint::Mesh::default();
    let mut interior = Vec::with_capacity(points.len());
    for (index, point) in points.iter().copied().enumerate() {
        let incoming = (point - points[(index + points.len() - 1) % points.len()]).normalized();
        let outgoing = (points[(index + 1) % points.len()] - point).normalized();
        let before = egui::vec2(incoming.y, -incoming.x) * winding;
        let after = egui::vec2(outgoing.y, -outgoing.x) * winding;
        let normal = (before + after) / (1.0 + before.dot(after)).max(0.01);
        let inner = point - normal * feather;
        interior.push(inner);
        mesh.colored_vertex(inner, color);
        mesh.colored_vertex(point + normal * feather, Color32::TRANSPARENT);
        if index > 0 {
            let previous = ((index - 1) * 2) as u32;
            let current = (index * 2) as u32;
            mesh.add_triangle(previous, current, previous + 1);
            mesh.add_triangle(previous + 1, current, current + 1);
        }
    }
    let last = ((points.len() - 1) * 2) as u32;
    mesh.add_triangle(last, 0, last + 1);
    mesh.add_triangle(last + 1, 0, 1);
    let mut remaining: Vec<_> = (0..points.len()).collect();
    while remaining.len() > 2 {
        let ear = (0..remaining.len()).find(|index| {
            let a = interior[remaining[(index + remaining.len() - 1) % remaining.len()]];
            let b = interior[remaining[*index]];
            let c = interior[remaining[(index + 1) % remaining.len()]];
            if cross(b - a, c - b) * winding <= 0.00001 {
                return false;
            }
            !remaining.iter().any(|candidate| {
                let point = interior[*candidate];
                if point == a || point == b || point == c {
                    return false;
                }
                cross(b - a, point - a) * winding >= -0.00001
                    && cross(c - b, point - b) * winding >= -0.00001
                    && cross(a - c, point - c) * winding >= -0.00001
            })
        });
        let Some(index) = ear else { break };
        mesh.add_triangle(
            (remaining[(index + remaining.len() - 1) % remaining.len()] * 2) as u32,
            (remaining[index] * 2) as u32,
            (remaining[(index + 1) % remaining.len()] * 2) as u32,
        );
        remaining.remove(index);
    }
    mesh
}

pub fn paint(painter: &egui::Painter, rect: Rect, icon: Icon, color: Color32) {
    let point =
        |x: f32, y: f32| rect.min + Vec2::new(x / 24.0 * rect.width(), y / 24.0 * rect.height());
    let scale = rect.width().min(rect.height()) / 24.0;
    let stroke = Stroke::new(1.6, color);
    let line = |coordinates: &[(f32, f32)]| {
        rounded_stroke(
            painter,
            coordinates.iter().map(|(x, y)| point(*x, *y)).collect(),
            stroke,
            2.7 * scale,
        );
    };
    let polygon = |coordinates: &[(f32, f32)], radius: f32| {
        let points: Vec<_> = coordinates.iter().map(|(x, y)| point(*x, *y)).collect();
        painter.add(egui::Shape::convex_polygon(
            rounded_path(&points, radius * scale, true),
            color,
            Stroke::NONE,
        ));
    };
    let arc = |center: (f32, f32), radius: f32, start: f32, end: f32| {
        let points = (0..=20)
            .map(|index| {
                let angle = (start + (end - start) * index as f32 / 20.0).to_radians();
                point(
                    center.0 + radius * angle.cos(),
                    center.1 + radius * angle.sin(),
                )
            })
            .collect();
        rounded_stroke(painter, points, stroke, 0.0);
    };
    // The library's two upright books from `left`, and where its leaning one
    // begins. They are centred on pixels a whole step apart, so both look the
    // same and no thicker than the other icons' lines.
    let upright_books = |left: f32, step: f32, top: f32, bottom: f32| {
        let pixels = painter.ctx().pixels_per_point();
        let first = (point(left, 0.0).x * pixels).round() - 0.5;
        let step = (step * scale * pixels).round();
        for x in [first, first + step] {
            let ends = [top, bottom].map(|y| egui::pos2(x / pixels, point(0.0, y).y));
            rounded_stroke(painter, ends.to_vec(), stroke, 0.0);
        }
        (first + step * 2.0) / pixels
    };
    match icon {
        Icon::Home => {
            // A roof with eaves over the walls, and a door. The walls, the
            // floor and the lintel are centred on pixels, so they stay crisp
            // at the sidebar's size.
            let pixels = painter.ctx().pixels_per_point();
            let snap = |value: f32| ((value * pixels).floor() + 0.5) / pixels;
            let middle = point(12.0, 0.0).x;
            let floor = snap(point(0.0, 20.2).y);
            // From the left end up or down to `across`, over, and back.
            let bracket = |left: f32, ends: f32, across: f32, radius: f32| {
                let right = middle * 2.0 - left;
                let path = vec![
                    egui::pos2(left, ends),
                    egui::pos2(left, across),
                    egui::pos2(right, across),
                    egui::pos2(right, ends),
                ];
                rounded_stroke(painter, path, stroke, radius * scale);
            };
            let roof = [(2.6, 11.2), (12.0, 3.2), (21.4, 11.2)];
            let roof = roof.map(|(x, y)| point(x, y));
            rounded_stroke(painter, roof.to_vec(), stroke, 1.5 * scale);
            bracket(snap(point(5.1, 0.0).x), point(0.0, 10.4).y, floor, 2.0);
            // The door, whole pixels wide, ends short of the floor's edge.
            let door = middle - (2.5 * scale * pixels).round() / pixels;
            let lintel = snap(point(0.0, 12.7).y);
            bracket(door, floor - 1.1 * scale, lintel, 1.2);
        }
        Icon::Compass => {
            painter.circle_stroke(point(12.0, 12.0), 9.0 * scale, stroke);
            // The needle, to the north-east.
            line(&[
                (15.9, 8.1),
                (13.7, 13.7),
                (8.1, 15.9),
                (10.3, 10.3),
                (15.9, 8.1),
            ]);
        }
        Icon::Clock => {
            painter.circle_stroke(point(12.0, 12.0), 9.0 * scale, stroke);
            line(&[(12.0, 6.0), (12.0, 12.0), (16.5, 14.5)]);
        }
        Icon::ArrowLeft => {
            line(&[(20.0, 12.0), (4.0, 12.0)]);
            line(&[(10.0, 6.0), (4.0, 12.0), (10.0, 18.0)]);
        }
        Icon::ArrowRight => {
            line(&[(4.0, 12.0), (20.0, 12.0)]);
            line(&[(14.0, 6.0), (20.0, 12.0), (14.0, 18.0)]);
        }
        // Their tips stay sharp: rounded as other lines are, at this size
        // the two looked like brackets.
        Icon::ChevronLeft | Icon::ChevronRight => {
            let side = if matches!(icon, Icon::ChevronLeft) {
                1.0
            } else {
                -1.0
            };
            let path = [(3.0, -6.0), (-3.0, 0.0), (3.0, 6.0)];
            let path = path.map(|(x, y)| point(12.0 + x * side, 12.0 + y));
            let pen = Stroke::new((2.0 * scale).max(stroke.width), color);
            rounded_stroke(painter, path.to_vec(), pen, 0.3 * scale);
        }
        Icon::Settings => {
            let gear_stroke = Stroke::new(1.8, color);
            let mut outline = Vec::with_capacity(25);
            for tooth in 0..6 {
                let center_angle = tooth as f32 * 60.0 - 90.0;
                for (offset, radius) in [(-19.0, 7.5), (-14.0, 9.3), (14.0, 9.3), (19.0, 7.5)] {
                    let angle = (center_angle + offset).to_radians();
                    outline.push(point(
                        12.0 + radius * angle.cos(),
                        12.0 + radius * angle.sin(),
                    ));
                }
            }
            outline.push(outline[0]);
            rounded_stroke(painter, outline, gear_stroke, 1.5 * scale);
            painter.circle_stroke(point(12.0, 12.0), 3.0 * scale, gear_stroke);
        }
        Icon::Interface => {
            painter.rect_stroke(
                Rect::from_min_max(point(3.0, 4.0), point(21.0, 17.0)),
                2.5 * scale,
                stroke,
                egui::StrokeKind::Middle,
            );
            line(&[(12.0, 17.0), (12.0, 21.0)]);
            line(&[(8.0, 21.0), (16.0, 21.0)]);
        }
        Icon::Palette => {
            // A painter's palette: a round board with a notch for the thumb
            // at the lower right, and four paint dabs.
            let (from, to) = (55.0_f32, 345.0_f32);
            let mut outline: Vec<egui::Pos2> = (0..=40)
                .map(|i| {
                    let angle = (from + (to - from) * i as f32 / 40.0).to_radians();
                    point(12.0 + 9.0 * angle.cos(), 12.0 + 9.0 * angle.sin())
                })
                .collect();
            // The notch curves inwards from the arc's end back to its start.
            let end = (
                12.0 + 9.0 * to.to_radians().cos(),
                12.0 + 9.0 * to.to_radians().sin(),
            );
            let start = (
                12.0 + 9.0 * from.to_radians().cos(),
                12.0 + 9.0 * from.to_radians().sin(),
            );
            let control = (14.5, 13.0);
            for i in 1..10 {
                let t = i as f32 / 10.0;
                let (a, b, c) = ((1.0 - t) * (1.0 - t), 2.0 * (1.0 - t) * t, t * t);
                outline.push(point(
                    a * end.0 + b * control.0 + c * start.0,
                    a * end.1 + b * control.1 + c * start.1,
                ));
            }
            painter.add(egui::Shape::closed_line(outline, stroke));
            // Four dabs on an arc between the middle and the rim, across
            // from the thumb's bite.
            for angle in [140.0_f32, 195.0, 250.0, 305.0] {
                let angle = angle.to_radians();
                painter.circle_filled(
                    point(12.0 + 4.8 * angle.cos(), 12.0 + 4.8 * angle.sin()),
                    1.5 * scale,
                    color,
                );
            }
        }
        Icon::Storage => {
            let top = (0..=32)
                .map(|i| {
                    let angle = i as f32 / 32.0 * std::f32::consts::TAU;
                    point(12.0 + 8.0 * angle.cos(), 5.5 + 3.0 * angle.sin())
                })
                .collect();
            painter.add(egui::Shape::closed_line(top, stroke));
            line(&[(4.0, 5.5), (4.0, 18.0)]);
            line(&[(20.0, 5.5), (20.0, 18.0)]);
            let bottom = (0..=16)
                .map(|i| {
                    let angle = i as f32 / 16.0 * std::f32::consts::PI;
                    point(12.0 + 8.0 * angle.cos(), 18.0 + 3.0 * angle.sin())
                })
                .collect();
            rounded_stroke(painter, bottom, stroke, 0.8 * scale);
        }
        Icon::Info => {
            painter.circle_stroke(point(12.0, 12.0), 9.0 * scale, stroke);
            painter.circle_filled(point(12.0, 7.5), 1.0 * scale, color);
            line(&[(12.0, 11.5), (12.0, 17.0)]);
        }
        Icon::Play => polygon(&[(6.5, 3.0), (21.0, 12.0), (6.5, 21.0)], 2.8),
        Icon::Pause => {
            // Both bars use the same integer pixel dimensions and positions.
            // Independent floating edges can make one look wider at fractional DPI.
            let pixels_per_point = painter.ctx().pixels_per_point();
            let width = (5.5 * scale * pixels_per_point).round().max(2.0);
            let gap = (2.0 * scale * pixels_per_point).round().max(1.0);
            let height = (18.0 * scale * pixels_per_point).round().max(4.0);
            let left = (rect.center().x * pixels_per_point - (width * 2.0 + gap) * 0.5).round();
            let top = (rect.center().y * pixels_per_point - height * 0.5).round();
            for left in [left, left + width + gap] {
                painter.rect_filled(
                    Rect::from_min_size(
                        egui::pos2(left, top) / pixels_per_point,
                        egui::vec2(width, height) / pixels_per_point,
                    ),
                    width * 0.5 / pixels_per_point,
                    color,
                );
            }
        }
        Icon::Previous => {
            painter.rect_filled(
                Rect::from_min_max(point(4.0, 4.0), point(7.5, 20.0)),
                1.75 * scale,
                color,
            );
            polygon(&[(20.5, 3.5), (6.5, 12.0), (20.5, 20.5)], 2.5);
        }
        Icon::Next => {
            painter.rect_filled(
                Rect::from_min_max(point(16.5, 4.0), point(20.0, 20.0)),
                1.75 * scale,
                color,
            );
            polygon(&[(3.5, 3.5), (17.5, 12.0), (3.5, 20.5)], 2.5);
        }
        Icon::Volume(_) | Icon::VolumeMuted | Icon::Speaker(_) => {
            let pose = match icon {
                Icon::Volume(waves) => speaker::Pose::standing(waves),
                Icon::Speaker(pose) => pose,
                _ => speaker::Pose::MUTED,
            };
            let body = rounded_path(
                &[
                    point(3.0, 8.5),
                    point(6.5, 8.5),
                    point(12.0, 3.0),
                    point(12.0, 21.0),
                    point(6.5, 15.5),
                    point(3.0, 15.5),
                ],
                2.7 * scale,
                true,
            );
            painter.add(egui::Shape::mesh(filled_concave_mesh(
                &body,
                color,
                painter.ctx().pixels_per_point(),
            )));
            let lines = [((16.0, 9.5), (21.0, 14.5)), ((16.0, 14.5), (21.0, 9.5))];
            for ((from, to), drawn) in lines.into_iter().zip(speaker::cross_lines(pose.cross)) {
                if drawn > 0.0 {
                    let end = |from: f32, to: f32| egui::lerp(from..=to, drawn);
                    line(&[from, (end(from.0, to.0), end(from.1, to.1))]);
                }
            }
            for (index, (radius_x, radius_y)) in [(5.0, 7.0), (8.0, 10.0)].into_iter().enumerate() {
                let there = pose.waves[index];
                if there <= 0.0 {
                    continue;
                }
                let (half, out) = speaker::wave(pose, index);
                let points = (0..=20)
                    .map(|step| {
                        let angle = (half * (step as f32 / 10.0 - 1.0)).to_radians();
                        point(
                            13.0 + (radius_x + out) * angle.cos(),
                            12.0 + (radius_y + out) * angle.sin(),
                        )
                    })
                    .collect();
                let stroke = Stroke::new(stroke.width, color.gamma_multiply(there));
                rounded_stroke(painter, points, stroke, 0.0);
            }
        }
        Icon::Library => {
            let book = upright_books(4.0, 5.0, 4.0, 20.0);
            let at = |x: f32, y: f32| egui::pos2(book + x * scale, point(0.0, y).y);
            let cover = [(0.0, 5.0), (4.0, 4.0), (8.0, 19.0), (4.0, 20.0), (0.0, 5.0)];
            let cover = cover.map(|(x, y)| at(x, y));
            rounded_stroke(painter, cover.to_vec(), stroke, 0.5 * scale);
        }
        Icon::PlaylistAdd | Icon::PlaylistRemove => {
            // The library with the corner of its leaning book given to the
            // sign, which stands exactly where "Add to queue" has its plus:
            // the two icons end on the same lines at the right and below.
            let book = upright_books(3.4, 4.0, 5.3, 21.0);
            let at = |x: f32, y: f32| egui::pos2(book + x * scale, point(0.0, y).y);
            let cover = [(1.5, 12.0), (0.0, 6.3), (4.0, 5.3), (4.6, 7.6)];
            let cover = cover.map(|(x, y)| at(x, y));
            rounded_stroke(painter, cover.to_vec(), stroke, 0.5 * scale);
            line(&[(12.5, 16.5), (21.5, 16.5)]);
            if matches!(icon, Icon::PlaylistAdd) {
                line(&[(17.0, 12.0), (17.0, 21.0)]);
            }
        }
        Icon::Search => {
            painter.circle_stroke(point(10.0, 10.0), 6.5 * scale, stroke);
            let handle_start = 10.0 + (6.5 + stroke.width / scale) / 2.0_f32.sqrt();
            line(&[(handle_start, handle_start), (21.0, 21.0)]);
        }
        Icon::Refresh => {
            // One arrow round most of a circle, its head solid as Loop's are.
            const RADIUS: f32 = 7.9;
            const END: f32 = 308.0;
            let pen = Stroke::new((2.1 * scale).max(stroke.width), color);
            let on = |angle: f32| Vec2::angled(angle.to_radians()) * RADIUS;
            let place = |at: Vec2| (12.0 + at.x, 12.0 + at.y);
            let path = (0..=56).map(|index| {
                let (x, y) = place(on(END - 5.0 * index as f32));
                point(x, y)
            });
            rounded_stroke(painter, path.collect(), pen, 0.0);
            // The head follows the circle: along its middle's tangent.
            let along = Vec2::angled((END + 106.0).to_radians());
            let across = along.rot90() * 5.0;
            let base = on(END) - along * 1.2;
            let head = [base + across, base + along * 7.4, base - across];
            polygon(&head.map(place), 1.2);
        }
        Icon::Plus => {
            line(&[(5.0, 12.0), (19.0, 12.0)]);
            line(&[(12.0, 5.0), (12.0, 19.0)]);
        }
        Icon::Headphones => {
            // A band running down into two solid cups: outlined ones filled
            // up unevenly at the size of a text line. On a large placeholder
            // the band thickens with the cups.
            let stroke = Stroke::new(stroke.width.max(1.9 * scale), color);
            let mut band = vec![point(3.4, 17.0)];
            band.extend((0..=24).map(|index| {
                let angle = std::f32::consts::PI * (1.0 + index as f32 / 24.0);
                point(12.0 + 8.6 * angle.cos(), 12.6 + 8.6 * angle.sin())
            }));
            band.push(point(20.6, 17.0));
            rounded_stroke(painter, band, stroke, 0.0);
            for left in [2.6, 16.4] {
                painter.rect_filled(
                    Rect::from_min_max(point(left, 14.0), point(left + 5.0, 21.4)),
                    2.4 * scale,
                    color,
                );
            }
        }
        // Both lie beside previous, play and next: a heavier pen than the
        // other icons' and solid arrowheads, as those are solid.
        Icon::Shuffle => modes::shuffle(painter, rect, color, 0.0),
        Icon::Loop | Icon::LoopOne => {
            let pen = Stroke::new(modes::pen(scale), color);
            // The lower half is the upper one turned half round.
            for turned in [false, true] {
                let at = |x: f32, y: f32| {
                    if turned { (24.0 - x, 24.0 - y) } else { (x, y) }
                };
                let mut half = vec![at(3.2, 12.0)];
                half.extend((0..=12).map(|index| {
                    let angle = std::f32::consts::PI * (1.0 + index as f32 / 24.0);
                    at(7.0 + 3.8 * angle.cos(), 9.8 + 3.8 * angle.sin())
                }));
                half.push(at(18.0, 6.0));
                let half = half.into_iter().map(|(x, y)| point(x, y)).collect();
                rounded_stroke(painter, half, pen, 0.0);
                // Its rounded tip ends flush with the other half's outer edge.
                polygon(&[at(17.25, 2.0), at(22.65, 6.0), at(17.25, 10.0)], 1.2);
            }
            if matches!(icon, Icon::LoopOne) {
                let one = modes::ONE.map(|at| point(at.x, at.y)).to_vec();
                rounded_stroke(painter, one, pen, 0.5 * scale);
            }
        }
        Icon::Grip => {
            for (x, y) in [(9.0, 6.0), (9.0, 12.0), (9.0, 18.0)] {
                painter.circle_filled(point(x, y), 1.5 * scale, color);
                painter.circle_filled(point(x + 6.0, y), 1.5 * scale, color);
            }
        }
        Icon::More => {
            for x in [5.0, 12.0, 19.0] {
                painter.circle_filled(point(x, 12.0), 1.9 * scale, color);
            }
        }
        Icon::Close => {
            line(&[(6.0, 6.0), (18.0, 18.0)]);
            line(&[(18.0, 6.0), (6.0, 18.0)]);
        }
        Icon::RemoveFromLibrary => {
            painter.circle_stroke(point(12.0, 12.0), 9.0 * scale, stroke);
            line(&[(9.0, 9.0), (15.0, 15.0)]);
            line(&[(15.0, 9.0), (9.0, 15.0)]);
        }
        Icon::Account => {
            painter.circle_stroke(point(12.0, 8.0), 3.5 * scale, stroke);
            let shoulders = [
                (4.0, 21.0),
                (4.5, 18.5),
                (7.0, 16.0),
                (12.0, 15.0),
                (17.0, 16.0),
                (19.5, 18.5),
                (20.0, 21.0),
            ];
            line(&shoulders);
        }
        Icon::Lyrics => {
            // Balance the heavier capsule against the handle so the microphone
            // sits on the same optical center as adjacent player controls.
            let mic_point = |x: f32, y: f32| {
                point(
                    11.25 + (x + y) * std::f32::consts::FRAC_1_SQRT_2,
                    12.75 + (x - y) * std::f32::consts::FRAC_1_SQRT_2,
                )
            };
            rounded_stroke(
                painter,
                [
                    (-1.6, 1.2),
                    (-1.25, -8.3),
                    (0.0, -9.0),
                    (1.25, -8.3),
                    (1.6, 1.2),
                ]
                .into_iter()
                .map(|(x, y)| mic_point(x, y))
                .collect(),
                stroke,
                1.0 * scale,
            );
            let mut head = Vec::with_capacity(34);
            for (center, start) in [(6.0, 0.0), (3.0, std::f32::consts::PI)] {
                for index in 0..=16 {
                    let angle = start + std::f32::consts::PI * index as f32 / 16.0;
                    head.push(mic_point(3.0 * angle.cos(), center + 3.0 * angle.sin()));
                }
            }
            painter.add(egui::Shape::closed_line(head, stroke));
            rounded_stroke(
                painter,
                vec![mic_point(-2.8, 2.0), mic_point(2.8, 2.0)],
                stroke,
                0.0,
            );
        }
        Icon::Expand => {
            line(&[(3.0, 9.0), (3.0, 3.0), (9.0, 3.0)]);
            line(&[(15.0, 3.0), (21.0, 3.0), (21.0, 9.0)]);
            line(&[(21.0, 15.0), (21.0, 21.0), (15.0, 21.0)]);
            line(&[(9.0, 21.0), (3.0, 21.0), (3.0, 15.0)]);
        }
        Icon::Collapse => {
            line(&[(3.0, 8.0), (8.0, 8.0), (8.0, 3.0)]);
            line(&[(16.0, 3.0), (16.0, 8.0), (21.0, 8.0)]);
            line(&[(21.0, 16.0), (16.0, 16.0), (16.0, 21.0)]);
            line(&[(8.0, 21.0), (8.0, 16.0), (3.0, 16.0)]);
        }
        Icon::Devices => {
            // The screen's outline stops short of the phone.
            line(&[
                (11.0, 16.5),
                (2.5, 16.5),
                (2.5, 4.5),
                (20.0, 4.5),
                (20.0, 6.5),
            ]);
            line(&[(7.0, 20.0), (11.0, 20.0)]);
            line(&[
                (18.0, 9.5),
                (21.5, 9.5),
                (21.5, 20.5),
                (14.5, 20.5),
                (14.5, 9.5),
                (18.0, 9.5),
            ]);
        }
        Icon::Computer => {
            line(&[
                (12.0, 4.0),
                (21.5, 4.0),
                (21.5, 16.5),
                (2.5, 16.5),
                (2.5, 4.0),
                (12.0, 4.0),
            ]);
            line(&[(8.0, 20.0), (16.0, 20.0)]);
        }
        Icon::Phone => {
            line(&[
                (12.0, 2.5),
                (18.0, 2.5),
                (18.0, 21.5),
                (6.0, 21.5),
                (6.0, 2.5),
                (12.0, 2.5),
            ]);
            line(&[(10.5, 18.0), (13.5, 18.0)]);
        }
        Icon::MiniPlayer => {
            // The window's outline stops short of the small one.
            line(&[
                (9.0, 19.0),
                (3.0, 19.0),
                (3.0, 4.0),
                (21.0, 4.0),
                (21.0, 9.5),
            ]);
            polygon(
                &[(12.0, 12.5), (22.0, 12.5), (22.0, 20.0), (12.0, 20.0)],
                1.8,
            );
        }
        Icon::Queue => {
            line(&[(3.0, 5.0), (21.0, 5.0)]);
            line(&[(3.0, 11.0), (21.0, 11.0)]);
            line(&[(3.0, 17.0), (11.0, 17.0)]);
            polygon(&[(16.0, 15.0), (21.0, 18.0), (16.0, 21.0)], 1.3);
        }
        Icon::QueueAdd => {
            line(&[(3.0, 6.0), (16.0, 6.0)]);
            line(&[(3.0, 11.0), (13.0, 11.0)]);
            line(&[(3.0, 16.0), (10.0, 16.0)]);
            line(&[(17.0, 12.0), (17.0, 21.0)]);
            line(&[(12.5, 16.5), (21.5, 16.5)]);
        }
        Icon::PlayNext => {
            line(&[(3.0, 8.0), (10.0, 8.0)]);
            line(&[(3.0, 13.0), (13.0, 13.0)]);
            line(&[(3.0, 18.0), (16.0, 18.0)]);
            line(&[(17.0, 3.0), (17.0, 12.0)]);
            line(&[(12.5, 7.5), (21.5, 7.5)]);
        }
        Icon::Radio => {
            painter.circle_filled(point(12.0, 12.0), 2.3 * scale, color);
            for radius in [6.0, 10.0] {
                arc((12.0, 12.0), radius, -45.0, 45.0);
                arc((12.0, 12.0), radius, 135.0, 225.0);
            }
        }
        Icon::Album => {
            painter.circle_stroke(point(12.0, 12.0), 9.0 * scale, stroke);
            painter.circle_stroke(point(12.0, 12.0), 3.0 * scale, stroke);
            painter.circle_filled(point(12.0, 12.0), 0.9 * scale, color);
        }
        Icon::Pin => {
            line(&[(8.0, 3.5), (16.0, 3.5)]);
            line(&[
                (9.0, 3.5),
                (9.0, 10.0),
                (5.5, 14.0),
                (18.5, 14.0),
                (15.0, 10.0),
                (15.0, 3.5),
            ]);
            line(&[(12.0, 14.0), (12.0, 21.0)]);
        }
        Icon::Edit => {
            line(&[
                (4.0, 16.5),
                (4.0, 20.0),
                (7.5, 20.0),
                (20.0, 7.5),
                (16.5, 4.0),
                (4.0, 16.5),
            ]);
            line(&[(14.5, 6.0), (18.0, 9.5)]);
        }
        Icon::Trash => {
            line(&[(4.0, 6.0), (20.0, 6.0)]);
            line(&[(8.5, 6.0), (8.5, 3.5), (15.5, 3.5), (15.5, 6.0)]);
            line(&[(6.0, 6.0), (7.0, 20.0), (17.0, 20.0), (18.0, 6.0)]);
            line(&[(10.0, 10.0), (10.5, 16.5)]);
            line(&[(14.0, 10.0), (13.5, 16.5)]);
        }
        Icon::CopyLink => {
            line(&[(9.0, 15.0), (15.0, 9.0)]);
            line(&[
                (7.0, 13.0),
                (4.0, 16.0),
                (4.0, 19.0),
                (7.0, 21.0),
                (10.0, 20.0),
                (13.0, 17.0),
            ]);
            line(&[
                (11.0, 7.0),
                (14.0, 4.0),
                (17.0, 3.0),
                (20.0, 5.0),
                (20.0, 8.0),
                (17.0, 11.0),
            ]);
        }
        Icon::Sliders => {
            // The equalizer's tracks and solid knobs lying down, the same
            // upside down. Both run along the middle of a row of pixels:
            // elsewhere they blur.
            let pixel = 1.0 / painter.pixels_per_point();
            let middle = (rect.center() / pixel).round() * pixel;
            let whole = |units: f32| ((units * scale / pixel - 0.5).round() + 0.5) * pixel;
            for side in [-1.0, 1.0] {
                let y = middle.y + side * whole(4.5);
                let end = Vec2::new(8.5 * scale, 0.0);
                let track = egui::pos2(middle.x, y);
                // Not a `line_segment`: egui moves those between pixels.
                rounded_stroke(painter, vec![track - end, track + end], stroke, 0.0);
                let knob = egui::pos2(middle.x - side * whole(4.0), y);
                painter.circle_filled(knob, 3.0 * scale, color);
            }
        }
        Icon::Equalizer => {
            // Solid knobs on full tracks stay readable at sidebar sizes.
            for (x, knob) in [(5.0, 15.0), (12.0, 8.0), (19.0, 13.0)] {
                line(&[(x, 3.5), (x, 20.5)]);
                painter.circle_filled(point(x, knob), 3.0 * scale, color);
            }
        }
        Icon::Check => {
            line(&[(4.5, 12.5), (9.5, 17.5), (19.5, 6.5)]);
        }
        Icon::Block => {
            // The slash meets the ring at its inner edge on the diagonal.
            painter.circle_stroke(point(12.0, 12.0), 8.5 * scale, stroke);
            line(&[(6.2, 6.2), (17.8, 17.8)]);
        }
        Icon::Motion => {
            // The ball on the right; the lines trail off its left side,
            // the middle one longest, all clear of it.
            painter.circle_stroke(point(15.5, 12.0), 5.5 * scale, stroke);
            line(&[(5.0, 8.0), (8.0, 8.0)]);
            line(&[(2.5, 12.0), (7.0, 12.0)]);
            line(&[(5.0, 16.0), (8.0, 16.0)]);
        }
        Icon::Eye | Icon::EyeOff => {
            // Two arcs through the corners (2.5, 12) and (21.5, 12) meeting
            // 6.5 above and below the middle, round the pupil.
            arc((12.0, 15.69), 10.19, 201.2, 338.8);
            arc((12.0, 8.31), 10.19, 21.2, 158.8);
            painter.circle_stroke(point(12.0, 12.0), 3.0 * scale, stroke);
            if matches!(icon, Icon::EyeOff) {
                line(&[(4.5, 4.5), (19.5, 19.5)]);
            }
        }
        Icon::Folder => {
            line(&[
                (3.5, 18.5),
                (3.5, 5.5),
                (9.5, 5.5),
                (11.5, 8.0),
                (20.5, 8.0),
                (20.5, 18.5),
                (3.5, 18.5),
            ]);
            line(&[(3.5, 11.5), (20.5, 11.5)]);
        }
        Icon::Save => {
            line(&[(12.0, 3.5), (12.0, 15.0)]);
            line(&[(7.0, 10.0), (12.0, 15.0), (17.0, 10.0)]);
            line(&[(4.0, 14.5), (4.0, 20.0), (20.0, 20.0), (20.0, 14.5)]);
        }
        Icon::Copy => {
            line(&[
                (9.0, 9.0),
                (20.0, 9.0),
                (20.0, 20.0),
                (9.0, 20.0),
                (9.0, 9.0),
            ]);
            line(&[(4.5, 15.0), (4.5, 4.5), (15.0, 4.5)]);
        }
        Icon::Heart | Icon::HeartFilled => {
            let contour = heart_path(rect);
            if matches!(icon, Icon::HeartFilled) {
                painter.add(egui::Shape::mesh(filled_concave_mesh(
                    &contour,
                    color,
                    painter.ctx().pixels_per_point(),
                )));
            } else {
                painter.add(egui::Shape::closed_line(contour, stroke));
            }
        }
        Icon::Dislike => {
            line(&THUMB_HAND);
            line(&THUMB_CUFF);
        }
        Icon::DislikeFilled => {
            let hand: Vec<_> = THUMB_SOLID_HAND
                .iter()
                .map(|(x, y)| point(*x, *y))
                .collect();
            painter.add(egui::Shape::mesh(filled_concave_mesh(
                &rounded_path(&hand, 1.4 * scale, true),
                color,
                painter.ctx().pixels_per_point(),
            )));
            polygon(&THUMB_SOLID_CUFF, 1.4);
        }
    }
}

/// Thumbs down: the hand with its thumb pointing down, and the cuff.
const THUMB_HAND: [(f32, f32); 10] = [
    (12.2, 21.0),
    (16.8, 14.2),
    (16.8, 3.5),
    (7.0, 3.5),
    (3.3, 11.8),
    (4.9, 13.8),
    (9.7, 13.8),
    (8.9, 17.9),
    (10.3, 21.0),
    (12.2, 21.0),
];
const THUMB_CUFF: [(f32, f32); 5] = [
    (16.8, 3.5),
    (20.7, 3.5),
    (20.7, 14.2),
    (16.8, 14.2),
    (16.8, 3.5),
];
/// The same as solid shapes, grown by half the outline's width so both icons
/// cover the same area; a gap keeps the cuff apart from the hand.
const THUMB_SOLID_HAND: [(f32, f32); 9] = [
    (12.6, 21.9),
    (16.0, 16.9),
    (16.0, 2.7),
    (6.5, 2.7),
    (2.4, 11.9),
    (4.5, 14.6),
    (8.7, 14.6),
    (8.0, 18.1),
    (9.8, 21.9),
];
const THUMB_SOLID_CUFF: [(f32, f32); 4] = [(17.6, 2.7), (21.5, 2.7), (21.5, 15.0), (17.6, 15.0)];

/// How long a thumbs-down strikes, or lets go.
pub const THUMB_SECONDS: f32 = 0.5;

/// The thumbs-down the user has just pressed, `progress` into its motion.
#[derive(Clone, Copy, Debug)]
pub struct ThumbSwing {
    /// It marks the track; otherwise the mark is taken off.
    pub down: bool,
    pub progress: f32,
}

/// The thumbs-down of a track, a sibling of [`heart_button`].
pub fn dislike_button(
    ui: &mut egui::Ui,
    label: &str,
    enabled: bool,
    disliked: bool,
    swing: Option<ThumbSwing>,
) -> Response {
    let icon = if disliked {
        Icon::DislikeFilled
    } else {
        Icon::Dislike
    };
    track_button_painted(
        ui,
        icon,
        label,
        enabled,
        disliked,
        false,
        |ui, _, rect, color| match swing.filter(|swing| swing.progress < 1.0) {
            Some(swing) => paint_thumb_swing(ui, rect, swing, color),
            None => paint(ui.painter(), rect, icon, color),
        },
    )
}

/// Where the thumb is, in the icon's grid of 24.
#[derive(Clone, Copy, Debug, Default)]
struct ThumbPose {
    /// Degrees about the wrist: up when positive.
    turn: f32,
    /// How far below its place.
    drop: f32,
    /// How much flatter, against the ground.
    squash: f32,
    /// How much of it is filled.
    fill: f32,
}

/// The part of the strike in which the thumb swings back, and the one at
/// which it hits.
const THUMB_RAISED_AT: f32 = 0.24;
const THUMB_HITS_AT: f32 = 0.4;

fn thumb_pose(swing: ThumbSwing) -> ThumbPose {
    use egui::emath::{easing, lerp};
    use std::f32::consts::PI;
    const RAISED: (f32, f32) = (22.0, -2.2);
    const HIT: (f32, f32) = (-14.0, 2.0);
    let progress = swing.progress.clamp(0.0, 1.0);
    if !swing.down {
        // It hops off, and what filled it drains.
        let hop = (PI * (progress / 0.6).min(1.0)).sin();
        let landing = (PI * ((progress - 0.6) / 0.4).max(0.0)).sin();
        return ThumbPose {
            turn: 12.0 * hop,
            drop: -2.4 * hop,
            squash: 0.07 * landing,
            fill: 1.0 - easing::cubic_out((progress / 0.45).min(1.0)),
        };
    }
    if progress < THUMB_RAISED_AT {
        let raised = easing::cubic_out(progress / THUMB_RAISED_AT);
        return ThumbPose {
            turn: RAISED.0 * raised,
            drop: RAISED.1 * raised,
            ..Default::default()
        };
    }
    if progress < THUMB_HITS_AT {
        let fall = ((progress - THUMB_RAISED_AT) / (THUMB_HITS_AT - THUMB_RAISED_AT)).powi(2);
        return ThumbPose {
            turn: lerp(RAISED.0..=HIT.0, fall),
            drop: lerp(RAISED.1..=HIT.1, fall),
            ..Default::default()
        };
    }
    let after = (progress - THUMB_HITS_AT) / (1.0 - THUMB_HITS_AT);
    let ring = (-4.5 * after).exp() * (3.0 * PI * after).cos() * (1.0 - after);
    ThumbPose {
        turn: HIT.0 * ring,
        drop: HIT.1 * ring,
        squash: 0.14 * (PI * (after / 0.35).min(1.0)).sin(),
        fill: easing::cubic_out((after / 0.45).min(1.0)),
    }
}

/// The thumb in `rect` as it swings back, strikes the ground and fills from
/// the blow while dust flies aside; taken off, it hops and drains.
fn paint_thumb_swing(ui: &egui::Ui, rect: Rect, swing: ThumbSwing, color: Color32) {
    const WRIST: egui::Pos2 = egui::pos2(18.7, 8.9);
    const GROUND: f32 = 21.0;
    let painter = ui.painter();
    let accent = crate::ui::theme::accent();
    let pose = thumb_pose(swing);
    let scale = rect.width() / 24.0;
    let turn = egui::emath::Rot2::from_angle(pose.turn.to_radians());
    let place = |point: egui::Pos2| {
        let point = WRIST + turn * (point - WRIST);
        let point = egui::pos2(
            12.0 + (point.x - 12.0) * (1.0 + 0.6 * pose.squash),
            GROUND + (point.y - GROUND) * (1.0 - pose.squash) + pose.drop,
        );
        rect.min + point.to_vec2() * scale
    };
    // The outline goes as the solid shape, with its gap, takes its place.
    let outline = color.gamma_multiply(1.0 - ((pose.fill - 0.7) / 0.3).max(0.0));
    for path in [&THUMB_HAND[..], &THUMB_CUFF[..]] {
        rounded_stroke(
            painter,
            path.iter()
                .map(|(x, y)| place(egui::pos2(*x, *y)))
                .collect(),
            Stroke::new(1.6, outline),
            2.7 * scale,
        );
    }
    if pose.fill > 0.02 {
        // Each part grows from its own middle, so it stays inside itself.
        for (path, middle) in [
            (&THUMB_SOLID_HAND[..], egui::pos2(12.5, 10.0)),
            (&THUMB_SOLID_CUFF[..], egui::pos2(19.55, 8.85)),
        ] {
            let points: Vec<_> = path
                .iter()
                .map(|(x, y)| place(middle + (egui::pos2(*x, *y) - middle) * pose.fill))
                .collect();
            painter.add(egui::Shape::mesh(filled_concave_mesh(
                &rounded_path(&points, 1.4 * scale * pose.fill, true),
                if swing.down { color } else { accent },
                ui.ctx().pixels_per_point(),
            )));
        }
    }
    let dust = (swing.progress - THUMB_HITS_AT) / 0.45;
    if swing.down && dust > 0.0 && dust < 1.0 {
        let from = rect.min + egui::vec2(11.3, 22.0) * scale;
        let reach = rect.width() * (0.2 + 0.34 * egui::emath::easing::cubic_out(dust));
        let radius = rect.width() / 18.0 * 1.2 * (1.0 - dust).sqrt();
        let alpha = (dust / 0.08).min(1.0) * (1.0 - dust * dust);
        for (x, y) in [(-1.0, -0.1), (1.0, -0.1), (-0.72, -0.5), (0.72, -0.5)] {
            painter.circle_filled(
                from + egui::vec2(x, y) * reach,
                radius,
                color.gamma_multiply(alpha),
            );
        }
    }
    ui.ctx().request_repaint();
}

/// A button beside the title of My music: under the pointer it has the square
/// of the magnifier over a list of tracks (`search_field`), and nothing behind
/// it otherwise.
/// `paint_icon` gets the icon's place and colour.
pub fn title_button(
    ui: &mut egui::Ui,
    label: &str,
    enabled: bool,
    paint_icon: impl FnOnce(&egui::Painter, &Response, Rect, Color32),
) -> Response {
    ui.add_enabled_ui(enabled, |ui| {
        // The row is as tall as it was with round buttons.
        let size = egui::vec2(TITLE_BUTTON, TITLE_BUTTON + 2.0);
        let (slot, response) = ui.allocate_exact_size(size, Sense::click());
        let rect = Rect::from_center_size(slot.center(), Vec2::splat(TITLE_BUTTON));
        let lit =
            response.hovered() || response.has_focus() || response.is_pointer_button_down_on();
        let color = if lit {
            let square =
                Rect::from_center_size(rect.center(), Vec2::splat(super::search_field::HEIGHT));
            ui.painter()
                .rect_filled(square, 8.0, crate::ui::theme::surface());
            crate::ui::theme::strong()
        } else {
            ui.style().interact(&response).fg_stroke.color
        };
        paint_icon(ui.painter(), &response, rect.shrink(8.0), color);
        response.widget_info(|| {
            egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), label)
        });
        response.on_hover_text(label)
    })
    .inner
}

/// The side of the buttons beside the title of My music.
pub const TITLE_BUTTON: f32 = 36.0;

pub fn compact_button(
    ui: &mut egui::Ui,
    icon: Icon,
    label: &str,
    enabled: bool,
    primary: bool,
) -> Response {
    ui.add_enabled_ui(enabled, |ui| {
        let (rect, response) = ui.allocate_exact_size(Vec2::splat(38.0), Sense::click());
        let visuals = ui.style().interact(&response);
        let fill = if primary {
            crate::ui::theme::primary()
        } else {
            visuals.bg_fill
        };
        let morph = primary && matches!(icon, Icon::Play | Icon::Pause);
        if morph {
            // Only the circle grows: Play and Pause stand on whole pixels and
            // would tremble on the way.
            let grown = ui.ctx().animate_bool_with_time_and_easing(
                response.id.with("grown"),
                response.hovered() || response.is_pointer_button_down_on(),
                PLAY_GROWTH_SECONDS,
                egui::emath::easing::cubic_out,
            );
            let radius = rect.width() * 0.5 + PLAY_GROWTH * grown;
            ui.painter().circle_filled(rect.center(), radius, fill);
        } else if primary
            // On VK Mix's colours the button would be lost without it; the
            // others have their circle only under the pointer.
            || matches!(icon, Icon::Sliders)
            || response.hovered()
            || response.has_focus()
            || response.is_pointer_button_down_on()
        {
            ui.painter().rect_filled(rect, 19.0, fill);
        }
        let inset = if primary && matches!(icon, Icon::Play) {
            PLAY_INSET
        } else if primary && matches!(icon, Icon::Pause) {
            PAUSE_INSET
        } else {
            9.0
        };
        let color = if primary {
            let lit = response.hovered() || response.is_pointer_button_down_on();
            play_color(fill, lit)
        } else {
            visuals.fg_stroke.color
        };
        if morph {
            play_pause_in_circle(
                ui.painter(),
                response.id.with("play-pause-morph"),
                rect.shrink(PAUSE_INSET),
                matches!(icon, Icon::Pause),
                color,
            );
        } else if matches!(icon, Icon::Previous | Icon::Next) {
            crate::ui::skip::paint(
                ui.painter(),
                response.id,
                rect.shrink(inset),
                matches!(icon, Icon::Next),
                response.clicked(),
                color,
            );
        } else {
            paint(ui.painter(), rect.shrink(inset), icon, color);
        }
        response.widget_info(|| {
            egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), label)
        });
        response.on_hover_text(label)
    })
    .inner
}

/// The player's Play and Pause at any size, its middle at `center`, without
/// the circle growing under the pointer. `busy` shows the spinner instead.
pub fn play_circle(
    ui: &mut egui::Ui,
    center: egui::Pos2,
    size: f32,
    pause: bool,
    busy: bool,
    label: &str,
) -> Response {
    let rect = Rect::from_center_size(center, Vec2::splat(size));
    let response = ui.interact(rect, ui.id().with("play-circle"), Sense::click());
    let fill = crate::ui::theme::primary();
    ui.painter().circle_filled(rect.center(), size * 0.5, fill);
    // On whole points, as in the player: the signs' edges stay sharp.
    let sign = rect.shrink((PAUSE_INSET * size / 38.0).round());
    let lit = response.hovered() || response.is_pointer_button_down_on();
    let color = play_color(fill, lit);
    if busy {
        Spinner::new().color(color).paint_at(ui, sign.shrink(2.0));
    } else {
        let id = response.id.with("play-pause-morph");
        play_pause_in_circle(ui.painter(), id, sign, pause, color);
    }
    if response.has_focus() {
        ui.painter().circle_stroke(
            rect.center(),
            size * 0.5 + 2.0,
            Stroke::new(1.5, crate::ui::theme::accent()),
        );
    }
    if response.clicked() {
        // A click leaves no focus ring behind.
        response.surrender_focus();
    }
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), label)
    });
    response.on_hover_text(label)
}

/// Play and Pause on their circle: white or black by theme, turned over where
/// the accent's fill would swallow them. A light sign is softened at rest and
/// pure under the pointer: the hover shows as it brightening on its circle. A
/// dark one is always pure: mixed with a bright circle it looked washed out,
/// as if the circle showed through it.
fn play_color(fill: Color32, lit: bool) -> Color32 {
    let pure = crate::ui::palette::current().play_icon_on(fill);
    if pure.intensity() < 0.5 || lit {
        pure
    } else {
        egui::lerp(egui::Rgba::from(pure)..=egui::Rgba::from(fill), 0.35).into()
    }
}

/// Where Play and Pause sit in the player's 38-point circle.
const PLAY_INSET: f32 = 5.0;
const PAUSE_INSET: f32 = 7.0;
/// How much wider that circle is on each side under the pointer, in points,
/// and how long it takes to grow, in seconds.
const PLAY_GROWTH: f32 = 2.5;
const PLAY_GROWTH_SECONDS: f32 = 0.2;
/// How long Play takes to become Pause and back, in seconds.
const PLAY_PAUSE_MORPH: f32 = 0.22;
/// Points along each corner of the morphing shapes.
const CORNER_POINTS: usize = 13;

/// Play's box for Pause's `rect`: a twelfth larger on each side, as the
/// player gives them (28 and 24 points), so the triangle looks as large as
/// the bars.
fn play_box(pause: Rect) -> Rect {
    pause.expand(pause.width() / 12.0)
}

/// The same in a circle, with as much space before the flat side as after
/// the tip. The tip is rounded, so with the box in the middle Play stands
/// half a point to the right in the player.
fn play_box_in_circle(pause: Rect) -> Rect {
    let play = play_box(pause);
    play.translate(Vec2::new(-play.width() / 50.0, 0.0))
}

/// Play or Pause in `rect` (Pause's box; Play's is a little larger, see
/// [`play_box`]), flowing into each other when `pause` changes for the same
/// `id`, as the player's button does. A place not drawn in the previous
/// frame (scrolled away, hidden) shows its state without a morph.
pub fn play_pause(painter: &egui::Painter, id: egui::Id, rect: Rect, pause: bool, color: Color32) {
    play_pause_at(painter, id, rect, play_box(rect), pause, color);
}

/// The same in the middle of a round button.
pub fn play_pause_in_circle(
    painter: &egui::Painter,
    id: egui::Id,
    rect: Rect,
    pause: bool,
    color: Color32,
) {
    let play = play_box_in_circle(rect);
    play_pause_at(painter, id, rect, play, pause, color);
}

fn play_pause_at(
    painter: &egui::Painter,
    id: egui::Id,
    rect: Rect,
    play: Rect,
    pause: bool,
    color: Color32,
) {
    let position = play_pause_position(painter.ctx(), id, pause);
    if position > 0.0 && position < 1.0 {
        paint_morph(
            painter,
            play,
            rect,
            egui::emath::easing::cubic_in_out(position),
            color,
        );
    } else {
        // At rest, the icon it stands at: the frame of a press has not
        // moved yet and still shows the old one.
        if position >= 1.0 {
            paint(painter, rect, Icon::Pause, color);
        } else {
            paint(painter, play, Icon::Play, color);
        }
    }
}

/// Where the morph is, from Play (0) to Pause (1). It moves with the clock
/// (egui's `animate_bool` steps at most one frame's length at a time, and
/// uneven frames made it stutter) and turns back from where it is; the
/// frame that changes direction does not move.
fn play_pause_position(ctx: &egui::Context, id: egui::Id, pause: bool) -> f32 {
    #[derive(Clone, Copy)]
    struct Morph {
        position: f32,
        pause: bool,
        tick: f64,
        frame: u64,
    }
    let now = ctx.input(|input| input.time);
    let frame = ctx.cumulative_frame_nr();
    let end = if pause { 1.0 } else { 0.0 };
    let mut morph = ctx
        .data_mut(|data| data.get_temp::<Morph>(id))
        .filter(|morph| frame <= morph.frame + 1)
        .unwrap_or(Morph {
            position: end,
            pause,
            tick: now,
            frame,
        });
    morph.frame = frame;
    if morph.pause == pause {
        let step = (now - morph.tick).max(0.0) as f32 / PLAY_PAUSE_MORPH;
        morph.position = if pause {
            (morph.position + step).min(1.0)
        } else {
            (morph.position - step).max(0.0)
        };
    } else {
        morph.pause = pause;
    }
    morph.tick = now;
    ctx.data_mut(|data| data.insert_temp(id, morph));
    if morph.position != end {
        ctx.request_repaint();
    }
    morph.position
}

/// The rounded corner at `corner` between the edges to `before` and
/// `after`, as `samples` points from the first edge to the second; a corner
/// without rounding is the same point repeated, so every corner has as many
/// points and shapes can turn into each other point by point.
fn fillet(
    before: egui::Pos2,
    corner: egui::Pos2,
    after: egui::Pos2,
    radius: f32,
    samples: usize,
) -> Vec<egui::Pos2> {
    let incoming = (before - corner).normalized();
    let outgoing = (after - corner).normalized();
    let bisector = incoming + outgoing;
    if radius <= f32::EPSILON || bisector.length_sq() < 0.0001 {
        return vec![corner; samples];
    }
    let half_angle = incoming.dot(outgoing).clamp(-1.0, 1.0).acos() * 0.5;
    let trim = radius / half_angle.tan();
    let center = corner + bisector.normalized() * (radius / half_angle.sin());
    let start = corner + incoming * trim - center;
    let finish = corner + outgoing * trim - center;
    let start_angle = start.y.atan2(start.x);
    let sweep = (start.x * finish.y - start.y * finish.x).atan2(start.dot(finish));
    (0..samples)
        .map(|sample| {
            let angle = start_angle + sweep * sample as f32 / (samples - 1) as f32;
            center + Vec2::angled(angle) * radius
        })
        .collect()
}

/// A closed outline of four corners, each with its own rounding.
fn four_corners(corners: [egui::Pos2; 4], radii: [f32; 4]) -> Vec<egui::Pos2> {
    (0..4)
        .flat_map(|index| {
            fillet(
                corners[(index + 3) % 4],
                corners[index],
                corners[(index + 1) % 4],
                radii[index],
                CORNER_POINTS,
            )
        })
        .collect()
}

/// The two halves of Play (0) on their way to the two bars of Pause (1).
/// Play is cut down the middle: the left half becomes the left bar, the
/// right half — its tip split in two — the right one. At the start the
/// halves overlap a little so no seam shows between them.
fn play_pause_shapes(
    play: Rect,
    pause: Rect,
    toward: f32,
    pixels_per_point: f32,
) -> [Vec<egui::Pos2>; 2] {
    let at = |rect: Rect, x: f32, y: f32| rect.min + Vec2::new(x, y) * (rect.width() / 24.0);
    // The same triangle and rounding as `Icon::Play`.
    let play_radius = 2.8 * play.width() / 24.0;
    let top = |x: f32| at(play, x, 3.0 + (x - 6.5) / 14.5 * 9.0);
    let bottom = |x: f32| at(play, x, 21.0 - (x - 6.5) / 14.5 * 9.0);
    let (corner, tip, base) = (
        at(play, 6.5, 3.0),
        at(play, 21.0, 12.0),
        at(play, 6.5, 21.0),
    );
    let (middle, overlap) = (13.75, 0.6);
    let left_play = [
        fillet(
            base,
            corner,
            top(middle + overlap),
            play_radius,
            CORNER_POINTS,
        ),
        vec![top(middle + overlap); CORNER_POINTS],
        vec![bottom(middle + overlap); CORNER_POINTS],
        fillet(
            bottom(middle + overlap),
            base,
            corner,
            play_radius,
            CORNER_POINTS,
        ),
    ]
    .concat();
    let tip_arc = fillet(
        top(middle - overlap),
        tip,
        bottom(middle - overlap),
        play_radius,
        CORNER_POINTS * 2 - 1,
    );
    let right_play = [
        vec![top(middle - overlap); CORNER_POINTS],
        tip_arc[..CORNER_POINTS].to_vec(),
        tip_arc[CORNER_POINTS - 1..].to_vec(),
        vec![bottom(middle - overlap); CORNER_POINTS],
    ]
    .concat();
    // The bars of `Icon::Pause`, on the same whole pixels: 5.5 wide, 2
    // apart, 18 tall, fully round.
    let scale = pause.width() / 24.0;
    let width = (5.5 * scale * pixels_per_point).round().max(2.0);
    let gap = (2.0 * scale * pixels_per_point).round().max(1.0);
    let height = (18.0 * scale * pixels_per_point).round().max(4.0);
    let first = (pause.center().x * pixels_per_point - (width * 2.0 + gap) * 0.5).round();
    let top = (pause.center().y * pixels_per_point - height * 0.5).round();
    let bar_radius = width * 0.5 / pixels_per_point;
    let bar = |left: f32| {
        let rect = Rect::from_min_size(
            egui::pos2(left, top) / pixels_per_point,
            egui::vec2(width, height) / pixels_per_point,
        );
        four_corners(
            [
                rect.left_top(),
                rect.right_top(),
                rect.right_bottom(),
                rect.left_bottom(),
            ],
            [bar_radius; 4],
        )
    };
    // Point for point, duplicates kept: every shape has as many points in
    // the same order, so the cut between the halves stays at known places
    // (`LEFT_CUT`, `RIGHT_CUT`).
    let blend = |from: &[egui::Pos2], to: &[egui::Pos2]| -> Vec<egui::Pos2> {
        from.iter()
            .zip(to)
            .map(|(from, to)| from.lerp(*to, toward))
            .collect()
    };
    [
        blend(&left_play, &bar(first)),
        blend(&right_play, &bar(first + width + gap)),
    ]
}

/// The edge along which Play is cut, in each half: from this point to the
/// next. The left half's runs down from the last point of its top edge;
/// the right half's closes it, from the last point of its bottom edge
/// back to the first.
const LEFT_CUT: usize = CORNER_POINTS * 2 - 1;
const RIGHT_CUT: usize = CORNER_POINTS * 4 - 1;

fn paint_morph(painter: &egui::Painter, play: Rect, pause: Rect, toward: f32, color: Color32) {
    let pixels_per_point = painter.ctx().pixels_per_point();
    for mesh in morph_meshes(play, pause, toward, color, pixels_per_point) {
        painter.add(egui::Shape::mesh(mesh));
    }
}

/// The two halves as meshes. Each is filled as a fan from its middle —
/// both stay convex all the way, and a fan has no holes however close
/// their points come (the ear clipping used before lost triangles among
/// the near-duplicate points of the first frames and flashed a hole in
/// Play). Their outlines are smoothed by a band a pixel wide, centred on
/// the edge, except along the cut: there it lies outside the half while
/// the halves still overlap, so the two bands never thin each other into
/// a light seam, and it comes back to the centre as the gap between the
/// bars opens to its full width.
fn morph_meshes(
    play: Rect,
    pause: Rect,
    toward: f32,
    color: Color32,
    pixels_per_point: f32,
) -> [egui::epaint::Mesh; 2] {
    let [left, right] = play_pause_shapes(play, pause, toward, pixels_per_point);
    let cut_x = |shape: &[egui::Pos2], from: usize| {
        (shape[from].x + shape[(from + 1) % shape.len()].x) * 0.5
    };
    let gap = (cut_x(&right, RIGHT_CUT) - cut_x(&left, LEFT_CUT)) * pixels_per_point;
    let full_gap = (2.0 * pause.width() / 24.0 * pixels_per_point)
        .round()
        .max(1.0);
    let centred = (gap / full_gap).clamp(0.0, 1.0);
    [
        smooth_convex_mesh(&left, LEFT_CUT, centred, color, pixels_per_point),
        smooth_convex_mesh(&right, RIGHT_CUT, centred, color, pixels_per_point),
    ]
}

/// A convex outline filled from its middle, with a smoothing band a pixel
/// wide along its edge: centred on it, but on the edge from `cut` to the
/// next point lying outside it by `1 − centred` of its half-width.
/// Repeated points are allowed.
fn smooth_convex_mesh(
    points: &[egui::Pos2],
    cut: usize,
    centred: f32,
    color: Color32,
    pixels_per_point: f32,
) -> egui::epaint::Mesh {
    let count = points.len();
    let mut mesh = egui::epaint::Mesh::default();
    if count < 3 {
        return mesh;
    }
    let signed_area: f32 = (0..count)
        .map(|index| {
            let (point, next) = (points[index], points[(index + 1) % count]);
            point.x * next.y - next.x * point.y
        })
        .sum();
    let winding = if signed_area < 0.0 { -1.0 } else { 1.0 };
    // The nearest point along the outline that is not this one, so that
    // repeated points still get the direction of their edges.
    let apart = |index: usize, forward: bool| {
        let here = points[index];
        (1..count)
            .map(|step| {
                if forward {
                    points[(index + step) % count]
                } else {
                    points[(index + count - step) % count]
                }
            })
            .find(|point| point.distance_sq(here) > 1e-6)
            .unwrap_or(here)
    };
    let feather = 0.5 / pixels_per_point;
    let on_cut = |index: usize| index == cut || index == (cut + 1) % count;
    let mut inner = Vec::with_capacity(count);
    for (index, point) in points.iter().copied().enumerate() {
        let incoming = (point - apart(index, false)).normalized();
        let outgoing = (apart(index, true) - point).normalized();
        let before = egui::vec2(incoming.y, -incoming.x) * winding;
        let after = egui::vec2(outgoing.y, -outgoing.x) * winding;
        // A mitre, but never longer than twice the band: a sharp turn
        // between nearly equal points must not throw a spike out.
        let normal = (before + after) / (1.0 + before.dot(after)).max(0.5);
        let shift = if on_cut(index) { 1.0 - centred } else { 0.0 };
        let inside = point - normal * feather * (1.0 - shift);
        let outside = point + normal * feather * (1.0 + shift);
        inner.push(inside);
        mesh.colored_vertex(inside, color);
        mesh.colored_vertex(outside, Color32::TRANSPARENT);
    }
    for index in 0..count {
        let (current, next) = ((index * 2) as u32, (((index + 1) % count) * 2) as u32);
        mesh.add_triangle(current, next, current + 1);
        mesh.add_triangle(current + 1, next, next + 1);
    }
    let middle = inner
        .iter()
        .fold(Vec2::ZERO, |sum, point| sum + point.to_vec2())
        / count as f32;
    let centre = mesh.vertices.len() as u32;
    mesh.colored_vertex(middle.to_pos2(), color);
    for index in 0..count {
        mesh.add_triangle(
            centre,
            (index * 2) as u32,
            (((index + 1) % count) * 2) as u32,
        );
    }
    mesh
}

/// Playback modes use a colored glyph and dot rather than an idle button frame.
pub fn toggle_button_sized(
    ui: &mut egui::Ui,
    icon: Icon,
    label: &str,
    enabled: bool,
    selected: bool,
    size: f32,
) -> Response {
    ui.add_enabled_ui(enabled, |ui| {
        let (rect, response) = ui.allocate_exact_size(Vec2::splat(size), Sense::click());
        let visuals = ui.style().interact(&response);
        if response.hovered() || response.has_focus() || response.is_pointer_button_down_on() {
            ui.painter().rect_filled(rect, size * 0.5, visuals.bg_fill);
        }
        let color = if selected {
            crate::ui::theme::accent()
        } else {
            visuals.fg_stroke.color
        };
        let place = Vec2::splat(if matches!(icon, Icon::Lyrics) {
            22.0
        } else {
            20.0
        });
        let place = Rect::from_center_size(rect.center(), place);
        if matches!(icon, Icon::Shuffle | Icon::Loop | Icon::LoopOne) {
            modes::paint(ui.painter(), response.id, place, icon, selected, color);
        } else {
            paint(ui.painter(), place, icon, color);
        }
        if selected {
            ui.painter().circle_filled(
                egui::pos2(rect.center().x, rect.bottom() - 4.0),
                1.5,
                color,
            );
        }
        response.widget_info(|| {
            egui::WidgetInfo::selected(egui::WidgetType::Button, ui.is_enabled(), selected, label)
        });
        response
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .on_hover_text(label)
    })
    .inner
}

pub fn panel_button(ui: &mut egui::Ui, rect: Rect, icon: Icon, label: &str) -> Response {
    panel_button_untold(ui, rect, icon, label).on_hover_text(label)
}

/// `panel_button` with `label` for screen readers alone: where something
/// else opens under the pointer.
pub fn panel_button_untold(ui: &mut egui::Ui, rect: Rect, icon: Icon, label: &str) -> Response {
    let response = ui
        .put(rect, egui::Button::new("").frame(false))
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    paint(
        ui.painter(),
        rect.shrink(6.0),
        icon,
        if response.hovered() {
            crate::ui::theme::strong()
        } else {
            crate::ui::theme::muted()
        },
    );
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), label)
    });
    response
}

/// How long a heart pulses or breaks.
pub const HEART_SECONDS: f32 = 0.55;

/// How a heart moves after the user pressed it.
#[derive(Clone, Copy, Debug, Default)]
pub struct HeartMotion {
    /// The user has just asked to add this: when it turns liked, its heart
    /// pulses. Hearts that turn liked by themselves (VK confirming the
    /// library, a list loading) stay still.
    pub asked: bool,
    /// How far into breaking the heart is of what the user has just removed.
    pub broken: Option<f32>,
}

/// Compact library action: the caller owns the saved state and server request.
pub fn heart_button(
    ui: &mut egui::Ui,
    label: &str,
    enabled: bool,
    liked: bool,
    motion: HeartMotion,
) -> Response {
    let icon = if liked {
        Icon::HeartFilled
    } else {
        Icon::Heart
    };
    let response = track_button_painted(
        ui,
        icon,
        label,
        enabled,
        liked,
        false,
        |ui, id, rect, color| paint_heart(ui, id, rect, liked, color, motion),
    );
    if response.clicked() {
        let pressed = PressedHeart {
            rect: response.rect.shrink(2.0),
            clip: ui.clip_rect(),
            layer: ui.layer_id(),
            frame: ui.ctx().cumulative_frame_nr(),
        };
        ui.ctx()
            .data_mut(|data| data.insert_temp(egui::Id::NULL, pressed));
    }
    response
}

/// The heart of the button `id` in `rect`: at rest in `color`, or moving.
pub fn paint_heart(
    ui: &egui::Ui,
    id: egui::Id,
    rect: Rect,
    liked: bool,
    color: Color32,
    motion: HeartMotion,
) {
    let icon = if liked {
        Icon::HeartFilled
    } else {
        Icon::Heart
    };
    // Followed at every frame, to know when it turns liked.
    let pulse = heart_pulse(ui.ctx(), id, liked, motion.asked);
    // The row that has taken a removed track's place: the heart of the track
    // breaks there, and the row's own comes through.
    let left = left_heart(ui.ctx(), rect);
    if let Some(progress) = left.or(motion.broken).filter(|progress| *progress < 1.0) {
        paint_heart_break(ui, rect, progress, Some((icon, color)));
    } else if let Some(progress) = pulse {
        paint_heart_pulse(ui, rect, progress, color);
    } else {
        paint(ui.painter(), rect, icon, color);
    }
}

/// The heart pressed last, and in which frame.
#[derive(Clone, Copy)]
struct PressedHeart {
    rect: Rect,
    clip: Rect,
    layer: egui::LayerId,
    frame: u64,
}

/// The place of a heart whose row has left the list: it breaks there.
#[derive(Clone, Copy)]
struct LeftHeart {
    pressed: PressedHeart,
    at: std::time::Instant,
    /// The last frame in which another heart in its place showed it.
    shown: u64,
}

impl LeftHeart {
    fn progress(&self) -> f32 {
        self.at.elapsed().as_secs_f32() / HEART_SECONDS
    }
}

/// The heart pressed in this frame goes on breaking in its place, though its
/// row leaves the list at once.
pub fn leave_heart(ctx: &egui::Context, at: std::time::Instant) {
    let frame = ctx.cumulative_frame_nr();
    ctx.data_mut(|data| {
        let pressed = data.get_temp::<PressedHeart>(egui::Id::NULL);
        if let Some(pressed) = pressed.filter(|pressed| pressed.frame == frame) {
            let left = LeftHeart {
                pressed,
                at,
                shown: frame,
            };
            data.insert_temp(egui::Id::NULL, left);
        }
    });
}

/// Another page is open, or the track is back: nothing breaks any more.
pub fn forget_left_heart(ctx: &egui::Context) {
    ctx.data_mut(|data| data.remove::<LeftHeart>(egui::Id::NULL));
}

/// How far the heart that was in `rect` is into breaking.
fn left_heart(ctx: &egui::Context, rect: Rect) -> Option<f32> {
    let frame = ctx.cumulative_frame_nr();
    ctx.data_mut(|data| {
        let mut left = data.get_temp::<LeftHeart>(egui::Id::NULL)?;
        if left.pressed.rect.center().distance(rect.center()) > 2.0 {
            return None;
        }
        left.shown = frame;
        data.insert_temp(egui::Id::NULL, left);
        Some(left.progress())
    })
}

/// Breaks the heart left behind when no other has taken its place, as after
/// the last row. Call it once the page is drawn.
pub fn paint_left_heart(ui: &egui::Ui) {
    let ctx = ui.ctx();
    let Some(left) = ctx.data(|data| data.get_temp::<LeftHeart>(egui::Id::NULL)) else {
        return;
    };
    let progress = left.progress();
    if progress >= 1.0 {
        forget_left_heart(ctx);
    } else if left.shown != ctx.cumulative_frame_nr() {
        let painter = ctx
            .layer_painter(left.pressed.layer)
            .with_clip_rect(left.pressed.clip);
        break_heart(&painter, left.pressed.rect, progress);
    }
}

/// How far this place's heart is into its pulse, or `None` when it is at
/// rest: a pulse starts when the heart turns liked in a frame after one it
/// was drawn unliked in, while `asked`.
fn heart_pulse(ctx: &egui::Context, id: egui::Id, liked: bool, asked: bool) -> Option<f32> {
    #[derive(Clone, Copy)]
    struct Pulse {
        liked: bool,
        frame: u64,
        started: Option<f64>,
    }
    let id = id.with("heart-pulse");
    let now = ctx.input(|input| input.time);
    let frame = ctx.cumulative_frame_nr();
    let previous = ctx
        .data_mut(|data| data.get_temp::<Pulse>(id))
        .filter(|pulse| frame <= pulse.frame + 1);
    let mut pulse = previous.unwrap_or(Pulse {
        liked,
        frame,
        started: None,
    });
    if liked && asked && previous.is_some_and(|previous| !previous.liked) {
        pulse.started = Some(now);
    }
    if !liked {
        pulse.started = None;
    }
    pulse.liked = liked;
    pulse.frame = frame;
    let progress = pulse
        .started
        .map(|started| (now - started) as f32 / HEART_SECONDS);
    if progress.is_some_and(|progress| progress >= 1.0) {
        pulse.started = None;
    }
    ctx.data_mut(|data| data.insert_temp(id, pulse));
    let progress = progress.filter(|progress| *progress < 1.0)?;
    ctx.request_repaint();
    Some(progress.max(0.0))
}

/// The heart in `rect`, `progress` into its pulse, over the plain one the
/// button drew: it swells a little and back, fills from its middle out of
/// its outline, and six dots fly off it and fade.
fn paint_heart_pulse(ui: &egui::Ui, rect: Rect, progress: f32, color: Color32) {
    use egui::emath::easing;
    let painter = ui.painter();
    let centre = rect.center();
    let swell = 1.0 + 0.22 * (std::f32::consts::PI * (progress / 0.7).min(1.0)).sin();
    let heart = Rect::from_center_size(centre, rect.size() * swell);
    let pixels_per_point = ui.ctx().pixels_per_point();
    painter.add(egui::Shape::closed_line(
        heart_path(heart),
        Stroke::new(1.6, color),
    ));
    let fill = easing::cubic_out((progress / 0.45).min(1.0));
    if fill > 0.01 {
        let inside = Rect::from_center_size(centre, heart.size() * fill);
        painter.add(egui::Shape::mesh(filled_concave_mesh(
            &heart_path(inside),
            color,
            pixels_per_point,
        )));
    }
    // The dots: out from the heart's edge, shrinking and fading.
    // They set off from just outside the swollen heart once it has
    // filled a little, so they never sit on it.
    let burst = ((progress - 0.25) / 0.75).clamp(0.0, 1.0);
    if burst > 0.0 && burst < 1.0 {
        let reach = rect.width() * (0.66 + 0.3 * easing::cubic_out(burst));
        let radius = rect.width() / 18.0 * 1.3 * (1.0 - burst).sqrt();
        // In quickly rather than popping up, then out as they slow.
        let alpha = (burst / 0.08).min(1.0) * (1.0 - burst * burst);
        for dot in 0..6 {
            let angle = std::f32::consts::TAU * dot as f32 / 6.0 - std::f32::consts::FRAC_PI_2;
            painter.circle_filled(
                centre + Vec2::angled(angle) * reach,
                radius,
                color.gamma_multiply(alpha),
            );
        }
    }
}

/// The part of the break in which the heart is still whole.
const HEART_CRACKS_AT: f32 = 0.2;

/// The left and right halves of the heart in `rect`, split from its cleft to
/// its tip along one zigzag.
fn heart_halves(rect: Rect) -> [Vec<egui::Pos2>; 2] {
    // The contour starts in the cleft and passes the tip halfway.
    const TIP: usize = 42;
    let contour = heart_path(rect);
    let crack =
        [(14.4, 11.0), (9.6, 14.2)].map(|(x, y)| rect.min + egui::vec2(x, y) * rect.size() / 24.0);
    let mut right = contour[..=TIP].to_vec();
    right.extend(crack.iter().rev());
    let mut left = contour[TIP..].to_vec();
    left.push(contour[0]);
    left.extend(crack);
    [left, right]
}

/// The heart in `rect`, `progress` into breaking, while the one that `stays`
/// there comes through.
fn paint_heart_break(ui: &egui::Ui, rect: Rect, progress: f32, stays: Option<(Icon, Color32)>) {
    let shown = ((progress - HEART_CRACKS_AT) / (1.0 - HEART_CRACKS_AT) - 0.5) / 0.5;
    if let Some((icon, color)) = stays.filter(|_| shown > 0.0) {
        paint(
            ui.painter(),
            rect,
            icon,
            color.gamma_multiply(shown.min(1.0)),
        );
    }
    // In full colour even in a row whose buttons are faded meanwhile.
    let painter = ui
        .ctx()
        .layer_painter(ui.layer_id())
        .with_clip_rect(ui.clip_rect());
    break_heart(&painter, rect, progress);
}

/// The breaking heart itself: it shrinks a little, snaps in two along a
/// zigzag, and the halves swing apart from the tip, fall and fade.
fn break_heart(painter: &egui::Painter, rect: Rect, progress: f32) {
    use egui::emath::easing;
    let color = crate::ui::theme::accent();
    let pixels_per_point = painter.ctx().pixels_per_point();
    let whole = |scale: f32| Rect::from_center_size(rect.center(), rect.size() * scale);
    if progress < HEART_CRACKS_AT {
        let shrink = easing::cubic_out((progress / HEART_CRACKS_AT).max(0.0));
        painter.add(egui::Shape::mesh(filled_concave_mesh(
            &heart_path(whole(1.0 - 0.14 * shrink)),
            color,
            pixels_per_point,
        )));
        painter.ctx().request_repaint();
        return;
    }
    let apart = ((progress - HEART_CRACKS_AT) / (1.0 - HEART_CRACKS_AT)).min(1.0);
    if apart >= 1.0 {
        return;
    }
    let size = rect.width();
    let place = whole(0.86 + 0.14 * easing::cubic_out((apart / 0.2).min(1.0)));
    let tip = place.min + egui::vec2(12.0, 19.85) * place.size() / 24.0;
    let turn = (8.0 + 16.0 * apart * apart).to_radians();
    let aside = size * (0.05 + 0.13 * apart);
    let fall = size * 0.5 * apart.powi(3);
    let color = color.gamma_multiply(1.0 - ((apart - 0.5) / 0.5).max(0.0));
    for (half, side) in heart_halves(place).into_iter().zip([-1.0, 1.0]) {
        let turned = egui::emath::Rot2::from_angle(turn * side);
        let moved: Vec<_> = half
            .into_iter()
            .map(|point| tip + turned * (point - tip) + egui::vec2(aside * side, fall))
            .collect();
        painter.add(egui::Shape::mesh(filled_concave_mesh(
            &moved,
            color,
            pixels_per_point,
        )));
    }
    painter.ctx().request_repaint();
}

/// The colour of a small track action: the accent of a selected one or the
/// muted gray. A clear step towards white when `lit` (hovered): the gray
/// turns nearly white, the accent lightens.
fn track_button_color(selected: bool, lit: bool) -> Color32 {
    let (base, step) = if selected {
        (crate::ui::theme::accent(), 0.35)
    } else {
        (crate::ui::theme::muted(), 0.75)
    };
    if lit {
        base.lerp_to_gamma(crate::ui::theme::strong(), step)
    } else {
        base
    }
}

/// Small track actions share the heart's spacing, colors and pending state.
pub fn track_button(
    ui: &mut egui::Ui,
    icon: Icon,
    label: &str,
    enabled: bool,
    selected: bool,
    pending: bool,
) -> Response {
    track_button_painted(
        ui,
        icon,
        label,
        enabled,
        selected,
        pending,
        |ui, _, rect, color| paint(ui.painter(), rect, icon, color),
    )
}

/// [`track_button`] with its icon drawn by `draw` (its id, place and colour).
fn track_button_painted(
    ui: &mut egui::Ui,
    icon: Icon,
    label: &str,
    enabled: bool,
    selected: bool,
    pending: bool,
    draw: impl FnOnce(&egui::Ui, egui::Id, Rect, Color32),
) -> Response {
    ui.add_enabled_ui(enabled && !pending, |ui| {
        let (rect, response) = ui.allocate_exact_size(Vec2::splat(22.0), Sense::click());
        let color = track_button_color(selected, response.hovered() || response.has_focus());
        if pending {
            Spinner::new().color(color).paint_at(ui, rect.shrink(2.0));
        } else {
            draw(ui, response.id, rect.shrink(2.0), color);
        }
        response.widget_info(|| {
            egui::WidgetInfo::selected(
                if matches!(
                    icon,
                    Icon::Heart | Icon::HeartFilled | Icon::Dislike | Icon::DislikeFilled
                ) {
                    egui::WidgetType::Checkbox
                } else {
                    egui::WidgetType::Button
                },
                ui.is_enabled(),
                selected,
                label,
            )
        });
        // Like, dislike and track mix are buttons, not links: the arrow.
        response.on_hover_text(label)
    })
    .inner
}

pub fn show(ui: &mut egui::Ui, icon: Icon, color: Color32, size: f32) -> Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(size), Sense::hover());
    paint(ui.painter(), rect, icon, color);
    response
}

pub fn button(ui: &mut egui::Ui, icon: Icon, label: &str, enabled: bool) -> Response {
    wide_button(ui, Some(icon), label, enabled, 0.0)
}

/// A dialog's close cross at `rect` (28 points): highlighted under the
/// pointer or focus, with a pointing hand, as in every other dialog.
pub fn close_button(ui: &mut egui::Ui, rect: Rect, label: &str) -> bool {
    let response = ui.interact(rect, ui.id().with(("dialog-close", label)), Sense::click());
    if response.hovered() || response.has_focus() {
        ui.painter()
            .rect_filled(rect, 8.0, crate::ui::theme::selected());
    }
    paint(
        ui.painter(),
        rect.shrink(7.0),
        Icon::Close,
        crate::ui::theme::muted(),
    );
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, label));
    response
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(label)
        .clicked()
}

/// How wide [`button`] is for `label`.
pub fn button_width(ui: &egui::Ui, label: &str) -> f32 {
    let font = egui::TextStyle::Button.resolve(ui.style());
    ui.fonts_mut(|fonts| fonts.layout_no_wrap(label.into(), font, Color32::PLACEHOLDER))
        .size()
        .x
        + 54.0
}

/// How wide a [`wide_button`] has to be to say any of `labels` without getting
/// wider or narrower.
pub fn widest_button(ui: &egui::Ui, labels: &[&str]) -> f32 {
    labels
        .iter()
        .map(|label| button_width(ui, label))
        .fold(0.0, f32::max)
        .ceil()
}

/// [`button`] at least `width` wide, its icon and name in the middle. With no
/// icon the spinner is in its place, as in every other loading place.
pub fn wide_button(
    ui: &mut egui::Ui,
    icon: Option<Icon>,
    label: &str,
    enabled: bool,
    width: f32,
) -> Response {
    ui.add_enabled_ui(enabled, |ui| {
        let font = egui::TextStyle::Button.resolve(ui.style());
        let text_color = ui.visuals().text_color();
        let galley = ui.painter().layout_no_wrap(label.into(), font, text_color);
        let own = galley.size().x + 54.0;
        let size = Vec2::new(own.max(width), 36.0);
        let shift = ((size.x - own) * 0.5).round();
        let (rect, response) = ui.allocate_exact_size(size, Sense::click());
        let visuals = ui.style().interact(&response);
        ui.painter().rect(
            rect,
            8.0,
            visuals.bg_fill,
            visuals.bg_stroke,
            egui::StrokeKind::Inside,
        );
        let icon_rect =
            Rect::from_min_size(rect.min + Vec2::new(12.0 + shift, 10.0), Vec2::splat(16.0));
        match icon {
            // "Listen"/"Pause" flows like the player's button.
            Some(icon @ (Icon::Play | Icon::Pause)) => play_pause(
                ui.painter(),
                response.id.with("play-pause-morph"),
                icon_rect,
                matches!(icon, Icon::Pause),
                visuals.fg_stroke.color,
            ),
            Some(icon) => paint(ui.painter(), icon_rect, icon, visuals.fg_stroke.color),
            None => Spinner::new()
                .color(visuals.fg_stroke.color)
                .paint_at(ui, icon_rect),
        }
        ui.painter().galley(
            rect.min + Vec2::new(36.0 + shift, (36.0 - galley.size().y) * 0.5),
            galley,
            text_color,
        );
        response.widget_info(|| {
            egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), label)
        });
        response
    })
    .inner
}

#[cfg(test)]
mod tests {
    use super::*;

    fn render(icon: Icon, size: f32) -> (egui::Context, egui::FullOutput, Rect) {
        render_at(icon, size, 1.0)
    }

    fn render_at(
        icon: Icon,
        size: f32,
        pixels_per_point: f32,
    ) -> (egui::Context, egui::FullOutput, Rect) {
        let context = egui::Context::default();
        context.set_pixels_per_point(pixels_per_point);
        context.tessellation_options_mut(|options| options.prerasterized_discs = false);
        let rect = Rect::from_min_size(egui::pos2(12.0, 12.0), Vec2::splat(size));
        let mut output = context.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(80.0, 80.0),
                )),
                ..Default::default()
            },
            |ui| paint(ui.painter(), rect, icon, Color32::WHITE),
        );
        output.textures_delta.clear();
        (context, output, rect)
    }

    #[test]
    fn play_and_pause_move_with_the_clock_and_turn_back_from_where_they_are() {
        let context = egui::Context::default();
        let id = egui::Id::new("synthetic-morph");
        let at = |time: f64, pause: bool| {
            let mut position = f32::NAN;
            let mut output = context.run_ui(
                egui::RawInput {
                    time: Some(time),
                    ..Default::default()
                },
                |ui| position = play_pause_position(ui.ctx(), id, pause),
            );
            output.textures_delta.clear();
            position
        };
        assert_eq!(at(1.0, false), 0.0);
        // Long after the last frame, the press does not jump ahead.
        assert_eq!(at(9.0, true), 0.0);
        let quarter = f64::from(PLAY_PAUSE_MORPH) / 4.0;
        // A slow frame moves it as far as the time that passed.
        assert!((at(9.0 + 2.0 * quarter, true) - 0.5).abs() < 0.001);
        // Pressed again: back from halfway, not from the end.
        assert!((at(9.0 + 3.0 * quarter, false) - 0.5).abs() < 0.001);
        assert!((at(9.0 + 4.0 * quarter, false) - 0.25).abs() < 0.001);
        assert_eq!(at(10.0, false), 0.0);
    }

    #[test]
    fn play_is_drawn_as_large_as_pause_looks_wherever_they_share_a_place() {
        // The player's sizes: Play in 28 points, Pause in 24, same centre.
        let pause = Rect::from_center_size(egui::pos2(40.0, 40.0), Vec2::splat(24.0));
        let play = play_box(pause);
        assert_eq!(play.center(), pause.center());
        assert!((play.width() - 28.0).abs() < 0.001);
        let button = Rect::from_center_size(pause.center(), Vec2::splat(38.0));
        assert_eq!(play, button.shrink(PLAY_INSET));
        assert_eq!(pause, button.shrink(PAUSE_INSET));
    }

    #[test]
    fn play_in_a_circle_has_as_much_space_at_its_left_as_at_its_right() {
        for size in [28.0, 38.0, 44.0] {
            let circle = Rect::from_center_size(egui::pos2(40.0, 40.0), Vec2::splat(size));
            let pause = circle.shrink((PAUSE_INSET * size / 38.0_f32).round());
            let play = play_box_in_circle(pause);
            let [left, right] = play_pause_shapes(play, pause, 0.0, 1.0);
            let shape = Rect::from_points(&left).union(Rect::from_points(&right));
            let (before, after) = (shape.left() - circle.left(), circle.right() - shape.right());
            assert!(
                (before - after).abs() < 0.15,
                "{size}: {before} and {after}"
            );
            assert!((shape.center().y - circle.center().y).abs() < 0.01);
            if size == 38.0 {
                // On whole pixels in the player.
                assert!((before - 12.0).abs() < 0.1, "{before}");
            }
        }
    }

    #[test]
    fn a_place_not_drawn_last_frame_shows_its_state_without_a_morph() {
        let context = egui::Context::default();
        let id = egui::Id::new("synthetic-row");
        let frame = |time: f64, draw: Option<bool>| {
            let mut position = f32::NAN;
            let mut output = context.run_ui(
                egui::RawInput {
                    time: Some(time),
                    ..Default::default()
                },
                |ui| {
                    if let Some(pause) = draw {
                        position = play_pause_position(ui.ctx(), id, pause);
                    }
                },
            );
            output.textures_delta.clear();
            position
        };
        assert_eq!(frame(1.0, Some(false)), 0.0);
        // Scrolled away while its track started, then back.
        frame(1.1, None);
        assert_eq!(frame(1.2, Some(true)), 1.0);
        // Drawn every frame, a change flows.
        assert_eq!(frame(1.3, Some(false)), 1.0);
        let midway = frame(1.3 + f64::from(PLAY_PAUSE_MORPH) / 2.0, Some(false));
        assert!(midway > 0.0 && midway < 1.0);
    }

    #[test]
    fn a_press_shows_the_old_icon_until_the_morph_moves() {
        let context = egui::Context::default();
        // Pause draws its bars as rectangles; Play and the morph do not.
        let bars = |time: f64, icon: Icon| {
            let mut output = context.run_ui(
                egui::RawInput {
                    time: Some(time),
                    screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, Vec2::splat(80.0))),
                    ..Default::default()
                },
                |ui| {
                    compact_button(ui, icon, "synthetic", true, true);
                },
            );
            output.textures_delta.clear();
            output
                .shapes
                .iter()
                .filter(|clipped| match &clipped.shape {
                    egui::Shape::Rect(rect) => rect.rect.width() < 10.0,
                    _ => false,
                })
                .count()
        };
        assert_eq!(bars(1.0, Icon::Play), 0);
        // The frame of the press: still Play, not Pause for a frame.
        assert_eq!(bars(1.0, Icon::Pause), 0);
        assert_eq!(
            bars(1.0 + f64::from(PLAY_PAUSE_MORPH) / 2.0, Icon::Pause),
            0
        );
        assert_eq!(bars(2.0, Icon::Pause), 2);
        // And back: still Pause on the press.
        assert_eq!(bars(3.0, Icon::Play), 2);
        assert_eq!(bars(4.0, Icon::Play), 0);
    }

    #[test]
    fn the_play_circle_grows_smoothly_under_the_pointer_and_back() {
        let ctx = egui::Context::default();
        let mut time = 0.0;
        let mut circle = |pointer: egui::Pos2| {
            time += 1.0 / 60.0;
            let mut output = ctx.run_ui(
                egui::RawInput {
                    time: Some(time),
                    events: vec![egui::Event::PointerMoved(pointer)],
                    ..Default::default()
                },
                |ui| {
                    let rect = Rect::from_min_size(egui::pos2(20.0, 20.0), Vec2::splat(38.0));
                    ui.scope_builder(egui::UiBuilder::new().max_rect(rect), |ui| {
                        compact_button(ui, Icon::Pause, "synthetic", true, true);
                    });
                },
            );
            output.textures_delta.clear();
            let circle = output.shapes.iter().find_map(|shape| match &shape.shape {
                egui::Shape::Circle(circle) => Some((circle.center, circle.radius)),
                _ => None,
            });
            let (centre, radius) = circle.expect("the circle");
            assert_eq!(centre, egui::pos2(39.0, 39.0));
            radius
        };
        let (away, over) = (egui::pos2(200.0, 200.0), egui::pos2(39.0, 39.0));
        circle(away);
        assert_eq!(circle(away), 19.0);
        for (pointer, end) in [(over, 19.0 + PLAY_GROWTH), (away, 19.0)] {
            let mut last = circle(pointer);
            for _ in 0..20 {
                let next = circle(pointer);
                assert!((next - last).abs() < 0.8, "{last} -> {next}");
                assert!((end - next).abs() <= (end - last).abs());
                last = next;
            }
            assert_eq!(last, end);
        }
    }

    #[test]
    fn a_plain_round_button_has_its_circle_only_under_the_pointer() {
        for (icon, primary, always) in [
            (Icon::Settings, false, false),
            (Icon::Plus, false, false),
            (Icon::Settings, true, true),
            (Icon::Sliders, false, true),
        ] {
            let ctx = egui::Context::default();
            let mut time = 0.0;
            let mut circle = |events: Vec<egui::Event>| {
                time += 0.1;
                let mut output = ctx.run_ui(
                    egui::RawInput {
                        time: Some(time),
                        events,
                        ..Default::default()
                    },
                    |ui| {
                        let rect = Rect::from_min_size(egui::pos2(20.0, 20.0), Vec2::splat(38.0));
                        ui.scope_builder(egui::UiBuilder::new().max_rect(rect), |ui| {
                            compact_button(ui, icon, "synthetic", true, primary);
                        });
                    },
                );
                output.textures_delta.clear();
                output.shapes.iter().any(|shape| {
                    matches!(&shape.shape, egui::Shape::Rect(rect)
                        if rect.rect.size() == Vec2::splat(38.0) && rect.fill.a() > 0)
                })
            };
            let (away, over) = (egui::pos2(200.0, 200.0), egui::pos2(39.0, 39.0));
            let button = |pressed| egui::Event::PointerButton {
                pos: over,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            };
            circle(vec![egui::Event::PointerMoved(away)]);
            assert_eq!(circle(Vec::new()), always, "{icon:?} at rest");
            circle(vec![egui::Event::PointerMoved(over)]);
            assert!(circle(Vec::new()), "{icon:?} under the pointer");
            circle(vec![button(true)]);
            circle(vec![button(false)]);
            circle(vec![egui::Event::PointerMoved(away)]);
            assert_eq!(circle(Vec::new()), always, "{icon:?} after a click");
        }
    }

    #[test]
    fn play_flows_into_pause_through_two_halves() {
        let button = Rect::from_min_size(egui::pos2(0.0, 0.0), Vec2::splat(38.0));
        let bounds = |points: &[egui::Pos2]| Rect::from_points(points);
        // At the start the halves together are the play triangle: from its
        // flat side to its tip, its full height.
        let [left, right] = play_pause_shapes(
            button.shrink(PLAY_INSET),
            button.shrink(PAUSE_INSET),
            0.0,
            1.0,
        );
        let play = bounds(&left).union(bounds(&right));
        let triangle = button.shrink(PLAY_INSET);
        let unit = triangle.width() / 24.0;
        assert!((play.left() - (triangle.left() + 6.5 * unit)).abs() < 0.01);
        // The tip is rounded: it stops short of its corner.
        assert!(play.right() < triangle.left() + 21.0 * unit);
        assert!(play.right() > triangle.left() + 18.0 * unit);
        assert!(bounds(&left).right() > bounds(&right).left(), "no seam");
        // At the end they are Pause's bars on whole pixels, 2 apart, the
        // same width, around the middle.
        for pixels_per_point in [1.0, 1.25, 1.5, 2.0] {
            let [left, right] = play_pause_shapes(
                button.shrink(PLAY_INSET),
                button.shrink(PAUSE_INSET),
                1.0,
                pixels_per_point,
            );
            let (left, right) = (bounds(&left), bounds(&right));
            for edge in [left.left(), left.right(), right.left(), right.top()] {
                let pixels = edge * pixels_per_point;
                assert!(
                    (pixels - pixels.round()).abs() < 0.01,
                    "{edge} at {pixels_per_point}"
                );
            }
            assert!((left.width() - right.width()).abs() < 0.01);
            let gap = (right.left() - left.right()) * pixels_per_point;
            assert!((gap - (2.0 * pixels_per_point).round()).abs() < 0.01);
            assert!(((left.left() + right.right()) * 0.5 - button.center().x).abs() <= 1.0);
            assert!(
                (left.height() * pixels_per_point - (18.0 * pixels_per_point).round()).abs() < 0.01
            );
        }
        // On the way every point is a real point.
        for step in 0..=20 {
            for shape in play_pause_shapes(
                button.shrink(PLAY_INSET),
                button.shrink(PAUSE_INSET),
                step as f32 / 20.0,
                1.5,
            ) {
                assert!(shape.len() >= 3);
                assert!(
                    shape
                        .iter()
                        .all(|point| point.x.is_finite() && point.y.is_finite())
                );
            }
        }
    }

    #[test]
    fn a_heart_breaks_into_two_halves_and_leaves_an_empty_one() {
        let area = |points: &[egui::Pos2]| {
            let twice: f32 = (0..points.len())
                .map(|index| {
                    let (a, b) = (points[index], points[(index + 1) % points.len()]);
                    a.x * b.y - b.x * a.y
                })
                .sum();
            twice.abs() / 2.0
        };
        let rect = Rect::from_min_size(egui::pos2(30.0, 10.0), Vec2::splat(18.0));
        let halves = heart_halves(rect).map(|half| area(&half));
        assert!((halves[0] + halves[1] - area(&heart_path(rect))).abs() < 0.01);
        assert!((halves[0] / halves[1] - 1.0).abs() < 0.2, "{halves:?}");

        let shapes = |draw: &dyn Fn(&egui::Ui)| {
            let context = egui::Context::default();
            let mut output = context.run_ui(egui::RawInput::default(), |ui| draw(ui));
            output.textures_delta.clear();
            let shapes: Vec<_> = output.shapes.into_iter().map(|shape| shape.shape).collect();
            shapes
        };
        let empty = Color32::from_gray(120);
        let broken = |progress: f32| {
            shapes(&move |ui: &egui::Ui| {
                paint_heart_break(ui, rect, progress, Some((Icon::Heart, empty)))
            })
        };
        let meshes = |shapes: &[egui::Shape]| {
            shapes
                .iter()
                .filter(|shape| matches!(shape, egui::Shape::Mesh(_)))
                .count()
        };
        assert_eq!(meshes(&broken(0.0)), 1);
        assert_eq!(meshes(&broken(0.4)), 2);
        // It ends as the very heart that then stays there.
        let rest = shapes(&|ui: &egui::Ui| paint(ui.painter(), rect, Icon::Heart, empty));
        assert_eq!(broken(1.0), rest);
    }

    /// It strikes and hops in one movement, without jumps, and ends as the
    /// icon that stays there.
    #[test]
    fn a_thumb_moves_smoothly_and_comes_to_rest() {
        for down in [true, false] {
            let pose = |step: usize| {
                thumb_pose(ThumbSwing {
                    down,
                    progress: step as f32 / 200.0,
                })
            };
            for step in 0..200 {
                let (before, after) = (pose(step), pose(step + 1));
                assert!((before.turn - after.turn).abs() < 3.0, "{down} {step}");
                assert!((before.drop - after.drop).abs() < 0.4, "{down} {step}");
                assert!((before.squash - after.squash).abs() < 0.02);
                assert!((before.fill - after.fill).abs() < 0.08);
            }
            for (step, fill) in [(0, !down), (200, down)] {
                let rest = pose(step);
                assert!(rest.turn.abs() < 0.01 && rest.drop.abs() < 0.01);
                assert!(rest.squash.abs() < 0.01);
                assert!((rest.fill - f32::from(u8::from(fill))).abs() < 0.01);
            }
        }
        let raised = thumb_pose(ThumbSwing {
            down: true,
            progress: THUMB_RAISED_AT,
        });
        let hit = thumb_pose(ThumbSwing {
            down: true,
            progress: THUMB_HITS_AT,
        });
        assert!(raised.turn > 15.0 && raised.drop < -1.0 && raised.fill == 0.0);
        assert!(hit.turn < -10.0 && hit.drop > 1.0);
    }

    /// Its row leaves the list at once, the heart breaks where it was: over
    /// the next row's heart, or alone when no row has taken the place.
    #[test]
    fn a_heart_whose_row_has_left_breaks_in_its_place() {
        let context = egui::Context::default();
        let mut time = 0.0;
        let mut frame = |events: Vec<egui::Event>, draw: &mut dyn FnMut(&mut egui::Ui)| {
            time += 0.02;
            let mut output = context.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, Vec2::splat(200.0))),
                    time: Some(time),
                    events,
                    ..Default::default()
                },
                |ui| {
                    draw(ui);
                    paint_left_heart(ui);
                },
            );
            output.textures_delta.clear();
            output
                .shapes
                .iter()
                .filter(|shape| matches!(shape.shape, egui::Shape::Mesh(_)))
                .count()
        };
        // An unliked heart is an outline: every mesh is a broken one's.
        let empty = |ui: &mut egui::Ui| {
            heart_button(ui, "Like", true, false, HeartMotion::default());
        };
        let mut place = egui::Pos2::ZERO;
        frame(vec![], &mut |ui| {
            place = heart_button(ui, "Like", true, true, HeartMotion::default())
                .rect
                .center();
        });
        let press = |pressed| {
            vec![
                egui::Event::PointerMoved(place),
                egui::Event::PointerButton {
                    pos: place,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                },
            ]
        };
        let past = |share: f32| {
            std::time::Instant::now() - std::time::Duration::from_secs_f32(HEART_SECONDS * share)
        };
        frame(press(true), &mut |ui| {
            heart_button(ui, "Like", true, true, HeartMotion::default());
        });
        // Half broken already in the frame it is pressed in.
        let at = past(0.4);
        frame(press(false), &mut |ui| {
            if heart_button(ui, "Like", true, true, HeartMotion::default()).clicked() {
                leave_heart(ui.ctx(), at);
            }
        });
        assert_eq!(frame(vec![], &mut |ui| empty(ui)), 2, "over the next row's");
        assert_eq!(frame(vec![], &mut |_| {}), 2, "after the last row");
        assert_eq!(
            frame(vec![], &mut |ui| {
                ui.add_space(60.0);
                empty(ui);
            }),
            2,
            "once, not in a heart elsewhere"
        );
        forget_left_heart(&context);
        assert_eq!(frame(vec![], &mut |ui| empty(ui)), 0, "another page");
        // Nothing was pressed in this frame: from a menu there is no place.
        frame(vec![], &mut |ui| leave_heart(ui.ctx(), at));
        assert_eq!(frame(vec![], &mut |_| {}), 0);
    }

    #[test]
    fn a_heart_pulses_only_when_the_user_s_like_lands() {
        let context = egui::Context::default();
        let id = egui::Id::new("synthetic-heart");
        let frame = |time: f64, liked: bool, asked: bool| {
            let mut pulse = None;
            let mut output = context.run_ui(
                egui::RawInput {
                    time: Some(time),
                    ..Default::default()
                },
                |ui| pulse = heart_pulse(ui.ctx(), id, liked, asked),
            );
            output.textures_delta.clear();
            pulse
        };
        // Liked by itself (VK confirming the library): no pulse.
        assert_eq!(frame(1.0, false, false), None);
        assert_eq!(frame(1.1, true, false), None);
        // Removed, then added by the user: it pulses through its length.
        assert_eq!(frame(1.2, false, true), None);
        assert_eq!(frame(1.3, true, true), Some(0.0));
        let length = f64::from(HEART_SECONDS);
        let halfway = frame(1.3 + length / 2.0, true, true).unwrap();
        assert!((halfway - 0.5).abs() < 0.01);
        assert_eq!(frame(1.3 + length + 0.01, true, true), None);
        // A heart first drawn already liked (a list scrolled to) stays still.
        let other = egui::Id::new("another-heart");
        let mut output = context.run_ui(
            egui::RawInput {
                time: Some(5.0),
                ..Default::default()
            },
            |ui| assert_eq!(heart_pulse(ui.ctx(), other, true, true), None),
        );
        output.textures_delta.clear();
    }

    #[test]
    fn the_morph_never_shows_a_hole_or_a_seam() {
        // Every point well inside a half is under its fill — the ear
        // clipping before it dropped triangles among the near-duplicate
        // points of the first frames, and Play flashed a hole. Checked from
        // the very first steps on, at several scales and sub-pixel places.
        let covered = |mesh: &egui::epaint::Mesh, fan_from: usize, point: egui::Pos2| {
            mesh.indices[fan_from..].chunks(3).any(|triangle| {
                let [a, b, c] = [0, 1, 2].map(|k| mesh.vertices[triangle[k] as usize].pos);
                let side = |p: egui::Pos2, q: egui::Pos2| {
                    (q - p).x * (point - p).y - (q - p).y * (point - p).x
                };
                let (ab, bc, ca) = (side(a, b), side(b, c), side(c, a));
                (ab >= -1e-4 && bc >= -1e-4 && ca >= -1e-4)
                    || (ab <= 1e-4 && bc <= 1e-4 && ca <= 1e-4)
            })
        };
        let steps = [0.00001, 0.0001, 0.001, 0.0024, 0.01]
            .into_iter()
            .chain((1..60).map(|step| egui::emath::easing::cubic_in_out(step as f32 / 60.0)));
        for toward in steps {
            for (offset, pixels_per_point) in [(0.0, 1.0), (0.33, 1.0), (0.5, 1.5), (0.7, 2.0)] {
                let pause = Rect::from_center_size(
                    egui::pos2(500.0 + offset, 300.0 + offset * 0.7),
                    Vec2::splat(24.0),
                );
                let play = play_box(pause);
                let meshes = morph_meshes(play, pause, toward, Color32::WHITE, pixels_per_point);
                let shapes = play_pause_shapes(play, pause, toward, pixels_per_point);
                let margin = 1.0 / pixels_per_point;
                for (mesh, shape) in meshes.iter().zip(&shapes) {
                    let edges: Vec<_> = (0..shape.len())
                        .map(|index| (shape[index], shape[(index + 1) % shape.len()]))
                        .filter(|(from, to)| from.distance_sq(*to) > 1e-6)
                        .collect();
                    let inside = |point: egui::Pos2| {
                        let sides = edges.iter().map(|(from, to)| {
                            let along = *to - *from;
                            (along.x * (point - *from).y - along.y * (point - *from).x)
                                / along.length()
                        });
                        let sides: Vec<f32> = sides.collect();
                        sides.iter().all(|side| *side > margin)
                            || sides.iter().all(|side| *side < -margin)
                    };
                    let bounds = Rect::from_points(shape);
                    let fan_from = shape.len() * 6;
                    let mut y = bounds.top();
                    while y < bounds.bottom() {
                        let mut x = bounds.left();
                        while x < bounds.right() {
                            let point = egui::pos2(x, y);
                            assert!(
                                !inside(point) || covered(mesh, fan_from, point),
                                "hole at {point:?}, step {toward} ×{pixels_per_point}"
                            );
                            x += 0.4;
                        }
                        y += 0.4;
                    }
                }
                // While the halves overlap, their opaque parts meet: no
                // light line between them.
                let left_cut = (shapes[0][LEFT_CUT].x + shapes[0][LEFT_CUT + 1].x) * 0.5;
                let right_cut = (shapes[1][RIGHT_CUT].x + shapes[1][0].x) * 0.5;
                if right_cut <= left_cut {
                    let left = meshes[0].vertices[LEFT_CUT * 2].pos.x;
                    let right = meshes[1].vertices[RIGHT_CUT * 2].pos.x;
                    assert!(left >= right - 0.01, "seam at {toward}");
                }
            }
        }
    }

    #[test]
    fn every_icon_tessellates_within_its_padded_bounds_at_small_and_large_sizes() {
        let icons = [
            Icon::Home,
            Icon::Compass,
            Icon::Clock,
            Icon::ArrowLeft,
            Icon::ArrowRight,
            Icon::ChevronLeft,
            Icon::ChevronRight,
            Icon::Library,
            Icon::Search,
            Icon::Refresh,
            Icon::Plus,
            Icon::Headphones,
            Icon::Play,
            Icon::Pause,
            Icon::Previous,
            Icon::Next,
            Icon::Volume(2),
            Icon::VolumeMuted,
            Icon::Settings,
            Icon::Interface,
            Icon::Palette,
            Icon::Storage,
            Icon::Info,
            Icon::Shuffle,
            Icon::Loop,
            Icon::LoopOne,
            Icon::Close,
            Icon::Account,
            Icon::Heart,
            Icon::HeartFilled,
            Icon::Dislike,
            Icon::DislikeFilled,
            Icon::QueueAdd,
            Icon::PlayNext,
            Icon::Queue,
            Icon::Lyrics,
            Icon::Expand,
            Icon::Collapse,
            Icon::MiniPlayer,
            Icon::Devices,
            Icon::Computer,
            Icon::Phone,
            Icon::PlaylistAdd,
            Icon::PlaylistRemove,
            Icon::Radio,
            Icon::Album,
            Icon::CopyLink,
            Icon::More,
            Icon::Copy,
            Icon::Sliders,
            Icon::Equalizer,
            Icon::Edit,
            Icon::Trash,
            Icon::RemoveFromLibrary,
            Icon::Pin,
            Icon::Save,
            Icon::Check,
            Icon::Folder,
            Icon::Block,
            Icon::Motion,
        ];
        for size in [12.0, 19.0, 20.0, 24.0, 32.0] {
            for icon in icons {
                let (context, output, rect) = render(icon, size);
                let primitives = context.tessellate(output.shapes, output.pixels_per_point);
                assert!(!primitives.is_empty(), "Missing {icon:?}");
                for primitive in primitives {
                    if let egui::epaint::Primitive::Mesh(mesh) = primitive.primitive {
                        assert!(!mesh.indices.is_empty());
                        assert!(
                            mesh.vertices.iter().all(|vertex| vertex.pos.is_finite()
                                && rect.expand(2.0).contains(vertex.pos)),
                            "Out of bounds {icon:?} at {size}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn pause_bars_are_thicker_than_their_gap_and_have_rounded_ends() {
        let (_, output, _) = render(Icon::Pause, 24.0);
        let mut bars: Vec<_> = output
            .shapes
            .iter()
            .filter_map(|shape| match &shape.shape {
                egui::Shape::Rect(rect) if rect.fill == Color32::WHITE => Some(rect),
                _ => None,
            })
            .collect();
        bars.sort_by(|left, right| left.rect.left().total_cmp(&right.rect.left()));
        assert_eq!(bars.len(), 2);
        let gap = bars[1].rect.left() - bars[0].rect.right();
        assert!(bars[0].rect.width() > gap && bars[1].rect.width() > gap);
        assert_eq!(gap, 2.0);
        assert!(
            bars.iter()
                .all(|bar| bar.rect.width() == 6.0 && bar.rect.height() == 18.0)
        );
        assert!(
            bars.iter()
                .all(|bar| bar.corner_radius.nw >= 3 && bar.corner_radius.se >= 3)
        );
    }

    #[test]
    fn filled_transport_glyphs_have_soft_turns_instead_of_three_sharp_corners() {
        for icon in [Icon::Play, Icon::Previous, Icon::Next] {
            let (_, output, _) = render(icon, 24.0);
            let path = output
                .shapes
                .iter()
                .find_map(|shape| match &shape.shape {
                    egui::Shape::Path(path)
                        if path.closed
                            && path.fill == Color32::WHITE
                            && path.stroke.width == 0.0 =>
                    {
                        Some(path)
                    }
                    _ => None,
                })
                .unwrap();
            assert!(path.points.len() > 3);
            let mut area = 0.0;
            for (index, current) in path.points.iter().enumerate() {
                let previous = path.points[(index + path.points.len() - 1) % path.points.len()];
                let next = path.points[(index + 1) % path.points.len()];
                let incoming = *current - previous;
                let outgoing = next - *current;
                if incoming.length() > 1e-4 && outgoing.length() > 1e-4 {
                    assert!(
                        incoming.normalized().dot(outgoing.normalized()) > 0.3,
                        "Sharp turn in {icon:?}"
                    );
                }
                area += current.x * next.y - next.x * current.y;
            }
            assert!(
                area.abs() * 0.5 > 50.0,
                "Solid transport glyph became too small"
            );
        }
    }

    fn alpha_at(primitives: &[egui::ClippedPrimitive], point: egui::Pos2) -> f32 {
        let mut alpha = 0.0_f32;
        let cross = |a: Vec2, b: Vec2| a.x * b.y - a.y * b.x;
        for primitive in primitives {
            if !primitive.clip_rect.contains(point) {
                continue;
            }
            let egui::epaint::Primitive::Mesh(mesh) = &primitive.primitive else {
                continue;
            };
            for triangle in mesh.indices.as_chunks::<3>().0 {
                let a = mesh.vertices[triangle[0] as usize];
                let b = mesh.vertices[triangle[1] as usize];
                let c = mesh.vertices[triangle[2] as usize];
                let area = cross(b.pos - a.pos, c.pos - a.pos);
                if area.abs() < 1e-6 {
                    continue;
                }
                let weights = [
                    cross(b.pos - point, c.pos - point) / area,
                    cross(c.pos - point, a.pos - point) / area,
                    cross(a.pos - point, b.pos - point) / area,
                ];
                if weights.iter().all(|weight| *weight >= -1e-5) {
                    alpha = alpha.max(
                        weights[0] * f32::from(a.color.a())
                            + weights[1] * f32::from(b.color.a())
                            + weights[2] * f32::from(c.color.a()),
                    );
                }
            }
        }
        alpha
    }

    fn sharp_triangle_alpha(points: Vec<egui::Pos2>, point: egui::Pos2) -> f32 {
        let context = egui::Context::default();
        let mut output = context.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, Vec2::splat(80.0))),
                ..Default::default()
            },
            |ui| {
                ui.painter().add(egui::Shape::convex_polygon(
                    points.clone(),
                    Color32::WHITE,
                    Stroke::NONE,
                ));
            },
        );
        output.textures_delta.clear();
        let primitives = context.tessellate(output.shapes, output.pixels_per_point);
        alpha_at(&primitives, point)
    }

    #[test]
    fn open_strokes_have_visible_round_caps_beyond_their_centerline_endpoints() {
        let (context, output, rect) = render(Icon::ArrowRight, 24.0);
        let primitives = context.tessellate(output.shapes, output.pixels_per_point);
        assert!(alpha_at(&primitives, rect.min + egui::vec2(3.5, 12.0)) > 80.0);
        assert!(alpha_at(&primitives, rect.min + egui::vec2(2.5, 10.5)) < 10.0);
    }

    #[test]
    fn play_tip_has_a_broad_round_silhouette_at_the_actual_player_size() {
        let (context, output, rect) = render(Icon::Play, 24.0);
        let primitives = context.tessellate(output.shapes, output.pixels_per_point);
        let point = |x: f32, y: f32| rect.min + egui::vec2(x, y);

        // The rounded nose stays solid through a broad middle and drops off
        // before the old sharp point, rather than merely adding path vertices.
        assert!(alpha_at(&primitives, point(17.0, 12.0)) > 230.0);
        assert!(alpha_at(&primitives, point(17.0, 10.8)) > 170.0);
        assert!(alpha_at(&primitives, point(19.6, 12.0)) < 20.0);
        assert!(alpha_at(&primitives, point(20.0, 12.0)) < 5.0);
        assert!(
            sharp_triangle_alpha(
                vec![point(6.5, 3.0), point(21.0, 12.0), point(6.5, 21.0)],
                point(19.6, 12.0)
            ) > 230.0
        );
    }

    #[test]
    fn skip_triangle_tips_are_visibly_round_at_twenty_pixels() {
        for (icon, triangle, tip) in [
            (
                Icon::Previous,
                [(20.5, 3.5), (6.5, 12.0), (20.5, 20.5)],
                (8.0, 12.0),
            ),
            (
                Icon::Next,
                [(3.5, 3.5), (17.5, 12.0), (3.5, 20.5)],
                (16.0, 12.0),
            ),
        ] {
            let (context, output, rect) = render(icon, 20.0);
            let triangle_shapes = output
                .shapes
                .into_iter()
                .filter(|shape| matches!(shape.shape, egui::Shape::Path(_)))
                .collect();
            let primitives = context.tessellate(triangle_shapes, output.pixels_per_point);
            let point = |(x, y)| rect.min + egui::vec2(x, y) * (20.0 / 24.0);
            assert!(alpha_at(&primitives, point(tip)) < 20.0);
            assert!(alpha_at(&primitives, point((12.0, 12.0))) > 230.0);
            assert!(
                sharp_triangle_alpha(triangle.into_iter().map(point).collect(), point(tip)) > 230.0
            );
        }
    }

    #[test]
    fn pause_bars_have_identical_pixel_coverage_even_at_fractional_display_scales() {
        for pixels_per_point in [1.0, 1.25, 1.5, 1.75, 2.0] {
            let (context, output, _) = render_at(Icon::Pause, 24.0, pixels_per_point);
            assert_eq!(output.pixels_per_point, pixels_per_point);
            let mut bars: Vec<_> = output
                .shapes
                .iter()
                .filter_map(|shape| match &shape.shape {
                    egui::Shape::Rect(rect) if rect.fill == Color32::WHITE => Some(rect.rect),
                    _ => None,
                })
                .collect();
            bars.sort_by(|left, right| left.left().total_cmp(&right.left()));
            assert_eq!(bars.len(), 2);
            assert!((bars[0].width() - bars[1].width()).abs() < 0.0001);
            for bar in &bars {
                for coordinate in [bar.left(), bar.top(), bar.right(), bar.bottom()] {
                    let pixel_coordinate = coordinate * pixels_per_point;
                    assert!((pixel_coordinate - pixel_coordinate.round()).abs() < 0.0001);
                }
            }
            let primitives = context.tessellate(output.shapes, output.pixels_per_point);
            for y in 0..(bars[0].height() * pixels_per_point) as usize {
                for x in 0..(bars[0].width() * pixels_per_point) as usize {
                    let offset = egui::vec2(x as f32 + 0.5, y as f32 + 0.5) / pixels_per_point;
                    let left = alpha_at(&primitives, bars[0].min + offset);
                    let right = alpha_at(&primitives, bars[1].min + offset);
                    assert!(
                        (left - right).abs() < 0.01,
                        "Unequal bars at scale {pixels_per_point}: {left} / {right}"
                    );
                }
            }
        }
    }

    #[test]
    fn search_handle_starts_outside_the_lens_outer_edge_including_its_cap() {
        for size in [19.0, 20.0, 24.0] {
            let (context, output, _) = render(Icon::Search, size);
            let lens = output
                .shapes
                .iter()
                .find_map(|shape| match &shape.shape {
                    egui::Shape::Circle(circle) if circle.stroke.width > 0.0 => Some(*circle),
                    _ => None,
                })
                .unwrap();
            let handle_shapes = output
                .shapes
                .into_iter()
                .filter(|shape| matches!(shape.shape, egui::Shape::Mesh(_)))
                .collect();
            let primitives = context.tessellate(handle_shapes, output.pixels_per_point);
            assert!(!primitives.is_empty());
            let inside_lens = lens.center + Vec2::splat((lens.radius - 0.2) / 2.0_f32.sqrt());
            assert!(
                alpha_at(&primitives, inside_lens) < 5.0,
                "Handle enters the lens at {size}px"
            );
        }
    }

    #[test]
    fn home_is_symmetric_and_library_books_are_centred_on_pixels() {
        for size in [17.0, 19.0, 24.0] {
            let (_, output, rect) = render(Icon::Home, size);
            let parts: Vec<_> = output
                .shapes
                .iter()
                .filter_map(|shape| match &shape.shape {
                    egui::Shape::Mesh(mesh) => Some(mesh.calc_bounds()),
                    _ => None,
                })
                .collect();
            let [roof, walls, door] = parts[..] else {
                panic!("a roof, walls and a door");
            };
            for part in [roof, walls, door] {
                assert!((part.center().x - rect.center().x).abs() < 0.001);
                assert!(rect.expand(0.5).contains_rect(part));
            }
            assert!(roof.width() > walls.width() && walls.width() > door.width());
            assert!(door.top() > walls.top() && door.bottom() <= walls.bottom());
        }
        for icon in [Icon::Library, Icon::PlaylistAdd, Icon::PlaylistRemove] {
            for size in [16.0, 18.0, 20.0, 24.0, 32.0] {
                let (_, output, _) = render(icon, size);
                let lines: Vec<_> = output
                    .shapes
                    .iter()
                    .filter_map(|shape| match &shape.shape {
                        egui::Shape::Mesh(mesh) => Some(mesh.calc_bounds()),
                        _ => None,
                    })
                    .collect();
                // The two upright books: one pen, each centred on a pixel.
                let (first, second) = (lines[0], lines[1]);
                assert!((first.size() - second.size()).length() < 0.001);
                for book in [first, second] {
                    assert!((book.center().x.fract() - 0.5).abs() < 0.001, "{icon:?}");
                }
            }
        }
    }

    #[test]
    fn settings_is_a_continuous_toothed_gear_outline_with_one_center_hole() {
        for size in [19.0, 20.0, 24.0] {
            let (_, output, rect) = render(Icon::Settings, size);
            let paths: Vec<_> = output
                .shapes
                .iter()
                .filter_map(|shape| match &shape.shape {
                    egui::Shape::Path(path) => Some(path),
                    _ => None,
                })
                .collect();
            let circles: Vec<_> = output
                .shapes
                .iter()
                .filter_map(|shape| match &shape.shape {
                    egui::Shape::Circle(circle) => Some(circle),
                    _ => None,
                })
                .collect();
            assert_eq!(paths.len(), 1);
            assert!(paths[0].closed);
            assert_eq!(circles.len(), 1);
            assert!((circles[0].radius - size * 3.0 / 24.0).abs() < 0.001);
            let radii: Vec<_> = paths[0]
                .points
                .iter()
                .map(|point| point.distance(rect.center()) * 24.0 / size)
                .collect();
            assert!(radii.iter().any(|radius| *radius > 9.0));
            assert!(radii.iter().any(|radius| *radius < 7.8));
            let teeth = radii
                .iter()
                .zip(radii.iter().cycle().skip(1))
                .filter(|(a, b)| **a <= 8.8 && **b > 8.8)
                .count();
            assert_eq!(teeth, 6, "Gear should keep just six broad, rounded teeth");
            assert!(
                !output
                    .shapes
                    .iter()
                    .any(|shape| matches!(&shape.shape, egui::Shape::Mesh(_))),
                "Gear must have no detached spoke strokes"
            );
        }
    }

    #[test]
    fn volume_speaker_is_filled_and_sound_waves_remain_separate_thin_curves() {
        for size in [19.0, 20.0, 24.0] {
            let (context, output, rect) = render(Icon::Volume(2), size);
            let body = output
                .shapes
                .iter()
                .find_map(|shape| match &shape.shape {
                    egui::Shape::Mesh(mesh) => Some(mesh),
                    _ => None,
                })
                .unwrap();
            let contour_points = body.vertices.len() / 2;
            assert_eq!(
                body.indices.len(),
                contour_points * 9 - 6,
                "Speaker contour must be completely triangulated at {size}px"
            );
            let primitives = context.tessellate(output.shapes, output.pixels_per_point);
            let point = |x, y| rect.min + egui::vec2(x, y) * (size / 24.0);
            assert!(alpha_at(&primitives, point(6.0, 12.0)) > 250.0);
            assert!(alpha_at(&primitives, point(10.0, 12.0)) > 250.0);
            assert!(alpha_at(&primitives, point(18.0, 12.0)) > 230.0);
            assert!(alpha_at(&primitives, point(19.5, 12.0)) < 130.0);
            assert!(alpha_at(&primitives, point(21.0, 12.0)) > 230.0);
        }
    }

    #[test]
    fn volume_waves_follow_the_master_level_and_have_compact_vertical_spread() {
        for (volume, count) in [
            (0.01, 0),
            (0.2, 0),
            (0.21, 1),
            (0.5, 1),
            (0.51, 2),
            (1.0, 2),
        ] {
            let (_, output, rect) = render(Icon::volume(volume), 24.0);
            let waves: Vec<_> = output
                .shapes
                .iter()
                .filter_map(|shape| match &shape.shape {
                    egui::Shape::Mesh(mesh) => Some(mesh),
                    _ => None,
                })
                .skip(1)
                .collect();
            assert_eq!(waves.len(), count);
            for (index, wave) in waves.into_iter().enumerate() {
                let top = wave
                    .vertices
                    .iter()
                    .map(|vertex| vertex.pos.y)
                    .fold(f32::INFINITY, f32::min);
                let bottom = wave
                    .vertices
                    .iter()
                    .map(|vertex| vertex.pos.y)
                    .fold(f32::NEG_INFINITY, f32::max);
                let height = bottom - top;
                assert!(height < rect.height() * 0.75);
                if index == 1 {
                    assert!(height > rect.height() * 0.65);
                }
            }
        }
    }

    #[test]
    fn muted_volume_has_a_cross_but_quiet_audible_volume_has_a_plain_speaker() {
        assert!(matches!(Icon::volume(0.0), Icon::VolumeMuted));
        assert!(matches!(Icon::volume(0.01), Icon::Volume(0)));
        for (volume, cross) in [(0.0, true), (0.01, false)] {
            let (context, output, rect) = render(Icon::volume(volume), 24.0);
            let primitives = context.tessellate(output.shapes, output.pixels_per_point);
            let point = rect.min + egui::vec2(18.5, 12.0);
            assert_eq!(alpha_at(&primitives, point) > 230.0, cross);
        }
    }

    #[test]
    fn microphone_ink_is_centered_in_the_shared_player_icon_box() {
        for size in [20.0, 22.0, 24.0] {
            let (context, output, rect) = render(Icon::Lyrics, size);
            let primitives = context.tessellate(output.shapes, output.pixels_per_point);
            let mut mass = 0.0;
            let mut moment = Vec2::ZERO;
            for row in 0..48 {
                for column in 0..48 {
                    let point =
                        rect.min + egui::vec2(column as f32 + 0.5, row as f32 + 0.5) * size / 48.0;
                    let alpha = alpha_at(&primitives, point);
                    mass += alpha;
                    moment += point.to_vec2() * alpha;
                }
            }
            let center = (moment / mass).to_pos2();
            assert!(
                center.distance(rect.center()) < size * 0.025,
                "{center:?} at {size}"
            );
        }
    }

    #[test]
    fn filled_heart_has_two_round_lobes_a_clear_cleft_and_a_solid_center() {
        for size in [18.0, 24.0] {
            let (context, output, rect) = render(Icon::HeartFilled, size);
            let body = output
                .shapes
                .iter()
                .find_map(|shape| match &shape.shape {
                    egui::Shape::Mesh(mesh) => Some(mesh),
                    _ => None,
                })
                .unwrap();
            assert_eq!(body.indices.len(), body.vertices.len() / 2 * 9 - 6);
            let primitives = context.tessellate(output.shapes, output.pixels_per_point);
            let point = |x, y| rect.min + egui::vec2(x, y) * (size / 24.0);
            for (x, y) in [(7.5, 6.5), (16.5, 6.5), (12.0, 12.0), (12.0, 17.0)] {
                assert!(alpha_at(&primitives, point(x, y)) > 240.0);
            }
            assert!(alpha_at(&primitives, point(12.0, 4.2)) < 10.0);
            assert!(alpha_at(&primitives, point(12.0, 21.0)) < 5.0);
            assert!(alpha_at(&primitives, point(2.0, 4.0)) < 5.0);
            let (context, output, rect) = render(Icon::Heart, size);
            let primitives = context.tessellate(output.shapes, output.pixels_per_point);
            assert!(alpha_at(&primitives, rect.center()) < 5.0);
        }
    }

    #[test]
    fn heart_button_keeps_a_22_pixel_hitbox_selected_color_and_checkbox_semantics() {
        for (liked, enabled) in [(false, true), (true, true), (true, false)] {
            let context = egui::Context::default();
            let mut response = None;
            let mut frame = |events| {
                let mut output = context.run_ui(
                    egui::RawInput {
                        screen_rect: Some(Rect::from_min_size(
                            egui::Pos2::ZERO,
                            Vec2::splat(100.0),
                        )),
                        time: Some(1.0),
                        events,
                        ..Default::default()
                    },
                    |ui| {
                        response = Some(heart_button(
                            ui,
                            "Save track",
                            enabled,
                            liked,
                            HeartMotion::default(),
                        ));
                    },
                );
                output.textures_delta.clear();
                (output, response.take().unwrap())
            };
            let (output, response) = frame(vec![]);
            assert_eq!(response.rect.size(), Vec2::splat(22.0));
            assert_eq!(response.enabled(), enabled);
            assert!(!output.shapes.iter().any(|shape| matches!(&shape.shape, egui::Shape::Rect(rect) if rect.rect.size()==Vec2::splat(22.0))));
            if enabled {
                let expected_color = if liked {
                    crate::ui::theme::accent()
                } else {
                    crate::ui::theme::muted()
                };
                let primitives = context.tessellate(output.shapes, output.pixels_per_point);
                assert!(primitives.iter().any(|primitive| matches!(&primitive.primitive,egui::epaint::Primitive::Mesh(mesh) if mesh.vertices.iter().any(|vertex| vertex.color == expected_color))));
            }
            let position = response.rect.center();
            let event = |pressed| {
                vec![
                    egui::Event::PointerMoved(position),
                    egui::Event::PointerButton {
                        pos: position,
                        button: egui::PointerButton::Primary,
                        pressed,
                        modifiers: egui::Modifiers::NONE,
                    },
                ]
            };
            let _ = frame(event(true));
            let (output, response) = frame(event(false));
            assert_eq!(response.clicked(), enabled);
            assert_eq!(
                output.platform_output.cursor_icon,
                egui::CursorIcon::Default,
                "a button, not a link"
            );
            if enabled {
                assert!(output.platform_output.events.iter().any(|event| matches!(event,egui::output::OutputEvent::Clicked(info) if info.typ == egui::WidgetType::Checkbox && info.selected == Some(liked))));
            }
        }
    }

    #[test]
    fn playback_toggle_has_a_blue_selected_glyph_without_an_idle_button_background() {
        let context = egui::Context::default();
        crate::ui::theme::install(&context);
        for selected in [false, true] {
            let mut output = context.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(100.0, 80.0),
                    )),
                    ..Default::default()
                },
                |ui| {
                    toggle_button_sized(ui, Icon::Shuffle, "Shuffle", true, selected, 38.0);
                },
            );
            output.textures_delta.clear();
            assert!(!output.shapes.iter().any(|shape| matches!(&shape.shape,egui::Shape::Rect(rect) if rect.rect.size()==Vec2::splat(38.0))));
            let indicator = output.shapes.iter().any(|shape| matches!(&shape.shape,egui::Shape::Circle(circle) if circle.radius==1.5 && circle.fill==crate::ui::theme::accent()));
            assert_eq!(indicator, selected);
        }
    }
}
