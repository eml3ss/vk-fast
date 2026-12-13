//! iOS: the app's vertical lists (`theme::scroll_*`) scroll the way iOS
//! lists do, with UIKit's own numbers (as Flutter's iOS scrolling): the list
//! follows the finger once it has moved `SLOP` mostly up or down, past an end
//! it stretches like a rubber band, released it glides on and slows down as
//! `UIScrollView` does, and past an end a spring brings it back. A tap on a
//! gliding list only stops it. The touches are read before egui sees them
//! (`input`, from `raw_input_hook`), and the scroll is written into each
//! list's `ScrollArea` state before it is drawn; egui's own drag and bars are
//! off there (`theme`). The indicator is the system's (`sync`,
//! `eframe::scroll_indicators`).
//!
//! A real `UIScrollView` scrolling the lists is not used: while one tracks a
//! finger, UIKit runs the main run loop in a mode in which winit handles no
//! events and draws no frames, so the lists froze and jumped.

use std::cell::RefCell;

use eframe::egui;

use crate::scroll_physics::{Moving, SPEED_WINDOW, finger_speed, glide, stretch, unstretch};

/// How far the finger moves before the list follows it, as UIKit's pan.
const SLOP: f32 = 10.0;
/// A list moving faster than this when touched only stops.
const CATCH: f32 = 50.0;
/// The fastest glide, in points per second.
const MAX_SPEED: f32 = 8000.0;

/// A list as drawn in the last frame.
#[derive(Clone, Copy)]
struct List {
    id: egui::Id,
    layer: egui::LayerId,
    visible: egui::Rect,
    /// How far it scrolls.
    max: f32,
}

#[cfg_attr(not(target_os = "ios"), allow(dead_code))]
struct Noted {
    list: List,
    inner: egui::Rect,
    content: egui::Vec2,
    offset: f32,
}

/// A list moved by the finger or still moving.
struct Motion {
    id: egui::Id,
    at: Moving,
}

enum Touch {
    Up,
    /// Pressed, not yet moved far enough to scroll. `egui` says whether egui
    /// saw the press (a press that stopped a glide is kept from it).
    Down {
        list: Option<egui::Id>,
        origin: egui::Pos2,
        egui: bool,
    },
    /// The finger went sideways first: it is egui's (carousels).
    Sideways {
        egui: bool,
    },
    /// The finger drags `list`: `anchor` is where it started scrolling and
    /// `pulled` the scroll then, before the rubber band.
    Drag {
        list: egui::Id,
        anchor: f32,
        pulled: f32,
        y: f32,
        samples: Vec<(f64, f32)>,
    },
}

struct Scroll {
    lists: Vec<List>,
    motions: Vec<Motion>,
    touch: Touch,
    time: Option<f64>,
    /// The page's lists are under the full player.
    page_covered: bool,
    /// The app is dragging a row (lifted by holding) or carrying a track.
    gestures: bool,
    /// TEMPORARY: what the on-screen debug readout shows.
    debug: Debug,
}

/// TEMPORARY: counts for the on-screen readout of a device build.
#[derive(Default, Clone, Copy)]
struct Debug {
    presses: u32,
    moves: u32,
    releases: u32,
    touches: u32,
    drags: u32,
    applied: u32,
    pressed_list: Option<(f32, f32)>,
}

thread_local! {
    static NOTED: RefCell<Vec<Noted>> = const { RefCell::new(Vec::new()) };
    static SCROLL: RefCell<Scroll> = const {
        RefCell::new(Scroll {
            lists: Vec::new(),
            motions: Vec::new(),
            touch: Touch::Up,
            time: None,
            page_covered: false,
            gestures: true,
            debug: Debug {
                presses: 0,
                moves: 0,
                releases: 0,
                touches: 0,
                drags: 0,
                applied: 0,
                pressed_list: None,
            },
        })
    };
}

