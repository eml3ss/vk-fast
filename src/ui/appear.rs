//! What a page was waiting for comes up instead of popping in: tracks,
//! playlists and other cards in place of "Loading…". What is there already
//! when the page opens stands at once.
use std::{fmt::Debug, hash::Hash};

use eframe::egui::{self, emath::easing};

/// How long it takes, in seconds.
const DURATION: f64 = 0.22;

#[derive(Clone, Copy)]
struct State {
    waiting: bool,
    since: Option<f64>,
    frame: u64,
}

/// How visible the contents are: called in every frame, also while they are
/// not `ready`. `salt` tells them apart within `ui`.
pub fn share(ui: &egui::Ui, salt: impl Hash + Debug, ready: bool) -> f32 {
    let id = ui.id().with(("appear", salt));
    let now = ui.input(|input| input.time);
    let frame = ui.ctx().cumulative_frame_nr();
    let before = ui
        .data(|data| data.get_temp::<State>(id))
        // Not drawn in the last frame: the page is opened anew.
        .filter(|state| frame <= state.frame + 1);
    let since = match before {
        _ if !ready => None,
        Some(state) if state.waiting => Some(now),
        // A window made anew counts its time from zero again.
        Some(state) => state
            .since
            .filter(|since| (0.0..DURATION).contains(&(now - since))),
        None => None,
    };
    let state = State {
        waiting: !ready,
        since,
        frame,
    };
    ui.data_mut(|data| data.insert_temp(id, state));
    let Some(since) = since else { return 1.0 };
    ui.ctx().request_repaint();
    easing::cubic_out(((now - since) / DURATION) as f32)
}

/// Draws the rest of `ui` as visible as its contents are.
pub fn contents(ui: &mut egui::Ui, salt: impl Hash + Debug, ready: bool) {
    let share = share(ui, salt, ready);
    if share < 1.0 {
        ui.multiply_opacity(share);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_what_was_waited_for_comes_up() {
        let ctx = egui::Context::default();
        let mut tick = 0;
        let mut frame = |ready: Option<bool>| {
            tick += 1;
            let mut shown = 1.0;
            let mut output = ctx.run_ui(
                egui::RawInput {
                    time: Some(f64::from(tick) / 60.0),
                    ..Default::default()
                },
                |ui| {
                    if let Some(ready) = ready {
                        shown = share(ui, "test", ready);
                    }
                },
            );
            output.textures_delta.clear();
            shown
        };
        assert_eq!(frame(Some(true)), 1.0, "there from the first frame");
        frame(Some(false));
        let mut last = frame(Some(true));
        assert_eq!(last, 0.0);
        for _ in 0..13 {
            let shown = frame(Some(true));
            assert!(shown > last);
            last = shown;
        }
        assert_eq!(frame(Some(true)), 1.0);
        assert_eq!(frame(Some(true)), 1.0, "once");
        // Loaded while another page was open.
        frame(Some(false));
        frame(None);
        frame(None);
        assert_eq!(frame(Some(true)), 1.0);
    }
}
