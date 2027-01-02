//! Layouts that move instead of jumping. Beside the sliding right panel, or in
//! a window being resized, a page is laid out afresh for every width. Most of
//! it follows smoothly by itself, but some things change in steps: how many
//! cards stand in a row, whether a list has room for its Album column, how
//! large a header's cover is. Such a step is drawn as a move from the one
//! layout to the other.
//!
//! While the panel slides, both ends are known: the page without the panel and
//! the page beside it. Everything goes straight from its place in the one to
//! its place in the other, in step with the panel: a card that ends up larger
//! only grows on the way. A window can be dragged to any width, so there a step
//! starts when the width calls for it and takes its own time.
//!
//! Only a change of the room starts a move: more cards, another page or a
//! dragged column stand in their places at once.
use crate::ui::reveal::Opening;
use eframe::egui::{self, Context, Id, Rect, emath::easing};

/// How long a move takes, in seconds.
pub const SECONDS: f32 = 0.35;

/// A place on its way to the one its goal has. Sent elsewhere mid-way, it
/// heads there from where it is.
#[derive(Clone, Default)]
pub struct Motion<Goal> {
    pub goal: Goal,
    /// Where it set off from, while it moves.
    from: Option<f32>,
    progress: f32,
    tick: f64,
    pub at: f32,
    /// The frame it was last asked for in.
    frame: Option<u64>,
}

impl<Goal: PartialEq> Motion<Goal> {
    /// It was asked for in this frame or the one before.
    pub fn on_screen(&self, ctx: &Context) -> bool {
        let frame = ctx.cumulative_frame_nr();
        self.frame
            .is_some_and(|drawn| drawn == frame || drawn + 1 == frame)
    }

    pub fn moving(&self) -> bool {
        self.from.is_some()
    }

    /// Where it is this frame on its way to `goal`, which is at `target`.
    pub fn advance(&mut self, ctx: &Context, goal: Goal, target: f32) -> f32 {
        let now = ctx.input(|input| input.time);
        if !self.on_screen(ctx) {
            // Nothing was there to move: it stands in its place.
            self.from = None;
        } else if self.goal != goal {
            // The frame of the change does not move.
            self.from = Some(self.at);
            self.progress = 0.0;
        } else if self.from.is_some() {
            self.progress += (now - self.tick).max(0.0) as f32 / SECONDS;
        }
        self.goal = goal;
        self.tick = now;
        self.frame = Some(ctx.cumulative_frame_nr());
        self.at = match self.from {
            Some(from) if self.progress < 1.0 => {
                ctx.request_repaint();
                egui::lerp(from..=target, easing::cubic_out(self.progress))
            }
            _ => {
                self.from = None;
                target
            }
        };
        self.at
    }

    /// Straight to `goal`, without a move.
    fn stand(&mut self, ctx: &Context, goal: Goal, target: f32) -> f32 {
        self.frame = None;
        self.advance(ctx, goal, target)
    }
}

#[derive(Clone, Default)]
struct Step {
    motion: Motion<f32>,
    /// The width it was last chosen for.
    room: f32,
}

/// `value`, which was chosen for a `room` this wide, gliding to a new one when
/// the room changes. `id` names the choice.
pub fn settle_at(ctx: &Context, id: Id, room: f32, value: f32) -> f32 {
    let id = id.with("flow");
    let mut step = ctx
        .data_mut(|data| data.get_temp::<Step>(id))
        .unwrap_or_default();
    let at = if step.room == room && step.motion.goal != value {
        step.motion.stand(ctx, value, value)
    } else {
        step.motion.advance(ctx, value, value)
    };
    step.room = room;
    ctx.data_mut(|data| data.insert_temp(id, step));
    at
}

/// The page beside a panel on its way in or out.
#[derive(Clone, Copy)]
pub struct Slide {
    /// How much wider the page is without the panel than now.
    pub wider: f32,
    /// How much narrower it is beside all of it.
    pub narrower: f32,
    /// How much of the panel is there.
    pub share: f32,
}

/// The panel takes `taken` points from the page in this pass, of the `whole`
/// it takes when it stands. For the page, drawn after it.
pub fn page_slides(ctx: &Context, taken: f32, whole: f32) {
    page_between(ctx, whole, whole - taken, 0.0);
}

/// The page is `now` this wide in this pass, on its way between a `wide` and a
/// `narrow` one. For the page, drawn after it. With both panels on their way
/// it is between its widest without them and its narrowest beside them.
pub fn page_between(ctx: &Context, wide: f32, now: f32, narrow: f32) {
    let other = slide(ctx);
    let wider = (wide - now).max(0.0) + other.map_or(0.0, |other| other.wider);
    let narrower = (now - narrow).max(0.0) + other.map_or(0.0, |other| other.narrower);
    let slide = Slide {
        wider,
        narrower,
        share: (wider / (wider + narrower).max(1.0)).clamp(0.0, 1.0),
    };
    let pass = ctx.cumulative_pass_nr();
    ctx.data_mut(|data| data.insert_temp(Id::new("page-slide"), (pass, slide)));
}

