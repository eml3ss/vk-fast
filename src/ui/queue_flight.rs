//! "Add to queue" made visible: a copy of the track's cover flies from its
//! row into the queue (`animations::Kind::QueueAdd`): onto the added row
//! when the queue panel is open and shows it, onto the panel where the
//! track went when it does not, and to the player's queue button when the
//! panel is closed. Rows note where they drew each track's cover
//! (`note_cover`, `note_queue_row`), the queue its panel (`note_panel`), the
//! player its button (`note_target`); `start` sends the copy off and
//! `paint` draws every copy in flight over the window after the frame.
use std::collections::HashMap;

use eframe::egui::{self, Context, Id, LayerId, Order, Pos2, Rect, UiBuilder, emath::easing};

use crate::covers::cover_art::CoverCache;
use crate::ui::animations::{self, Kind};

type Key = (i64, i64);

/// Where tracks' covers were drawn this frame and the one before.
#[derive(Clone, Default)]
struct Covers {
    frame: u64,
    current: HashMap<Key, (Rect, Option<String>)>,
    previous: HashMap<Key, (Rect, Option<String>)>,
}

#[derive(Clone)]
struct Flight {
    key: Key,
    /// Added to the end of the queue, not to play next.
    at_end: bool,
    from: Rect,
    url: Option<String>,
    started: f64,
}

/// The copies in flight, and where the queue button, the open queue and
/// its added rows last stood (with the frame they were drawn in).
#[derive(Clone, Default)]
struct Flights {
    flying: Vec<Flight>,
    target: Option<(Rect, u64)>,
    panel: Option<(Rect, u64)>,
    /// Added rows of the open queue: the newest entry of each track.
    rows: HashMap<Key, (Rect, u64, u64)>,
}

fn covers_id() -> Id {
    Id::new("queue-flight-covers")
}

fn flights_id() -> Id {
    Id::new("queue-flight")
}

/// A row drew `key`'s cover (`url`) at `rect`.
pub fn note_cover(ctx: &Context, key: Key, rect: Rect, url: Option<&str>) {
    let frame = ctx.cumulative_frame_nr();
    ctx.data_mut(|data| {
        let covers = data.get_temp_mut_or_default::<Covers>(covers_id());
        if covers.frame != frame {
            covers.previous = std::mem::take(&mut covers.current);
            if covers.frame + 1 < frame {
                covers.previous.clear();
            }
            covers.frame = frame;
        }
        covers.current.insert(key, (rect, url.map(str::to_owned)));
    });
}

/// The open queue drew its list in `rect`.
pub fn note_panel(ctx: &Context, rect: Rect) {
    let frame = ctx.cumulative_frame_nr();
    ctx.data_mut(|data| {
        data.get_temp_mut_or_default::<Flights>(flights_id()).panel = Some((rect, frame));
    });
}

/// The open queue drew the added entry `id` of `key` with its cover at
/// `rect`; of several entries of one track the newest is kept.
pub fn note_queue_row(ctx: &Context, key: Key, id: u64, rect: Rect) {
    let frame = ctx.cumulative_frame_nr();
    ctx.data_mut(|data| {
        let rows = &mut data.get_temp_mut_or_default::<Flights>(flights_id()).rows;
        rows.retain(|_, (_, _, seen)| *seen + 1 >= frame);
        let newer = rows
            .get(&key)
            .is_none_or(|(_, newest, seen)| id >= *newest || *seen < frame);
        if newer {
            rows.insert(key, (rect, id, frame));
        }
    });
}

/// The player drew its queue button at `rect`.
pub fn note_target(ctx: &Context, rect: Rect) {
    let frame = ctx.cumulative_frame_nr();
    ctx.data_mut(|data| {
        data.get_temp_mut_or_default::<Flights>(flights_id()).target = Some((rect, frame));
    });
}

/// `key` was added to the queue: its cover flies off from where a row last
/// drew it, if one did in this frame or the one before (a track added from
/// elsewhere has nothing to fly), and the animation is on.
pub fn start(ctx: &Context, key: Key, at_end: bool) {
    if !animations::on(Kind::QueueAdd) {
        return;
    }
    let frame = ctx.cumulative_frame_nr();
    let found = ctx.data(|data| {
        data.get_temp::<Covers>(covers_id())
            .filter(|covers| covers.frame + 1 >= frame)
            .and_then(|covers| {
                covers
                    .current
                    .get(&key)
                    .or_else(|| covers.previous.get(&key))
                    .cloned()
            })
    });
    let Some((from, url)) = found else {
        return;
    };
    let started = ctx.input(|input| input.time);
    ctx.data_mut(|data| {
        data.get_temp_mut_or_default::<Flights>(flights_id())
            .flying
            .push(Flight {
                key,
                at_end,
                from,
                url,
                started,
            });
    });
    ctx.request_repaint();
}

