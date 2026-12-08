//! The cover flying between its small place (the player, or the lyrics
//! panel's track card) and fullscreen lyrics. A copy of the cover grows
//! from the small place into the fullscreen cover's, and shrinks back on the
//! way out. The flight is one position between the two ends, moving with the
//! clock towards the end asked for: asked the other way mid-flight, it turns
//! back from where it is. Both ends are taken afresh every frame, so a
//! window turning fullscreen meanwhile carries them along; an end not drawn
//! this frame is where it was last seen, as a share of the window, and an
//! end never seen yet only skips painting. While it flies, the fullscreen
//! cover is not drawn, nor, on the way back, the small one it lands on.

use eframe::egui::{self, Context, Id, LayerId, Order, Rect, UiBuilder, emath::easing, pos2};

use crate::cover_art::CoverCache;

/// How long a whole flight takes, in seconds.
const DURATION: f32 = 0.4;
/// The rounding of the small covers and of the fullscreen one.
const SMALL_RADIUS: f32 = 6.0;
const FULLSCREEN_RADIUS: f32 = 14.0;

/// Where the cover flies from and back to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Home {
    Player,
    /// The track card above the lyrics in the side panel.
    Panel,
}

/// One end as drawn this frame, and where it was last seen.
#[derive(Default)]
struct End {
    now: Option<Rect>,
    /// As a share of the window then.
    last: Option<Rect>,
}

impl End {
    fn saw(&mut self, rect: Rect, screen: Rect) {
        self.now = Some(rect);
        self.last = Some(share(rect, screen));
    }

    fn at(&self, screen: Rect) -> Option<Rect> {
        self.now
            .or_else(|| self.last.map(|last| unshare(last, screen)))
    }
}

#[derive(Default)]
pub struct Flight {
    moving: Option<Moving>,
    player: End,
    panel: End,
    fullscreen: End,
}

struct Moving {
    home: Home,
    /// Heading into fullscreen lyrics, or back home.
    opening: bool,
    /// 0 at home, 1 at the fullscreen cover.
    position: f32,
    /// When the position was last moved.
    tick: f64,
}

fn share(rect: Rect, screen: Rect) -> Rect {
    let at = |point: egui::Pos2| {
        pos2(
            (point.x - screen.left()) / screen.width().max(1.0),
            (point.y - screen.top()) / screen.height().max(1.0),
        )
    };
    Rect::from_min_max(at(rect.min), at(rect.max))
}

fn unshare(rect: Rect, screen: Rect) -> Rect {
    let at = |point: egui::Pos2| {
        pos2(
            screen.left() + point.x * screen.width(),
            screen.top() + point.y * screen.height(),
        )
    };
    Rect::from_min_max(at(rect.min), at(rect.max))
}

impl Flight {
    /// Before anything is drawn: no cover is drawn yet this frame.
    pub fn begin_frame(&mut self) {
        self.player.now = None;
        self.panel.now = None;
        self.fullscreen.now = None;
    }

    pub fn saw_player(&mut self, ctx: &Context, rect: Rect) {
        self.player.saw(rect, ctx.viewport_rect());
    }

    pub fn saw_panel(&mut self, ctx: &Context, rect: Rect) {
        self.panel.saw(rect, ctx.viewport_rect());
    }

    pub fn saw_fullscreen(&mut self, ctx: &Context, rect: Rect) {
        self.fullscreen.saw(rect, ctx.viewport_rect());
    }

    /// The panel's track card is drawn this frame.
    pub fn panel_shown(&self) -> bool {
        self.panel.now.is_some()
    }

    /// Fullscreen lyrics open (or close): the cover flies from `home` (or
    /// back to it). Mid-flight it turns back from where it is, to the home
    /// it came from.
    pub fn toggle(&mut self, ctx: &Context, opening: bool, home: Home) {
        let now = ctx.input(|input| input.time);
        if let Some(moving) = &mut self.moving {
            moving.opening = opening;
            moving.tick = now;
        } else {
            self.moving = Some(Moving {
                home,
                opening,
                position: if opening { 0.0 } else { 1.0 },
                tick: now,
            });
        }
        ctx.request_repaint();
    }

    /// The fullscreen cover waits while the copy flies.
    pub fn hides_fullscreen_cover(&self) -> bool {
        self.moving.is_some()
    }

    /// The small cover at `home` waits for the copy flying back to it.
    pub fn hides_home_cover(&self, home: Home) -> bool {
        self.moving
            .as_ref()
            .is_some_and(|moving| moving.home == home && !moving.opening)
    }

    /// Where the cover is this frame and how round; `None` when nothing
    /// flies or an end is not known yet. The frame that lands is still
    /// drawn (its cover was hidden in it); after it the flight is over.
    fn frame(&mut self, now: f64, screen: Rect) -> Option<(Rect, f32)> {
        let moving = self.moving.as_mut()?;
        let step = (now - moving.tick).max(0.0) as f32 / DURATION;
        moving.tick = now;
        moving.position = if moving.opening {
            (moving.position + step).min(1.0)
        } else {
            (moving.position - step).max(0.0)
        };
        let landed = if moving.opening {
            moving.position >= 1.0
        } else {
            moving.position <= 0.0
        };
        let eased = easing::cubic_in_out(moving.position);
        let home = match moving.home {
            Home::Player => self.player.at(screen),
            Home::Panel => self.panel.at(screen),
        };
        let large = self.fullscreen.at(screen);
        if landed {
            self.moving = None;
        }
        let (home, large) = (home?, large?);
        Some((
            home.lerp_towards(&large, eased),
            egui::lerp(SMALL_RADIUS..=FULLSCREEN_RADIUS, eased),
        ))
    }

