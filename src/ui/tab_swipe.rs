//! Presentation-only horizontal transition between the tabs of a page: the
//! search result categories, a community's or user's music. The tabs' order
//! gives the direction: the old one leaves, the new one comes in beside it.
use eframe::egui::{self, Align, Layout};

#[derive(Clone, Default)]
pub struct Swipe {
    active: Option<Transition>,
}

#[derive(Clone, Copy)]
struct Transition {
    from: usize,
    to: usize,
    started: f64,
}

#[derive(Clone, Copy, Debug)]
pub struct Frame {
    pub outgoing: usize,
    pub incoming: usize,
    pub outgoing_x: f32,
    pub incoming_x: f32,
}

impl Swipe {
    pub fn start(&mut self, from: usize, to: usize, now: f64) {
        self.active = (from != to && now.is_finite()).then_some(Transition {
            from,
            to,
            started: now,
        });
    }

    pub fn clear(&mut self) {
        self.active = None;
    }

    /// A tab is still sliding in: its height is not the real one yet.
    pub fn active(&self) -> bool {
        self.active.is_some()
    }

    pub fn frame(&mut self, now: f64, width: f32) -> Option<Frame> {
        let active = self.active?;
        // A re-created window counts its time from zero again.
        let elapsed = now - active.started;
        if !width.is_finite() || width <= 0.0 || !(0.0..0.18).contains(&elapsed) {
            self.clear();
            return None;
        }
        let t = (elapsed / 0.18) as f32;
        let progress = 1.0 - (1.0 - t).powi(3);
        let direction = if active.to > active.from { 1.0 } else { -1.0 };
        Some(Frame {
            outgoing: active.from,
            incoming: active.to,
            outgoing_x: -direction * width * progress,
            incoming_x: direction * width * (1.0 - progress),
        })
    }
}

/// Draws the tab `current` in the rest of `ui` with `contents`, which gets the
/// tab's number, and during a transition the tab it replaces too. Both then
/// ignore the pointer, and nothing is returned.
pub fn show<R>(
    ui: &mut egui::Ui,
    swipe: &mut Swipe,
    id: &'static str,
    current: usize,
    mut contents: impl FnMut(&mut egui::Ui, usize) -> R,
) -> Option<R> {
    let available = ui.available_rect_before_wrap();
    let width = available.width().max(1.0);
    let bounds = egui::Rect::from_min_size(
        available.min,
        egui::vec2(width, available.height().max(1.0)),
    );
    let clip = ui.clip_rect().intersect(egui::Rect::from_min_max(
        egui::pos2(bounds.left(), ui.clip_rect().top()),
        egui::pos2(bounds.right(), ui.clip_rect().bottom()),
    ));
    let animation = swipe
        .frame(ui.input(|input| input.time), width)
        .filter(|frame| frame.incoming == current);
    if let Some(frame) = animation {
        let mut outgoing = ui.new_child(
            egui::UiBuilder::new()
                .id_salt((id, "outgoing", frame.outgoing))
                .max_rect(bounds.translate(egui::vec2(frame.outgoing_x, 0.0)))
                .layout(Layout::top_down(Align::Min)),
        );
        outgoing.set_clip_rect(clip);
        outgoing.disable();
        outgoing.set_opacity(1.0);
        contents(&mut outgoing, frame.outgoing);
    }
    let offset = animation.map_or(0.0, |frame| frame.incoming_x);
    let mut incoming = ui.new_child(
        egui::UiBuilder::new()
            .id_salt((id, current))
            .max_rect(bounds.translate(egui::vec2(offset, 0.0)))
            .layout(Layout::top_down(Align::Min)),
    );
    incoming.set_clip_rect(clip);
    if animation.is_some() {
        incoming.disable();
        incoming.set_opacity(1.0);
    }
    let result = contents(&mut incoming, current);
    let height = incoming.min_rect().height().max(0.0);
    ui.advance_cursor_after_rect(egui::Rect::from_min_size(
        bounds.min,
        egui::vec2(width, height),
    ));
    if animation.is_some() {
        ui.ctx().request_repaint();
        return None;
    }
    Some(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn categories_slide_in_opposite_directions_and_finish_without_a_timer() {
        let mut swipe = Swipe::default();
        swipe.start(0, 2, 10.0);
        let first = swipe.frame(10.0, 500.0).unwrap();
        assert_eq!((first.outgoing, first.incoming), (0, 2));
        assert_eq!((first.outgoing_x, first.incoming_x), (0.0, 500.0));
        let middle = swipe.frame(10.09, 500.0).unwrap();
        assert!(middle.outgoing_x < 0.0 && middle.incoming_x > 0.0);
        assert!((middle.incoming_x - middle.outgoing_x - 500.0).abs() < 0.01);
        assert!(swipe.frame(10.19, 500.0).is_none());
        swipe.start(3, 1, 11.0);
        let reverse = swipe.frame(11.09, 500.0).unwrap();
        assert!(reverse.outgoing_x > 0.0 && reverse.incoming_x < 0.0);
    }

    #[test]
    fn a_new_selection_retargets_and_invalid_geometry_or_queries_cancel() {
        let mut swipe = Swipe::default();
        swipe.start(0, 1, 0.0);
        swipe.start(1, 3, 0.05);
        let frame = swipe.frame(0.05, 300.0).unwrap();
        assert_eq!((frame.outgoing, frame.incoming), (1, 3));
        assert!(swipe.frame(0.06, f32::NAN).is_none());
        swipe.start(1, 1, 0.0);
        assert!(swipe.frame(0.0, 300.0).is_none());
        swipe.start(1, 2, 0.0);
        swipe.clear();
        assert!(swipe.frame(0.1, 300.0).is_none());
        // The window was re-created mid-way: its time started again.
        swipe.start(0, 1, 50.0);
        assert!(swipe.frame(0.1, 300.0).is_none() && !swipe.active());
    }
}
