//! The selected item's pill in a navigation list (the sidebar's pages and
//! playlists, the settings sections) moves to the item clicked instead of
//! jumping there. A slot under the list is kept at its start; the selected
//! item reports where it is, and at the end the pill is drawn in the slot
//! between where it was and where it goes. Asked elsewhere mid-way, it
//! heads there from where it is. While it moves, items take the selected
//! colours as far as it covers them, so the dark text of a light pill
//! never shows on the panel before the pill gets there. Hover highlights
//! go in their own places under the pill, so it passes over them. A frame
//! without a selected item (the page changed mid-list) keeps the pill where
//! it is for that frame, so the next item still sees it move.

use eframe::egui::{
    self, Color32, Context, Id, LayerId, Rect, Shape, emath::easing, layers::ShapeIdx,
};

/// How long the pill takes to reach a newly selected item, in seconds.
#[cfg(test)]
const DURATION: f32 = crate::ui::animations::Kind::Selection.default_seconds();

/// Hover highlights at most: the hovered item, the focused one and those the
/// pointer has just left, still fading.
const HOVERS: usize = 4;

#[derive(Clone, Default)]
struct Pill {
    /// The item it is on or heading to.
    target: Option<Id>,
    /// Where it set off from, and that place's clip.
    from: Option<(Rect, Rect)>,
    progress: f32,
    tick: f64,
    /// Where it was drawn last frame, and the clip it was drawn in.
    shown: Option<(Rect, Rect)>,
    /// The frame it was last drawn in.
    frame: u64,
    /// The frame whose list keeps its place (see [`begin`]).
    begun: u64,
    slot: Option<(LayerId, ShapeIdx)>,
    /// Places for hover highlights, under the pill's.
    hover_slots: Vec<ShapeIdx>,
    /// Hover highlights this frame: place, clip, rounding, colour.
    hovers: Vec<(Rect, Rect, f32, Color32)>,
    /// The selected item this frame: its id, place, clip and rounding.
    reported: Option<(Id, Rect, Rect, f32)>,
    /// Last frame had no selected item, and the pill stayed where it was.
    waiting: bool,
    /// The rounding of the item it is on.
    radius: f32,
}

impl Pill {
    fn moving(&self) -> bool {
        self.waiting || (self.from.is_some() && self.progress < 1.0)
    }
}

fn load(ctx: &Context, group: Id) -> Pill {
    ctx.data_mut(|data| data.get_temp::<Pill>(group))
        .unwrap_or_default()
}

fn store(ctx: &Context, group: Id, pill: Pill) {
    ctx.data_mut(|data| data.insert_temp(group, pill));
}

/// Before the list: keeps the pill's place under every item.
pub fn begin(ui: &egui::Ui, group: Id) {
    let mut pill = load(ui.ctx(), group);
    pill.hover_slots = (0..HOVERS).map(|_| ui.painter().add(Shape::Noop)).collect();
    pill.hovers.clear();
    pill.slot = Some((ui.layer_id(), ui.painter().add(Shape::Noop)));
    pill.begun = ui.ctx().cumulative_frame_nr();
    pill.reported = None;
    store(ui.ctx(), group, pill);
}

/// Whether the list is drawn with its pill this frame ([`begin`] was
/// called); a list drawn on its own marks its selected item itself.
pub fn active(ctx: &Context, group: Id) -> bool {
    let pill = load(ctx, group);
    pill.slot.is_some() && pill.begun == ctx.cumulative_frame_nr()
}

/// A hovered (or focused) item's highlight, drawn under the pill.
pub fn hover(ui: &egui::Ui, group: Id, rect: Rect, radius: f32, color: Color32) {
    let mut pill = load(ui.ctx(), group);
    if pill.hovers.len() < HOVERS {
        pill.hovers.push((rect, ui.clip_rect(), radius, color));
    }
    store(ui.ctx(), group, pill);
}

/// The selected item: where it is, in `ui`'s clip, and how round.
pub fn select(ui: &egui::Ui, group: Id, item: Id, rect: Rect, radius: f32) {
    let mut pill = load(ui.ctx(), group);
    pill.reported = Some((item, rect, ui.clip_rect(), radius));
    store(ui.ctx(), group, pill);
}

/// How far `rect` takes the selected colours: while the pill moves, the
/// share of it the pill covers; at rest, whether it is the selected one.
pub fn coverage(ctx: &Context, group: Id, rect: Rect, selected: bool) -> f32 {
    let pill = load(ctx, group);
    match pill.shown {
        Some((shown, _)) if pill.moving() && rect.is_positive() => {
            let covered = shown.intersect(rect);
            if covered.is_positive() {
                covered.area() / rect.area()
            } else {
                0.0
            }
        }
        _ => f32::from(u8::from(selected)),
    }
}

