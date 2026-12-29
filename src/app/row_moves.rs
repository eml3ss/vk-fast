//! The rows of a list that was sorted or searched, on their way to their new
//! places. A row that stays in view slides there; one that leaves fades out,
//! drifting towards where it goes, and one that comes fades in from where it
//! was. Only what is in view moves, so a list of thousands costs the same.
//!
//! Only another sort or search starts a move: tracks that were just loaded,
//! added or removed stand in their places at once.
use super::track_sort::Sort;
use crate::model::Track;
use crate::ui::flow::Motion;
use eframe::egui::{self, Context, Rect, emath::GuiRounding};
use std::sync::Arc;

/// From one row to the next.
pub(super) const STRIDE: f32 = 58.0;
/// How far a row goes that comes into view or leaves it.
const DRIFT: f32 = 2.0 * STRIDE;
/// How much of the way a leaving row is still seen for, and how much of it is
/// over when the ones that come begin to show: their texts do not mix.
const GONE: f32 = 0.6;
const COMES: f32 = 0.3;

type Key = (i64, i64);

/// A row as it was drawn.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Row {
    pub key: Key,
    /// Its place in the whole list, whatever the order of the rows.
    pub source: usize,
    pub number: usize,
    /// Its top, on the screen.
    pub y: f32,
    pub shown: f32,
}

#[derive(Clone, Copy)]
struct From {
    row: Row,
    /// Drawn in this pass, in its new place.
    stays: bool,
    /// Where it goes if it does not stay.
    drift: Option<f32>,
}

/// How a row is drawn beside its place, and how strongly.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Place {
    pub by: f32,
    pub shown: f32,
}

impl Place {
    pub(super) const STANDS: Self = Self {
        by: 0.0,
        shown: 1.0,
    };
}

#[derive(Default)]
pub(super) struct RowMoves {
    list: String,
    sort: Sort,
    query: String,
    /// The rows' places in the list, as `None` if they stand like in it, now
    /// and before the change.
    order: Option<Arc<[usize]>>,
    before: Option<Arc<[usize]>>,
    /// From the old places (0) to the new ones (1), and which change it is.
    motion: Motion<u32>,
    changed: u64,
    /// The top of the first row in this pass.
    top: f32,
    pixels: f32,
    /// The places it set off from are counted from the first row's, and no
    /// longer on the screen: they scroll with the list. Not yet in the frame
    /// of the change, after which a shorter list may scroll back by itself.
    anchored: bool,
    from: Vec<From>,
    /// How far from their places the rows that come set off.
    came: Vec<(usize, f32)>,
    drawn: Vec<Row>,
    /// "Shuffle" over the rows, as it was drawn and as it leaves.
    line: Option<Rect>,
    line_from: Option<Rect>,
}

impl RowMoves {
    /// Before the rows of `list` are drawn, the first with its top at `top`.
    pub(super) fn begin(
        &mut self,
        ctx: &Context,
        list: &str,
        sort: Sort,
        query: &str,
        order: Option<&Arc<[usize]>>,
        top: f32,
    ) {
        let frame = ctx.cumulative_frame_nr();
        let mut turn = self.motion.goal;
        if self.list != list || !self.motion.on_screen(ctx) {
            *self = Self {
                list: list.to_owned(),
                sort,
                query: query.to_owned(),
                ..Self::default()
            };
            turn = 0;
        } else if self.sort != sort || self.query != query {
            self.sort = sort;
            query.clone_into(&mut self.query);
            self.before = self.order.take();
            self.from.clear();
            self.from.extend(self.drawn.iter().map(|row| From {
                row: *row,
                stays: false,
                drift: None,
            }));
            self.came.clear();
            self.line_from = self.line;
            self.changed = frame;
            self.anchored = false;
            self.motion.at = 0.0;
            turn = turn.wrapping_add(1);
        } else if !self.anchored && self.changed != frame {
            self.anchored = true;
            for from in &mut self.from {
                from.row.y -= top;
            }
            self.line_from = self
                .line_from
                .map(|line| line.translate(egui::vec2(0.0, -top)));
        }
        self.order = order.cloned();
        self.top = top;
        self.pixels = ctx.pixels_per_point();
        self.drawn.clear();
        self.line = None;
        self.motion.advance(ctx, turn, 1.0);
        if self.motion.moving() {
            for from in &mut self.from {
                from.stays = false;
            }
        } else {
            self.from.clear();
            self.line_from = None;
        }
    }

