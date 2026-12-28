//! Lyrics panel selection, background jobs and local provider settings.
use super::*;
use crate::{
    lyrics::{self, ConfigAction, Error, Event, Query, Service, Source, Status, VkSession},
    ui::lyrics_ui,
};

#[cfg(test)]
mod tests;

#[derive(Default)]
pub(super) struct State {
    pub(super) active: bool,
    pub(super) open: bool,
    pub(super) fullscreen: bool,
    /// Whether opening fullscreen lyrics made the window fullscreen (or
    /// maximized it): only then does leaving them restore it.
    resized_window: bool,
    previous_fullscreen: bool,
    previous_maximized: bool,
    service: Option<Service>,
    query: Option<Query>,
    pending: Option<u64>,
    data: Option<Arc<lyrics::Lyrics>>,
    /// `data` is plain lyrics shown while the search for timed ones goes on
    /// (or has to be started again, if it was canceled).
    provisional: bool,
    /// The answer that replaces provisional lyrics, waiting for a text
    /// selection in them to end.
    held: Option<Event>,
    error: Option<Error>,
    status: Option<Status>,
    settings_busy: bool,
    settings_error: Option<Error>,
    view: lyrics_ui::State,
    /// Fullscreen lyrics' own: while the cover flies, they are drawn over
    /// the panel's in the same frame.
    full_view: lyrics_ui::State,
    backdrop: crate::covers::backdrop::Backdrop,
    /// When fullscreen lyrics began to open, while their lines still rise
    /// into place.
    entrance: Option<f64>,
    /// Slide progress for the hover-revealed player bar under fullscreen
    /// lyrics when `hide_player_in_fullscreen` is on.
    player_reveal: Option<PlayerReveal>,
}

struct PlayerReveal {
    position: f32,
    tick: f64,
    frame: u64,
    /// True while sliding toward the target; a fresh wake from rest starts
    /// with `dt = 0` so an idle gap between pointer moves never snaps open.
    moving: bool,
}

/// Full height of `player_bar` (`80.0` body plus top and bottom padding).
pub(super) const PLAYER_BAR_HEIGHT: f32 = 80.0 + 2.0 * super::PLAYER_PADDING_Y as f32;

impl State {
    /// For the diagnostic log: what the lyrics panel holds, by kind only.
    pub(super) fn diagnostic(&self) -> String {
        if self.pending.is_some() && !self.provisional {
            return "loading".into();
        }
        if let Some(error) = self.error {
            return format!("error {error:?}");
        }
        match &self.data {
            None => "none".into(),
            Some(data) if data.instrumental => "instrumental".into(),
            Some(data) if data.synced => format!("synced, {} lines", data.lines.len()),
            Some(data) if self.pending.is_some() => {
                format!("plain, {} lines, looking for timed", data.lines.len())
            }
            Some(data) => format!("plain, {} lines", data.lines.len()),
        }
    }

    /// Whether `lyrics` are the ones on screen, found anew or not.
    fn shows(&self, lyrics: &Arc<lyrics::Lyrics>) -> bool {
        self.data.as_ref().is_some_and(|shown| {
            Arc::ptr_eq(shown, lyrics)
                || (shown.synced == lyrics.synced
                    && shown.instrumental == lyrics.instrumental
                    && shown.lines == lyrics.lines)
        })
    }

    /// Text is being selected in the lyrics on screen.
    fn selecting(&self, ctx: &egui::Context) -> bool {
        let view = if self.fullscreen {
            &self.full_view
        } else {
            &self.view
        };
        self.open && self.active && view.selecting(ctx)
    }

    /// `event` replaces provisional lyrics, but text in them is being
    /// selected right now.
    fn holds(&self, ctx: &egui::Context, event: &Event) -> bool {
        matches!(event, Event::Lyrics { id, result: Ok(lyrics), .. }
            if self.provisional && self.pending == Some(*id) && !self.shows(lyrics))
            && self.selecting(ctx)
    }

    fn cancel_pending(&mut self) {
        if let Some(service) = &self.service {
            service.cancel_fetch();
        }
        self.pending = None;
        self.held = None;
    }
    pub(super) fn clear_track(&mut self) {
        self.cancel_pending();
        self.query = None;
        self.data = None;
        self.provisional = false;
        self.error = None;
        self.reset_views();
    }

    fn reset_views(&mut self) {
        self.view.reset();
        self.full_view.reset();
    }
    pub(super) fn rebind(&mut self, ctx: &egui::Context) {
        if let Some(service) = &self.service {
            service.rebind(ctx);
        }
        self.reset_views();
        // Its textures went with the old window.
        self.backdrop = crate::covers::backdrop::Backdrop::default();
        self.player_reveal = None;
    }

    pub(super) fn reset_player_reveal(&mut self) {
        self.player_reveal = None;
    }
}