/// Whether any copy is in flight.
#[cfg(test)]
pub fn flying(ctx: &Context) -> usize {
    ctx.data(|data| {
        data.get_temp::<Flights>(flights_id())
            .map_or(0, |flights| flights.flying.len())
    })
}

/// Where `flight` lands this frame: on its added row in the open queue, or
/// where the track went in the open queue (its end, or near its top for
/// "play next") when that row is out of view, or small on the queue button
/// with the queue closed. `None` with neither drawn (the player hidden).
fn landing(flights: &Flights, flight: &Flight, frame: u64) -> Option<Rect> {
    let fresh = |seen: u64| seen + 1 >= frame;
    if let Some(panel) = flights
        .panel
        .filter(|(_, seen)| fresh(*seen))
        .map(|(rect, _)| rect)
    {
        if let Some((row, _, _)) = flights
            .rows
            .get(&flight.key)
            .filter(|(row, _, seen)| fresh(*seen) && panel.contains_rect(*row))
        {
            return Some(*row);
        }
        let side = flight.from.width().min(36.0);
        let at = if flight.at_end {
            Pos2::new(panel.center().x, panel.bottom() - side)
        } else {
            Pos2::new(panel.center().x, panel.top() + side * 2.5)
        };
        return Some(Rect::from_center_size(at, egui::Vec2::splat(side)));
    }
    flights
        .target
        .filter(|(_, seen)| fresh(*seen))
        .map(|(button, _)| {
            let side = button.width().min(flight.from.width()) * 0.55;
            Rect::from_center_size(button.center(), egui::Vec2::splat(side))
        })
}

/// Where a copy that left `from` for `to` is, `progress` into its flight:
/// along an arc thrown up a little, turning into `to`'s size, fading out
/// in the last quarter. `None` once it has landed.
fn place(from: Rect, to: Rect, progress: f32) -> Option<(Rect, f32)> {
    if progress >= 1.0 {
        return None;
    }
    let along = easing::cubic_in_out(progress.clamp(0.0, 1.0));
    let (start, end) = (from.center(), to.center());
    let lift = (start - end).length() * 0.25 + 24.0;
    let control = Pos2::new((start.x + end.x) * 0.5, start.y.min(end.y) - lift);
    let inverse = 1.0 - along;
    let centre = (start.to_vec2() * inverse * inverse
        + control.to_vec2() * 2.0 * inverse * along
        + end.to_vec2() * along * along)
        .to_pos2();
    let side = egui::lerp(from.width()..=to.width(), along);
    let opacity = 1.0 - ((progress - 0.75) / 0.25).clamp(0.0, 1.0);
    Some((
        Rect::from_center_size(centre, egui::Vec2::splat(side)),
        opacity,
    ))
}