    /// After the frame is drawn: the flying cover over everything, as the
    /// sharpest copy of `urls` already loaded.
    pub fn paint(&mut self, ctx: &Context, covers: &mut CoverCache, urls: &[&str]) {
        if self.moving.is_none() {
            return;
        }
        // Once more after the last frame, to draw the cover it stood for.
        ctx.request_repaint();
        let screen = ctx.viewport_rect();
        let Some((rect, radius)) = self.frame(ctx.input(|input| input.time), screen) else {
            return;
        };
        let id = Id::new("cover-flight");
        let ui = egui::Ui::new(
            ctx.clone(),
            id,
            UiBuilder::new()
                .layer_id(LayerId::new(Order::Foreground, id))
                .max_rect(screen),
        );
        covers.paint_loaded(&ui, urls, rect, radius);
    }

    #[cfg(test)]
    pub fn flying(&self) -> bool {
        self.moving.is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::vec2;

    fn screen() -> Rect {
        Rect::from_min_size(pos2(0.0, 0.0), vec2(1000.0, 800.0))
    }

    fn player() -> Rect {
        Rect::from_min_size(pos2(16.0, 740.0), vec2(40.0, 40.0))
    }

    fn large() -> Rect {
        Rect::from_min_size(pos2(100.0, 200.0), vec2(400.0, 400.0))
    }

    fn moving(home: Home, opening: bool) -> Flight {
        Flight {
            moving: Some(Moving {
                home,
                opening,
                position: if opening { 0.0 } else { 1.0 },
                tick: 10.0,
            }),
            ..Flight::default()
        }
    }

    fn half() -> f64 {
        10.0 + f64::from(DURATION) / 2.0
    }

    #[test]
    fn it_grows_from_the_player_into_the_fullscreen_cover() {
        let mut flight = moving(Home::Player, true);
        assert!(flight.hides_fullscreen_cover());
        assert!(!flight.hides_home_cover(Home::Player));
        flight.player.now = Some(player());
        flight.fullscreen.now = Some(large());
        let (at, radius) = flight.frame(10.0, screen()).unwrap();
        assert_eq!(at, player());
        assert_eq!(radius, SMALL_RADIUS);
        let (at, _) = flight.frame(half(), screen()).unwrap();
        assert!(at.width() > player().width() && at.width() < large().width());
        // The last frame lands on it, then nothing flies.
        let (at, radius) = flight.frame(11.0, screen()).unwrap();
        assert_eq!(at, large());
        assert_eq!(radius, FULLSCREEN_RADIUS);
        assert!(!flight.flying());
        assert!(flight.frame(11.1, screen()).is_none());
    }

    #[test]
    fn asked_back_mid_flight_it_turns_from_where_it_is() {
        let mut flight = moving(Home::Panel, true);
        flight.panel.now = Some(player());
        flight.fullscreen.now = Some(large());
        let (midway, _) = flight.frame(half(), screen()).unwrap();
        let ctx = Context::default();
        flight.toggle(&ctx, false, Home::Player);
        // Same place, same home, now hidden there until it lands.
        flight.moving.as_mut().unwrap().tick = half();
        assert!(flight.hides_home_cover(Home::Panel));
        let (at, _) = flight.frame(half(), screen()).unwrap();
        assert_eq!(at, midway);
        let (back, _) = flight.frame(half() + 0.05, screen()).unwrap();
        assert!(back.width() < midway.width());
        // Half the way back takes half the time.
        let (home, _) = flight
            .frame(half() + f64::from(DURATION) / 2.0, screen())
            .unwrap();
        assert_eq!(home, player());
        assert!(!flight.flying());
    }

    #[test]
    fn it_shrinks_back_from_where_the_fullscreen_cover_was() {
        let mut flight = moving(Home::Player, false);
        assert!(flight.hides_home_cover(Home::Player));
        flight.player.now = Some(player());
        flight.fullscreen.last = Some(share(large(), screen()));
        // The window got smaller meanwhile: the start keeps its share of it.
        let smaller = Rect::from_min_size(pos2(0.0, 0.0), vec2(500.0, 400.0));
        let (at, _) = flight.frame(10.0, smaller).unwrap();
        assert_eq!(
            at,
            Rect::from_min_size(pos2(50.0, 100.0), vec2(200.0, 200.0))
        );
    }

    #[test]
    fn an_end_not_drawn_yet_skips_the_frame_but_not_the_flight() {
        let ctx = Context::default();
        let mut flight = Flight::default();
        flight.saw_panel(&ctx, player());
        flight.toggle(&ctx, true, Home::Panel);
        // Opened from the panel: fullscreen lyrics are drawn from the
        // next frame on.
        assert!(flight.frame(0.0, screen()).is_none());
        assert!(flight.flying());
        flight.begin_frame();
        flight.fullscreen.now = Some(large());
        assert!(flight.frame(0.1, screen()).is_some());
        // It still ends on time.
        assert!(flight.frame(1.0, screen()).is_some());
        assert!(!flight.flying());
    }
}
