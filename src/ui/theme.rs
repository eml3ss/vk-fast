use eframe::egui::{self, Color32, FontData, FontDefinitions, FontFamily, FontId, TextStyle};

#[cfg(test)]
pub use crate::ui::palette::Accent;
pub use crate::ui::palette::Theme;

// The colours of the active theme (`crate::ui::palette`), read on every paint so
// a theme switch shows at once.
pub fn accent() -> Color32 {
    crate::ui::palette::current().accent
}
pub fn muted() -> Color32 {
    crate::ui::palette::current().muted
}
/// The page behind everything.
pub fn background() -> Color32 {
    crate::ui::palette::current().background
}
/// Cards, fields, menus and dialogs.
pub fn surface() -> Color32 {
    crate::ui::palette::current().surface
}
/// The sidebar, player bar and the lyrics/queue panel.
pub fn panel() -> Color32 {
    crate::ui::palette::current().panel
}
/// The brightest text and icons (white in dark themes), for hovered icons
/// and titles drawn on the page. White on the accent or a cover stays white.
pub fn strong() -> Color32 {
    crate::ui::palette::current().strong
}
pub fn error() -> Color32 {
    crate::ui::palette::current().error
}
pub fn warning() -> Color32 {
    crate::ui::palette::current().warning
}
/// Light themes draw dark text on light surfaces.
pub fn is_light() -> bool {
    crate::ui::palette::current().light
}
pub fn primary() -> Color32 {
    crate::ui::palette::current().primary
}
pub fn selected() -> Color32 {
    crate::ui::palette::current().selected
}
/// The chosen item of a navigation list: `selected` unless the theme sets it.
pub fn active() -> Color32 {
    let palette = crate::ui::palette::current();
    palette.active.unwrap_or(palette.selected)
}
/// Text and icons on [`active`] in place of `usual`: the theme's own
/// colour, or one that reads on its own `active` fill; `usual` otherwise.
pub fn on_active(usual: Color32) -> Color32 {
    let palette = crate::ui::palette::current();
    palette.on_active.unwrap_or_else(|| {
        palette
            .active
            .map_or(usual, |fill| palette.readable_on(fill, usual))
    })
}
/// Text and icons on a primary or accent `fill` in place of `usual`.
pub fn on_fill(fill: Color32, usual: Color32) -> Color32 {
    crate::ui::palette::current().readable_on(fill, usual)
}
/// Widgets in `style` filled with [`primary`] at rest and the accent when
/// hovered (Play, the home card's action): their text and icons switch
/// only where the usual text would not read on those fills.
pub fn on_primary_widgets(style: &mut egui::Style) {
    let palette = crate::ui::palette::current();
    let at_rest = palette.readable_on(palette.primary, palette.text);
    let hovered = palette.readable_on(palette.accent, palette.text);
    if at_rest == palette.text && hovered == palette.text {
        return;
    }
    let widgets = &mut style.visuals.widgets;
    widgets.inactive.fg_stroke.color = at_rest;
    widgets.hovered.fg_stroke.color = hovered;
    widgets.active.fg_stroke.color = hovered;
    style.visuals.override_text_color = Some(at_rest);
}
/// A filled button's label on [`primary`]: recoloured only where the
/// usual text would not read, so other themes keep egui's own text colour.
pub fn on_primary_text(text: impl Into<egui::RichText>) -> egui::RichText {
    let text = text.into();
    let palette = crate::ui::palette::current();
    let on = palette.readable_on(palette.primary, palette.text);
    if on == palette.text {
        text
    } else {
        text.color(on)
    }
}
/// A hovered item in a panel: darker than the panel, or lighter where the
/// panel is already as dark as the page.
pub fn panel_hover() -> Color32 {
    let palette = crate::ui::palette::current();
    if palette.panel == palette.background {
        palette.surface
    } else {
        palette.background
    }
}
/// `color`, a grey of the original dark look, in the active theme.
pub fn tone(color: Color32) -> Color32 {
    crate::ui::palette::current().tone(color)
}

/// `color`, a shade of the original blue accent, in the active accent.
pub fn accent_tone(color: Color32) -> Color32 {
    crate::ui::palette::current().accent_tone(color)
}

/// `color`, a light shade of the original blue for dark backgrounds, in the
/// active accent; light themes use the accent itself, which reads on them.
pub fn accent_light(color: Color32) -> Color32 {
    if is_light() {
        accent()
    } else {
        accent_tone(color)
    }
}

/// Draw `contents` as a dark scene in a light theme: views over a cover or
/// VK Mix's colours keep white text on dark shades. Other themes draw it as
/// usual.
pub fn dark_scene<R>(ui: &mut egui::Ui, contents: impl FnOnce(&mut egui::Ui) -> R) -> R {
    if !is_light() {
        return contents(ui);
    }
    crate::ui::palette::dark_scene(|| {
        ui.scope(|ui| {
            *ui.visuals_mut() = visuals(&crate::ui::palette::current());
            contents(ui)
        })
        .inner
    })
}

/// The outline of a white handle in light themes, where white alone is lost
/// on white cards.
pub fn handle_stroke() -> egui::Stroke {
    if is_light() {
        egui::Stroke::new(1.0, crate::ui::palette::current().control_hovered_stroke)
    } else {
        egui::Stroke::NONE
    }
}

/// The line between a panel and the page, in themes whose panels are as dark
/// as the page.
pub fn panel_line() -> Option<egui::Stroke> {
    crate::ui::palette::current()
        .panel_line
        .map(|color| egui::Stroke::new(1.0, color))
}

/// Draw the app in `theme` with `accent` from this frame on, with egui's own
/// widgets.
pub fn apply(ctx: &egui::Context, theme: Theme, accent: Color32) {
    crate::ui::palette::set_active(theme);
    crate::ui::palette::set_accent(accent);
    install_style(ctx);
    ctx.request_repaint();
}

/// Draw the whole window in `draft`, the theme being made in the theme
/// editor, or in the chosen theme again with `None`.
pub fn preview(ctx: &egui::Context, draft: Option<crate::ui::palette::Palette>) {
    crate::ui::palette::set_draft(draft);
    install_style(ctx);
    ctx.request_repaint();
}

pub fn wrapped_body(
    ui: &egui::Ui,
    text: &str,
    width: f32,
    align: egui::Align,
    color: Color32,
) -> egui::Label {
    let mut job = egui::text::LayoutJob::simple(
        text.to_owned(),
        FontId::proportional(14.0),
        color,
        width.max(1.0),
    );
    job.justify = false;
    job.halign = align;
    egui::Label::new(ui.painter().layout_job(job)).selectable(false)
}

/// One interpolated surface with a rounded, antialiased perimeter. Vertex
/// colors avoid the seams produced by clipping separate solid-color strips.
pub fn horizontal_gradient(
    painter: &egui::Painter,
    rect: egui::Rect,
    radius: f32,
    left: Color32,
    right: Color32,
) {
    if !rect.is_positive() {
        return;
    }
    let feather = 0.5 / painter.ctx().pixels_per_point();
    let radius = radius
        .min(rect.width().min(rect.height()) * 0.5)
        .max(feather);
    let color_at = |x: f32| {
        let fraction = ((x - rect.left()) / rect.width()).clamp(0.0, 1.0);
        let a = left.to_array();
        let b = right.to_array();
        let channels = std::array::from_fn::<_, 4, _>(|i| {
            egui::lerp(f32::from(a[i])..=f32::from(b[i]), fraction).round() as u8
        });
        Color32::from_rgba_premultiplied(channels[0], channels[1], channels[2], channels[3])
    };
    let mut mesh = egui::Mesh::default();
    mesh.colored_vertex(rect.center(), color_at(rect.center().x));
    for (center, start) in [
        (
            egui::pos2(rect.right() - radius, rect.top() + radius),
            -90.0_f32,
        ),
        (
            egui::pos2(rect.right() - radius, rect.bottom() - radius),
            0.0,
        ),
        (
            egui::pos2(rect.left() + radius, rect.bottom() - radius),
            90.0,
        ),
        (egui::pos2(rect.left() + radius, rect.top() + radius), 180.0),
    ] {
        for step in 0..=8 {
            let angle = (start + step as f32 * 90.0 / 8.0).to_radians();
            let normal = egui::vec2(angle.cos(), angle.sin());
            let inner = center + normal * (radius - feather);
            mesh.colored_vertex(inner, color_at(inner.x));
            mesh.colored_vertex(center + normal * (radius + feather), Color32::TRANSPARENT);
        }
    }
    let count = (mesh.vertices.len() - 1) as u32 / 2;
    for index in 0..count {
        let a = 1 + index * 2;
        let b = 1 + ((index + 1) % count) * 2;
        mesh.add_triangle(0, a, b);
        mesh.add_triangle(a, a + 1, b);
        mesh.add_triangle(b, a + 1, b + 1);
    }
    painter.add(egui::Shape::mesh(mesh));
}
/// A rounded rectangle filled left to right through several evenly spaced
/// colors. Vertical strips carry the colors; columns are dense inside the
/// corner arcs, and a thin transparent fringe antialiases the outline.
pub fn gradient_stops(painter: &egui::Painter, rect: egui::Rect, radius: f32, stops: &[Color32]) {
    let (Some(first), Some(last)) = (stops.first(), stops.last()) else {
        return;
    };
    if stops.len() == 1 || !rect.is_positive() {
        horizontal_gradient(painter, rect, radius, *first, *last);
        return;
    }
    let color = |point: egui::Pos2| stop_color(stops, (point.x - rect.left()) / rect.width());
    painter.add(egui::Shape::mesh(stops_mesh(
        painter, rect, radius, 0, &color,
    )));
}

/// The colour `fraction` (0–1) of the way through evenly spaced `stops`.
fn stop_color(stops: &[Color32], fraction: f32) -> Color32 {
    let position = fraction.clamp(0.0, 1.0) * (stops.len() - 1) as f32;
    let index = (position.floor() as usize).min(stops.len() - 2);
    let fraction = position - index as f32;
    let (a, b) = (stops[index].to_array(), stops[index + 1].to_array());
    let channels = std::array::from_fn::<_, 4, _>(|i| {
        egui::lerp(f32::from(a[i])..=f32::from(b[i]), fraction).round() as u8
    });
    Color32::from_rgba_premultiplied(channels[0], channels[1], channels[2], channels[3])
}