    /// Where the first row was when what is counted from it was measured.
    fn origin(&self) -> f32 {
        if self.anchored { self.top } else { 0.0 }
    }

    /// Whole pixels, so that a row's texts and cover move as one.
    fn step(&self, by: f32) -> f32 {
        if self.motion.at > 0.0 {
            by.round_to_pixels(self.pixels)
        } else {
            by
        }
    }

    /// Where the `rows` in view are drawn; `track` tells the place in the list
    /// and the key of a row's track. Asked before [`leaving`](Self::leaving).
    pub(super) fn places(
        &mut self,
        rows: std::ops::Range<usize>,
        track: impl Fn(usize) -> Option<(usize, Key)>,
    ) -> Vec<Place> {
        rows.map(|row| match track(row) {
            Some((source, key)) if self.motion.moving() => self.place(row, source, key),
            _ => Place::STANDS,
        })
        .collect()
    }

    fn place(&mut self, row: usize, source: usize, key: Key) -> Place {
        let at = self.motion.at;
        let stands = row as f32 * STRIDE;
        // The list may have grown at its start meanwhile.
        let from = self
            .from
            .iter()
            .position(|from| from.row.key == key && from.row.source == source)
            .or_else(|| {
                self.from
                    .iter()
                    .position(|from| from.row.key == key && !from.stays)
            });
        if let Some(index) = from {
            let origin = self.origin();
            let from = &mut self.from[index];
            from.stays = true;
            let row = from.row;
            return Place {
                by: self.step((origin + row.y - self.top - stands) * (1.0 - at)),
                shown: egui::lerp(row.shown..=1.0, at),
            };
        }
        let came = match self.came.iter().find(|came| came.0 == source) {
            Some(came) => came.1,
            None => {
                let came = slot(self.before.as_deref(), source).map_or(0.0, |slot| {
                    (slot as f32 * STRIDE - stands).clamp(-DRIFT, DRIFT)
                });
                self.came.push((source, came));
                came
            }
        };
        Place {
            by: self.step(came * (1.0 - at)),
            shown: ((at - COMES) / (1.0 - COMES)).clamp(0.0, 1.0),
        }
    }

    /// The rows of the list's `tracks` that have no place in view any more,
    /// where they are drawn now: under those that have.
    pub(super) fn leaving(&mut self, tracks: &[Track]) -> Vec<(Row, Track)> {
        let strength = 1.0 - self.motion.at / GONE;
        if !self.motion.moving() || strength <= 0.0 {
            return Vec::new();
        }
        let origin = self.origin();
        let mut leaving = Vec::new();
        for index in 0..self.from.len() {
            let From { row, stays, drift } = self.from[index];
            let track = tracks
                .get(row.source)
                .filter(|track| !stays && track.key() == row.key);
            let Some(track) = track else {
                continue;
            };
            let y = origin + row.y;
            let drift = drift.unwrap_or_else(|| {
                slot(self.order.as_deref(), row.source).map_or(0.0, |slot| {
                    (self.top + slot as f32 * STRIDE - y).clamp(-DRIFT, DRIFT)
                })
            });
            self.from[index].drift = Some(drift);
            let row = Row {
                y: y + self.step(drift * self.motion.at),
                shown: row.shown * strength,
                ..row
            };
            leaving.push((row, track.clone()));
        }
        leaving
    }

    /// A row was drawn: the next change moves it from there.
    pub(super) fn drawn(&mut self, row: Row) {
        self.drawn.push(row);
    }

    /// "Shuffle" was drawn over the rows.
    pub(super) fn line_drawn(&mut self, rect: Rect) {
        self.line = Some(rect);
    }

    /// "Shuffle" of a list that was just searched, and how strongly it shows.
    pub(super) fn leaving_line(&self) -> Option<(Rect, f32)> {
        let strength = 1.0 - self.motion.at / GONE;
        self.line_from
            .filter(|_| strength > 0.0)
            .map(|line| (line.translate(egui::vec2(0.0, self.origin())), strength))
    }
}

/// The row a track of the list stands in.
fn slot(order: Option<&[usize]>, source: usize) -> Option<usize> {
    match order {
        Some(order) => order.iter().position(|index| *index == source),
        None => Some(source),
    }
}

#[cfg(test)]
mod tests;
