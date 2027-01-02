//! «Недавнее»: what the account listened to last, in any of VK's applications.
//! VK keeps it and tells it; nothing is written down here but its last answer,
//! shown until the next one comes.
use super::*;

#[cfg(test)]
mod tests;

/// VK is told of a track a moment after it starts (`listening_app`), and has
/// it in the list a moment after that.
const PLAYED: Duration = Duration::from_secs(5);

#[derive(Default)]
pub(super) struct State {
    pub(super) request: Option<explore_app::Request<Vec<Track>>>,
    pub(super) error: Option<ApiError>,
    /// Asked for since the account signed in.
    asked: bool,
    /// Another track has started: when the list is to be read again.
    again: Option<Instant>,
}

impl MusicApp {
    /// Asks VK for the list while it is on the screen, and again once
    /// something more was listened to. Nothing that failed is asked again by
    /// itself.
    pub(super) fn drive_recent(&mut self, ctx: &egui::Context) {
        if self.settings_open
            || self.demo
            || self.in_tray()
            || !self.search_ready()
            || self.recents.request.is_some()
            || !matches!(self.page, MusicPage::Home | MusicPage::Recent)
        {
            return;
        }
        if let Some(at) = self.recents.again {
            let now = Instant::now();
            if now >= at {
                self.load_recent(ctx);
            } else {
                ctx.request_repaint_after(at - now);
            }
        } else if !self.recents.asked {
            self.load_recent(ctx);
        }
    }

    pub(super) fn load_recent(&mut self, ctx: &egui::Context) {
        if self.recents.request.is_some() {
            return;
        }
        self.recents.asked = true;
        self.recents.again = None;
        if cfg!(test) {
            return;
        }
        self.recents.request = self.explore_request(ctx, false, |client, owner, canceled| {
            client.recent_tracks(owner, canceled)
        });
        self.recents.error = self.recents.request.is_none().then_some(ApiError::Network);
    }

    /// A track has started here. VK knows of it only if it is told.
    pub(super) fn recent_played(&mut self, key: (i64, i64)) {
        if self.share_listening && !crate::audio::local_music::is_local_key(key) {
            self.recents.again = Some(Instant::now() + PLAYED);
        }
    }

    pub(super) fn poll_recent(&mut self, ctx: &egui::Context) {
        let Some(result) = self
            .recents
            .request
            .as_ref()
            .and_then(explore_app::Request::answer)
        else {
            return;
        };
        let owner = self.recents.request.take().map(|request| request.owner);
        if owner != self.session.as_ref().map(|session| session.profile.id) {
            return;
        }
        ctx.request_repaint();
        match result {
            Ok(tracks) => {
                crate::diagnostics::event("recent", &format!("from VK tracks={}", tracks.len()));
                self.recents.error = None;
                self.recent = tracks;
                self.track_view_cache.invalidate();
                self.save_recent(ctx);
            }
            Err(ApiError::Canceled) => {}
            Err(error @ (ApiError::Expired | ApiError::NoSession | ApiError::WrongAccount)) => {
                self.disconnect_session("recent", error);
            }
            // What is shown stays.
            Err(error) => {
                crate::diagnostics::event("recent", "not read");
                self.recents.error = Some(error);
            }
        }
    }
}