/// [`gradient_stops`] from top to bottom: the same rounded, antialiased
/// shape, built across and then turned on its diagonal.
pub fn vertical_gradient_stops(
    painter: &egui::Painter,
    rect: egui::Rect,
    radius: f32,
    stops: &[Color32],
) {
    if stops.len() < 2 || !rect.is_positive() {
        return;
    }
    let swap = |point: egui::Pos2| egui::pos2(point.y, point.x);
    let across = egui::Rect::from_min_max(swap(rect.min), swap(rect.max));
    let color = |point: egui::Pos2| stop_color(stops, (point.x - across.left()) / across.width());
    let mut mesh = stops_mesh(painter, across, radius, 0, &color);
    for vertex in &mut mesh.vertices {
        vertex.pos = swap(vertex.pos);
    }
    painter.add(egui::Shape::mesh(mesh));
}

/// A rounded, antialiased card filled with `color` (opaque) chosen at every
/// point, not just along the top and bottom: the same clean outline as
/// [`gradient_stops`], with the inside sampled every few points down each
/// column, for colours that change in both directions.
pub fn rounded_field(
    painter: &egui::Painter,
    rect: egui::Rect,
    radius: f32,
    color: impl Fn(egui::Pos2) -> Color32,
) {
    if rect.is_positive() {
        let rows = ((rect.height() / 6.0).ceil() as usize).saturating_sub(1);
        painter.add(egui::Shape::mesh(stops_mesh(
            painter, rect, radius, rows, &color,
        )));
    }
}

/// The rounded card's mesh: columns across it (dense round the corners),
/// each from its top outline point to its bottom one with `rows` points
/// between, and a pixel of fade outside the outline.
fn stops_mesh(
    painter: &egui::Painter,
    rect: egui::Rect,
    radius: f32,
    rows: usize,
    color: &dyn Fn(egui::Pos2) -> Color32,
) -> egui::Mesh {
    // One physical pixel of edge, split across the outline as egui's own
    // shapes do, so the rounded corners are as smooth as any other card.
    let half = 0.5 / painter.ctx().pixels_per_point();
    let radius = radius.min(rect.width().min(rect.height()) * 0.5).max(0.0);
    // Columns across the card: the top outline point of each, with its
    // outward normal. Corners are sampled by angle, so their steep ends are
    // as dense as their flat tops; the middle keeps the gradient's stops.
    let mut columns: Vec<(egui::Pos2, egui::Vec2)> = Vec::new();
    let arc_steps = ((radius * 1.5).ceil() as usize).clamp(1, 64);
    let left_center = egui::pos2(rect.left() + radius, rect.top() + radius);
    for step in 0..=arc_steps {
        let angle = std::f32::consts::PI * (1.0 + 0.5 * step as f32 / arc_steps as f32);
        let normal = egui::vec2(angle.cos(), angle.sin());
        columns.push((left_center + normal * radius, normal));
    }
    let middle = (rect.width() - 2.0 * radius).max(0.0);
    let middle_steps = ((middle / 8.0).ceil() as usize).max(1);
    for step in 1..middle_steps {
        let x = rect.left() + radius + middle * step as f32 / middle_steps as f32;
        columns.push((egui::pos2(x, rect.top()), egui::vec2(0.0, -1.0)));
    }
    let right_center = egui::pos2(rect.right() - radius, rect.top() + radius);
    for step in 0..=arc_steps {
        let angle = std::f32::consts::PI * (1.5 + 0.5 * step as f32 / arc_steps as f32);
        let normal = egui::vec2(angle.cos(), angle.sin());
        columns.push((right_center + normal * radius, normal));
    }
    columns.dedup_by(|a, b| (a.0 - b.0).length() < 0.01);
    let mirror = |point: egui::Pos2| egui::pos2(point.x, rect.top() + rect.bottom() - point.y);
    let mut mesh = egui::Mesh::default();
    for (top, normal) in &columns {
        let bottom = mirror(*top);
        let down = egui::vec2(normal.x, -normal.y);
        // Per column: outer top, top, the rows between, bottom, outer
        // bottom.
        let inner_top = *top - *normal * half;
        let inner_bottom = bottom - down * half;
        mesh.colored_vertex(*top + *normal * half, Color32::TRANSPARENT);
        mesh.colored_vertex(inner_top, color(*top));
        for row in 1..=rows {
            let point = inner_top + (inner_bottom - inner_top) * (row as f32 / (rows + 1) as f32);
            mesh.colored_vertex(point, color(point));
        }
        mesh.colored_vertex(inner_bottom, color(bottom));
        mesh.colored_vertex(bottom + down * half, Color32::TRANSPARENT);
    }
    let stride = 4 + rows as u32;
    let count = columns.len() as u32;
    for column in 0..count.saturating_sub(1) {
        let a = column * stride;
        let b = a + stride;
        for row in 0..stride - 1 {
            mesh.add_triangle(a + row, b + row, a + row + 1);
            mesh.add_triangle(a + row + 1, b + row, b + row + 1);
        }
    }
    // The straight left and right sides fade out over the same pixel: a fan
    // from the outer top across the column to the outer bottom.
    if count > 0 {
        for column in [0, count - 1] {
            let a = column * stride;
            for row in 1..stride - 1 {
                mesh.add_triangle(a, a + row, a + row + 1);
            }
        }
    }
    mesh
}

const SOFT_MOST: f32 = 160.0;
const REGULAR_WEIGHT: f32 = 400.0;
const SEMIBOLD_WEIGHT: f32 = 600.0;

pub fn semibold() -> FontFamily {
    FontFamily::Name("Inter Semibold".into())
}

/// The letters of text drawn without the atlas's thickening (`soft_text`) on
/// a screen of so many pixels per point: light ones are a little heavier, by
/// what they lose with it, which is more the smaller they are. Dark ones are
/// not thickened anywhere (`eframe`'s shader).
pub fn soft_text(size: f32, pixels: f32) -> egui::TextFormat {
    /// Measured: with it a line has as much ink as one from the atlas.
    const LOST: f32 = 2150.0;
    let more = if is_light() {
        0.0
    } else {
        (LOST / (size * pixels)).min(SOFT_MOST)
    };
    egui::TextFormat {
        font_id: FontId::proportional(size),
        color: Color32::PLACEHOLDER,
        coords: egui::epaint::text::VariationCoords::new([(b"wght", REGULAR_WEIGHT + more)]),
        ..Default::default()
    }
}

/// Text on its way from the regular weight (0) to the semibold one (1).
pub fn between_weights(size: f32, share: f32) -> egui::TextFormat {
    /// Every weight on the way has its own glyphs in the atlas: few are
    /// enough for it to look smooth.
    const STEPS: f32 = 20.0;
    let step = (share.clamp(0.0, 1.0) * STEPS).round();
    let family = if step == 0.0 {
        FontFamily::Proportional
    } else {
        semibold()
    };
    let mut format = egui::TextFormat {
        font_id: FontId::new(size, family),
        color: Color32::PLACEHOLDER,
        ..Default::default()
    };
    if step > 0.0 && step < STEPS {
        let weight = egui::lerp(REGULAR_WEIGHT..=SEMIBOLD_WEIGHT, step / STEPS);
        format.coords = egui::epaint::text::VariationCoords::new([(b"wght", weight)]);
    }
    format
}

/// Offset a heading without indenting the inputs, cards or rows following it.
pub fn inset_heading<R>(ui: &mut egui::Ui, contents: impl FnOnce(&mut egui::Ui) -> R) -> R {
    let mut rect = ui.available_rect_before_wrap();
    rect.min.x = (rect.min.x + 8.0).min(rect.max.x);
    ui.scope_builder(
        egui::UiBuilder::new().max_rect(rect).layout(*ui.layout()),
        contents,
    )
    .inner
}

pub fn switch(ui: &mut egui::Ui, value: &mut bool, label: &str) -> egui::Response {
    let (rect, mut response) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), 26.0), egui::Sense::click());
    if response.clicked() {
        *value = !*value;
        response.mark_changed();
        response.request_focus();
    }
    response.widget_info(|| {
        egui::WidgetInfo::selected(egui::WidgetType::Checkbox, ui.is_enabled(), *value, label)
    });
    let pill = egui::Rect::from_center_size(
        egui::pos2(rect.left() + 19.0, rect.center().y),
        egui::vec2(38.0, 22.0),
    );
    let fill = if *value {
        primary()
    } else {
        tone(Color32::from_rgb(49, 56, 67))
    };
    let painter = opaque_painter(ui);
    painter.rect_filled(pill, 11.0, fill);
    let progress = ui.ctx().animate_bool_responsive(response.id, *value);
    painter.circle_filled(
        egui::pos2(
            egui::lerp((pill.left() + 11.0)..=(pill.right() - 11.0), progress),
            pill.center().y,
        ),
        8.0,
        Color32::WHITE,
    );
    fade_disabled(ui, &painter, pill, 11.0);
    let label_rect = egui::Rect::from_min_max(egui::pos2(rect.left() + 50.0, rect.top()), rect.max);
    let mut text = egui::text::LayoutJob::simple_singleline(
        label.to_owned(),
        TextStyle::Body.resolve(ui.style()),
        ui.visuals().text_color(),
    );
    text.wrap = egui::text::TextWrapping::truncate_at_width(label_rect.width().max(0.0));
    let galley = ui.painter().layout_job(text);
    ui.painter().galley(
        egui::pos2(
            label_rect.left(),
            label_rect.center().y - galley.size().y * 0.5,
        ),
        galley,
        ui.visuals().text_color(),
    );
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// A check box in the switches' style: a rounded square, grey when off and
/// filled with the accent when on, where a rounded check draws itself in.
/// `label` is for screen readers and the tooltip; nothing is written beside it.
pub fn check(ui: &mut egui::Ui, value: &mut bool, label: &str) -> egui::Response {
    let (rect, mut response) =
        ui.allocate_exact_size(egui::vec2(CHECK_SIZE, CHECK_SIZE), egui::Sense::click());
    toggle_check(&mut response, value, ui.is_enabled(), label);
    paint_check(ui, rect, &response, *value);
    let label = label.to_owned();
    response
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(label)
}

