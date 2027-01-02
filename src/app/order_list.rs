//! A list in the settings whose rows are dragged into the order they work in,
//! with the track lists' motion (`row_drag`).
use super::*;
use std::hash::{Hash, Hasher};

/// The handle on the right of a row, and its distance from the row's content.
const GRIP: f32 = 16.0;
pub(super) const GRIP_ROOM: f32 = GRIP + 12.0;
/// How far a lifted row's card reaches beside its content.
const MARGIN: f32 = 8.0;

fn key<K: Hash>(item: &K) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    item.hash(&mut hasher);
    hasher.finish()
}

/// Draws `items` one under another, each `size` large with its handle; `row`
/// fills the rest. Returns the finished drag.
pub(super) fn show<K: Copy + Hash>(
    ui: &mut egui::Ui,
    name: &str,
    items: &[K],
    size: egui::Vec2,
    mut row: impl FnMut(&mut egui::Ui, K),
) -> Option<row_drag::Move> {
    let last = items.len().checked_sub(1)?;
    let stride = size.y + ui.spacing().item_spacing.y;
    let (list, _) = ui.allocate_exact_size(
        egui::vec2(size.x, stride * last as f32 + size.y),
        egui::Sense::hover(),
    );
    let id = egui::Id::new(("order-list", name));
    let mut content = |ui: &mut egui::Ui, rect: egui::Rect, item: K| {
        let rect = rect.shrink2(egui::vec2(MARGIN, 0.0));
        let grip = egui::Rect::from_center_size(
            egui::pos2(rect.right() - GRIP * 0.5, rect.center().y),
            egui::vec2(GRIP, GRIP),
        );
        icons::paint(ui.painter(), grip, icons::Icon::Grip, theme::muted());
        let inner = rect.with_max_x(rect.right() - GRIP_ROOM);
        let builder = egui::UiBuilder::new()
            .id_salt((name, key(&item)))
            .max_rect(inner);
        ui.scope_builder(builder, |ui| row(ui, item));
    };
    let cards = list.expand2(egui::vec2(MARGIN, 0.0));
    // A child of its own: the margins must not widen what is around the list.
    let ui = &mut ui.new_child(egui::UiBuilder::new().id_salt(name).max_rect(cards));
    let slots = 0..=last;
    let rows = row_drag::Rows {
        origin_y: list.top(),
        stride,
        height: size.y,
        // There is nowhere else to carry a row, so it stays with the
        // pointer however far that goes aside.
        reach: f32::INFINITY,
    };
    let mut lane = row_drag::Lane::begin_rows(ui, id, rows, 0, |dragged| {
        let index = items.iter().position(|item| key(item) == dragged)?;
        Some((index, slots.clone()))
    });
    for (index, item) in items.iter().enumerate() {
        let key = key(item);
        if lane.hides(key) {
            continue;
        }
        let rect = lane.rect(ui.ctx(), index, key);
        // Behind the row's own check boxes: they keep their clicks.
        let response = ui
            .interact(rect, id.with(key), egui::Sense::drag())
            .on_hover_cursor(egui::CursorIcon::Grab);
        if response.drag_started_by(egui::PointerButton::Primary) {
            lane.start(ui, index, key, rect, slots.clone());
        }
        content(ui, rect, *item);
    }
    let moved = lane.moved;
    if let Some((index, rect)) = lane.finish(ui) {
        content(ui, rect, items[index]);
        ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
    }
    moved
}

/// `order` after `moved` in the list of `shown`, a part of it: the choices
/// not shown keep their places.
pub(super) fn after<K: Copy + PartialEq, const N: usize>(
    order: [K; N],
    shown: &[K],
    moved: row_drag::Move,
) -> [K; N] {
    let mut items = order.to_vec();
    if let Some(neighbour) = moved.neighbour(|index| shown[index]) {
        row_drag::apply(&mut items, |item| *item, shown[moved.from], neighbour);
    }
    items.try_into().unwrap_or(order)
}