/// Draws every copy in flight over the window, after the frame.
pub fn paint(ctx: &Context, covers: &mut CoverCache) {
    let Some(mut flights) = ctx.data(|data| data.get_temp::<Flights>(flights_id())) else {
        return;
    };
    if flights.flying.is_empty() {
        return;
    }
    let frame = ctx.cumulative_frame_nr();
    let now = ctx.input(|input| input.time);
    let layer = flights_id().with("layer");
    let mut ui = egui::Ui::new(
        ctx.clone(),
        layer,
        UiBuilder::new()
            .layer_id(LayerId::new(Order::Foreground, layer))
            .max_rect(ctx.viewport_rect()),
    );
    let mut flying = std::mem::take(&mut flights.flying);
    flying.retain(|flight| {
        // Nowhere to land (the player hidden): it ends.
        let Some(to) = landing(&flights, flight, frame) else {
            return false;
        };
        let progress = animations::progress(Kind::QueueAdd, (now - flight.started) as f32);
        let Some((rect, opacity)) = place(flight.from, to, progress) else {
            return false;
        };
        let mut copy = ui.new_child(UiBuilder::new().max_rect(rect));
        copy.set_opacity(opacity);
        let urls: Vec<&str> = flight.url.iter().map(String::as_str).collect();
        covers.paint_loaded(&copy, &urls, rect, 4.0);
        true
    });
    flights.flying = flying;
    if !flights.flying.is_empty() {
        ctx.request_repaint();
    }
    ctx.data_mut(|data| data.insert_temp(flights_id(), flights));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_copy_rises_then_lands_on_its_place_and_fades() {
        let from = Rect::from_min_size(Pos2::new(300.0, 200.0), egui::Vec2::splat(40.0));
        let to = Rect::from_center_size(Pos2::new(900.0, 700.0), egui::Vec2::splat(18.0));
        let (start, opacity) = place(from, to, 0.0).unwrap();
        assert_eq!(start, from);
        assert_eq!(opacity, 1.0);
        // Thrown up first: above where it left.
        let (early, _) = place(from, to, 0.15).unwrap();
        assert!(early.center().y < from.center().y);
        let (late, fading) = place(from, to, 0.99).unwrap();
        assert!((late.center() - to.center()).length() < 2.0);
        assert!((late.width() - to.width()).abs() < 0.5);
        assert!(fading < 0.1);
        assert!(place(from, to, 1.0).is_none());
    }

    #[test]
    fn only_a_track_whose_cover_a_row_just_drew_flies() {
        let ctx = Context::default();
        let run = |time: f64, draw: &dyn Fn(&Context)| {
            let mut output = ctx.run_ui(
                egui::RawInput {
                    time: Some(time),
                    ..Default::default()
                },
                |ui| draw(ui.ctx()),
            );
            output.textures_delta.clear();
        };
        let rect = Rect::from_min_size(Pos2::new(10.0, 10.0), egui::Vec2::splat(40.0));
        run(1.0, &|ctx| note_cover(ctx, (1, 2), rect, None));
        run(1.01, &|ctx| {
            start(ctx, (9, 9), true);
            start(ctx, (1, 2), true);
        });
        assert_eq!(flying(&ctx), 1);
        // Long gone from the screen: nothing to fly from.
        run(5.0, &|_| {});
        run(5.01, &|ctx| start(ctx, (1, 2), true));
        assert_eq!(flying(&ctx), 1);
    }

    #[test]
    fn with_the_queue_open_it_lands_on_the_added_row_or_where_the_track_went() {
        let from = Rect::from_min_size(Pos2::new(300.0, 200.0), egui::Vec2::splat(40.0));
        let flight = |at_end| Flight {
            key: (1, 2),
            at_end,
            from,
            url: None,
            started: 0.0,
        };
        let button = Rect::from_center_size(Pos2::new(900.0, 760.0), egui::Vec2::splat(32.0));
        let panel = Rect::from_min_max(Pos2::new(1000.0, 60.0), Pos2::new(1300.0, 700.0));
        let row = Rect::from_center_size(Pos2::new(1030.0, 300.0), egui::Vec2::splat(36.0));
        let mut flights = Flights {
            target: Some((button, 10)),
            ..Default::default()
        };
        // Closed: small onto the button.
        let small = landing(&flights, &flight(true), 10).unwrap();
        assert_eq!(small.center(), button.center());
        assert!(small.width() < 20.0);
        // Open, the row out of view: the end of the list, or near its top.
        flights.panel = Some((panel, 10));
        let end = landing(&flights, &flight(true), 10).unwrap();
        assert!(panel.contains(end.center()) && end.center().y > panel.center().y);
        let next = landing(&flights, &flight(false), 10).unwrap();
        assert!(panel.contains(next.center()) && next.center().y < panel.center().y);
        // Its row shows: right onto its cover, at its size.
        flights.rows.insert((1, 2), (row, 7, 10));
        assert_eq!(landing(&flights, &flight(true), 11), Some(row));
        // A panel not drawn for a while is closed.
        assert_eq!(landing(&flights, &flight(true), 13), None);
    }

    #[test]
    fn of_two_entries_of_one_track_the_newest_is_the_landing() {
        let ctx = Context::default();
        let older = Rect::from_min_size(Pos2::new(0.0, 0.0), egui::Vec2::splat(36.0));
        let newer = Rect::from_min_size(Pos2::new(0.0, 100.0), egui::Vec2::splat(36.0));
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            note_queue_row(ui.ctx(), (1, 2), 5, newer);
            note_queue_row(ui.ctx(), (1, 2), 3, older);
        });
        output.textures_delta.clear();
        let rows = ctx.data(|data| data.get_temp::<Flights>(flights_id()).unwrap().rows);
        assert_eq!(
            rows.get(&(1, 2)).map(|(rect, id, _)| (*rect, *id)),
            Some((newer, 5))
        );
    }
}