/// The same check box with `label` written beside it; the whole line is
/// one click target, like a switch's.
pub fn check_row(ui: &mut egui::Ui, value: &mut bool, label: &str) -> egui::Response {
    let (rect, mut response) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), 28.0), egui::Sense::click());
    toggle_check(&mut response, value, ui.is_enabled(), label);
    let square = egui::Rect::from_center_size(
        egui::pos2(rect.left() + CHECK_SIZE * 0.5, rect.center().y),
        egui::vec2(CHECK_SIZE, CHECK_SIZE),
    );
    paint_check(ui, square, &response, *value);
    let label_rect = egui::Rect::from_min_max(
        egui::pos2(rect.left() + CHECK_LABEL_INSET, rect.top()),
        rect.max,
    );
    let color = if ui.is_enabled() {
        ui.visuals().text_color()
    } else {
        muted()
    };
    let mut text = egui::text::LayoutJob::simple_singleline(
        label.to_owned(),
        TextStyle::Body.resolve(ui.style()),
        color,
    );
    text.wrap = egui::text::TextWrapping::truncate_at_width(label_rect.width().max(0.0));
    let galley = ui.painter().layout_job(text);
    ui.painter().galley(
        egui::pos2(
            label_rect.left(),
            label_rect.center().y - galley.size().y * 0.5,
        ),
        galley,
        color,
    );
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// A menu's row with `label` and a smaller check box at its end; the whole
/// row is one click target.
pub fn check_item(ui: &mut egui::Ui, value: &mut bool, label: &str) -> egui::Response {
    const SIZE: f32 = 18.0;
    let (rect, mut response) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), 30.0), egui::Sense::click());
    toggle_check(&mut response, value, ui.is_enabled(), label);
    if response.hovered() || response.has_focus() {
        ui.painter().rect_filled(rect, 6.0, selected());
    }
    let color = ui.visuals().text_color();
    let font = TextStyle::Body.resolve(ui.style());
    let text = ui.painter().layout_no_wrap(label.to_owned(), font, color);
    let at = egui::pos2(rect.left() + 12.0, rect.center().y - text.size().y * 0.5);
    ui.painter().galley(at, text, color);
    let square = egui::Rect::from_center_size(
        egui::pos2(rect.right() - 8.0 - SIZE * 0.5, rect.center().y),
        egui::Vec2::splat(SIZE),
    );
    paint_check(ui, square, &response, *value);
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// A menu's row with one of several choices: a check mark at its end if it is
/// the one in use.
pub fn choice_item(ui: &mut egui::Ui, label: &str, chosen: bool) -> egui::Response {
    let (rect, response) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), 30.0), egui::Sense::click());
    if response.hovered() || response.has_focus() {
        ui.painter().rect_filled(rect, 6.0, selected());
    }
    let font = TextStyle::Body.resolve(ui.style());
    let color = ui.visuals().text_color();
    let name = ui.painter().layout_no_wrap(label.to_owned(), font, color);
    let at = egui::pos2(rect.left() + 12.0, rect.center().y - name.size().y * 0.5);
    ui.painter().galley(at, name, color);
    if chosen {
        let mark = egui::Rect::from_center_size(
            egui::pos2(rect.right() - 20.0, rect.center().y),
            egui::Vec2::splat(16.0),
        );
        crate::ui::icons::paint(ui.painter(), mark, crate::ui::icons::Icon::Check, accent());
    }
    response.widget_info(|| {
        egui::WidgetInfo::selected(
            egui::WidgetType::RadioButton,
            ui.is_enabled(),
            chosen,
            label,
        )
    });
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

const CHECK_SIZE: f32 = 22.0;
/// Where a `check_row` label starts, from the row's left edge.
pub const CHECK_LABEL_INSET: f32 = CHECK_SIZE + 12.0;

fn toggle_check(response: &mut egui::Response, value: &mut bool, enabled: bool, label: &str) {
    if response.clicked() {
        *value = !*value;
        response.mark_changed();
    }
    let checked = *value;
    response.widget_info(|| {
        egui::WidgetInfo::selected(egui::WidgetType::Checkbox, enabled, checked, label)
    });
}

/// A disabled widget fades as one piece. egui fades a disabled Ui by
/// drawing each shape translucent, so a widget's layers (its rail, fill and
/// handle; its box and check) showed through each other. This painter draws
/// them opaque; `fade_disabled` then veils the whole widget with the
/// card's colour, as much as egui would have faded it.
fn opaque_painter(ui: &egui::Ui) -> egui::Painter {
    let mut painter = ui.painter().clone();
    if !ui.is_enabled() {
        let alpha = ui.visuals().disabled_alpha().max(0.01);
        painter.set_opacity((ui.opacity() / alpha).min(1.0));
    }
    painter
}

/// Veils a disabled widget drawn opaque over `shape` (its outline, with
/// `radius`), in the settings card's colour.
fn fade_disabled(ui: &egui::Ui, painter: &egui::Painter, shape: egui::Rect, radius: f32) {
    if ui.is_enabled() {
        return;
    }
    let veil = 1.0 - ui.visuals().disabled_alpha();
    painter.rect_filled(shape, radius, surface().gamma_multiply(veil));
}

fn paint_check(ui: &egui::Ui, rect: egui::Rect, response: &egui::Response, value: bool) {
    let progress = ui.ctx().animate_bool_responsive(response.id, value);
    let hovered = ui.is_enabled() && (response.hovered() || response.has_focus());
    let off = tone(if hovered {
        Color32::from_rgb(62, 70, 83)
    } else {
        Color32::from_rgb(49, 56, 67)
    });
    let on = if hovered { accent() } else { primary() };
    let fill = lerp_color(off, on, progress);
    let painter = &opaque_painter(ui);
    let scale = rect.width() / CHECK_SIZE;
    painter.rect_filled(rect, 7.0 * scale, fill);
    if progress > 0.0 {
        // The check is drawn along its path as the box turns on.
        let point = |x: f32, y: f32| rect.min + egui::vec2(x, y) * rect.width();
        let path = [point(0.27, 0.52), point(0.43, 0.67), point(0.74, 0.35)];
        let first = path[0].distance(path[1]);
        let second = path[1].distance(path[2]);
        let drawn = (first + second) * progress;
        let mut points = vec![path[0]];
        if drawn <= first {
            points.push(path[0] + (path[1] - path[0]) * (drawn / first));
        } else {
            points.push(path[1]);
            points.push(path[1] + (path[2] - path[1]) * ((drawn - first) / second));
        }
        let color = on_fill(on, Color32::WHITE);
        painter.add(egui::Shape::line(
            points.clone(),
            egui::Stroke::new(2.2 * scale, color),
        ));
        // Round ends and joint: the line's own caps are square.
        for point in points {
            painter.circle_filled(point, 1.1 * scale, color);
        }
    }
    fade_disabled(ui, painter, rect, 7.0 * scale);
}

fn lerp_color(from: Color32, to: Color32, t: f32) -> Color32 {
    let (a, b) = (from.to_array(), to.to_array());
    let [r, g, bl, al] =
        std::array::from_fn(|i| egui::lerp(f32::from(a[i])..=f32::from(b[i]), t).round() as u8);
    Color32::from_rgba_premultiplied(r, g, bl, al)
}

/// egui's slider for settings, with its upright rounded handle in white and
/// the passed part of the rail filled with the accent blue, ending under the
/// handle.
pub fn slider<N: egui::emath::Numeric>(
    ui: &mut egui::Ui,
    value: &mut N,
    range: std::ops::RangeInclusive<N>,
    step: f64,
) -> egui::Response {
    // A handle wider than the widgets' rounding (8): egui ends the blue fill
    // that far past the handle's centre, so it stays hidden under it.
    const HEIGHT: f32 = 28.0;
    ui.scope(|ui| {
        // Disabled, it is drawn opaque and veiled once (`fade_disabled`):
        // egui's rail, its fill and the handle no longer show through.
        let disabled = !ui.is_enabled();
        if disabled {
            let alpha = ui.visuals().disabled_alpha().max(0.01);
            ui.set_opacity((ui.opacity() / alpha).min(1.0));
        }
        ui.spacing_mut().interact_size.y = HEIGHT;
        ui.visuals_mut().selection.bg_fill = accent();
        let response = ui.add(
            egui::Slider::new(value, range.clone())
                .step_by(step)
                .show_value(false)
                .trailing_fill(true),
        );
        // egui paints its handle in the rail's colour; this one is white, in
        // the same place and shape.
        let aspect = match ui.style().visuals.handle_shape {
            egui::style::HandleShape::Rect { aspect_ratio } => aspect_ratio,
            egui::style::HandleShape::Circle => 1.0,
        };
        let radius = response.rect.height() / 2.5;
        let (low, high) = (range.start().to_f64(), range.end().to_f64());
        let fraction = if high > low {
            ((value.to_f64() - low) / (high - low)).clamp(0.0, 1.0) as f32
        } else {
            0.0
        };
        let track = response.rect.x_range().shrink(radius * aspect);
        let x = egui::lerp(track.min..=track.max, fraction);
        let grow = ui.style().interact(&response).expansion;
        let half = egui::vec2(radius * aspect, radius) + egui::Vec2::splat(grow);
        let handle =
            egui::Rect::from_center_size(egui::pos2(x, response.rect.center().y), half * 2.0);
        // Exactly over egui's own handle: its rect and rounding.
        let rounding = ui.style().interact(&response).corner_radius;
        ui.painter().rect_filled(handle, rounding, Color32::WHITE);
        let outline = handle_stroke();
        if outline != egui::Stroke::NONE {
            ui.painter()
                .rect_stroke(handle, rounding, outline, egui::StrokeKind::Inside);
        }
        if disabled {
            let veil = 1.0 - ui.visuals().disabled_alpha();
            ui.painter().rect_filled(
                response.rect.union(handle).expand(1.0),
                0.0,
                surface().gamma_multiply(veil),
            );
        }
        response
    })
    .inner
}

const EXPLICIT_BADGES: &str = "vk-fast-explicit-badges";
/// The gap between the explicit badge and the artists after it.
pub const EXPLICIT_GAP: f32 = 6.0;