/// How far `item` is into being the selected one, in the time the pill takes
/// to get to it. Unlike [`coverage`], an item the pill only passes keeps
/// still. The frame of the change does not move; an item not drawn in the
/// previous frame stands at once.
pub fn emphasis(ctx: &Context, item: Id, selected: bool) -> f32 {
    #[derive(Clone, Copy)]
    struct Emphasis {
        share: f32,
        selected: bool,
        tick: f64,
        frame: u64,
    }
    let id = item.with("emphasis");
    let now = ctx.input(|input| input.time);
    let frame = ctx.cumulative_frame_nr();
    let end = f32::from(u8::from(selected));
    let mut state = ctx
        .data(|data| data.get_temp::<Emphasis>(id))
        .filter(|state| frame <= state.frame + 1)
        .unwrap_or(Emphasis {
            share: end,
            selected,
            tick: now,
            frame,
        });
    if state.selected == selected {
        let step = crate::ui::animations::progress(
            crate::ui::animations::Kind::Selection,
            (now - state.tick).max(0.0) as f32,
        );
        state.share += (end - state.share).clamp(-step, step);
    }
    state.selected = selected;
    state.tick = now;
    state.frame = frame;
    ctx.data_mut(|data| data.insert_temp(id, state));
    if state.share != end {
        ctx.request_repaint();
    }
    easing::cubic_in_out(state.share)
}

/// After the list: draws the pill, `color`, where it is this frame.
pub fn finish(ui: &egui::Ui, group: Id, color: Color32) {
    let ctx = ui.ctx();
    let mut pill = load(ctx, group);
    let now = ctx.input(|input| input.time);
    let frame = ctx.cumulative_frame_nr();
    // Not drawn in the previous frame (the other sidebar was shown): it
    // appears in place rather than flying in from long ago.
    if frame > pill.frame + 1 {
        pill.shown = None;
        pill.from = None;
        pill.target = None;
        pill.waiting = false;
    }
    pill.frame = frame;
    if let Some((layer, _)) = pill.slot {
        ctx.graphics_mut(|graphics| {
            let list = graphics.entry(layer);
            for (slot, (rect, clip, radius, color)) in pill.hover_slots.iter().zip(&pill.hovers) {
                list.set(*slot, *clip, Shape::rect_filled(*rect, *radius, *color));
            }
        });
    }
    let Some((item, rect, clip, radius)) = pill.reported else {
        match pill.shown {
            // The page changed mid-list: stay one frame for the next item.
            Some((at, clip)) if !pill.waiting && pill.target.is_some() => {
                pill.waiting = true;
                paint(ctx, &pill, at, clip, pill.radius, color);
            }
            _ => {
                pill.target = None;
                pill.shown = None;
                pill.from = None;
                pill.waiting = false;
            }
        }
        store(ctx, group, pill);
        return;
    };
    pill.waiting = false;
    pill.radius = radius;
    if pill.target != Some(item) {
        // Off to the new item from where it is; the frame of the change
        // does not move.
        pill.target = Some(item);
        pill.from = pill.shown;
        pill.progress = if pill.from.is_some() { 0.0 } else { 1.0 };
    } else {
        let step = crate::ui::animations::progress(
            crate::ui::animations::Kind::Selection,
            (now - pill.tick).max(0.0) as f32,
        );
        pill.progress = (pill.progress + step).min(1.0);
    }
    pill.tick = now;
    let (at, clip) = match pill.from {
        Some((from, from_clip)) if pill.progress < 1.0 => {
            let eased = easing::cubic_out(pill.progress);
            (from.lerp_towards(&rect, eased), clip.union(from_clip))
        }
        _ => {
            pill.from = None;
            (rect, clip)
        }
    };
    paint(ctx, &pill, at, clip, radius, color);
    pill.shown = Some((at, clip));
    if pill.moving() {
        ctx.request_repaint();
    }
    store(ctx, group, pill);
}

fn paint(ctx: &Context, pill: &Pill, at: Rect, clip: Rect, radius: f32, color: Color32) {
    if let Some((layer, slot)) = pill.slot {
        ctx.graphics_mut(|graphics| {
            graphics
                .entry(layer)
                .set(slot, clip, Shape::rect_filled(at, radius, color));
        });
    }
}