/// Notes a list drawn this frame.
pub fn note<R>(ui: &egui::Ui, output: &egui::scroll_area::ScrollAreaOutput<R>) {
    let visible = output.inner_rect.intersect(ui.clip_rect());
    if visible.width() < 1.0 || visible.height() < 1.0 {
        return;
    }
    NOTED.with_borrow_mut(|noted| {
        noted.push(Noted {
            list: List {
                id: output.id,
                layer: ui.layer_id(),
                visible,
                max: (output.content_size.y - output.inner_rect.height()).max(0.0),
            },
            inner: output.inner_rect,
            content: output.content_size,
            offset: output.state.offset.y,
        });
    });
}

/// Reads this frame's touches before egui does: scrolls the list under the
/// finger, glides the lists let go and writes their scroll for this frame.
/// The touch that drags a list is taken from egui once it starts scrolling
/// (a release there, so nothing stays pressed), and a tap that stops a
/// gliding list never reaches it.
pub fn input(ctx: &egui::Context, raw: &mut egui::RawInput) {
    SCROLL.with_borrow_mut(|scroll| {
        let now = raw.time.or(scroll.time).unwrap_or(0.0);
        let dt = scroll.time.map_or(0.0, |then| (now - then).clamp(0.0, 0.1)) as f32;
        scroll.time = Some(now);
        scroll.follow_app(ctx);
        let dragged = match scroll.touch {
            Touch::Drag { list, .. } => Some(list),
            _ => None,
        };
        let lists = scroll.lists.clone();
        for motion in &mut scroll.motions {
            if Some(motion.id) != dragged
                && let Some(list) = lists.iter().find(|list| list.id == motion.id)
            {
                glide(&mut motion.at, list.max, dt);
            }
        }
        let events = std::mem::take(&mut raw.events);
        for event in &events {
            match event {
                egui::Event::PointerButton {
                    pressed: true, pos, ..
                } => {
                    scroll.debug.presses += 1;
                    scroll.debug.pressed_list = scroll
                        .list_at(*pos)
                        .map(|list| (list.max, list.visible.height()));
                }
                egui::Event::PointerButton { pressed: false, .. } => scroll.debug.releases += 1,
                egui::Event::PointerMoved(_) => scroll.debug.moves += 1,
                egui::Event::Touch { .. } => scroll.debug.touches += 1,
                _ => {}
            }
        }
        for event in events {
            if let Some(event) = scroll.touch_event(ctx, event, now, &mut raw.events) {
                raw.events.push(event);
            }
        }
        if let Touch::Drag { samples, y, .. } = &mut scroll.touch {
            samples.push((now, *y));
            samples.retain(|(time, _)| now - time <= SPEED_WINDOW * 2.0);
        }
        scroll.apply(ctx);
    });
}

impl Scroll {
    /// Adopts a scroll the app set itself (to a row, after its contents
    /// shrank) for a list that is not being dragged.
    fn follow_app(&mut self, ctx: &egui::Context) {
        let dragged = match self.touch {
            Touch::Drag { list, .. } => Some(list),
            _ => None,
        };
        let lists = &self.lists;
        self.motions.retain_mut(|motion| {
            let Some(list) = lists.iter().find(|list| list.id == motion.id) else {
                return false;
            };
            let Some(state) = egui::scroll_area::State::load(ctx, motion.id) else {
                return false;
            };
            if Some(motion.id) == dragged {
                return true;
            }
            // egui keeps the scroll within the ends; anything else is the
            // app's own.
            let drawn = motion.at.offset.clamp(0.0, list.max);
            (state.offset.y - drawn).abs() <= 0.5
        });
    }

    /// The list under `pos`: one in an area over the page before the page's
    /// own, then the smallest (a list inside another). A list whose contents
    /// fit does not bounce, as in UIKit, and so is never one (nor is a
    /// carousel, which scrolls only sideways).
    fn list_at(&self, pos: egui::Pos2) -> Option<List> {
        let page = egui::LayerId::background();
        self.lists
            .iter()
            .filter(|list| list.max > 0.0 && list.visible.contains(pos))
            .filter(|list| !(self.page_covered && list.layer == page))
            .min_by(|a, b| {
                let over = |list: &List| list.layer == page;
                let area = |list: &List| list.visible.area();
                over(a).cmp(&over(b)).then(area(a).total_cmp(&area(b)))
            })
            .copied()
    }