/// Whether Settings show the explicit badge, for every list drawn this frame.
pub fn set_explicit_badges(ctx: &egui::Context, shown: bool) {
    ctx.data_mut(|data| data.insert_temp(egui::Id::new(EXPLICIT_BADGES), shown));
}

/// The size of `track`'s explicit badge at the start of an artists line in
/// `font_size`, when VK marks it explicit and Settings show the badge.
pub fn explicit_badge(
    ctx: &egui::Context,
    track: Option<&crate::model::Track>,
    font_size: f32,
) -> Option<f32> {
    let shown = ctx.data(|data| data.get_temp::<bool>(egui::Id::new(EXPLICIT_BADGES)));
    (track.is_some_and(|track| track.explicit) && shown.unwrap_or(true))
        .then(|| (font_size + 2.0).round().clamp(12.0, 16.0))
}

/// A boxed "E", like the explicit mark of other music services.
/// The letter is centred by its own outline, not by the text line around
/// it (which adds the font's ascent and descent and sat it a pixel low), and
/// the box and the letter sit on whole physical pixels.
pub fn paint_explicit_badge(painter: &egui::Painter, rect: egui::Rect) {
    let pixels = painter.pixels_per_point();
    let snap = |value: f32| (value * pixels).round() / pixels;
    let rect = egui::Rect::from_min_size(
        egui::pos2(snap(rect.left()), snap(rect.top())),
        egui::vec2(snap(rect.width()), snap(rect.height())),
    );
    painter.rect_filled(rect, 3.0, muted());
    let galley = painter.layout_no_wrap(
        "E".into(),
        FontId::new((rect.height() * 0.7).round(), semibold()),
        background(),
    );
    let offset = rect.center() - galley.mesh_bounds.center();
    painter.galley(
        egui::pos2(snap(offset.x), snap(offset.y)),
        galley,
        background(),
    );
}

/// One line whose "·" separators are drawn larger than the font's own dot,
/// which is hard to see in small muted text: they are laid out unseen, and
/// `paint_dotted` draws them.
pub fn dotted_line(text: &str, font: &egui::FontId, color: Color32) -> egui::text::LayoutJob {
    let mut job = egui::text::LayoutJob::default();
    for (index, part) in text.split('·').enumerate() {
        if index > 0 {
            let unseen = egui::TextFormat::simple(font.clone(), Color32::TRANSPARENT);
            job.append("·", 0.0, unseen);
        }
        job.append(part, 0.0, egui::TextFormat::simple(font.clone(), color));
    }
    job
}

/// Paints a `dotted_line` in `size`, its dots halfway up the digits.
pub fn paint_dotted(
    painter: &egui::Painter,
    pos: egui::Pos2,
    line: std::sync::Arc<egui::Galley>,
    size: f32,
    color: Color32,
) {
    const CAP_HEIGHT: f32 = 0.727;
    const RADIUS: f32 = 0.12;
    for row in &line.rows {
        for glyph in row.row.glyphs.iter().filter(|glyph| glyph.chr == '·') {
            let center = pos
                + row.pos.to_vec2()
                + egui::vec2(
                    glyph.pos.x + glyph.advance_width * 0.5,
                    glyph.pos.y - size * CAP_HEIGHT * 0.5,
                );
            painter.circle_filled(center, size * RADIUS, color);
        }
    }
    painter.galley(pos, line, color);
}

/// The artists line of a track: the explicit badge first, then `contents`
/// in the width left, laid out as without the badge.
pub fn badged_line<R>(
    ui: &mut egui::Ui,
    badge: Option<f32>,
    contents: impl FnOnce(&mut egui::Ui) -> R,
) -> R {
    let Some(size) = badge else {
        return contents(ui);
    };
    let width = ui.available_width().max(0.0);
    let left = ui.cursor().left();
    let line = ui.allocate_ui_with_layout(
        egui::vec2(width, 0.0),
        egui::Layout::left_to_right(egui::Align::Min),
        |ui| {
            ui.add_space(size + EXPLICIT_GAP);
            ui.allocate_ui_with_layout(
                egui::vec2((width - size - EXPLICIT_GAP).max(0.0), 0.0),
                egui::Layout::top_down(egui::Align::Min),
                contents,
            )
        },
    );
    // Centred on the line drawn after it, whatever its height.
    let rows = line.inner.response.rect;
    paint_explicit_badge(
        &ui.painter().with_clip_rect(ui.clip_rect()),
        egui::Rect::from_center_size(
            egui::pos2(left + size * 0.5, rows.center().y),
            egui::vec2(size, size),
        ),
    );
    line.inner.inner
}

pub fn track_title(
    track: &crate::model::Track,
    color: Color32,
    font: FontId,
) -> egui::text::LayoutJob {
    let mut title = egui::text::LayoutJob::default();
    let (base, version) = track.title_parts();
    title.append(
        base,
        0.0,
        egui::TextFormat {
            font_id: font.clone(),
            color,
            ..Default::default()
        },
    );
    if let Some(version) = version {
        title.append(
            &format!(" {version}"),
            0.0,
            egui::TextFormat {
                font_id: font,
                color: muted(),
                ..Default::default()
            },
        );
    }
    title
}

fn scrollbar_scope<R>(
    ui: &mut egui::Ui,
    render: impl FnOnce(
        &mut egui::Ui,
        std::sync::Arc<egui::Style>,
    ) -> egui::scroll_area::ScrollAreaOutput<R>,
) -> egui::scroll_area::ScrollAreaOutput<R> {
    // Taken here, so a list nested inside a fading one keeps its own bar.
    let fading = FADE_NEXT_BARS.with(|next| next.replace(false));
    let bare = BARE_NEXT_BAR.with(|next| next.replace(false));
    let user_scrolling = USER_SCROLLING.with(|next| next.replace(None));
    // Apply the lighter colors to the bar while keeping content controls unchanged.
    let content_style = ui.style().clone();
    ui.scope(|ui| {
        let visuals = ui.visuals_mut();
        let palette = crate::ui::palette::current();
        visuals.widgets.inactive.bg_fill = palette.scroll_handle;
        visuals.widgets.hovered.bg_fill = palette.scroll_hovered;
        visuals.widgets.active.bg_fill = palette.scroll_active;
        if !fading {
            return render(ui, content_style);
        }
        // A thin bar shown only for a moment is brighter than a list's
        // usual one, and brighter still on the pointer and while dragged:
        // each step closer to the theme's text, so light themes darken it.
        let toward_text = |t| palette.scroll_active.lerp_to_gamma(palette.text, t);
        visuals.widgets.inactive.bg_fill = toward_text(0.15);
        visuals.widgets.hovered.bg_fill = toward_text(0.35);
        visuals.widgets.active.bg_fill = toward_text(0.6);
        let key = ui.id().with("fading-scroll-bar");
        let now = ui.input(|input| input.time);
        let mut seen = ui.ctx().data(|data| data.get_temp::<FadingBar>(key));
        if let Some(bar) = &mut seen
            && bar.moved_at > now
        {
            // Moved in a window closed since, whose clock was ahead.
            bar.moved_at = f64::NEG_INFINITY;
        }
        let opacity = seen.map_or(0.0, |bar| bar_opacity(now - bar.moved_at));
        let solid = ui.spacing().scroll;
        ui.spacing_mut().scroll = egui::style::ScrollStyle {
            floating: true,
            // Half as wide until the pointer reaches it; egui then widens
            // it to the full bar with its own short animation.
            floating_width: solid.bar_width / 2.0,
            // Over the rows, taking no room of its own: the page keeps its
            // full width with the bar hidden.
            floating_allocated_width: 0.0,
            dormant_handle_opacity: opacity,
            active_handle_opacity: opacity,
            interact_handle_opacity: 1.0,
            dormant_background_opacity: 0.0,
            active_background_opacity: 0.0,
            interact_background_opacity: if bare { 0.0 } else { 1.0 },
            ..solid
        };
        // The bar lies over the rows' right edge. While the pointer is on it
        // (or drags it) the rows under it do not take the pointer: their
        // clip stops at the bar, which then covers that strip anyway.
        let pointer = ui.input(|input| input.pointer.hover_pos());
        let blocked = seen.filter(|bar| {
            bar.overflows
                && (pointer.is_some_and(|point| bar.gutter.contains(point))
                    || ui.ctx().is_being_dragged(bar.area.with(1_usize)))
        });
        BLOCKED_STRIP.with(|strip| strip.set(blocked.map(|bar| bar.gutter.left())));
        let output = render(ui, content_style);
        BLOCKED_STRIP.with(|strip| strip.set(None));
        let offset = output.state.offset.y;
        // The pointer on the bar keeps it, and it fades only once the pointer
        // has left, as after scrolling.
        let gutter = egui::Rect::from_x_y_ranges(
            output.inner_rect.right() - solid.bar_width..=output.inner_rect.right(),
            output.inner_rect.y_range(),
        );
        let overflows = output.content_size.y > output.inner_rect.height();
        let on_bar = overflows && pointer.is_some_and(|point| gutter.contains(point));
        let moved = match user_scrolling {
            None => seen.is_some_and(|bar| (bar.offset - offset).abs() > 0.5),
            // The wheel over a list that scrolls itself shows the bar even
            // before egui's smoothing has moved it.
            Some(user) => overflows && (user || ui.ctx().is_being_dragged(output.id.with(1_usize))),
        };
        let moved_at = match seen {
            // Another list in the same place (a new page) starts hidden.
            Some(bar) if bar.area == output.id && (on_bar || moved) => now,
            Some(bar) if bar.area == output.id => bar.moved_at,
            _ => f64::NEG_INFINITY,
        };
        ui.ctx().data_mut(|data| {
            data.insert_temp(
                key,
                FadingBar {
                    area: output.id,
                    offset,
                    moved_at,
                    gutter,
                    overflows,
                },
            )
        });
        let since = now - moved_at;
        if since < BAR_HOLD {
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_secs_f64(BAR_HOLD - since));
        } else if since < BAR_HOLD + BAR_FADE {
            ui.ctx().request_repaint();
        }
        output
    })
    .inner
}