pub fn slide(ctx: &Context) -> Option<Slide> {
    ctx.data(|data| data.get_temp::<(u64, Slide)>(Id::new("page-slide")))
        .filter(|(pass, _)| *pass == ctx.cumulative_pass_nr())
        .map(|(_, slide)| slide)
}

/// What `of` chooses for a `room` as wide as the page or less by something
/// that never changes, moving when it chooses differently. `id` names the
/// choice; one made from `Ui::unique_id` would change with the number of
/// widgets above.
pub fn by_width(ctx: &Context, id: Id, room: f32, of: impl Fn(f32) -> f32) -> f32 {
    match slide(ctx) {
        Some(slide) => egui::lerp(
            of(room + slide.wider)..=of(room - slide.narrower),
            slide.share,
        ),
        None => settle_at(ctx, id, room, of(room)),
    }
}

/// How many columns a grid has in a room of its width, or what it is between:
/// `share` of the way from the `one` layout to the `other`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Columns {
    one: (usize, f32),
    other: (usize, f32),
    share: f32,
}

/// The columns of a grid as wide as `ui`, `fit` saying how many there are in
/// a room.
pub fn columns(ui: &egui::Ui, key: &'static str, fit: impl Fn(f32) -> usize) -> Columns {
    let room = ui.available_width();
    if let Some(slide) = slide(ui.ctx()) {
        let end = |room: f32| (fit(room).max(1), room);
        return Columns {
            one: end(room + slide.wider),
            other: end(room - slide.narrower),
            share: slide.share,
        };
    }
    wrap(ui, key, fit(room))
}

/// The columns of a grid whose cards have one size, as many as fit. For one
/// that is not as wide as the page allows: how wide it ends up beside a
/// sliding panel is not known.
pub fn wrap(ui: &egui::Ui, key: &'static str, fitting: usize) -> Columns {
    let room = ui.available_width();
    let id = ui.id().with(key);
    Columns::between(settle_at(ui.ctx(), id, room, fitting as f32), room)
}

impl Columns {
    fn between(at: f32, room: f32) -> Self {
        let fewer = at.floor().max(1.0);
        let share = (at - fewer).clamp(0.0, 1.0);
        let more = fewer as usize + usize::from(share > 0.0);
        Self {
            one: (fewer as usize, room),
            other: (more, room),
            share,
        }
    }

    /// A plain list, not on its way from or to anything else.
    pub fn is_list(self) -> bool {
        self.one.0 == 1 && self.other.0 == 1
    }

    /// What `of` says of a number of columns in a room, or something between
    /// the two.
    pub fn value(self, of: impl Fn(usize, f32) -> f32) -> f32 {
        let one = of(self.one.0, self.one.1);
        if self.one == self.other {
            one
        } else {
            egui::lerp(one..=of(self.other.0, self.other.1), self.share)
        }
    }

    pub fn rect(self, of: impl Fn(usize, f32) -> Rect) -> Rect {
        let one = of(self.one.0, self.one.1);
        if self.one == self.other {
            one
        } else {
            one.lerp_towards(&of(self.other.0, self.other.1), self.share)
        }
    }

    /// How much of the item `index` shows in a grid that ends after `rows`.
    pub fn shown(self, index: usize, rows: Option<usize>) -> f32 {
        self.value(|columns, _| f32::from(u8::from(rows.is_none_or(|rows| index < rows * columns))))
    }

    /// The row and the column of an item. One past the last of `rows` stands
    /// further along it, out of sight: that is where it goes and comes from.
    pub fn spot(index: usize, columns: usize, rows: Option<usize>) -> (f32, f32) {
        let row = (index / columns).min(rows.map_or(usize::MAX, |rows| rows.max(1) - 1));
        (row as f32, (index - row * columns) as f32)
    }

    /// How tall `count` items are with rows `stride` apart and `gap` of that
    /// left out after the last one.
    pub fn height(
        self,
        count: usize,
        rows: Option<usize>,
        stride: impl Fn(usize, f32) -> f32,
        gap: f32,
    ) -> f32 {
        self.value(|columns, room| {
            let all = count.div_ceil(columns);
            let rows = rows.map_or(all, |rows| rows.min(all));
            rows as f32 * stride(columns, room) - gap
        })
    }
}

