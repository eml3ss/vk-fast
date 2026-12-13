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

/// The sense for a row `id` at `rect`; `drag` says whether it may move.
pub fn row_sense(ui: &egui::Ui, id: egui::Id, rect: egui::Rect, drag: bool) -> Sense {
    if !drag {
        return Sense::click();
    }
    if !cfg!(target_os = "ios") {
        let _ = (ui, id, rect);
        return Sense::click_and_drag();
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
            Sense::click_and_drag()
        }
        Some(time) => {
            ctx.request_repaint_after_secs((HOLD - time) as f32);
            Sense::click()
        }
        None => Sense::click(),
    }
}
