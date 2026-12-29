//! A list that shows its first rows, opens to all of them and closes again:
//! its lower edge slides over rows that stand in their places, and what is
//! below the list goes with it.
use crate::ui::flow::Motion;
use eframe::egui::{self, Context, Id, Rect, emath::GuiRounding};

/// Whether the list `id` is open.
#[derive(Clone, Copy)]
pub struct Opening {
    pub id: Id,
    pub open: bool,
}

/// The lower edge of a list on its way.
#[derive(Clone, Copy, Debug)]
pub struct Edge {
    pub height: f32,
    bottom: f32,
    at: f32,
}

#[derive(Clone, Default)]
struct Way {
    /// From the first rows (0) to all of them (1).
    motion: Motion<bool>,
    /// How tall the list is closed, open, and at the open end of this way.
    short: f32,
    full: f32,
    whole: f32,
    height: f32,
}

impl Way {
    fn advance(&mut self, ctx: &Context, open: bool) {
        let at = self.motion.advance(ctx, open, f32::from(u8::from(open)));
        self.height = if !self.motion.moving() {
            if open { self.full } else { self.short }
        } else {
            let height = egui::lerp(self.short..=self.whole, at);
            if at > 0.0 && at < 1.0 {
                // What is below stands on whole pixels all the way.
                height.round_to_pixels(ctx.pixels_per_point())
            } else {
                height
            }
        };
    }
}

fn moving_id() -> Id {
    Id::new("lists-on-their-way")
}

impl Opening {
    fn way(self) -> Id {
        self.id.with("way")
    }

    /// Where the list that starts here ends while it opens or closes; `None`
    /// while it stands. It is `short` closed and `full` open.
    pub fn edge(self, ui: &egui::Ui, short: f32, full: f32) -> Option<Edge> {
        let ctx = ui.ctx();
        let top = ui.next_widget_position().y;
        let mut way = ctx
            .data_mut(|data| data.get_temp::<Way>(self.way()))
            .unwrap_or_default();
        way.short = short;
        way.full = full;
        if !way.motion.moving() {
            way.whole = if self.open {
                // What opens past the window is not seen: on the way to it a
                // long list would be open in the first few frames.
                full.min((ui.clip_rect().bottom() - top).max(short))
            } else {
                full
            };
        }
        way.advance(ctx, self.open);
        let edge = way.motion.moving().then_some(Edge {
            height: way.height,
            bottom: top + way.height,
            at: way.motion.at,
        });
        let frame = ctx.cumulative_frame_nr();
        ctx.data_mut(|data| {
            data.insert_temp(self.way(), way);
            if edge.is_some() {
                let moving = data.get_temp_mut_or_default::<(u64, Vec<Id>)>(moving_id());
                if moving.0 != frame {
                    *moving = (frame, Vec::new());
                }
                if !moving.1.contains(&self.way()) {
                    moving.1.push(self.way());
                }
            }
        });
        edge
    }
}

impl Edge {
    pub fn clip(self, clip: Rect) -> Rect {
        clip.with_max_y(clip.bottom().min(self.bottom))
    }

    /// How strongly a row or a card shows: as far as the edge is past it.
    pub fn shown(self, item: Rect) -> f32 {
        let open = (self.bottom - item.top()) / item.height().max(1.0);
        egui::lerp(open.clamp(0.0, 1.0)..=1.0, self.at)
    }
}

#[derive(Clone, Copy)]
struct Page {
    frame: u64,
    length: f32,
    view: f32,
    offset: f32,
}

/// Where a page scrolled to its end is scrolled to while a list on it closes.
/// egui itself would notice only in the next frame that the page got shorter:
/// what is at its end would hop up and come back. Asked before the page is
/// drawn, after [`page_drawn`] in the frame before.
pub fn page_offset(ctx: &Context, page: Id) -> Option<f32> {
    let frame = ctx.cumulative_frame_nr();
    let last = |drawn: u64| drawn == frame || drawn + 1 == frame;
    let page = ctx
        .data(|data| data.get_temp::<Page>(page))
        .filter(|page| last(page.frame))?;
    let moving = ctx
        .data(|data| data.get_temp::<(u64, Vec<Id>)>(moving_id()))
        .filter(|moving| last(moving.0))?;
    let longer: f32 = moving
        .1
        .iter()
        .filter_map(|id| ctx.data(|data| data.get_temp::<Way>(*id)))
        .map(|mut way| {
            let before = way.height;
            let open = way.motion.goal;
            way.advance(ctx, open);
            way.height - before
        })
        .sum();
    let end = (page.length + longer - page.view).max(0.0);
    (longer < 0.0 && page.offset > end).then_some(end)
}

pub fn page_drawn<R>(ctx: &Context, page: Id, output: &egui::scroll_area::ScrollAreaOutput<R>) {
    let drawn = Page {
        frame: ctx.cumulative_frame_nr(),
        length: output.content_size.y,
        view: output.inner_rect.height(),
        offset: output.state.offset.y,
    };
    ctx.data_mut(|data| data.insert_temp(page, drawn));
}