impl MusicApp {
    pub fn right_panel_state(&self) -> crate::platform::window_state::RightPanel {
        crate::platform::window_state::RightPanel {
            lyrics_open: self.lyrics.active && self.lyrics.open,
            queue_open: self.queue_ui.open,
            split: if self.queue_ui.split > 0.0 && self.queue_ui.split < 1.0 {
                self.queue_ui.split
            } else {
                0.5
            },
        }
    }

    pub fn restore_right_panel_state(&mut self, state: crate::platform::window_state::RightPanel) {
        self.lyrics.active = state.lyrics_open;
        self.lyrics.open = state.lyrics_open;
        self.queue_ui.open = state.queue_open;
        self.queue_ui.split = if state.split > 0.0 && state.split < 1.0 {
            state.split
        } else {
            0.5
        };
    }

    fn ensure_lyrics_service(&mut self, ctx: &egui::Context) {
        if self.lyrics.service.is_none() && self.lyrics.settings_error.is_none() {
            match Service::new(ctx) {
                Ok(service) => self.lyrics.service = Some(service),
                Err(error) => {
                    self.lyrics.error = Some(error);
                    self.lyrics.settings_error = Some(error);
                }
            }
        }
    }

    fn apply_lyrics_event(&mut self, event: Event) {
        match event {
            Event::Settings { result, completed } => {
                if completed {
                    self.lyrics.settings_busy = false;
                    self.lyrics.pending = None;
                }
                if completed || !self.lyrics.settings_busy {
                    match result {
                        Ok(status) => {
                            self.lyrics.status = Some(status);
                            if completed {
                                self.lyrics.settings_error = None;
                                self.lyrics.error = None;
                                self.lyrics.data = None;
                                self.lyrics.provisional = false;
                                self.lyrics.reset_views();
                            }
                        }
                        Err(error) => {
                            self.lyrics.settings_error = Some(error);
                            if completed {
                                self.lyrics.error = Some(error);
                            }
                        }
                    }
                }
            }
            Event::Provisional { id, query, lyrics } => {
                // Lyrics on screen (a reload) wait for the final ones.
                if self.lyrics.pending == Some(id)
                    && self.lyrics.query.as_ref() == Some(&query)
                    && self.lyrics.data.is_none()
                {
                    self.lyrics.data = Some(lyrics);
                    self.lyrics.provisional = true;
                    self.lyrics.reset_views();
                }
            }
            Event::Lyrics { id, query, result } => {
                if self.lyrics.pending == Some(id) && self.lyrics.query.as_ref() == Some(&query) {
                    self.lyrics.pending = None;
                    let provisional = std::mem::take(&mut self.lyrics.provisional);
                    match result {
                        // Nothing better was found: the view stays as it is.
                        Ok(lyrics) if provisional && self.lyrics.shows(&lyrics) => {}
                        Ok(lyrics) => {
                            self.lyrics.data = Some(lyrics);
                            self.lyrics.error = None;
                            self.lyrics.reset_views();
                        }
                        Err(error) => self.lyrics.error = Some(error),
                    }
                }
            }
        }
    }

    fn receive_lyrics_event(&mut self, ctx: &egui::Context, event: Event) {
        if self.lyrics.holds(ctx, &event) {
            self.lyrics.held = Some(event);
        } else {
            self.apply_lyrics_event(event);
        }
    }

    pub(super) fn poll_lyrics(&mut self, ctx: &egui::Context) {
        if let Some(event) = self.lyrics.held.take() {
            self.receive_lyrics_event(ctx, event);
        }
        while let Some(event) = self.lyrics.service.as_ref().and_then(Service::poll) {
            self.receive_lyrics_event(ctx, event);
        }
        if self.tray_background_requested()
            || ctx.input(|input| input.viewport().minimized == Some(true))
        {
            if self.lyrics.pending.is_some() {
                self.lyrics.cancel_pending();
            }
            return;
        }
        if !self.lyrics_wanted() {
            return;
        }
        let query = self.playing.as_ref().map(Query::from_track);
        if query != self.lyrics.query {
            let same_track = query.as_ref().map(|query| query.key)
                == self.lyrics.query.as_ref().map(|query| query.key);
            if same_track && self.lyrics.pending.is_some() {
                // The search under way answers for this recording too; its
                // reply is matched against the query it was asked with.
            } else if same_track && self.lyrics.data.is_some() {
                // Richer metadata for the same recording (opening fullscreen
                // asks for it) keeps the lyrics already found.
                self.lyrics.query = query;
            } else {
                self.lyrics.clear_track();
                self.lyrics.query = query;
            }
        }
        if (self.lyrics.data.is_none() || self.lyrics.provisional)
            && self.lyrics.error.is_none()
            && self.lyrics.pending.is_none()
            && !self.lyrics.settings_busy
            && let Some(query) = self.lyrics.query.clone()
        {
            self.ensure_lyrics_service(ctx);
            if let Some(service) = &self.lyrics.service {
                // VK knows no local file: it is not asked about one.
                let vk = self
                    .session
                    .as_ref()
                    .filter(|_| !crate::audio::local_music::is_local_key(query.key))
                    .and_then(|session| {
                        session.music.clone().map(|client| VkSession {
                            owner: session.profile.id,
                            client,
                        })
                    });
                self.lyrics.pending = Some(service.fetch(query, vk));
            }
        }
    }