thread_local! {
    static FADE_NEXT_BARS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static BARE_NEXT_BAR: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static FADE_IN_TESTS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static USER_SCROLLING: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
    static BLOCKED_STRIP: std::cell::Cell<Option<f32>> = const { std::cell::Cell::new(None) };
}

/// How long a page's scroll bar stays after the list stops moving.
const BAR_HOLD: f64 = 1.5;
/// How long it then takes to fade out.
const BAR_FADE: f64 = 0.3;

#[derive(Clone, Copy)]
struct FadingBar {
    area: egui::Id,
    offset: f32,
    moved_at: f64,
    /// Where the bar takes the pointer, at its full width.
    gutter: egui::Rect,
    overflows: bool,
}

/// The contents of a fading list: its own style, and no pointer under the
/// bar while the pointer is on it.
fn enter_contents(ui: &mut egui::Ui, style: std::sync::Arc<egui::Style>) {
    ui.set_style(style);
    // Taken, so a list nested inside keeps its own clip.
    if let Some(left) = BLOCKED_STRIP.with(|strip| strip.take()) {
        let mut clip = ui.clip_rect();
        clip.max.x = clip.max.x.min(left);
        ui.set_clip_rect(clip);
    }
}

/// The bar's handle `since` seconds after its list last moved.
fn bar_opacity(since: f64) -> f32 {
    let t = ((since - BAR_HOLD) / BAR_FADE).clamp(0.0, 1.0) as f32;
    1.0 - t * t * (3.0 - 2.0 * t)
}

/// Makes the next scroll list (one of the `scroll_*` functions, called
/// right after) show its bar over its right edge, taking no room, only while
/// it scrolls, for 1.5 s after it stops and while the pointer is on the bar.
/// For the main pages, the queue, lyrics and the search popup; other popups
/// and settings keep their bars.
pub fn fade_next_scroll_bar() {
    // Tests measure the bars at rest; the fade has its own test.
    if cfg!(test) && !FADE_IN_TESTS.with(std::cell::Cell::get) {
        return;
    }
    FADE_NEXT_BARS.with(|next| next.set(true));
}

/// `fade_next_scroll_bar` with nothing behind the handle under the pointer,
/// for the library in the sidebar. In tests too: its bar never takes room.
pub fn fade_next_scroll_bar_bare() {
    FADE_NEXT_BARS.with(|next| next.set(true));
    BARE_NEXT_BAR.with(|next| next.set(true));
}

/// Lets a test see fading bars (they are off in tests).
#[cfg(test)]
pub fn fade_bars_in_tests(on: bool) {
    FADE_IN_TESTS.with(|fade| fade.set(on));
}

/// `fade_next_scroll_bar` for a list that also scrolls itself (lyrics
/// following their line): only the user's scrolling, `user_scrolling` this
/// frame or dragging the bar, shows the bar.
pub fn fade_next_scroll_bar_for_user(user_scrolling: bool) {
    fade_next_scroll_bar();
    if FADE_NEXT_BARS.with(std::cell::Cell::get) {
        USER_SCROLLING.with(|next| next.set(Some(user_scrolling)));
    }
}

/// egui gives the wheel to nothing while a widget is dragged. A dragged row
/// (moved within a list or carried to a playlist or the queue) still lets
/// the wheel scroll the list under the pointer. Call it after the contents,
/// so a list inside another one scrolls first.
fn wheel_while_dragging(ui: &mut egui::Ui) {
    if ui.ctx().dragged_id().is_none() {
        return;
    }
    let over = ui
        .input(|input| input.pointer.hover_pos())
        .is_some_and(|point| ui.clip_rect().contains(point));
    let delta = ui.input(|input| input.smooth_scroll_delta.y);
    if !over || delta == 0.0 {
        return;
    }
    ui.scroll_with_delta_animation(egui::vec2(0.0, delta), egui::style::ScrollAnimation::none());
    ui.input_mut(|input| input.smooth_scroll_delta.y = 0.0);
}

/// Ctrl + mouse wheel over a vertical list scrolls it by a page per notch,
/// using the same smooth easing as Page Up / Page Down. Called after the
/// list's contents so the innermost vertical list under the pointer takes it.
fn ctrl_wheel_pages(ui: &mut egui::Ui) -> f32 {
    if ui.ctx().current_pass_index() != 0 {
        return 0.0;
    }
    let vertical = ui.min_rect().height() > ui.clip_rect().height() + 1.0;
    let over = ui
        .input(|input| input.pointer.hover_pos())
        .is_some_and(|point| ui.clip_rect().contains(point));
    if !vertical || !over {
        return 0.0;
    }
    let consumed_id = egui::Id::new("ctrl-wheel-page-consumed");
    let frame = ui.ctx().cumulative_frame_nr();
    if ui
        .ctx()
        .data(|data| data.get_temp::<u64>(consumed_id) == Some(frame))
    {
        return 0.0;
    }
    let pages = ui.input(|input| {
        let mut total = 0.0_f32;
        for event in &input.events {
            if let egui::Event::MouseWheel {
                unit,
                delta,
                modifiers,
                ..
            } = event
                && modifiers.ctrl
                && !modifiers.shift
                && !modifiers.alt
                && delta.y != 0.0
            {
                total += match unit {
                    egui::MouseWheelUnit::Line | egui::MouseWheelUnit::Page => -delta.y.signum(),
                    egui::MouseWheelUnit::Point => (-delta.y / 40.0).clamp(-1.0, 1.0),
                };
            }
        }
        total
    });
    if pages != 0.0 {
        ui.ctx()
            .data_mut(|data| data.insert_temp(consumed_id, frame));
        ui.input_mut(|input| input.smooth_scroll_delta.y = 0.0);
    }
    pages
}

/// After a list's contents: the wheel during a drag, and the middle-click
/// autoscroll of a list that shows its anchor, wherever the pointer is.
/// `bounds` overrides the vertical `(top, bottom)` of the full list when the
/// caller only laid out the visible slice (as `ScrollArea::show_rows` does).
fn after_contents(ui: &mut egui::Ui, bounds: Option<(f32, f32)>) {
    wheel_while_dragging(ui);
    if let Some(delta) = crate::ui::autoscroll::take_for(ui) {
        ui.scroll_with_delta_animation(
            egui::vec2(0.0, delta),
            egui::style::ScrollAnimation::none(),
        );
    }
    // Page keys and Ctrl + wheel: the distance still to go eases out over a
    // few frames; another step while it is under way adds a page to it, so
    // quick steps slide on smoothly instead of restarting the motion.
    let remaining_id = ui.id().with("key-scroll-remaining");
    let mut remaining = ui
        .ctx()
        .data(|data| data.get_temp::<f32>(remaining_id))
        .unwrap_or(0.0);
    let wheel_pages = ctrl_wheel_pages(ui);
    if wheel_pages != 0.0 {
        if remaining * wheel_pages < 0.0 {
            remaining = 0.0;
        }
        remaining += wheel_pages * ui.clip_rect().height() * 0.85;
    }
    let content_height = bounds.map(|(top, bottom)| (bottom - top).max(0.0));
    match crate::ui::autoscroll::take_key_scroll_for(ui, content_height) {
        // Most of a screen, leaving a little of the previous one in view.
        Some(crate::ui::autoscroll::KeyScroll::Page(direction)) => {
            remaining += direction * ui.clip_rect().height() * 0.85;
        }
        Some(crate::ui::autoscroll::KeyScroll::Glide(points)) => remaining += points,
        Some(crate::ui::autoscroll::KeyScroll::Top) => {
            remaining = 0.0;
            let top = bounds.map_or_else(|| ui.min_rect().min.y, |(top, _)| top);
            ui.scroll_to_rect(
                egui::Rect::from_min_size(
                    egui::pos2(ui.min_rect().min.x, top),
                    egui::vec2(1.0, 1.0),
                ),
                Some(egui::Align::Min),
            );
        }
        Some(crate::ui::autoscroll::KeyScroll::Bottom) => {
            remaining = 0.0;
            let (top, bottom) =
                bounds.unwrap_or_else(|| (ui.min_rect().min.y, ui.min_rect().max.y));
            ui.scroll_to_rect(
                egui::Rect::from_min_size(
                    egui::pos2(ui.min_rect().min.x, (bottom - 1.0).max(top)),
                    egui::vec2(1.0, 1.0),
                ),
                Some(egui::Align::Max),
            );
        }
        None => {}
    }
    if remaining != 0.0 {
        let dt = ui.input(|input| input.stable_dt).clamp(0.001, 0.05);
        let eased = remaining * (1.0 - (-dt / KEY_SCROLL_EASE).exp());
        let step = if remaining.abs() < 1.0 {
            remaining
        } else {
            eased
        };
        ui.scroll_with_delta_animation(
            egui::vec2(0.0, -step),
            egui::style::ScrollAnimation::none(),
        );
        remaining -= step;
        ui.ctx().request_repaint();
    }
    ui.ctx().data_mut(|data| {
        if remaining == 0.0 {
            data.remove::<f32>(remaining_id);
        } else {
            data.insert_temp(remaining_id, remaining);
        }
    });
}

/// How quickly a Page key's scroll settles: the time constant of its ease.
const KEY_SCROLL_EASE: f32 = 0.08;

pub fn scroll_area<R>(
    ui: &mut egui::Ui,
    area: egui::ScrollArea,
    contents: impl FnOnce(&mut egui::Ui) -> R,
) -> egui::scroll_area::ScrollAreaOutput<R> {
    scrollbar_scope(ui, |ui, content_style| {
        area.scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::VisibleWhenNeeded)
            .show(ui, |ui| {
                enter_contents(ui, content_style);
                let inner = contents(ui);
                after_contents(ui, None);
                inner
            })
    })
}

pub fn scroll_rows<R>(
    ui: &mut egui::Ui,
    area: egui::ScrollArea,
    row_height: f32,
    rows: usize,
    contents: impl FnOnce(&mut egui::Ui, std::ops::Range<usize>) -> R,
) -> egui::scroll_area::ScrollAreaOutput<R> {
    scrollbar_scope(ui, |ui, content_style| {
        area.scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::VisibleWhenNeeded)
            .show_rows(ui, row_height, rows, |ui, range| {
                enter_contents(ui, content_style);
                let first_row = range.start;
                let inner = contents(ui, range);
                let spacing = ui.spacing().item_spacing.y;
                let stride = row_height + spacing;
                let top = ui.min_rect().min.y - first_row as f32 * stride;
                let total_height = (stride * rows as f32 - spacing).max(0.0);
                after_contents(ui, Some((top, top + total_height)));
                inner
            })
    })
}

