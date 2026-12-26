//! The cover of a card clicked to open its page flies into its place in
//! that page's header, and back into the card when Back leaves the page: a
//! copy moves from one place to the other, which waits, undrawn, until it
//! lands. Cards and headers say where they show a cover (`arrive`), by the
//! release's identity (its covers' addresses may differ: the page's data
//! brings its own); the copy is drawn after the frame (`paint`), over
//! everything. Kept in egui's memory, so the pages need no wiring of their
//! own.
//!
//! The flight is one position, 0 at the card and 1 in the header, moving
//! with the clock towards the end asked for: Back mid-way to the header, or
//! the card clicked mid-way back, turns it round from where it is.

use eframe::egui::{self, Context, Id, LayerId, Order, Rect, UiBuilder, emath::easing};

use crate::covers::cover_art::CoverCache;

/// How long a whole flight takes, in seconds.
#[cfg(test)]
const DURATION: f32 = crate::ui::animations::Kind::AlbumCover.default_seconds();
/// How long it waits for the header to show, before giving up: the new
/// page draws its header at once.
const WAIT: f64 = 0.6;
/// Back, the card it returns to shows in the next frame or not at all (Back
/// led elsewhere, or the card is scrolled away).
const WAIT_BACK: f64 = 0.1;
/// Both covers' rounding.
const RADIUS: f32 = 6.0;

/// A release: owner and ID.
pub type Key = (i64, i64);

/// Where a cover is shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    /// A release's card among others, as on an artist's page.
    Card,
    /// The header of the release's own page.
    Header,
}

#[derive(Clone)]
struct Flight {
    key: Key,
    /// Where it heads.
    toward: Place,
    urls: Vec<String>,
    /// Where each end last showed the cover.
    card: Option<Rect>,
    /// Which card it flies from or back to: a release may have more than
    /// one on a page (its latest releases and its tab). Back from a page
    /// not opened from a card, the first of them to show.
    card_slot: Option<Id>,
    header: Option<Rect>,
    /// The frame the end it heads for last said where it is; `None` until
    /// it has since the flight set off (or turned round).
    seen: Option<u64>,
    /// When it set off or turned round, and how long it waits from then
    /// for the end it heads for to show.
    since: f64,
    wait: f64,
    /// 0 at the card, 1 in the header.
    position: f32,
    tick: f64,
}

impl Flight {
    fn new(key: Key, toward: Place, now: f64) -> Self {
        Self {
            key,
            toward,
            urls: Vec::new(),
            card: None,
            card_slot: None,
            header: None,
            seen: None,
            since: now,
            wait: wait(toward),
            position: match toward {
                Place::Header => 0.0,
                Place::Card => 1.0,
            },
            tick: now,
        }
    }

    /// Heads for `toward` from where it is.
    fn turn(&mut self, toward: Place, now: f64) {
        if self.toward != toward {
            self.toward = toward;
            self.seen = None;
            self.since = now;
            self.wait = wait(toward);
        }
        self.tick = now;
    }

    fn add_url(&mut self, url: Option<&str>) {
        if let Some(url) = url.filter(|url| !url.is_empty())
            && !self.urls.iter().any(|known| known == url)
        {
            self.urls.push(url.to_owned());
        }
    }

    fn end(&self, place: Place) -> Option<Rect> {
        match place {
            Place::Card => self.card,
            Place::Header => self.header,
        }
    }
}

fn wait(toward: Place) -> f64 {
    match toward {
        Place::Header => WAIT,
        Place::Card => WAIT_BACK,
    }
}

/// The page header drawn last: its release, cover and the frame.
#[derive(Clone)]
struct Header {
    key: Key,
    url: Option<String>,
    at: Rect,
    frame: u64,
}

fn key() -> Id {
    Id::new("page-cover-flight")
}

fn header_key() -> Id {
    Id::new("page-cover-flight-header")
}

/// The release and card the last page was opened from: the flight there is
/// long over when Back comes, and Back returns into that card.
fn origin_key() -> Id {
    Id::new("page-cover-flight-origin")
}

fn enabled_key() -> Id {
    Id::new("page-cover-flight-enabled")
}

/// Whether the app lets covers fly (not in tests, nor with the animation
/// turned off); set every frame.
pub fn set_enabled(ctx: &Context, enabled: bool) {
    ctx.data_mut(|data| data.insert_temp(enabled_key(), enabled));
}