    /// Whether lyrics are on screen: in the panel, fullscreen or, while the
    /// mini player shows instead of the window, in it.
    fn lyrics_wanted(&self) -> bool {
        if self.mini.open {
            self.mini.shows_lyrics()
        } else {
            self.lyrics.open && self.lyrics.active
        }
    }

    /// The mini player's lyrics were opened or closed, or the window they
    /// are shown in changed.
    pub(super) fn follow_mini_lyrics(&mut self, ctx: &egui::Context) {
        self.lyrics.view.reset();
        if self.lyrics_wanted() {
            self.poll_lyrics(ctx);
        } else {
            self.lyrics.cancel_pending();
        }
    }

    /// Fullscreen lyrics' drifting patches of `cover`'s colours, under the
    /// mini player's lyrics and queue. They stand still while the window is
    /// not in focus, and with the animation turned off in Settings.
    pub(super) fn mini_backdrop(&mut self, ui: &egui::Ui, rect: egui::Rect, cover: Option<&str>) {
        let moving = self.animated_backdrop
            && ui.input(|input| input.focused)
            && matches!(self.playback_snapshot().state, PlaybackState::Playing);
        let image = self.covers.ready_image(ui.ctx(), cover, 512.0);
        self.lyrics
            .backdrop
            .paint(ui, rect, cover, image, moving, false);
    }

    pub(super) fn mini_lyrics(&mut self, ui: &mut egui::Ui, rect: egui::Rect) {
        let snapshot = self.playback_snapshot();
        let seek = lyrics_ui::compact(
            ui,
            &mut self.lyrics.view,
            rect,
            lyrics_ui::View {
                language: self.language,
                track: self.playing.as_ref(),
                lyrics: self.lyrics.data.as_deref(),
                error: self.lyrics.error,
                loading: self.lyrics.pending.is_some() || self.lyrics.settings_busy,
                position: snapshot.position,
                playing: matches!(snapshot.state, PlaybackState::Playing),
                fullscreen: false,
                retry_allowed: false,
                show_track: false,
                window_buttons: None,
                hide_cover: false,
                entrance: None,
                hover_player_room: 0.0,
            },
        );
        if self.lyrics.held.is_some() && !self.lyrics.selecting(ui.ctx()) {
            ui.ctx().request_repaint();
        }
        if let Some(at) = seek {
            self.handle_lyrics_action(ui.ctx(), lyrics_ui::Action::Seek(at));
        }
    }

    pub(super) fn toggle_lyrics(&mut self, ctx: &egui::Context) {
        let next = !(self.lyrics.active && self.lyrics.open);
        if self.lyrics.fullscreen {
            self.set_lyrics_fullscreen(ctx, false);
        }
        self.lyrics.active = true;
        self.lyrics.open = next;
        if !next {
            self.lyrics.cancel_pending();
        }
        self.lyrics.view.reset();
        self.poll_lyrics(ctx);
        ctx.request_repaint();
    }

    pub(super) fn toggle_queue(&mut self, ctx: &egui::Context) {
        let next = !self.queue_ui.open;
        if self.lyrics.fullscreen {
            self.set_lyrics_fullscreen(ctx, false);
        }
        self.queue_ui.open = next;
        if next {
            self.synchronize_order();
        }
        ctx.request_repaint();
    }

    pub(super) fn set_lyrics_fullscreen(&mut self, ctx: &egui::Context, fullscreen: bool) {
        self.set_lyrics_fullscreen_from(ctx, fullscreen, None);
    }