/// `scroll_rows` with `lead` points of other content (a control over the
/// rows) above the first row, scrolling with them. `contents` also gets
/// the lead's place while any of it is in view.
pub fn scroll_rows_led<R>(
    ui: &mut egui::Ui,
    area: egui::ScrollArea,
    lead: f32,
    row_height: f32,
    rows: usize,
    contents: impl FnOnce(&mut egui::Ui, std::ops::Range<usize>, Option<egui::Rect>) -> R,
) -> egui::scroll_area::ScrollAreaOutput<R> {
    scrollbar_scope(ui, |ui, content_style| {
        area.scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::VisibleWhenNeeded)
            .show_viewport(ui, |ui, viewport| {
                enter_contents(ui, content_style);
                // The same arithmetic as `ScrollArea::show_rows`, shifted
                // down by the lead and its gap.
                let spacing = ui.spacing().item_spacing.y;
                let stride = row_height + spacing;
                let start = if lead > 0.0 { lead + spacing } else { 0.0 };
                ui.set_height((start + stride * rows as f32 - spacing).max(0.0));
                let top = ui.max_rect().top();
                let x = ui.max_rect().x_range();
                let lead_rect = (lead > 0.0 && viewport.min.y < lead)
                    .then(|| egui::Rect::from_x_y_ranges(x, top..=top + lead));
                let mut min_row = ((viewport.min.y - start) / stride).floor().max(0.0) as usize;
                let mut max_row = ((viewport.max.y - start) / stride).ceil().max(0.0) as usize + 1;
                if max_row > rows {
                    let diff = max_row.saturating_sub(min_row);
                    max_row = rows;
                    min_row = rows.saturating_sub(diff);
                }
                let y_min = top + start + min_row as f32 * stride;
                let y_max = top + start + max_row as f32 * stride;
                let inner = ui
                    .scope_builder(
                        egui::UiBuilder::new()
                            .max_rect(egui::Rect::from_x_y_ranges(x, y_min..=y_max)),
                        |ui| {
                            ui.skip_ahead_auto_ids(min_row);
                            contents(ui, min_row..max_row, lead_rect)
                        },
                    )
                    .inner;
                // Run on the full virtualized viewport UI (not the visible row
                // slice) so Home and End target the true top and bottom.
                after_contents(ui, None);
                inner
            })
    })
}

pub fn scroll_viewport<R>(
    ui: &mut egui::Ui,
    area: egui::ScrollArea,
    contents: impl FnOnce(&mut egui::Ui, egui::Rect) -> R,
) -> egui::scroll_area::ScrollAreaOutput<R> {
    scrollbar_scope(ui, |ui, content_style| {
        area.scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::VisibleWhenNeeded)
            .show_viewport(ui, |ui, viewport| {
                enter_contents(ui, content_style);
                let inner = contents(ui, viewport);
                after_contents(ui, None);
                inner
            })
    })
}

pub fn install(ctx: &egui::Context) {
    install_fonts(ctx);
    install_style(ctx);
}

/// Inter, plus the script fallbacks once they are loaded.
pub fn install_fonts(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();
    let fallback = fonts.families[&FontFamily::Proportional].clone();
    for (name, weight) in [
        ("Inter", REGULAR_WEIGHT),
        ("Inter Semibold", SEMIBOLD_WEIGHT),
    ] {
        let mut data = FontData::from_static(crate::ui::ui_fonts::INTER);
        data.tweak.coords = egui::epaint::text::VariationCoords::new([(b"wght", weight)]);
        fonts.font_data.insert(name.into(), data.into());
        let mut family = fallback.clone();
        family.insert(0, name.into());
        fonts.families.insert(FontFamily::Name(name.into()), family);
    }
    fonts
        .families
        .get_mut(&FontFamily::Proportional)
        .unwrap()
        .insert(0, "Inter".into());
    // egui's own fallbacks (symbols, emoji) sit on Inter's baseline too.
    for name in &fallback {
        if let Some(data) = fonts.font_data.get_mut(name) {
            crate::ui::ui_fonts::align_baseline(std::sync::Arc::make_mut(data));
        }
    }
    crate::ui::ui_fonts::append(&mut fonts);
    ctx.set_fonts(fonts);
    crate::ui::ui_fonts::mark(ctx);
}

fn install_style(ctx: &egui::Context) {
    ctx.set_visuals(visuals(&crate::ui::palette::current()));
    ctx.global_style_mut(|style| {
        style.interaction.selectable_labels = false;
        style
            .text_styles
            .insert(TextStyle::Body, FontId::new(14.0, FontFamily::Proportional));
        style
            .text_styles
            .insert(TextStyle::Button, FontId::new(14.0, semibold()));
        style.text_styles.insert(
            TextStyle::Small,
            FontId::new(12.0, FontFamily::Proportional),
        );
        style
            .text_styles
            .insert(TextStyle::Heading, FontId::new(26.0, semibold()));
        style.spacing.item_spacing = egui::vec2(10.0, 8.0);
        style.spacing.button_padding = egui::vec2(14.0, 8.0);
        style.spacing.interact_size.y = 34.0;
        style.spacing.scroll = egui::style::ScrollStyle {
            bar_width: 8.0,
            bar_inner_margin: 6.0,
            // The page's own 8-point padding is the bar's gap to the window
            // edge, the same as the content's gap on the left.
            bar_outer_margin: 0.0,
            handle_min_length: 28.0,
            ..egui::style::ScrollStyle::solid()
        };
    });
}

/// egui's widget colours in `palette`: its dark look with the app's own
/// colours, and every other grey toned to the theme.
pub fn visuals(palette: &crate::ui::palette::Palette) -> egui::Visuals {
    let mut visuals = egui::Visuals::dark();
    if palette.light {
        let light = egui::Visuals::light();
        visuals.dark_mode = false;
        visuals.window_shadow = light.window_shadow;
        visuals.popup_shadow = light.popup_shadow;
        visuals.warn_fg_color = palette.warning;
        visuals.error_fg_color = palette.error;
        visuals.text_cursor.stroke.color = palette.text;
    }
    let tone = |color: &mut Color32| *color = palette.tone(*color);
    for widget in [
        &mut visuals.widgets.noninteractive,
        &mut visuals.widgets.inactive,
        &mut visuals.widgets.hovered,
        &mut visuals.widgets.active,
        &mut visuals.widgets.open,
    ] {
        tone(&mut widget.bg_fill);
        tone(&mut widget.weak_bg_fill);
        tone(&mut widget.bg_stroke.color);
        tone(&mut widget.fg_stroke.color);
        widget.corner_radius = egui::CornerRadius::same(8);
    }
    tone(&mut visuals.window_stroke.color);
    tone(&mut visuals.code_bg_color);
    if let Some(line) = palette.panel_line {
        // Separators, such as the player bar's top edge.
        visuals.widgets.noninteractive.bg_stroke.color = line;
    }
    visuals.panel_fill = palette.background;
    visuals.window_fill = palette.surface;
    visuals.extreme_bg_color = palette.field;
    visuals.faint_bg_color = palette.surface;
    visuals.override_text_color = Some(palette.text);
    visuals.selection.bg_fill = palette.selected;
    visuals.selection.stroke = egui::Stroke::new(1.0, palette.accent);
    visuals.hyperlink_color = palette.link;
    visuals.window_corner_radius = egui::CornerRadius::same(12);
    visuals.menu_corner_radius = egui::CornerRadius::same(8);
    visuals.widgets.inactive.bg_fill = palette.control;
    visuals.widgets.inactive.bg_stroke = egui::Stroke::new(1.0, palette.control_stroke);
    visuals.widgets.hovered.bg_fill = palette.control_hovered;
    visuals.widgets.hovered.bg_stroke = egui::Stroke::new(1.0, palette.control_hovered_stroke);
    visuals.widgets.active.bg_fill = palette.selected;
    visuals.widgets.active.bg_stroke = egui::Stroke::new(1.0, palette.accent);
    visuals
}