    fn motion(&mut self, ctx: &egui::Context, id: egui::Id) -> Option<&mut Motion> {
        if let Some(index) = self.motions.iter().position(|motion| motion.id == id) {
            return self.motions.get_mut(index);
        }
        let state = egui::scroll_area::State::load(ctx, id)?;
        self.motions.push(Motion {
            id,
            at: Moving {
                offset: state.offset.y,
                speed: 0.0,
            },
        });
        self.motions.last_mut()
    }

    /// Handles one input event; returns it if egui should still see it
    /// (events egui gets in its place go to `out`).
    fn touch_event(
        &mut self,
        ctx: &egui::Context,
        event: egui::Event,
        now: f64,
        out: &mut Vec<egui::Event>,
    ) -> Option<egui::Event> {
        match event {
            egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed: true,
                ..
            } => {
                let list = self.list_at(pos);
                let mut caught = false;
                if let Some(list) = list
                    && let Some(motion) = self.motion(ctx, list.id)
                {
                    let past = motion.at.offset < 0.0 || motion.at.offset > list.max;
                    caught = motion.at.speed.abs() > CATCH || past;
                    motion.at.speed = 0.0;
                }
                self.touch = Touch::Down {
                    list: list.map(|list| list.id),
                    origin: pos,
                    egui: !caught,
                };
                (!caught).then_some(event)
            }
            egui::Event::PointerMoved(pos) => self.moved(ctx, pos, now, event, out),
            egui::Event::PointerButton {
                button: egui::PointerButton::Primary,
                pressed: false,
                ..
            }
            | egui::Event::PointerGone => {
                let seen = match std::mem::replace(&mut self.touch, Touch::Up) {
                    Touch::Up => true,
                    Touch::Down { egui, .. } | Touch::Sideways { egui } => egui,
                    Touch::Drag {
                        list, samples, y, ..
                    } => {
                        let speed = finger_speed(&samples, now, y);
                        if let Some(motion) = self.motion(ctx, list) {
                            motion.at.speed = (-speed).clamp(-MAX_SPEED, MAX_SPEED);
                        }
                        false
                    }
                };
                (seen || matches!(event, egui::Event::PointerGone)).then_some(event)
            }
            other => Some(other),
        }
    }

    fn moved(
        &mut self,
        ctx: &egui::Context,
        pos: egui::Pos2,
        now: f64,
        event: egui::Event,
        out: &mut Vec<egui::Event>,
    ) -> Option<egui::Event> {
        match self.touch {
            Touch::Down { list, origin, egui } => {
                let moved = pos - origin;
                if moved.length() <= SLOP {
                    return egui.then_some(event);
                }
                let Some(id) = list.filter(|_| self.gestures && moved.y.abs() >= moved.x.abs())
                else {
                    self.touch = Touch::Sideways { egui };
                    return egui.then_some(event);
                };
                let Some(list) = self.lists.iter().find(|each| each.id == id).copied() else {
                    return egui.then_some(event);
                };
                let offset = self.motion(ctx, id).map_or(0.0, |motion| motion.at.offset);
                self.debug.drags += 1;
                self.touch = Touch::Drag {
                    list: id,
                    anchor: pos.y,
                    pulled: unstretch(offset, list.max, list.visible.height()),
                    y: pos.y,
                    samples: vec![(now, pos.y)],
                };
                // egui sees the finger move this far and lets go of the press
                // there, so it is no tap and nothing stays pressed or dragged.
                if egui {
                    ctx.request_repaint();
                    out.push(event);
                    out.push(egui::Event::PointerButton {
                        pos,
                        button: egui::PointerButton::Primary,
                        pressed: false,
                        modifiers: egui::Modifiers::default(),
                    });
                }
                None
            }
            Touch::Drag {
                list: id,
                anchor,
                pulled,
                ref mut y,
                ..
            } => {
                *y = pos.y;
                let list = self.lists.iter().find(|each| each.id == id).copied();
                if let Some(list) = list
                    && let Some(motion) = self.motion(ctx, id)
                {
                    let raw = pulled + anchor - pos.y;
                    motion.at.offset = stretch(raw, list.max, list.visible.height());
                    motion.at.speed = 0.0;
                }
                None
            }
            Touch::Sideways { egui } => egui.then_some(event),
            Touch::Up => Some(event),
        }
    }

    /// Writes the lists' scroll into their egui state for this frame and
    /// forgets the lists that came to rest.
    fn apply(&mut self, ctx: &egui::Context) {
        let dragged = match self.touch {
            Touch::Drag { list, .. } => Some(list),
            _ => None,
        };
        let lists = &self.lists;
        let debug = &mut self.debug;
        let mut moving = false;
        self.motions.retain(|motion| {
            let Some(mut state) = egui::scroll_area::State::load(ctx, motion.id) else {
                return false;
            };
            state.offset.y = motion.at.offset;
            state.store(ctx, motion.id);
            debug.applied += 1;
            let max = lists
                .iter()
                .find(|list| list.id == motion.id)
                .map_or(0.0, |list| list.max);
            let rest = motion.at.speed == 0.0
                && Some(motion.id) != dragged
                && (0.0..=max).contains(&motion.at.offset);
            moving |= !rest;
            !rest
        });
        if moving {
            ctx.request_repaint();
        }
    }
}