    /// `home`: where the cover flies from (or back to); without it, from
    /// the player, and back to the lyrics panel's track card if it will
    /// show.
    pub(super) fn set_lyrics_fullscreen_from(
        &mut self,
        ctx: &egui::Context,
        fullscreen: bool,
        home: Option<crate::ui::cover_flight::Home>,
    ) {
        if self.lyrics.fullscreen == fullscreen {
            return;
        }
        if fullscreen {
            self.lyrics.open = true;
            self.lyrics.active = true;
            // "Within the window": the lyrics fill the window as it is, and
            // leaving them changes nothing either.
            self.lyrics.resized_window = !self.fullscreen_in_window;
            self.lyrics.previous_fullscreen =
                ctx.input(|input| input.viewport().fullscreen.unwrap_or(false));
            self.lyrics.previous_maximized =
                ctx.input(|input| input.viewport().maximized.unwrap_or(false));
        }
        self.lyrics.fullscreen = fullscreen;
        if self.cover_flight_enabled {
            use crate::ui::animations::{Kind, on};
            use crate::ui::cover_flight::Home;
            // Their lines rise into place only into a scene opening afresh,
            // not one turned back on its way out.
            self.lyrics.entrance =
                (fullscreen && on(Kind::FullscreenLyrics) && !self.cover_flight.flying())
                    .then(|| ctx.input(|input| input.time));
            let panel = self.lyrics.active && self.lyrics.open && !self.queue_ui.open;
            let home = home.unwrap_or(if !fullscreen && panel {
                Home::Panel
            } else {
                Home::Player
            });
            if on(Kind::FullscreenLyrics) {
                self.cover_flight.toggle(ctx, fullscreen, home);
            }
        }
        // Each opening fetches the playing track's metadata afresh (the large
        // album cover); the frame loop does it for every later track too.
        self.fullscreen_metadata = None;
        // Opening, fullscreen lyrics start at the current line; closing,
        // the panel's do, while fullscreen ones fade out as they stand.
        self.lyrics.player_reveal = None;
        if fullscreen {
            self.lyrics.full_view.reset();
        } else {
            self.lyrics.view.reset();
        }
        if self.lyrics.resized_window {
            ctx.send_viewport_cmd(if cfg!(windows) && !self.lyrics.previous_fullscreen {
                // Windows' borderless fullscreen breaks the custom title bar:
                // the taskbar vanishes and the classic frame shows through.
                // The lyrics fill a maximized window there instead.
                egui::ViewportCommand::Maximized(fullscreen || self.lyrics.previous_maximized)
            } else {
                egui::ViewportCommand::Fullscreen(fullscreen || self.lyrics.previous_fullscreen)
            });
        }
        ctx.request_repaint();
    }

    pub(super) fn right_panel(&mut self, ui: &mut egui::Ui) {
        let lyrics = self.lyrics.active && self.lyrics.open;
        if lyrics && self.queue_ui.open {
            self.queue_and_lyrics_panel(ui);
            return;
        }
        if self.queue_ui.open || !self.lyrics.active {
            self.queue_panel(ui);
            return;
        }
        // The edge only resizes: a drag or double click must not close it.
        let mut open = self.lyrics.open;
        let mut action = None;
        // A collapsed panel draws no card.
        self.lyrics.view.artwork = None;
        let shown = self
            .right_side_panel(ui)
            .show_collapsible(ui, &mut open, |ui| {
                ui.set_clip_rect(ui.clip_rect().intersect(ui.max_rect()));
                action = self.lyrics_contents(ui, false, true, None);
            });
        if let Some(artwork) = self.lyrics.view.artwork {
            self.cover_flight.saw_panel(ui.ctx(), artwork);
        }
        if let Some(shown) = shown {
            self.remember_panel_width(
                ui.ctx(),
                1,
                super::RIGHT_PANEL_ID,
                shown.response.rect.width(),
            );
        }
        if let Some(action) = action {
            self.handle_lyrics_action(ui.ctx(), action);
        }
    }