#[cfg(test)]
mod tests {
    #[test]
    fn disabled_checks_switches_and_sliders_fade_as_one_piece() {
        let ctx = egui::Context::default();
        super::install(&ctx);
        for enabled in [true, false] {
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(400.0, 300.0),
                    )),
                    ..Default::default()
                },
                |ui| {
                    ui.add_enabled_ui(enabled, |ui| {
                        let mut on = true;
                        super::check(ui, &mut on, "Check");
                        super::switch(ui, &mut on, "Switch");
                        let mut value = 120.0_f32;
                        super::slider(ui, &mut value, 50.0..=250.0, 5.0);
                    });
                },
            );
            output.textures_delta.clear();
            let fills: Vec<egui::Color32> = output
                .shapes
                .iter()
                .filter_map(|shape| match &shape.shape {
                    egui::Shape::Rect(rect) => Some(rect.fill),
                    egui::Shape::Circle(circle) => Some(circle.fill),
                    _ => None,
                })
                .filter(|fill| *fill != egui::Color32::TRANSPARENT)
                .collect();
            let veil =
                super::surface().gamma_multiply(1.0 - ctx.global_style().visuals.disabled_alpha());
            let (veils, layers): (Vec<egui::Color32>, Vec<egui::Color32>) =
                fills.iter().partition(|fill| **fill == veil);
            // Every layer is opaque: nothing shows through another.
            assert!(
                layers.iter().all(|fill| fill.a() == 255),
                "enabled={enabled}: {layers:?}"
            );
            // Disabled, one veil each fades the check, the switch and the
            // slider.
            assert_eq!(veils.len(), if enabled { 0 } else { 3 }, "{fills:?}");
        }
    }

    #[test]
    fn page_keys_scroll_the_list_under_the_pointer_and_home_returns_to_the_top() {
        use crate::ui::autoscroll::{KeyScroll, request_key_scroll};
        let ctx = egui::Context::default();
        install(&ctx);
        let mut tick = 0;
        let mut frame = |ask: Option<KeyScroll>| {
            tick += 1;
            let mut offset = 0.0;
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(400.0, 300.0),
                    )),
                    // Long frames let egui's scroll animation finish.
                    time: Some(f64::from(tick)),
                    events: vec![egui::Event::PointerMoved(egui::pos2(100.0, 100.0))],
                    ..Default::default()
                },
                |ui| {
                    // A sideways strip above the list never takes the scroll.
                    let output =
                        scroll_area(ui, egui::ScrollArea::vertical().id_salt("page"), |ui| {
                            scroll_area(
                                ui,
                                egui::ScrollArea::horizontal().id_salt("strip"),
                                |ui| {
                                    ui.allocate_exact_size(
                                        egui::vec2(900.0, 140.0),
                                        egui::Sense::hover(),
                                    );
                                },
                            );
                            ui.allocate_exact_size(egui::vec2(380.0, 3000.0), egui::Sense::hover());
                        });
                    offset = output.state.offset.y;
                    if let Some(scroll) = ask {
                        request_key_scroll(ui.ctx(), egui::pos2(100.0, 100.0), scroll);
                    }
                },
            );
            output.textures_delta.clear();
            offset
        };
        frame(None);
        frame(Some(KeyScroll::Page(1.0)));
        let mut offset = 0.0;
        for _ in 0..40 {
            offset = frame(None);
        }
        // About a screen, keeping a little of the previous one.
        assert!((offset - 300.0 * 0.85).abs() < 2.0, "{offset}");
        frame(Some(KeyScroll::Page(1.0)));
        for _ in 0..40 {
            offset = frame(None);
        }
        assert!((offset - 600.0 * 0.85).abs() < 2.0, "{offset}");
        frame(Some(KeyScroll::Page(-1.0)));
        for _ in 0..40 {
            offset = frame(None);
        }
        assert!((offset - 300.0 * 0.85).abs() < 2.0, "{offset}");
        // Two quick presses add up instead of restarting the motion.
        frame(Some(KeyScroll::Page(1.0)));
        frame(Some(KeyScroll::Page(1.0)));
        for _ in 0..40 {
            offset = frame(None);
        }
        assert!((offset - 900.0 * 0.85).abs() < 2.0, "{offset}");
        frame(Some(KeyScroll::Bottom));
        for _ in 0..40 {
            offset = frame(None);
        }
        assert!(offset > 2500.0, "End jumps to bottom: {offset}");
        frame(Some(KeyScroll::Top));
        for _ in 0..40 {
            offset = frame(None);
        }
        assert_eq!(offset, 0.0);
    }

    #[test]
    fn home_and_end_jump_to_ends_of_virtualized_row_lists() {
        use crate::ui::autoscroll::{KeyScroll, request_key_scroll};
        let check = |led: bool| {
            let ctx = egui::Context::default();
            install(&ctx);
            let mut tick = 0;
            let row_height = 54.0;
            let rows = 200usize;
            let mut frame = |ask: Option<KeyScroll>| {
                tick += 1;
                let mut state = (0.0f32, 0.0f32, 0.0f32);
                let mut output = ctx.run_ui(
                    egui::RawInput {
                        screen_rect: Some(egui::Rect::from_min_size(
                            egui::Pos2::ZERO,
                            egui::vec2(400.0, 300.0),
                        )),
                        time: Some(f64::from(tick)),
                        events: vec![egui::Event::PointerMoved(egui::pos2(100.0, 100.0))],
                        ..Default::default()
                    },
                    |ui| {
                        let area = egui::ScrollArea::vertical()
                            .id_salt(("virtual-list", led))
                            .max_height(300.0)
                            .auto_shrink([false, false]);
                        let out = if led {
                            scroll_rows_led(ui, area, 40.0, row_height, rows, |ui, range, _| {
                                for _ in range {
                                    ui.allocate_exact_size(
                                        egui::vec2(360.0, row_height),
                                        egui::Sense::hover(),
                                    );
                                }
                            })
                        } else {
                            scroll_rows(ui, area, row_height, rows, |ui, range| {
                                for _ in range {
                                    ui.allocate_exact_size(
                                        egui::vec2(360.0, row_height),
                                        egui::Sense::hover(),
                                    );
                                }
                            })
                        };
                        state = (
                            out.state.offset.y,
                            out.content_size.y,
                            out.inner_rect.height(),
                        );
                        if let Some(scroll) = ask {
                            request_key_scroll(ui.ctx(), egui::pos2(100.0, 100.0), scroll);
                        }
                    },
                );
                output.textures_delta.clear();
                state
            };
            frame(None);
            frame(Some(KeyScroll::Bottom));
            let mut last = (0.0, 0.0, 0.0);
            for _ in 0..40 {
                last = frame(None);
            }
            let expected_bottom = (last.1 - last.2).max(0.0);
            assert!(
                (last.0 - expected_bottom).abs() < 2.0,
                "led={led}: offset={}, expected_bottom={expected_bottom}",
                last.0
            );
            frame(Some(KeyScroll::Top));
            for _ in 0..40 {
                last = frame(None);
            }
            assert_eq!(last.0, 0.0, "led={led}: Home returns to exact top");
        };
        check(false);
        check(true);
    }

    #[test]
    fn ctrl_wheel_scrolls_vertical_list_by_a_page_per_notch() {
        let ctx = egui::Context::default();
        install(&ctx);
        let mut tick = 0;
        let mut frame = |extra_events: Vec<egui::Event>| {
            tick += 1;
            let mut offset = 0.0;
            let mut events = vec![egui::Event::PointerMoved(egui::pos2(100.0, 100.0))];
            events.extend(extra_events);
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(400.0, 300.0),
                    )),
                    time: Some(f64::from(tick)),
                    events,
                    ..Default::default()
                },
                |ui| {
                    let output =
                        scroll_area(ui, egui::ScrollArea::vertical().id_salt("page"), |ui| {
                            // A sideways strip under the pointer must not consume Ctrl + wheel.
                            scroll_area(
                                ui,
                                egui::ScrollArea::horizontal().id_salt("strip"),
                                |ui| {
                                    ui.allocate_exact_size(
                                        egui::vec2(900.0, 140.0),
                                        egui::Sense::hover(),
                                    );
                                },
                            );
                            ui.allocate_exact_size(egui::vec2(380.0, 3000.0), egui::Sense::hover());
                        });
                    offset = output.state.offset.y;
                },
            );
            output.textures_delta.clear();
            offset
        };
        let ctrl_wheel = |y: f32| {
            vec![egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Line,
                delta: egui::vec2(0.0, y),
                phase: egui::TouchPhase::Move,
                modifiers: egui::Modifiers::CTRL,
            }]
        };
        frame(Vec::new());
        // Windows sends -3.0 lines per notch: still one page down.
        frame(ctrl_wheel(-3.0));
        let mut offset = 0.0;
        for _ in 0..40 {
            offset = frame(Vec::new());
        }
        assert!((offset - 300.0 * 0.85).abs() < 2.0, "{offset}");
        // Another notch down adds a second page.
        frame(ctrl_wheel(-1.0));
        for _ in 0..40 {
            offset = frame(Vec::new());
        }
        assert!((offset - 600.0 * 0.85).abs() < 2.0, "{offset}");
        // Notch up returns one page.
        frame(ctrl_wheel(3.0));
        for _ in 0..40 {
            offset = frame(Vec::new());
        }
        assert!((offset - 300.0 * 0.85).abs() < 2.0, "{offset}");
    }

    use super::*;

    #[test]
    fn a_fading_page_bar_shows_while_its_list_moves_and_fades_after() {
        FADE_IN_TESTS.with(|on| on.set(true));
        let ctx = egui::Context::default();
        let frame = |time: f64, scroll: f32| {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(400.0, 300.0),
                )),
                time: Some(time),
                ..Default::default()
            };
            let mut output = ctx.run_ui(input, |ui| {
                fade_next_scroll_bar();
                let mut area = egui::ScrollArea::vertical().id_salt("page");
                if scroll > 0.0 {
                    area = area.vertical_scroll_offset(scroll);
                }
                scroll_area(ui, area, |ui| {
                    ui.add_space(2000.0);
                });
            });
            output.textures_delta.clear();
            // The handle's opacity: the alpha of its fill (the handle is the
            // bar's shorter rectangle; the track runs the full height).
            output
                .shapes
                .iter()
                .find_map(|clipped| match &clipped.shape {
                    egui::Shape::Rect(rect)
                        if rect.rect.width() > 0.0
                            && (27.5..250.0).contains(&rect.rect.height()) =>
                    {
                        Some(f32::from(rect.fill.a()) / 255.0)
                    }
                    _ => None,
                })
                .unwrap_or(0.0)
        };
        frame(0.0, 0.0);
        assert!(frame(0.1, 0.0) < 0.01, "hidden before any scrolling");
        frame(1.0, 200.0);
        assert!(frame(1.1, 0.0) > 0.99, "shown while the list moves");
        assert!(frame(2.4, 0.0) > 0.99, "still shown 1.4 s after it stopped");
        assert!(frame(3.0, 0.0) < 0.01, "faded out 2 s after it stopped");
        FADE_IN_TESTS.with(|on| on.set(false));
    }

    #[test]
    fn rows_under_a_fading_bar_do_not_take_the_pointer_on_it() {
        FADE_IN_TESTS.with(|on| on.set(true));
        let ctx = egui::Context::default();
        let frame = |pointer: egui::Pos2| {
            let mut input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(400.0, 300.0),
                )),
                ..Default::default()
            };
            input.events.push(egui::Event::PointerMoved(pointer));
            let mut row = None;
            let mut output = ctx.run_ui(input, |ui| {
                fade_next_scroll_bar();
                scroll_area(ui, egui::ScrollArea::vertical().id_salt("page"), |ui| {
                    let (_, response) = ui.allocate_exact_size(
                        egui::vec2(ui.available_width(), 40.0),
                        egui::Sense::click(),
                    );
                    row = Some(response.contains_pointer());
                    ui.add_space(2000.0);
                });
            });
            output.textures_delta.clear();
            row.unwrap()
        };
        let right = 400.0;
        let on_bar = egui::pos2(right - 3.0, 20.0);
        for _ in 0..3 {
            frame(on_bar);
        }
        assert!(!frame(on_bar), "the row under the bar took the pointer");
        assert!(
            frame(egui::pos2(right - 40.0, 20.0)),
            "the row beside it lost it"
        );
        FADE_IN_TESTS.with(|on| on.set(false));
    }

    #[test]
    fn the_bar_holds_then_fades_smoothly() {
        assert_eq!(bar_opacity(0.0), 1.0);
        assert_eq!(bar_opacity(BAR_HOLD), 1.0);
        let middle = bar_opacity(BAR_HOLD + BAR_FADE / 2.0);
        assert!((middle - 0.5).abs() < 0.01);
        assert_eq!(bar_opacity(BAR_HOLD + BAR_FADE), 0.0);
        assert_eq!(bar_opacity(f64::INFINITY), 0.0);
    }

    #[test]
    fn default_theme_draws_egui_widgets_exactly_as_before_themes() {
        // The visuals the app always installed, written out as they were.
        let mut original = egui::Visuals::dark();
        original.panel_fill = Color32::from_rgb(15, 17, 21);
        original.window_fill = Color32::from_rgb(23, 27, 33);
        original.extreme_bg_color = Color32::from_rgb(18, 21, 27);
        original.faint_bg_color = Color32::from_rgb(23, 27, 33);
        original.override_text_color = Some(Color32::from_rgb(231, 235, 242));
        original.selection.bg_fill = Color32::from_rgb(27, 44, 67);
        original.selection.stroke = egui::Stroke::new(1.0, Color32::from_rgb(54, 112, 196));
        original.hyperlink_color = Color32::from_rgb(98, 148, 219);
        original.window_corner_radius = egui::CornerRadius::same(12);
        original.menu_corner_radius = egui::CornerRadius::same(8);
        for visual in [
            &mut original.widgets.noninteractive,
            &mut original.widgets.inactive,
            &mut original.widgets.hovered,
            &mut original.widgets.active,
            &mut original.widgets.open,
        ] {
            visual.corner_radius = egui::CornerRadius::same(8);
        }
        original.widgets.inactive.bg_fill = Color32::from_rgb(32, 38, 47);
        original.widgets.inactive.bg_stroke = egui::Stroke::new(1.0, Color32::from_rgb(43, 50, 61));
        original.widgets.hovered.bg_fill = Color32::from_rgb(42, 50, 63);
        original.widgets.hovered.bg_stroke = egui::Stroke::new(1.0, Color32::from_rgb(69, 87, 112));
        original.widgets.active.bg_fill = Color32::from_rgb(27, 44, 67);
        original.widgets.active.bg_stroke = egui::Stroke::new(1.0, Color32::from_rgb(54, 112, 196));
        assert_eq!(visuals(crate::ui::themes::original_dark()), original);
        assert_eq!(visuals(Theme::default().palette()), original);
        // Tests never switch the global theme, so this is the default too.
        let context = egui::Context::default();
        install(&context);
        assert_eq!(context.global_style().visuals, original);
        assert!(!context.global_style().interaction.selectable_labels);
        assert_eq!(panel_line(), None);
        assert_eq!(panel_hover(), Color32::from_rgb(15, 17, 21));
    }

    #[test]
    fn oled_theme_paints_page_and_panels_black_and_separates_them_by_lines() {
        let oled = Theme::from_code("oled").unwrap().palette();
        let visuals = visuals(oled);
        assert_eq!(visuals.panel_fill, Color32::BLACK);
        assert_eq!(oled.panel, Color32::BLACK);
        // Separators (the player bar's edge) use the panel line.
        assert_eq!(
            Some(visuals.widgets.noninteractive.bg_stroke.color),
            oled.panel_line
        );
        // Menus, cards and controls still stand out from the black page.
        assert_ne!(visuals.window_fill, Color32::BLACK);
        assert_ne!(visuals.widgets.inactive.bg_fill, Color32::BLACK);
        assert_ne!(visuals.widgets.inactive.weak_bg_fill, Color32::BLACK);
        for theme in Theme::all() {
            let visuals = super::visuals(theme.palette());
            assert_eq!(visuals.panel_fill, theme.palette().background);
            assert_eq!(visuals.window_fill, theme.palette().surface);
            assert_eq!(visuals.override_text_color, Some(theme.palette().text));
        }
    }

    #[test]
    fn gradient_card_edges_fade_all_around_like_other_rounded_shapes() {
        let ctx = egui::Context::default();
        ctx.set_pixels_per_point(1.25);
        let rect = egui::Rect::from_min_size(egui::pos2(10.3, 10.6), egui::vec2(300.0, 120.0));
        let mut output = ctx.run_ui(Default::default(), |ui| {
            gradient_stops(
                ui.painter(),
                rect,
                16.0,
                &[Color32::RED, Color32::GREEN, Color32::BLUE],
            );
        });
        output.textures_delta.clear();
        let mesh = output
            .shapes
            .into_iter()
            .find_map(|shape| match shape.shape {
                egui::Shape::Mesh(mesh) => Some(mesh),
                _ => None,
            })
            .unwrap();
        let half = 0.5 / 1.25;
        let rounded = |point: egui::Pos2| {
            // Distance outside the rounded rectangle (negative inside).
            let inner = rect.shrink(16.0);
            let dx = (inner.left() - point.x)
                .max(point.x - inner.right())
                .max(0.0);
            let dy = (inner.top() - point.y)
                .max(point.y - inner.bottom())
                .max(0.0);
            let corner = egui::vec2(dx, dy).length() - 16.0;
            if dx > 0.0 && dy > 0.0 {
                corner
            } else {
                (rect.left() - point.x)
                    .max(point.x - rect.right())
                    .max(rect.top() - point.y)
                    .max(point.y - rect.bottom())
            }
        };
        for vertex in &mesh.vertices {
            let distance = rounded(vertex.pos);
            if vertex.color.a() == 0 {
                assert!((distance - half).abs() < 0.05, "outer {:?}", vertex.pos);
            } else {
                assert!((distance + half).abs() < 0.05, "inner {:?}", vertex.pos);
            }
        }
        // The straight sides fade too, not only the top and bottom.
        let side = |x: f32| {
            mesh.indices.chunks(3).any(|triangle| {
                triangle.iter().any(|i| {
                    let vertex = mesh.vertices[*i as usize];
                    vertex.color.a() == 0
                        && (vertex.pos.x - x).abs() < 0.05
                        && (vertex.pos.y - rect.center().y).abs() < rect.height() * 0.4
                })
            })
        };
        assert!(side(rect.left() - half) && side(rect.right() + half));
    }

    fn heading_layout(inset: bool) -> (egui::Rect, egui::Rect, egui::Rect) {
        let context = egui::Context::default();
        install(&context);
        let mut heading = egui::Rect::NOTHING;
        let mut action = egui::Rect::NOTHING;
        let mut row = egui::Rect::NOTHING;
        let mut output = context.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(600.0, 300.0),
                )),
                ..Default::default()
            },
            |ui| {
                ui.horizontal(|ui| {
                    heading = if inset {
                        inset_heading(ui, |ui| ui.heading("Page heading")).rect
                    } else {
                        ui.heading("Page heading").rect
                    };
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        action = ui
                            .add_sized([100.0, 36.0], egui::Button::new("Refresh"))
                            .rect;
                    });
                });
                row = ui
                    .allocate_exact_size(egui::vec2(500.0, 54.0), egui::Sense::hover())
                    .0;
            },
        );
        output.textures_delta.clear();
        (heading, action, row)
    }

    #[test]
    fn heading_inset_moves_only_the_heading_and_preserves_following_rows_and_right_actions() {
        let normal = heading_layout(false);
        let inset = heading_layout(true);
        assert!((inset.0.left() - normal.0.left() - 8.0).abs() < 0.01);
        assert_eq!(inset.0.y_range(), normal.0.y_range());
        assert_eq!(inset.1, normal.1);
        assert_eq!(inset.2, normal.2);
    }

    #[test]
    fn wrapped_russian_body_keeps_regular_font_and_natural_spacing_in_justified_layouts() {
        let text = "Источник вернул неподходящий текст. Попробуйте позже.";
        for align in [egui::Align::Min, egui::Align::Center] {
            let context = egui::Context::default();
            install(&context);
            let mut output = context.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(280.0, 180.0),
                    )),
                    ..Default::default()
                },
                |ui| {
                    ui.style_mut().override_font_id = Some(FontId::monospace(14.0));
                    ui.with_layout(
                        egui::Layout::centered_and_justified(egui::Direction::TopDown),
                        |ui| {
                            ui.add(wrapped_body(ui, text, 240.0, align, muted()));
                        },
                    );
                },
            );
            output.textures_delta.clear();
            let galley = output
                .shapes
                .iter()
                .find_map(|shape| match &shape.shape {
                    egui::Shape::Text(shape) if shape.galley.text() == text => Some(&shape.galley),
                    _ => None,
                })
                .unwrap();
            assert!(!galley.job.justify);
            assert_eq!(
                galley.job.sections[0].format.font_id.family,
                FontFamily::Proportional
            );
            assert_eq!(galley.job.sections[0].format.font_id.size, 14.0);
        }
    }

    #[test]
    fn section_heading_aligns_with_the_existing_popular_searches_indent() {
        let context = egui::Context::default();
        install(&context);
        let mut output = context.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(600.0, 300.0),
                )),
                ..Default::default()
            },
            |ui| {
                inset_heading(ui, |ui| {
                    ui.label(egui::RichText::new("Section heading").size(20.0))
                });
                crate::ui::search_ui::queries(
                    ui,
                    crate::i18n::Language::English,
                    crate::ui::search_ui::QueryKind::Popular,
                    &["Query".into()],
                    false,
                    None,
                    None,
                );
            },
        );
        output.textures_delta.clear();
        let left = |caption: &str| {
            output
                .shapes
                .iter()
                .find_map(|shape| match &shape.shape {
                    egui::Shape::Text(text) if text.galley.text() == caption => Some(text.pos.x),
                    _ => None,
                })
                .unwrap()
        };
        assert_eq!(left("Section heading"), 8.0);
        assert_eq!(left("Popular searches"), 8.0);
    }
}