/// Once the whole frame is drawn: keeps its lists for the next frame's
/// touches and shows the system's indicators over them.
pub fn sync(ctx: &egui::Context, page_covered: bool) {
    let noted = NOTED.take();
    let gestures = !crate::touch_drag::row_lifted(ctx) && crate::track_drag::carried(ctx).is_none();
    let motions = SCROLL.with_borrow_mut(|scroll| {
        scroll.page_covered = page_covered;
        scroll.gestures = gestures;
        scroll.lists = noted.iter().map(|noted| noted.list).collect();
        scroll
            .motions
            .iter()
            .map(|motion| (motion.id, motion.at.offset))
            .collect::<Vec<_>>()
    });
    // A list still moving draws the next frame too (asked here as well:
    // a repaint asked before the frame began may not count).
    if !motions.is_empty() {
        ctx.request_repaint();
    }
    #[cfg(target_os = "ios")]
    debug_readout(ctx, &noted, &motions);
    #[cfg(target_os = "ios")]
    indicators(ctx, noted, &motions, page_covered);
    #[cfg(not(target_os = "ios"))]
    let _ = (noted, motions);
}

/// TEMPORARY: what the scrolling sees, over the top of the screen, to find
/// on a device why lists do not scroll.
#[cfg(target_os = "ios")]
fn debug_readout(ctx: &egui::Context, noted: &[Noted], motions: &[(egui::Id, f32)]) {
    let (debug, touch, gestures, covered, time) = SCROLL.with_borrow(|scroll| {
        let touch = match &scroll.touch {
            Touch::Up => "up".to_owned(),
            Touch::Down { list, egui, .. } => {
                format!("down list={} egui={egui}", list.is_some())
            }
            Touch::Sideways { egui } => format!("sideways egui={egui}"),
            Touch::Drag {
                anchor, y, pulled, ..
            } => {
                format!("drag pulled={pulled:.0} moved={:.0}", anchor - y)
            }
        };
        (
            scroll.debug,
            touch,
            scroll.gestures,
            scroll.page_covered,
            scroll.time.unwrap_or(0.0),
        )
    });
    let mut text = format!(
        "t={time:.2} press={} move={} release={} touch={} drags={} applied={}\n\
         touch: {touch} gestures={gestures} covered={covered}\n\
         pressed list max/h: {:?}\nmotions: {:?}\n",
        debug.presses,
        debug.moves,
        debug.releases,
        debug.touches,
        debug.drags,
        debug.applied,
        debug.pressed_list,
        motions
            .iter()
            .map(|(_, offset)| offset.round())
            .collect::<Vec<_>>(),
    );
    for noted in noted.iter().take(6) {
        let list = noted.list;
        let stored = egui::scroll_area::State::load(ctx, list.id).map(|state| state.offset.y);
        text += &format!(
            "list {:?} vis=({:.0},{:.0} {:.0}x{:.0}) max={:.0} drawn={:.0} stored={:?} bg={}\n",
            list.id.short_debug_format(),
            list.visible.left(),
            list.visible.top(),
            list.visible.width(),
            list.visible.height(),
            list.max,
            noted.offset,
            stored.map(f32::round),
            list.layer == egui::LayerId::background(),
        );
    }
    let painter = ctx.debug_painter();
    let top = f32::from(crate::ios_tabs::safe_area().top) + 4.0;
    let galley = painter.layout(
        text,
        egui::FontId::monospace(10.0),
        egui::Color32::YELLOW,
        ctx.content_rect().width() - 16.0,
    );
    let rect = egui::Rect::from_min_size(egui::pos2(8.0, top), galley.size()).expand(4.0);
    painter.rect_filled(rect, 4.0, egui::Color32::from_black_alpha(200));
    painter.galley(egui::pos2(8.0, top), galley, egui::Color32::YELLOW);
}