/// `count` cards in rows, each drawn by `item` in a child of its own. `cell`
/// gives a card's size for a number of columns in a room, and `gap` what is
/// between them. Cards out of sight only keep their place.
pub fn grid(
    ui: &mut egui::Ui,
    columns: Columns,
    count: usize,
    cell: impl Fn(usize, f32) -> egui::Vec2,
    gap: egui::Vec2,
    item: impl FnMut(&mut egui::Ui, usize),
) {
    opening_grid(ui, columns, count, None, cell, gap, item);
}

/// A [`grid`] that has only so many first cards until its `opening` opens.
pub fn opening_grid(
    ui: &mut egui::Ui,
    columns: Columns,
    count: usize,
    opening: Option<(Opening, usize)>,
    cell: impl Fn(usize, f32) -> egui::Vec2,
    gap: egui::Vec2,
    mut item: impl FnMut(&mut egui::Ui, usize),
) {
    if count == 0 {
        return;
    }
    let tall = |count| {
        let stride = |columns, room| cell(columns, room).y + gap.y;
        columns.height(count, None, stride, gap.y)
    };
    let edge =
        opening.and_then(|(opening, first)| opening.edge(ui, tall(first.min(count)), tall(count)));
    let count = match opening {
        Some((opening, first)) if edge.is_none() && !opening.open => first.min(count),
        _ => count,
    };
    let height = edge.map_or_else(|| tall(count), |edge| edge.height);
    let (area, _) = ui.allocate_exact_size(
        egui::vec2(ui.available_width(), height),
        egui::Sense::hover(),
    );
    // Pictures load a little before they come into view.
    let near = ui.clip_rect().expand2(egui::vec2(0.0, 64.0));
    let near = edge.map_or(near, |edge| edge.clip(near));
    for index in 0..count {
        let rect = columns.rect(|columns, room| {
            let size = cell(columns, room);
            let (row, column) = Columns::spot(index, columns, None);
            let place = area.min + egui::vec2(column, row) * (size + gap);
            Rect::from_min_size(place, size)
        });
        if !near.intersects(rect) {
            // The cards after it keep their ids.
            ui.skip_ahead_auto_ids(1);
            continue;
        }
        let mut card = ui.new_child(
            egui::UiBuilder::new()
                .id_salt(("flow-cell", index))
                .max_rect(rect)
                .layout(egui::Layout::top_down(egui::Align::Min)),
        );
        if let Some(edge) = edge {
            card.set_clip_rect(edge.clip(ui.clip_rect()));
            card.multiply_opacity(edge.shown(rect));
        }
        item(&mut card, index);
    }
}

/// The letters of a text on their way to the rows a new width gives them, and
/// its height with them. Wrapped anew mid-way, they head there from where they
/// are.
pub struct Rewrap {
    /// How far each of them was from its new place, and the height from the
    /// new one.
    from: Vec<egui::Vec2>,
    taller: f32,
    since: f64,
}

impl Rewrap {
    /// From the places and the height a text `had` to those it `has` now.
    /// `earlier` is the move it was still on.
    pub fn new(
        had: (&[egui::Pos2], f32),
        has: (&[egui::Pos2], f32),
        earlier: Option<&Self>,
        now: f64,
    ) -> Self {
        let shift = |index| earlier.map_or(egui::Vec2::ZERO, |earlier| earlier.shift(index, now));
        let taller = earlier.map_or(0.0, |earlier| earlier.taller(now));
        Self {
            from: had
                .0
                .iter()
                .zip(has.0)
                .enumerate()
                .map(|(index, (had, has))| *had + shift(index) - *has)
                .collect(),
            taller: had.1 + taller - has.1,
            since: now,
        }
    }

    /// How much of the way is left, from 1 to 0.
    fn left(&self, now: f64) -> f32 {
        let gone = (now - self.since).max(0.0) as f32 / SECONDS;
        1.0 - easing::cubic_out(gone.min(1.0))
    }

    pub fn moving(&self, now: f64) -> bool {
        now - self.since < f64::from(SECONDS)
    }

    /// How far the letter is from its place.
    pub fn shift(&self, letter: usize, now: f64) -> egui::Vec2 {
        self.from
            .get(letter)
            .map_or(egui::Vec2::ZERO, |from| *from * self.left(now))
    }