/// `from` blended towards `to` as far as `share` (0 to 1).
pub fn blend(from: Color32, to: Color32, share: f32) -> Color32 {
    from.lerp_to_gamma(to, share.clamp(0.0, 1.0))
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::{pos2, vec2};

    fn rect(top: f32) -> Rect {
        Rect::from_min_size(pos2(0.0, top), vec2(200.0, 40.0))
    }

    /// One frame of a list whose item `selected` is selected; the pill as drawn.
    fn frame(context: &Context, time: f64, selected: Option<usize>) -> Option<Rect> {
        let group = Id::new("synthetic-pill");
        let mut drawn = None;
        let mut output = context.run_ui(
            egui::RawInput {
                time: Some(time),
                screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(400.0, 400.0))),
                ..Default::default()
            },
            |ui| {
                begin(ui, group);
                if let Some(index) = selected {
                    select(ui, group, Id::new(index), rect(index as f32 * 40.0), 9.0);
                }
                finish(ui, group, Color32::RED);
            },
        );
        output.textures_delta.clear();
        for clipped in &output.shapes {
            if let egui::Shape::Rect(shape) = &clipped.shape
                && shape.fill == Color32::RED
            {
                drawn = Some(shape.rect);
            }
        }
        drawn
    }

    #[test]
    fn the_pill_moves_to_the_item_clicked_and_turns_from_where_it_is() {
        let context = Context::default();
        let group = Id::new("synthetic-pill");
        // The first selection is simply there.
        assert_eq!(frame(&context, 1.0, Some(0)), Some(rect(0.0)));
        // Another item: the frame of the click keeps it where it was.
        assert_eq!(frame(&context, 2.0, Some(4)), Some(rect(0.0)));
        let quarter = f64::from(DURATION) / 4.0;
        let midway = frame(&context, 2.0 + quarter, Some(4)).unwrap();
        assert!(midway.top() > 0.0 && midway.top() < 160.0);
        // The old item is still partly under it, the new one not yet fully.
        let old = coverage(&context, group, rect(0.0), false);
        let new = coverage(&context, group, rect(160.0), true);
        assert!(old < 1.0 && new < 1.0);
        // Clicked back mid-way: it heads back from where it is.
        assert_eq!(frame(&context, 2.0 + quarter, Some(0)), Some(midway));
        let back = frame(&context, 2.0 + 2.0 * quarter, Some(0)).unwrap();
        assert!(back.top() < midway.top());
        assert_eq!(frame(&context, 3.0, Some(0)), Some(rect(0.0)));
        // At rest only the selected item takes its colours.
        assert_eq!(coverage(&context, group, rect(0.0), true), 1.0);
        assert_eq!(coverage(&context, group, rect(40.0), false), 0.0);
    }

    #[test]
    fn a_frame_without_a_selected_item_keeps_the_pill_for_the_next_one() {
        let context = Context::default();
        assert_eq!(frame(&context, 1.0, Some(4)), Some(rect(160.0)));
        // The page changed mid-list: no item selected for a frame.
        assert_eq!(frame(&context, 1.01, None), Some(rect(160.0)));
        // The item above then still sees it move up.
        assert_eq!(frame(&context, 1.02, Some(0)), Some(rect(160.0)));
        let moving = frame(&context, 1.02 + f64::from(DURATION) / 4.0, Some(0)).unwrap();
        assert!(moving.top() > 0.0 && moving.top() < 160.0);
    }

    #[test]
    fn without_a_selected_item_there_is_no_pill_and_the_next_one_appears_in_place() {
        let context = Context::default();
        assert_eq!(frame(&context, 1.0, Some(0)), Some(rect(0.0)));
        frame(&context, 1.1, None);
        assert_eq!(frame(&context, 1.2, None), None);
        assert_eq!(frame(&context, 1.3, Some(3)), Some(rect(120.0)));
    }

    #[test]
    fn a_hover_highlight_is_drawn_under_the_pill() {
        let context = Context::default();
        let group = Id::new("synthetic-hover");
        let mut output = context.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(400.0, 400.0))),
                ..Default::default()
            },
            |ui| {
                begin(ui, group);
                select(ui, group, Id::new(0), rect(0.0), 9.0);
                hover(ui, group, rect(40.0), 9.0, Color32::BLUE);
                finish(ui, group, Color32::RED);
            },
        );
        output.textures_delta.clear();
        let order = |color: Color32| {
            output.shapes.iter().position(
                |clipped| matches!(&clipped.shape, egui::Shape::Rect(shape) if shape.fill == color),
            )
        };
        assert!(order(Color32::BLUE).unwrap() < order(Color32::RED).unwrap());
    }
}