/// The system's indicators over this frame's lists.
#[cfg(target_os = "ios")]
fn indicators(
    ctx: &egui::Context,
    noted: Vec<Noted>,
    motions: &[(egui::Id, f32)],
    page_covered: bool,
) {
    let Some(window) = crate::ios_tabs::window() else {
        return;
    };
    let zoom = f64::from(ctx.zoom_factor());
    let points = |value: f32| f64::from(value) * zoom;
    let mut lists = Vec::new();
    for noted in noted {
        let list = noted.list;
        // The page's lists under the full player keep no indicator.
        if page_covered && list.layer == egui::LayerId::background() {
            continue;
        }
        let motion = motions.iter().find(|(id, _)| *id == list.id);
        let offset = motion.map_or(noted.offset, |(_, offset)| *offset);
        // A list cut by its parent keeps the part in view; its contents
        // shrink by as much, so the indicator reaches both ends.
        let cut = noted.inner.size() - list.visible.size();
        lists.push(eframe::ScrollList {
            id: list.id.value(),
            frame: [
                points(list.visible.left()),
                points(list.visible.top()),
                points(list.visible.width()),
                points(list.visible.height()),
            ],
            content: [
                points((noted.content.x - cut.x).max(list.visible.width())),
                points((noted.content.y - cut.y).max(list.visible.height())),
            ],
            offset: [0.0, points(offset)],
            moving: motion.is_some(),
        });
    }
    eframe::scroll_indicators(&window, &lists, !crate::theme::is_light());
}