    /// How much taller than in the end the text is.
    pub fn taller(&self, now: f64) -> f32 {
        self.taller * self.left(now)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(ctx: &Context, time: f64, room: f32, value: f32) -> f32 {
        let mut at = f32::NAN;
        let mut output = ctx.run_ui(
            egui::RawInput {
                time: Some(time),
                ..Default::default()
            },
            |ui| at = settle_at(ui.ctx(), Id::new("choice"), room, value),
        );
        output.textures_delta.clear();
        at
    }

    #[test]
    fn only_a_change_of_the_room_starts_a_move() {
        let ctx = Context::default();
        assert_eq!(at(&ctx, 1.0, 500.0, 4.0), 4.0);
        // More cards in the same room, or a dragged column.
        assert_eq!(at(&ctx, 1.1, 500.0, 2.0), 2.0);
        // A wider page: from where it was, on to the new place.
        assert_eq!(at(&ctx, 1.2, 600.0, 3.0), 2.0);
        let up = at(&ctx, 1.25, 610.0, 3.0);
        assert!(up > 2.0 && up < 3.0, "{up}");
        // Narrower again mid-way: back from the same place.
        assert_eq!(at(&ctx, 1.25, 500.0, 2.0), up);
        let back = at(&ctx, 1.3, 490.0, 2.0);
        assert!(back > 2.0 && back < up, "{back}");
        assert_eq!(at(&ctx, 2.0, 490.0, 2.0), 2.0);
        // Not drawn for a frame: the page it comes back on is laid out.
        let mut output = ctx.run_ui(egui::RawInput::default(), |_| {});
        output.textures_delta.clear();
        assert_eq!(at(&ctx, 2.1, 900.0, 5.0), 5.0);
    }

    #[test]
    fn a_grid_between_two_layouts_is_between_their_places() {
        let at = |at| Columns::between(at, 600.0);
        let rest = at(3.0);
        assert_eq!((rest.one, rest.share), (rest.other, 0.0));
        let moving = at(2.25);
        assert_eq!((moving.one.0, moving.other.0, moving.share), (2, 3, 0.25));
        // The third card: first in the second row of two, last in a row of
        // three.
        assert_eq!(Columns::spot(2, 2, None), (1.0, 0.0));
        assert_eq!(Columns::spot(2, 3, None), (0.0, 2.0));
        // Past the only row it stands further along it, fading.
        assert_eq!(Columns::spot(2, 2, Some(1)), (0.0, 2.0));
        assert_eq!(moving.shown(1, Some(1)), 1.0);
        assert_eq!(moving.shown(2, Some(1)), 0.25);
        assert_eq!(moving.shown(3, Some(1)), 0.0);
        assert_eq!(moving.shown(3, None), 1.0);
        // Five cards: three rows of two, two of three.
        let height = |columns: Columns, rows| columns.height(5, rows, |_, _| 50.0, 10.0);
        assert_eq!(height(at(2.0), None), 140.0);
        assert_eq!(height(rest, None), 90.0);
        assert_eq!(height(moving, None), 127.5);
        assert_eq!(height(moving, Some(1)), 40.0);
    }

    #[test]
    fn beside_a_sliding_panel_a_card_only_grows_or_only_shrinks() {
        let width =
            |columns: usize, room: f32| (room - 14.0 * (columns - 1) as f32) / columns as f32;
        let fit = |room: f32| ((room + 14.0) / 174.0) as usize;
        // From seven cards in a row to five larger ones.
        let (page, whole) = (1230.0, 330.0);
        assert_eq!((fit(page), fit(page - whole)), (7, 5));
        let ctx = Context::default();
        let mut before = width(7, page);
        for step in 0..=20 {
            let taken = whole * step as f32 / 20.0;
            let mut at = f32::NAN;
            let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
                page_slides(ui.ctx(), taken, whole);
                ui.set_width(page - taken);
                let live = ui.available_width();
                assert!((live - (page - taken)).abs() < 0.01);
                at = columns(ui, "cards", fit).value(width);
            });
            output.textures_delta.clear();
            assert!(at >= before - 0.01, "{taken}: {at} after {before}");
            before = at;
        }
        assert!((before - width(5, page - whole)).abs() < 0.01);
        // The panel stands: the page is told nothing any more.
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            assert!(slide(ui.ctx()).is_none());
        });
        output.textures_delta.clear();
    }

    #[test]
    fn letters_sent_to_another_row_mid_way_go_there_from_where_they_are() {
        let place = |x: f32, y: f32| [egui::pos2(x, y)];
        let (one, two, three) = (place(90.0, 10.0), place(0.0, 30.0), place(40.0, 30.0));
        let first = Rewrap::new((&one, 20.0), (&two, 40.0), None, 1.0);
        let at = |rewrap: &Rewrap, place: [egui::Pos2; 1], now| place[0] + rewrap.shift(0, now);
        assert_eq!(at(&first, two, 1.0), one[0]);
        assert_eq!(40.0 + first.taller(1.0), 20.0);
        let second = Rewrap::new((&two, 40.0), (&three, 40.0), Some(&first), 1.1);
        assert!((at(&first, two, 1.1) - at(&second, three, 1.1)).length() < 0.001);
        assert!((first.taller(1.1) - second.taller(1.1)).abs() < 0.001);
        assert!(second.moving(1.4) && !second.moving(1.5));
        assert_eq!(at(&second, three, 1.5), three[0]);
        assert_eq!(second.taller(1.5), 0.0);
    }
}
