//! The slide between the tabs of a page: the search result categories, a
//! community's or user's music. The tabs lie side by side on a strip, in their
//! order, and the page moves along it: the old tab leaves as the new one comes
//! in beside it. A spring moves it, so it neither starts nor stops with a jerk,
//! and another tab clicked on the way only turns it where it is.
use eframe::egui::{self, Align, Layout};

/// How hard the spring pulls: half of the way takes a tenth of a second, and
/// after a quarter of one there is hardly anything left to go.
const PULL: f32 = 17.0;
/// Between two tabs on the strip, in points.
const GAP: f32 = 40.0;
/// A frame that took longer (the new tab's first one) moves no further than
/// this one, in seconds.
const LONGEST: f32 = 0.05;

#[derive(Clone, Default)]
pub struct Swipe {
    /// The tabs on the strip and their places on it. Empty at rest.
    strip: Vec<(usize, i32)>,
    /// Where the page is on it, how fast it goes and where to.
    at: f32,
    speed: f32,
    goal: i32,
    tick: f64,
}

/// A tab and how far aside it is.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Layer {
    pub tab: usize,
    pub x: f32,
}

impl Swipe {
    pub fn start(&mut self, from: usize, to: usize, now: f64) {
        if from == to || !now.is_finite() {
            self.clear();
            return;
        }
        if self.strip.is_empty() {
            self.strip.push((from, 0));
            (self.at, self.speed, self.goal, self.tick) = (0.0, 0.0, 0, now);
        }
        if let Some((_, place)) = self.strip.iter().find(|(tab, _)| *tab == to) {
            // Back to one that is still in sight.
            self.goal = *place;
            return;
        }
        let side = if to > from { 1 } else { -1 };
        // Past those still in sight: none of them is thrown out of its place.
        self.goal += side;
        while self.strip.iter().any(|(_, place)| *place == self.goal) {
            self.goal += side;
        }
        self.strip.push((to, self.goal));
    }

    pub fn clear(&mut self) {
        self.strip.clear();
    }

    pub fn active(&self) -> bool {
        !self.strip.is_empty()
    }

    /// How much of the open tab is there, for what is drawn outside of it.
    pub fn share(&self) -> f32 {
        if self.active() {
            (1.0 - (self.at - self.goal as f32).abs()).max(0.0)
        } else {
            1.0
        }
    }

    /// The tabs in sight of a page this wide, the open one last. None at rest.
    pub fn frame(&mut self, now: f64, width: f32) -> Vec<Layer> {
        let step = (now - self.tick) as f32;
        // A re-created window counts its time from zero again.
        if !self.active() || !(0.0..1.0).contains(&step) || !(width.is_finite() && width > 0.0) {
            self.clear();
            return Vec::new();
        }
        self.tick = now;
        // A critically damped spring, exact for a step of any length.
        let step = step.min(LONGEST);
        let goal = self.goal as f32;
        let left = self.at - goal;
        let push = self.speed + PULL * left;
        let fade = (-PULL * step).exp();
        self.at = goal + (left + push * step) * fade;
        self.speed = (self.speed - PULL * push * step) * fade;
        let stride = width + GAP;
        if (self.at - goal).abs() * stride < 0.3 && self.speed.abs() * stride < 10.0 {
            self.clear();
            return Vec::new();
        }
        let (at, open) = (self.at, self.goal);
        self.strip
            .retain(|(_, place)| *place == open || (*place as f32 - at).abs() < 1.0);
        self.strip.sort_by_key(|(_, place)| *place == open);
        self.strip
            .iter()
            .map(|(tab, place)| Layer {
                tab: *tab,
                x: (*place as f32 - at) * stride,
            })
            .collect()
    }
}