/// The scroll of the list under `pos` in the last frame, for tests.
#[cfg(test)]
pub fn offset_at(ctx: &egui::Context, pos: egui::Pos2) -> Option<f32> {
    let list = SCROLL.with_borrow(|scroll| scroll.list_at(pos))?;
    egui::scroll_area::State::load(ctx, list.id).map(|state| state.offset.y)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Harness {
        ctx: egui::Context,
        time: f64,
        offset: f32,
        clicks: usize,
    }

    impl Harness {
        fn new() -> Self {
            let ctx = egui::Context::default();
            Self {
                ctx,
                time: 0.0,
                offset: 0.0,
                clicks: 0,
            }
        }

        /// One frame as on iOS: the touches go through `input` first.
        fn frame(&mut self, events: Vec<egui::Event>) {
            self.time += 1.0 / 120.0;
            let mut raw = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(400.0, 800.0),
                )),
                time: Some(self.time),
                events,
                ..Default::default()
            };
            input(&self.ctx, &mut raw);
            let mut offset = 0.0;
            let mut clicks = 0;
            let mut output = self.ctx.run_ui(raw, |ui| {
                let area = egui::ScrollArea::vertical()
                    .id_salt("list")
                    .auto_shrink([false, false])
                    .scroll_source(egui::scroll_area::ScrollSource {
                        drag: egui::scroll_area::DragScroll::Never,
                        ..Default::default()
                    });
                let output = area.show(ui, |ui| {
                    for row in 0..200 {
                        let response =
                            ui.add_sized([300.0, 50.0], egui::Button::new(format!("row {row}")));
                        clicks += usize::from(response.clicked());
                    }
                });
                offset = output.state.offset.y;
                note(ui, &output);
            });
            output.textures_delta.clear();
            sync(&self.ctx, false);
            self.offset = offset;
            self.clicks += clicks;
        }

        fn press(&mut self, y: f32) {
            let pos = egui::pos2(150.0, y);
            self.frame(vec![
                egui::Event::PointerMoved(pos),
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::default(),
                },
            ]);
        }

        fn move_to(&mut self, y: f32) {
            self.frame(vec![egui::Event::PointerMoved(egui::pos2(150.0, y))]);
        }

        fn release(&mut self, y: f32) {
            let pos = egui::pos2(150.0, y);
            self.frame(vec![
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: egui::Modifiers::default(),
                },
                egui::Event::PointerGone,
            ]);
        }
    }

    #[test]
    fn a_swipe_scrolls_the_list_with_the_finger_and_glides_on() {
        let mut harness = Harness::new();
        harness.frame(Vec::new());
        harness.frame(Vec::new());
        harness.press(600.0);
        // Past the slop the list follows the finger from where it is.
        harness.move_to(585.0);
        let start = harness.offset;
        for step in 1..=20 {
            harness.move_to(585.0 - step as f32 * 15.0);
        }
        assert!(
            (harness.offset - start - 300.0).abs() < 1.0,
            "{start} {}",
            harness.offset
        );
        harness.release(285.0);
        let let_go = harness.offset;
        for _ in 0..240 {
            harness.frame(Vec::new());
        }
        assert!(
            harness.offset > let_go + 300.0,
            "{let_go} {}",
            harness.offset
        );
        assert_eq!(harness.clicks, 0);
    }

    #[test]
    fn a_tap_still_clicks_and_one_on_a_gliding_list_only_stops_it() {
        let mut harness = Harness::new();
        harness.frame(Vec::new());
        harness.press(400.0);
        harness.release(400.0);
        assert_eq!(harness.clicks, 1);

        harness.press(600.0);
        for step in 0..=10 {
            harness.move_to(585.0 - step as f32 * 30.0);
        }
        harness.release(285.0);
        harness.frame(Vec::new());
        harness.press(400.0);
        let caught = harness.offset;
        harness.release(400.0);
        for _ in 0..30 {
            harness.frame(Vec::new());
        }
        assert_eq!(harness.clicks, 1);
        assert!((harness.offset - caught).abs() < 1.0);
    }

    #[test]
    fn pulled_past_the_top_it_stretches_and_springs_back() {
        let mut harness = Harness::new();
        harness.frame(Vec::new());
        harness.press(200.0);
        for step in 1..=20 {
            harness.move_to(200.0 + step as f32 * 15.0);
        }
        assert!(harness.offset == 0.0);
        let pulled = SCROLL.with_borrow(|scroll| scroll.motions[0].at.offset);
        assert!(pulled < -20.0 && pulled > -300.0, "{pulled}");
        harness.release(500.0);
        for _ in 0..120 {
            harness.frame(Vec::new());
        }
        assert!(SCROLL.with_borrow(|scroll| scroll.motions.is_empty()));
    }
}
