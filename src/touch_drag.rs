//! iOS: rows move only after the finger holds still on them. A row that
//! sensed drags at once took every swipe over it, so a list could not be
//! scrolled by its rows; here a row senses only taps until the finger has
//! rested on it for `HOLD`, then takes the drag from the scroll area
//! (`Context::set_dragged_id`) and moves as with a mouse. Elsewhere rows
//! sense drags as before.

use eframe::egui::{self, Sense};

/// How long the finger rests on a row before the row lifts.
#[cfg_attr(not(target_os = "ios"), allow(dead_code))]
const HOLD: f64 = 0.4;
/// Movement still counted as resting, as egui's click distance.
#[cfg_attr(not(target_os = "ios"), allow(dead_code))]
const STILL: f32 = 6.0;

/// Where the last row lifted by holding is kept.
#[cfg_attr(not(target_os = "ios"), allow(dead_code))]
const LIFTED: &str = "touch-drag-lifted";

/// Whether a row lifted by holding is being dragged now: swipes then move
/// it rather than scroll the list under it.
#[cfg_attr(not(target_os = "ios"), allow(dead_code))]
pub fn row_lifted(ctx: &egui::Context) -> bool {
    let lifted = ctx.data(|data| data.get_temp::<egui::Id>(egui::Id::new(LIFTED)));
    lifted.is_some_and(|id| ctx.is_being_dragged(id))
}

/// iOS: rows are not dragged at all for now (reordering, carrying a track to
/// a playlist or the queue): a hold before a swipe lifted them too easily.
/// They come back in an edit mode of their own.
const IOS_ROW_DRAGS: bool = false;

/// The sense for a row `id` at `rect`; `drag` says whether it may move.
pub fn row_sense(ui: &egui::Ui, id: egui::Id, rect: egui::Rect, drag: bool) -> Sense {
    if !drag {
        return Sense::click();
    }
    if !cfg!(target_os = "ios") {
        let _ = (ui, id, rect);
        return Sense::click_and_drag();
    }
    if !IOS_ROW_DRAGS {
        return Sense::click();
    }
    held_sense(ui, id, rect)
}

#[cfg_attr(not(target_os = "ios"), allow(dead_code))]
fn held_sense(ui: &egui::Ui, id: egui::Id, rect: egui::Rect) -> Sense {
    let ctx = ui.ctx();
    if ctx.is_being_dragged(id) {
        return Sense::click_and_drag();
    }
    let held = ui.input(|input| {
        let pointer = &input.pointer;
        let origin = pointer.press_origin()?;
        let still = pointer
            .total_drag_delta()
            .is_none_or(|delta| delta.length() <= STILL);
        (pointer.primary_down()
            && still
            && rect.contains(origin)
            && ui.clip_rect().contains(origin))
        .then(|| input.time - pointer.press_start_time().unwrap_or(input.time))
    });
    match held {
        Some(time) if time >= HOLD => {
            ctx.set_dragged_id(id);
            ctx.data_mut(|data| data.insert_temp(egui::Id::new(LIFTED), id));
            Sense::click_and_drag()
        }
        Some(time) => {
            ctx.request_repaint_after_secs((HOLD - time) as f32);
            Sense::click()
        }
        None => Sense::click(),
    }
}