/// Draws the tab `current` in the rest of `ui` with `contents`, which gets the
/// tab's number, and those beside it while the page slides. Only the open one
/// takes the pointer, from the first frame on.
pub fn show<R>(
    ui: &mut egui::Ui,
    swipe: &mut Swipe,
    id: &'static str,
    current: usize,
    mut contents: impl FnMut(&mut egui::Ui, usize) -> R,
) -> R {
    let available = ui.available_rect_before_wrap();
    let bounds = egui::Rect::from_min_size(available.min, available.size().max(egui::Vec2::ONE));
    let opacity = ui.opacity();
    // As far as the page goes: nothing is cut off before its edges.
    let width = bounds.width().max(ui.clip_rect().width());
    let mut layers = swipe.frame(ui.input(|input| input.time), width);
    let moving = layers.last().is_some_and(|open| open.tab == current);
    if !moving {
        layers = vec![Layer {
            tab: current,
            x: 0.0,
        }];
    }
    let mut draw = |layer: Layer, open: bool| {
        // The same id going and coming: covers and rows keep their state.
        let tab = egui::UiBuilder::new()
            .id(ui.id().with((id, layer.tab)))
            .max_rect(bounds.translate(egui::vec2(layer.x, 0.0)))
            .layout(Layout::top_down(Align::Min));
        let mut tab = ui.new_child(tab);
        if !open {
            tab.disable();
            // Without the paleness of what is disabled.
            tab.set_opacity(opacity);
        }
        let result = contents(&mut tab, layer.tab);
        (result, tab.min_rect().height().max(0.0))
    };
    let open = layers.pop().expect("the open tab");
    for layer in layers {
        draw(layer, false);
    }
    let (result, height) = draw(open, true);
    ui.advance_cursor_after_rect(egui::Rect::from_min_size(
        bounds.min,
        egui::vec2(bounds.width(), height),
    ));
    if moving {
        ui.ctx().request_repaint();
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    const WIDTH: f32 = 960.0;
    const STRIDE: f32 = WIDTH + GAP;

    fn of(layers: &[Layer], tab: usize) -> Option<f32> {
        layers
            .iter()
            .find(|layer| layer.tab == tab)
            .map(|layer| layer.x)
    }

    #[test]
    fn both_tabs_slide_side_by_side_and_neither_start_nor_stop_with_a_jerk() {
        for (from, to, side) in [(0, 2, 1.0), (3, 1, -1.0)] {
            let mut swipe = Swipe::default();
            swipe.start(from, to, 10.0);
            let first = swipe.frame(10.0, WIDTH);
            assert_eq!(of(&first, from), Some(0.0));
            assert_eq!(first.last().map(|open| open.tab), Some(to));
            let mut last = side * STRIDE;
            let mut steps = Vec::new();
            for frame in 1.. {
                assert!(frame < 120, "it comes to rest");
                let layers = swipe.frame(10.0 + f64::from(frame) / 120.0, WIDTH);
                let Some(new) = of(&layers, to) else { break };
                if let Some(old) = of(&layers, from) {
                    assert!((new - old - side * STRIDE).abs() < 0.01, "side by side");
                }
                steps.push((last - new) * side);
                last = new;
            }
            assert!(!swipe.active() && last.abs() < 1.0);
            let fastest = steps.iter().copied().fold(0.0, f32::max);
            assert!(steps.iter().all(|step| *step >= 0.0), "only forwards");
            assert!(steps[0] < fastest * 0.3 && *steps.last().unwrap() < 0.3);
        }
    }

    #[test]
    fn another_tab_on_the_way_turns_it_without_a_jump() {
        // Back, on to a third one, and to one between the two in sight.
        for (first, second) in [((0, 1), 0), ((0, 1), 3), ((0, 3), 1)] {
            let mut swipe = Swipe::default();
            swipe.start(first.0, first.1, 0.0);
            let mut now = 0.0;
            let mut layers = Vec::new();
            for _ in 0..12 {
                now += 1.0 / 120.0;
                layers = swipe.frame(now, WIDTH);
            }
            assert_eq!(layers.len(), 2);
            swipe.start(first.1, second, now);
            let turned = swipe.frame(now, WIDTH);
            for layer in &layers {
                let x = of(&turned, layer.tab).unwrap();
                assert!((x - layer.x).abs() < 0.01, "in its place");
            }
            assert_eq!(turned.last().map(|open| open.tab), Some(second));
            for _ in 0..240 {
                now += 1.0 / 120.0;
                let next = swipe.frame(now, WIDTH);
                for layer in &next {
                    let before = of(&layers, layer.tab);
                    assert!(before.is_none_or(|x| (layer.x - x).abs() < STRIDE * 0.12));
                }
                layers = next;
            }
            assert!(!swipe.active());
        }
    }

    #[test]
    fn the_same_tab_or_a_window_made_anew_ends_it() {
        let mut swipe = Swipe::default();
        swipe.start(1, 1, 0.0);
        assert!(!swipe.active() && swipe.share() == 1.0);
        swipe.start(0, 1, 50.0);
        assert!(swipe.active() && swipe.share() == 0.0);
        assert!(swipe.frame(50.0, f32::NAN).is_empty() && !swipe.active());
        // Its time started again.
        swipe.start(0, 1, 50.0);
        assert!(swipe.frame(0.1, WIDTH).is_empty() && !swipe.active());
    }
}