    /// Queue on top, lyrics below, split by a draggable divider.
    fn queue_and_lyrics_panel(&mut self, ui: &mut egui::Ui) {
        const MIN_PART: f32 = 140.0;
        let mut open = true;
        let mut close_queue = false;
        let mut action = None;
        let shown = self
            .right_side_panel(ui)
            .show_collapsible(ui, &mut open, |ui| {
                ui.set_clip_rect(ui.clip_rect().intersect(ui.max_rect()));
                let full = ui.available_rect_before_wrap();
                let split = if self.queue_ui.split > 0.0 {
                    self.queue_ui.split
                } else {
                    0.5
                };
                let low = (MIN_PART / full.height().max(1.0)).min(0.5);
                let divider = full.top() + full.height() * split.clamp(low, 1.0 - low);
                let top =
                    egui::Rect::from_min_max(full.min, egui::pos2(full.right(), divider - 8.0));
                let bottom =
                    egui::Rect::from_min_max(egui::pos2(full.left(), divider + 8.0), full.max);
                let clip = ui.clip_rect();
                close_queue = ui
                    .scope_builder(
                        egui::UiBuilder::new()
                            .id_salt("queue-above-lyrics")
                            .max_rect(top),
                        |ui| {
                            ui.set_clip_rect(clip.intersect(top));
                            self.queue_contents(ui)
                        },
                    )
                    .inner;
                let handle = egui::Rect::from_min_max(
                    egui::pos2(full.left(), divider - 6.0),
                    egui::pos2(full.right(), divider + 6.0),
                );
                let response =
                    ui.interact(handle, ui.id().with("queue-lyrics-divider"), Sense::drag());
                if response.hovered() || response.dragged() {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeVertical);
                }
                if response.dragged()
                    && let Some(pointer) = response.interact_pointer_pos()
                {
                    self.queue_ui.split =
                        ((pointer.y - full.top()) / full.height().max(1.0)).clamp(low, 1.0 - low);
                }
                ui.painter().hline(
                    full.x_range(),
                    divider,
                    egui::Stroke::new(
                        1.0,
                        if response.hovered() || response.dragged() {
                            theme::accent()
                        } else {
                            ui.visuals().widgets.noninteractive.bg_stroke.color
                        },
                    ),
                );
                action = ui
                    .scope_builder(
                        egui::UiBuilder::new()
                            .id_salt("lyrics-below-queue")
                            .max_rect(bottom),
                        |ui| {
                            ui.set_clip_rect(clip.intersect(bottom));
                            self.lyrics_contents(ui, false, false, None)
                        },
                    )
                    .inner;
                ui.allocate_rect(full, Sense::hover());
            });
        self.queue_ui.open &= !close_queue;
        if let Some(shown) = shown {
            self.remember_panel_width(
                ui.ctx(),
                1,
                super::RIGHT_PANEL_ID,
                shown.response.rect.width(),
            );
        }
        if let Some(action) = action {
            self.handle_lyrics_action(ui.ctx(), action);
        }
    }

    fn lyrics_contents(
        &mut self,
        ui: &mut egui::Ui,
        fullscreen: bool,
        show_track: bool,
        window_buttons: Option<egui::Rect>,
    ) -> Option<lyrics_ui::Action> {
        let snapshot = self.playback_snapshot();
        let retry_allowed = self
            .lyrics
            .status
            .is_none_or(|status| status.request_retry_after <= unix_now());
        let entrance = if fullscreen {
            let now = ui.input(|input| input.time);
            let entrance = self
                .lyrics
                .entrance
                .map(|start| (now - start) as f32)
                .filter(|elapsed| *elapsed < lyrics_ui::entrance_total());
            if entrance.is_some() {
                ui.ctx().request_repaint();
            } else {
                self.lyrics.entrance = None;
            }
            entrance
        } else {
            None
        };
        let action = lyrics_ui::show(
            ui,
            if fullscreen {
                &mut self.lyrics.full_view
            } else {
                &mut self.lyrics.view
            },
            &mut self.covers,
            self.animated_backdrop.then_some(&mut self.lyrics.backdrop),
            lyrics_ui::View {
                language: self.language,
                track: self.playing.as_ref(),
                lyrics: self.lyrics.data.as_deref(),
                error: self.lyrics.error,
                loading: self.lyrics.pending.is_some() || self.lyrics.settings_busy,
                position: snapshot.position,
                playing: matches!(snapshot.state, PlaybackState::Playing),
                fullscreen,
                retry_allowed,
                show_track,
                window_buttons,
                hide_cover: if fullscreen {
                    self.cover_flight.hides_fullscreen_cover()
                } else {
                    self.cover_flight
                        .hides_home_cover(crate::ui::cover_flight::Home::Panel)
                },
                entrance,
                hover_player_room: if fullscreen && self.hide_player_in_fullscreen {
                    PLAYER_BAR_HEIGHT
                } else {
                    0.0
                },
            },
        );
        // The selection the final lyrics waited for is over: nothing else
        // may wake the window to show them.
        if self.lyrics.held.is_some() && !self.lyrics.selecting(ui.ctx()) {
            ui.ctx().request_repaint();
        }
        action
    }

    /// While the cover flies to or from fullscreen lyrics, their scene over
    /// the window drawn as it is: growing out of the cover's home and
    /// turning opaque on the way in, shrinking back into it on the way out.
    /// `full` is where the lyrics stand once open.
    pub(super) fn lyrics_scene(&mut self, ctx: &egui::Context, full: egui::Rect) {
        let Some((shown, opacity)) = self.cover_flight.scene(ctx.viewport_rect(), full) else {
            return;
        };
        if !shown.is_positive() || opacity <= 0.0 {
            return;
        }
        // The whole scene, text and all, shrinks into the part it shows
        // (and grows out of it), filling it: drawn where it stands open,
        // carried there by the layer's transform.
        let id = egui::Id::new("lyrics-scene");
        let transform = crate::ui::cover_flight::scene_transform(full, shown);
        ctx.set_transform_layer(egui::LayerId::new(egui::Order::Middle, id), transform);
        let clip = transform.inverse() * shown;
        egui::Area::new(id)
            .order(egui::Order::Middle)
            // Its opacity is the flight's alone: egui's own fade-in, as
            // the scene comes back on the way out, let the window flash
            // through it.
            .fade_in(false)
            .fixed_pos(full.min)
            .constrain(false)
            .show(ctx, |ui| {
                ui.multiply_opacity(opacity);
                ui.scope_builder(egui::UiBuilder::new().max_rect(full), |ui| {
                    ui.set_clip_rect(clip);
                    // The window under the scene takes no clicks through it.
                    let _ = ui.interact(clip, ui.id().with("cover"), egui::Sense::click());
                    theme::dark_scene(ui, |ui| self.lyrics_fullscreen(ui));
                    ui.expand_to_include_rect(full);
                });
            });
    }

    /// Advances the hover-revealed fullscreen player animation and returns
    /// its eased slide progress (`0.0` hidden, `1.0` fully shown).
    pub(super) fn advance_fullscreen_hover_player(&mut self, ctx: &egui::Context) -> f32 {
        let window = ctx.viewport_rect();
        let height = PLAYER_BAR_HEIGHT;
        let was_visible = self
            .lyrics
            .player_reveal
            .as_ref()
            .is_some_and(|reveal| reveal.position > 0.0);
        let in_zone = ctx.pointer_hover_pos().is_some_and(|pos| {
            window.contains(pos) && pos.y >= (window.bottom() - height).max(window.top())
        });
        let held_open = was_visible
            && (self.seek_position.is_some()
                || ctx.dragged_id().is_some()
                || egui::Popup::is_any_open(ctx));
        let target = if in_zone || held_open { 1.0 } else { 0.0 };
        let now = ctx.input(|input| input.time);
        let frame = ctx.cumulative_frame_nr();
        let reveal = self.lyrics.player_reveal.get_or_insert(PlayerReveal {
            position: 0.0,
            tick: now,
            frame,
            moving: false,
        });
        let dt = if reveal.moving && frame == reveal.frame + 1 {
            (now - reveal.tick).max(0.0) as f32
        } else {
            0.0
        };
        if frame != reveal.frame || !reveal.moving {
            let step =
                crate::ui::animations::progress(crate::ui::animations::Kind::FullscreenPlayer, dt);
            reveal.position = if target > reveal.position {
                (reveal.position + step).min(target)
            } else {
                (reveal.position - step).max(target)
            };
            reveal.tick = now;
            reveal.frame = frame;
        }
        reveal.moving = reveal.position != target;
        if reveal.moving {
            ctx.request_repaint();
        }
        egui::emath::easing::cubic_in_out(reveal.position)
    }

    /// Paints the hover-revealed player bar over fullscreen lyrics at `eased`
    /// (`0.0` hidden below the window, `1.0` resting at the bottom edge).
    pub(super) fn paint_fullscreen_hover_player(
        &mut self,
        ui: &mut egui::Ui,
        dark_bar: bool,
        eased: f32,
    ) {
        if eased <= 0.0 {
            return;
        }
        let ctx = ui.ctx().clone();
        let window = ctx.viewport_rect();
        let height = PLAYER_BAR_HEIGHT;
        let y = (window.bottom() - height * eased).max(window.top());
        let panel = egui::Rect::from_min_size(
            egui::pos2(window.left(), y),
            egui::vec2(window.width(), height),
        );
        egui::Area::new(egui::Id::new("fullscreen-hover-player"))
            .order(egui::Order::Middle)
            .fade_in(false)
            .fixed_pos(panel.min)
            .constrain(false)
            .show(&ctx, |ui| {
                ui.set_clip_rect(window);
                ui.scope_builder(egui::UiBuilder::new().max_rect(panel), |ui| {
                    let mut draw = |ui: &mut egui::Ui| {
                        if dark_bar {
                            *ui.visuals_mut() = theme::visuals(&crate::ui::palette::current());
                        }
                        // Block clicks on empty bar space from reaching the lyrics below.
                        let _ = ui.interact(panel, ui.id().with("backdrop"), egui::Sense::click());
                        Frame::new()
                            .fill(theme::panel())
                            .inner_margin(egui::Margin::symmetric(16, PLAYER_PADDING_Y))
                            .show(ui, |ui| {
                                ui.set_width((window.width() - 32.0).max(0.0));
                                self.player_bar(ui);
                            });
                        if !dark_bar {
                            ui.painter().hline(
                                panel.x_range(),
                                panel.top(),
                                egui::Stroke::new(
                                    1.0,
                                    ui.visuals().widgets.noninteractive.bg_stroke.color,
                                ),
                            );
                        }
                    };
                    if dark_bar {
                        crate::ui::palette::dark_scene(|| draw(ui));
                    } else {
                        draw(ui);
                    }
                });
            });
    }

    /// The lyrics over the whole window. A window that is not fullscreen
    /// keeps VK Fast's own buttons at the top right.
    pub(super) fn lyrics_fullscreen(&mut self, ui: &mut egui::Ui) {
        let page = ui.available_rect_before_wrap();
        // One identity whether drawn over the window while the cover flies
        // or in place of it: the lines keep their scroll from one to the
        // other.
        ui.scope_builder(
            egui::UiBuilder::new()
                .id(egui::Id::new("fullscreen-lyrics"))
                .max_rect(page),
            |ui| self.lyrics_fullscreen_contents(ui),
        );
    }

    fn lyrics_fullscreen_contents(&mut self, ui: &mut egui::Ui) {
        let page = ui.available_rect_before_wrap();
        let buttons = if self.system_titlebar {
            0.0
        } else {
            titlebar::controls_width(ui.ctx())
        };
        // Where the header has them in the window: its margin from the
        // top right corner.
        let rect = egui::Rect::from_min_size(
            egui::pos2(
                page.right() - f32::from(HEADER_MARGIN.right) - buttons,
                page.top() + f32::from(HEADER_MARGIN.top),
            ),
            egui::vec2(buttons, titlebar::CONTROL_HEIGHT),
        );
        // The lyrics' own buttons join them in one row, on their left.
        let window_buttons = (buttons > 0.0).then_some(rect);
        let action = self.lyrics_contents(ui, true, true, window_buttons);
        if let Some(artwork) = self.lyrics.full_view.artwork {
            self.cover_flight.saw_fullscreen(ui.ctx(), artwork);
        }
        if let Some(action) = action {
            self.handle_lyrics_action(ui.ctx(), action);
        }
        if buttons > 0.0 {
            let language = self.language;
            ui.scope_builder(
                egui::UiBuilder::new()
                    .id_salt("fullscreen-window-buttons")
                    .max_rect(rect)
                    .layout(Layout::left_to_right(Align::Center)),
                |ui| titlebar::controls(ui, language),
            );
        }
    }

    fn handle_lyrics_action(&mut self, ctx: &egui::Context, action: lyrics_ui::Action) {
        match action {
            lyrics_ui::Action::Close => {
                self.lyrics.open = false;
                self.lyrics.cancel_pending();
            }
            lyrics_ui::Action::Fullscreen => {
                // Opened from the panel, the cover flies from its card.
                let home = (!self.lyrics.fullscreen && self.cover_flight.panel_shown())
                    .then_some(crate::ui::cover_flight::Home::Panel);
                self.set_lyrics_fullscreen_from(ctx, !self.lyrics.fullscreen, home);
            }
            lyrics_ui::Action::Reload => {
                self.lyrics.cancel_pending();
                self.lyrics.error = None;
                self.lyrics.settings_error = None;
                self.ensure_lyrics_service(ctx);
                if let (Some(service), Some(query)) =
                    (&self.lyrics.service, self.lyrics.query.clone())
                {
                    let vk = self
                        .session
                        .as_ref()
                        .filter(|_| !crate::audio::local_music::is_local_key(query.key))
                        .and_then(|session| {
                            session.music.clone().map(|client| VkSession {
                                owner: session.profile.id,
                                client,
                            })
                        });
                    self.lyrics.pending = Some(service.reload(query, vk));
                }
            }
            lyrics_ui::Action::Retry => {
                self.lyrics.error = None;
                self.lyrics.pending = None;
                self.lyrics.settings_error = None;
                self.poll_lyrics(ctx);
            }
            lyrics_ui::Action::Settings => {
                self.set_lyrics_fullscreen(ctx, false);
                self.lyrics.open = false;
                self.queue_ui.open = false;
                self.settings_section = SettingsSection::Playback;
                self.settings_query = "lyrics".into();
                self.open_settings(ctx);
            }
            lyrics_ui::Action::Seek(at) => {
                self.cancel_delayed_advance();
                self.seek_position = None;
                self.finished_handled = false;
                self.commit_playback_seek(at);
            }
            lyrics_ui::Action::Album => {
                if let Some(track) = self.playing.clone() {
                    if self.lyrics.fullscreen {
                        self.set_lyrics_fullscreen(ctx, false);
                    }
                    let action = track.album.as_ref().map_or_else(
                        || TrackAction::TrackAlbum(track.key(), track.display_title().into_owned()),
                        |album| TrackAction::Album(album.clone()),
                    );
                    self.handle_track_action(ctx, action);
                }
            }
            lyrics_ui::Action::Artist(artist) => {
                if self.lyrics.fullscreen {
                    self.set_lyrics_fullscreen(ctx, false);
                }
                self.navigate_music(ctx, MusicPage::Artist(artist));
            }
        }
        ctx.request_repaint();
    }

    fn configure_lyrics(&mut self, ctx: &egui::Context, action: ConfigAction) {
        self.ensure_lyrics_service(ctx);
        if let Some(service) = &self.lyrics.service {
            service.configure(action);
            self.lyrics.settings_busy = true;
            self.lyrics.settings_error = None;
            self.lyrics.pending = None;
            self.lyrics.error = None;
        }
    }

    pub(super) fn lyrics_settings(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        self.ensure_lyrics_service(&ctx);
        let language = self.language;
        let t = |ru, en| language.text(ru, en);
        let status = self.lyrics.status.unwrap_or_default();
        let mut source = status.source;
        // Changes show at once and save in the background: nothing greys
        // out or spins while the service writes them. The source is the
        // block's title.
        ui.label(RichText::new(t("Источник текстов", "Lyrics source")).family(theme::semibold()));
        ui.label(
            RichText::new(t(
                "VK, Musixmatch, LRCLIB и NetEase дают текст с таймкодами, если он есть. Genius — обычный текст.",
                "VK, Musixmatch, LRCLIB and NetEase give timed lyrics when they have them. Genius provides plain lyrics.",
            ))
            .small()
            .color(theme::muted()),
        );
        egui::ComboBox::from_id_salt("lyrics-source")
            .selected_text(source.name())
            // Tall enough for every source, without a scrollbar.
            .height(400.0)
            .show_ui(ui, |ui| {
                for item in [
                    Source::Lrclib,
                    Source::NetEase,
                    Source::Vk,
                    Source::Musixmatch,
                    Source::Genius,
                ] {
                    ui.selectable_value(&mut source, item, item.name());
                }
            });
        if source != status.source {
            self.lyrics.status = Some(Status { source, ..status });
            self.configure_lyrics(&ctx, ConfigAction::Source(source));
        }
        ui.add_space(4.0);
        // Every source but the chosen one can be asked when it has nothing.
        for other in Source::ALL {
            if other == source {
                continue;
            }
            let mut enabled = status.fallback(other);
            let label = match other {
                Source::Vk => t("Искать в VK, если текст недоступен", "Fallback to VK"),
                Source::Musixmatch => t(
                    "Искать в Musixmatch, если текст недоступен",
                    "Fallback to Musixmatch",
                ),
                Source::Lrclib => t(
                    "Искать в LRCLIB, если текст недоступен",
                    "Fallback to LRCLIB",
                ),
                Source::NetEase => t(
                    "Искать в NetEase, если текст недоступен",
                    "Fallback to NetEase",
                ),
                Source::Genius => t(
                    "Искать в Genius, если текст недоступен",
                    "Fallback to Genius",
                ),
            };
            if theme::check_row(ui, &mut enabled, label).changed() {
                let mut changed = self.lyrics.status.unwrap_or(status);
                changed.set_fallback(other, enabled);
                self.lyrics.status = Some(changed);
                self.configure_lyrics(&ctx, ConfigAction::Fallback(other, enabled));
            }
        }
        ui.label(
            RichText::new(t(
                "Сначала ищется текст с таймкодами во всех источниках, и только без него — обычный.",
                "Timed lyrics are looked for in every source first, plain ones only when none has timing.",
            ))
            .small()
            .color(theme::muted()),
        );
        ui.add_space(8.0);
        if source == Source::Musixmatch {
            ui.label(
                RichText::new(if status.token_rejected {
                    t(
                        "Токен Musixmatch отклонён. Обновите его.",
                        "The Musixmatch token was rejected. Renew it.",
                    )
                } else if status.token_ready {
                    t("Токен Musixmatch готов.", "The Musixmatch token is ready.")
                } else {
                    t(
                        "Токен Musixmatch создастся при первом открытии текста.",
                        "A Musixmatch token will be created when you first open lyrics.",
                    )
                })
                .small()
                .color(theme::muted()),
            );
            if ui
                .add_enabled(
                    !self.lyrics.settings_busy
                        && self.lyrics.pending.is_none()
                        && self.lyrics.status.is_some()
                        && status.token_retry_after <= unix_now(),
                    egui::Button::new(t("Обновить токен Musixmatch", "Renew Musixmatch token")),
                )
                .clicked()
            {
                self.configure_lyrics(&ctx, ConfigAction::Generate);
            }
            if status.token_retry_after > unix_now() {
                ui.label(
                    RichText::new(t(
                        "Повторное обновление будет доступно позже.",
                        "The token can be renewed again later.",
                    ))
                    .small()
                    .color(theme::muted()),
                );
            }
        }
        if let Some(error) = self.lyrics.settings_error {
            ui.label(RichText::new(error.message(language)).color(theme::error()));
            if ui.button(t("Повторить", "Retry")).clicked() {
                self.lyrics.settings_error = None;
                self.configure_lyrics(&ctx, ConfigAction::Reload);
            }
        }
    }
}

fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}