fn enabled(ctx: &Context) -> bool {
    ctx.data(|data| data.get_temp::<bool>(enabled_key()).unwrap_or(false))
}

fn current(ctx: &Context) -> Option<Flight> {
    ctx.data(|data| data.get_temp::<Option<Flight>>(key()).flatten())
}

fn store(ctx: &Context, flight: Flight) {
    ctx.data_mut(|data| data.insert_temp(key(), Some(flight)));
    ctx.request_repaint();
}

/// The card `slot` of release `key`, showing its cover at `url` in `from`,
/// was clicked to open the release's page. Mid-way back into that card, the
/// copy turns round.
pub fn launch(ctx: &Context, key: Key, slot: Id, url: Option<&str>, from: Rect) {
    if !enabled(ctx) {
        return;
    }
    let now = ctx.input(|input| input.time);
    let mut flight = current(ctx)
        .filter(|flight| flight.key == key && flight.card_slot.is_none_or(|known| known == slot))
        .unwrap_or_else(|| Flight::new(key, Place::Header, now));
    flight.turn(Place::Header, now);
    flight.card_slot = Some(slot);
    flight.card = Some(from);
    flight.add_url(url);
    ctx.data_mut(|data| data.insert_temp::<(Key, Id)>(origin_key(), (key, slot)));
    store(ctx, flight);
}

/// Back is leaving a page: if it showed a release's header last frame, the
/// cover flies from there into the release's card, should the page Back
/// returns to show one. Mid-way to the header, the copy turns round.
pub fn back(ctx: &Context) {
    if !enabled(ctx) {
        return;
    }
    let frame = ctx.cumulative_frame_nr();
    let Some(header) = ctx.data(|data| data.get_temp::<Header>(header_key())) else {
        return;
    };
    if header.frame + 1 < frame {
        return;
    }
    let now = ctx.input(|input| input.time);
    let mut flight = current(ctx)
        .filter(|flight| flight.key == header.key)
        .unwrap_or_else(|| {
            let mut flight = Flight::new(header.key, Place::Card, now);
            // Into the card the page was opened from, if it was.
            flight.card_slot = ctx
                .data(|data| data.get_temp::<(Key, Id)>(origin_key()))
                .filter(|(key, _)| *key == header.key)
                .map(|(_, slot)| slot);
            flight
        });
    flight.turn(Place::Card, now);
    flight.header = Some(header.at);
    flight.add_url(header.url.as_deref());
    store(ctx, flight);
}

/// `place` (the card `slot`, for a card) shows release `key`'s cover at
/// `url` in `at`. True while a copy flies there: the place leaves its cover
/// undrawn.
pub fn arrive(
    ctx: &Context,
    place: Place,
    slot: Id,
    key: Key,
    url: Option<&str>,
    at: Rect,
) -> bool {
    let frame = ctx.cumulative_frame_nr();
    ctx.data_mut(|data| {
        if place == Place::Header {
            data.insert_temp(
                header_key(),
                Header {
                    key,
                    url: url.map(str::to_owned),
                    at,
                    frame,
                },
            );
        }
        let Some(flight) = data
            .get_temp_mut_or_default::<Option<Flight>>(self::key())
            .as_mut()
        else {
            return false;
        };
        if flight.key != key || flight.toward != place {
            return false;
        }
        if place == Place::Card {
            match flight.card_slot {
                Some(known) if known != slot => return false,
                Some(_) => {}
                None => flight.card_slot = Some(slot),
            }
        }
        flight.add_url(url);
        match place {
            Place::Card => flight.card = Some(at),
            Place::Header => flight.header = Some(at),
        }
        flight.seen = Some(frame);
        true
    })
}

/// After the frame: the copy where it is now, within `page` (the page's
/// part of the window: the player and the side panels stay over it, as
/// over the covers it flies between). It lands in the frame its place was
/// left undrawn; a place that stops showing (another page) ends it there.
pub fn paint(ctx: &Context, covers: &mut CoverCache, page: Rect) {
    let Some(mut flight) = current(ctx) else {
        return;
    };
    let now = ctx.input(|input| input.time);
    let frame = ctx.cumulative_frame_nr();
    let rect = match step(&mut flight, now, frame) {
        Step::Done => {
            ctx.data_mut(|data| data.remove::<Option<Flight>>(key()));
            return;
        }
        Step::Waiting(rect) => {
            store(ctx, flight.clone());
            // Back from the header, the copy shows only once its card does:
            // Back may lead to a page without one, and it must not hang over
            // that page. Turned round mid-way, it stays where it is.
            let setting_off_back = flight.toward == Place::Card && flight.position >= 1.0;
            match rect {
                Some(rect) if !setting_off_back => rect,
                _ => return,
            }
        }
        Step::At(rect, last) => {
            if last {
                ctx.data_mut(|data| data.remove::<Option<Flight>>(key()));
            } else {
                store(ctx, flight.clone());
            }
            rect
        }
    };
    let id = key().with("layer");
    let mut ui = egui::Ui::new(
        ctx.clone(),
        id,
        UiBuilder::new()
            .layer_id(LayerId::new(Order::Foreground, id))
            .max_rect(ctx.viewport_rect()),
    );
    ui.set_clip_rect(page);
    // The header's soft shadow comes in as the copy nears it (and goes as
    // it leaves), so it does not pop in or out.
    let shade = easing::cubic_in_out(flight.position);
    ui.painter().add(
        egui::Shadow {
            offset: [0, 7],
            blur: 24,
            spread: 0,
            color: egui::Color32::from_black_alpha((130.0 * shade) as u8),
        }
        .as_shape(rect, RADIUS as u8),
    );
    let urls: Vec<&str> = flight.urls.iter().map(String::as_str).collect();
    covers.paint_loaded(&ui, &urls, rect, RADIUS);
}

#[derive(Debug, PartialEq)]
enum Step {
    /// The end it heads for has not shown yet: where the copy stands, if
    /// both ends are known.
    Waiting(Option<Rect>),
    /// Where the copy is, and whether this is its last frame.
    At(Rect, bool),
    Done,
}

/// Where the copy stands between the two ends; one end unknown, at the
/// other.
fn place(flight: &Flight) -> Option<Rect> {
    let eased = easing::cubic_in_out(flight.position);
    match (flight.card, flight.header) {
        (Some(card), Some(header)) => Some(card.lerp_towards(&header, eased)),
        (card, header) => card.or(header),
    }
}

fn step(flight: &mut Flight, now: f64, frame: u64) -> Step {
    let Some(seen) = flight.seen else {
        flight.tick = now;
        return if now - flight.since > flight.wait {
            Step::Done
        } else {
            Step::Waiting(place(flight))
        };
    };
    if seen != frame || flight.end(flight.toward).is_none() {
        return Step::Done;
    }
    let moved = crate::ui::animations::progress(
        crate::ui::animations::Kind::AlbumCover,
        (now - flight.tick).max(0.0) as f32,
    );
    flight.tick = now;
    let landed = match flight.toward {
        Place::Header => {
            flight.position = (flight.position + moved).min(1.0);
            flight.position >= 1.0
        }
        Place::Card => {
            flight.position = (flight.position - moved).max(0.0);
            flight.position <= 0.0
        }
    };
    match place(flight) {
        Some(rect) => Step::At(rect, landed),
        None => Step::Done,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::{pos2, vec2};

    const RELEASE: Key = (-7, 42);

    fn card_slot() -> Id {
        Id::new("latest-releases-card")
    }

    fn card() -> Rect {
        Rect::from_min_size(pos2(500.0, 300.0), vec2(200.0, 200.0))
    }

    fn header() -> Rect {
        Rect::from_min_size(pos2(40.0, 60.0), vec2(180.0, 180.0))
    }

    fn opening() -> Flight {
        let mut flight = Flight::new(RELEASE, Place::Header, 10.0);
        flight.card = Some(card());
        flight
    }

    /// Runs one frame at `time`, so frames count as in the app.
    fn frame(ctx: &Context, time: f64, contents: impl FnMut(&mut egui::Ui)) {
        let mut output = ctx.run_ui(
            egui::RawInput {
                time: Some(time),
                ..Default::default()
            },
            contents,
        );
        output.textures_delta.clear();
    }

    #[test]
    fn the_copy_waits_for_its_place_then_flies_into_it() {
        let mut flight = opening();
        assert_eq!(step(&mut flight, 10.1, 1), Step::Waiting(Some(card())));
        // Its clock runs from its place's first frame: none of the wait
        // counts.
        flight.header = Some(header());
        flight.seen = Some(2);
        assert_eq!(step(&mut flight, 10.1, 2), Step::At(card(), false));
        flight.seen = Some(3);
        let Step::At(at, false) = step(&mut flight, 10.1 + f64::from(DURATION) / 2.0, 3) else {
            panic!()
        };
        assert!(at.width() < 200.0 && at.width() > 180.0 && at.left() < 500.0);
        flight.seen = Some(4);
        assert_eq!(step(&mut flight, 11.0, 4), Step::At(header(), true));
    }

    #[test]
    fn a_place_that_never_shows_or_goes_away_ends_the_flight() {
        let mut flight = opening();
        assert_eq!(step(&mut flight, 10.0 + WAIT + 0.1, 5), Step::Done);
        let mut flight = opening();
        flight.header = Some(header());
        flight.seen = Some(1);
        assert_eq!(step(&mut flight, 10.1, 2), Step::Done);
    }

    #[test]
    fn the_header_of_the_same_release_waits_for_it_whatever_its_cover_address() {
        let ctx = Context::default();
        let card_url = Some("https://example.invalid/small.jpg");
        let page_url = Some("https://example.invalid/large.jpg");
        frame(&ctx, 1.0, |ui| {
            // Not enabled (as in tests of pages): nothing flies.
            launch(ui.ctx(), RELEASE, card_slot(), card_url, card());
            assert!(!arrive(
                ui.ctx(),
                Place::Header,
                Id::new("header"),
                RELEASE,
                page_url,
                header()
            ));
        });
        frame(&ctx, 2.0, |ui| {
            set_enabled(ui.ctx(), true);
            launch(ui.ctx(), RELEASE, card_slot(), card_url, card());
            // Another card of the same release is not where it heads.
            assert!(!arrive(
                ui.ctx(),
                Place::Card,
                card_slot(),
                RELEASE,
                card_url,
                card()
            ));
            assert!(!arrive(
                ui.ctx(),
                Place::Header,
                Id::new("header"),
                (-7, 43),
                page_url,
                header()
            ));
            assert!(arrive(
                ui.ctx(),
                Place::Header,
                Id::new("header"),
                RELEASE,
                page_url,
                header()
            ));
        });
    }

    #[test]
    fn back_sends_the_header_cover_into_the_releases_card() {
        let ctx = Context::default();
        let url = Some("https://example.invalid/large.jpg");
        frame(&ctx, 1.0, |ui| {
            set_enabled(ui.ctx(), true);
            arrive(
                ui.ctx(),
                Place::Header,
                Id::new("header"),
                RELEASE,
                url,
                header(),
            );
        });
        frame(&ctx, 1.1, |ui| {
            back(ui.ctx());
            assert!(!arrive(
                ui.ctx(),
                Place::Header,
                Id::new("header"),
                RELEASE,
                url,
                header()
            ));
            assert!(arrive(
                ui.ctx(),
                Place::Card,
                card_slot(),
                RELEASE,
                None,
                card()
            ));
        });
        // A header gone longer than a frame sends nothing back.
        let ctx = Context::default();
        frame(&ctx, 1.0, |ui| {
            set_enabled(ui.ctx(), true);
            arrive(
                ui.ctx(),
                Place::Header,
                Id::new("header"),
                RELEASE,
                url,
                header(),
            );
        });
        frame(&ctx, 1.1, |_| {});
        frame(&ctx, 1.2, |ui| {
            back(ui.ctx());
            assert!(!arrive(
                ui.ctx(),
                Place::Card,
                card_slot(),
                RELEASE,
                None,
                card()
            ));
        });
    }

    #[test]
    fn back_mid_way_turns_the_copy_round_from_where_it_is() {
        let mut flight = opening();
        flight.header = Some(header());
        flight.seen = Some(1);
        step(&mut flight, 10.0, 1);
        flight.seen = Some(2);
        let half = 10.0 + f64::from(DURATION) / 2.0;
        let Step::At(midway, false) = step(&mut flight, half, 2) else {
            panic!()
        };
        // Back: it waits for the card where it is, not at the header.
        flight.turn(Place::Card, half);
        assert_eq!(
            step(&mut flight, half + 0.01, 3),
            Step::Waiting(Some(midway))
        );
        flight.seen = Some(4);
        let Step::At(at, false) = step(&mut flight, half + 0.01, 4) else {
            panic!()
        };
        assert_eq!(at, midway);
        // Half the way back takes half the time.
        flight.seen = Some(5);
        assert_eq!(
            step(&mut flight, half + 0.01 + f64::from(DURATION) / 2.0, 5),
            Step::At(card(), true)
        );
    }

    #[test]
    fn the_card_clicked_mid_way_back_sends_the_copy_to_the_header_again() {
        let ctx = Context::default();
        let url = Some("https://example.invalid/cover.jpg");
        frame(&ctx, 1.0, |ui| {
            set_enabled(ui.ctx(), true);
            arrive(
                ui.ctx(),
                Place::Header,
                Id::new("header"),
                RELEASE,
                url,
                header(),
            );
        });
        // What `paint` does after each frame, without a cover cache.
        let advance = |ctx: &Context, time: f64| {
            let mut flight = current(ctx).unwrap();
            step(&mut flight, time, ctx.cumulative_frame_nr());
            store(ctx, flight);
        };
        frame(&ctx, 1.1, |ui| {
            back(ui.ctx());
            arrive(ui.ctx(), Place::Card, card_slot(), RELEASE, url, card());
            advance(ui.ctx(), 1.1);
        });
        frame(&ctx, 1.2, |ui| {
            arrive(ui.ctx(), Place::Card, card_slot(), RELEASE, url, card());
            advance(ui.ctx(), 1.2);
            launch(ui.ctx(), RELEASE, card_slot(), url, card());
        });
        let flight = current(&ctx).unwrap();
        assert_eq!(flight.toward, Place::Header);
        // Not from the card again: from where it was on its way back.
        assert!(flight.position > 0.0 && flight.position < 1.0);
    }

    #[test]
    fn back_lands_in_the_card_it_came_from_not_in_another_of_the_same_release() {
        let ctx = Context::default();
        let url = Some("https://example.invalid/cover.jpg");
        let tab_slot = Id::new("albums-tab-card");
        let tab = Rect::from_min_size(pos2(500.0, 900.0), vec2(200.0, 200.0));
        frame(&ctx, 1.0, |ui| {
            set_enabled(ui.ctx(), true);
            launch(ui.ctx(), RELEASE, tab_slot, url, tab);
        });
        frame(&ctx, 1.1, |ui| {
            arrive(
                ui.ctx(),
                Place::Header,
                Id::new("header"),
                RELEASE,
                url,
                header(),
            );
        });
        frame(&ctx, 1.2, |ui| {
            back(ui.ctx());
            // The latest releases' card of the same release keeps its cover.
            assert!(!arrive(
                ui.ctx(),
                Place::Card,
                card_slot(),
                RELEASE,
                url,
                card()
            ));
            assert!(arrive(ui.ctx(), Place::Card, tab_slot, RELEASE, url, tab));
        });
        // Back from a page not opened from a card: the first card to show
        // takes it, the other keeps its cover.
        let ctx = Context::default();
        frame(&ctx, 1.0, |ui| {
            set_enabled(ui.ctx(), true);
            arrive(
                ui.ctx(),
                Place::Header,
                Id::new("header"),
                RELEASE,
                url,
                header(),
            );
        });
        frame(&ctx, 1.1, |ui| {
            back(ui.ctx());
            assert!(arrive(
                ui.ctx(),
                Place::Card,
                card_slot(),
                RELEASE,
                url,
                card()
            ));
            assert!(!arrive(ui.ctx(), Place::Card, tab_slot, RELEASE, url, tab));
        });
    }

    #[test]
    fn back_long_after_landing_still_returns_into_the_card_it_came_from() {
        let ctx = Context::default();
        let url = Some("https://example.invalid/cover.jpg");
        let tab_slot = Id::new("albums-tab-card");
        let tab = Rect::from_min_size(pos2(500.0, 900.0), vec2(200.0, 200.0));
        frame(&ctx, 1.0, |ui| {
            set_enabled(ui.ctx(), true);
            launch(ui.ctx(), RELEASE, tab_slot, url, tab);
        });
        // Landed and over.
        ctx.data_mut(|data| data.remove::<Option<Flight>>(key()));
        frame(&ctx, 5.0, |ui| {
            arrive(
                ui.ctx(),
                Place::Header,
                Id::new("header"),
                RELEASE,
                url,
                header(),
            );
        });
        frame(&ctx, 5.1, |ui| {
            back(ui.ctx());
            assert!(!arrive(
                ui.ctx(),
                Place::Card,
                card_slot(),
                RELEASE,
                url,
                card()
            ));
            assert!(arrive(ui.ctx(), Place::Card, tab_slot, RELEASE, url, tab));
        });
    }
}
