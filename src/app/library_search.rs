//! The search in My music: VK looks through all of it, so the rest of the list
//! need not be downloaded. What is here already is found at once, as before,
//! and VK's tracks join below it.
use super::*;
use crate::vk::api::{LibraryFound, LibraryMore};

#[cfg(test)]
mod tests;

/// VK is asked once nothing more is typed for this long.
const TYPED: Duration = Duration::from_millis(300);
/// The most of its tracks that are shown.
const MOST: usize = 1000;

#[derive(Clone, Copy, PartialEq, Eq)]
struct Stamp {
    tail: Option<(usize, usize)>,
    library: local_music_app::LibraryStamp,
    found: u64,
}

#[derive(Default)]
pub(super) struct State {
    /// What is being looked for.
    query: String,
    /// When VK is asked for it.
    ask_at: Option<Instant>,
    request: Option<explore_app::Request<LibraryFound>>,
    /// VK's tracks for `found_for`. Until it answers the next query, those
    /// that match that one too stay.
    found: Vec<Track>,
    found_for: String,
    found_revision: u64,
    next: Option<LibraryMore>,
    /// VK did not look for it: the whole list is read, as scrolling to its
    /// end would.
    failed: bool,
    /// My music with those of VK's tracks that are not in it yet from `own`.
    list: Vec<Track>,
    own: usize,
    stamp: Option<Stamp>,
}

impl State {
    fn set_found(&mut self, found: Vec<Track>) {
        self.found = found;
        self.found_revision = self.found_revision.wrapping_add(1);
    }

    pub(super) fn tracks(&self) -> &[Track] {
        &self.found
    }

    pub(super) fn tracks_mut(&mut self) -> &mut [Track] {
        self.found_revision = self.found_revision.wrapping_add(1);
        &mut self.found
    }
}

impl MusicApp {
    /// What My music shows without a search.
    pub(super) fn library_base(&self) -> &[Track] {
        if self.library_tail_mode() {
            &self.library_tail
        } else {
            // Saved local files stand among VK's tracks.
            self.local_library_view().unwrap_or(&self.library.tracks)
        }
    }

    fn library_search_stamp(&self) -> Stamp {
        Stamp {
            tail: self
                .library_tail_mode()
                .then_some((self.library_tail.as_ptr() as usize, self.library_tail.len())),
            library: self.library_stamp(),
            found: self.library_search.found_revision,
        }
    }

    /// The same with what VK found besides, while there is a search.
    pub(super) fn library_search_view(&self) -> Option<&[Track]> {
        let state = &self.library_search;
        (self.page == MusicPage::Library
            && !state.list.is_empty()
            && !self.filter.trim().is_empty()
            && state.stamp == Some(self.library_search_stamp()))
        .then_some(state.list.as_slice())
    }

    /// From which row of the list its place in My music is not known.
    pub(super) fn library_found_from(&self) -> Option<usize> {
        self.library_search_view().map(|_| self.library_search.own)
    }

    /// From which row VK says itself that the track is what is looked for.
    pub(super) fn library_matches_from(&self) -> usize {
        self.library_found_from()
            .filter(|_| self.library_search.found_for == self.filter.trim())
            .unwrap_or(usize::MAX)
    }

    /// Whether VK looks through My music for this account.
    pub(super) fn vk_searches_library(&self) -> bool {
        !self.demo && self.vk_connected() && !self.library_search.failed
    }

    pub(super) fn library_search_busy(&self) -> bool {
        self.library_search.ask_at.is_some() || self.library_search.request.is_some()
    }

    /// Follows what is typed over My music.
    pub(super) fn drive_library_search(&mut self, ctx: &egui::Context) {
        let query = self.filter.trim();
        if self.library_search.query != query {
            let state = &mut self.library_search;
            state.query = query.to_owned();
            state.request = None;
            state.next = None;
            state.failed = false;
            state.ask_at = None;
            if query.is_empty() {
                state.found_for.clear();
                state.set_found(Vec::new());
            } else if self.vk_searches_library() {
                self.library_search.ask_at = Some(Instant::now() + TYPED);
            }
        }
        if let Some(at) = self.library_search.ask_at {
            let now = Instant::now();
            if now < at {
                ctx.request_repaint_after(at - now);
            } else {
                self.library_search.ask_at = None;
                self.ask_library_search(ctx, None);
            }
        }
        self.refresh_library_search();
    }

    /// The list is seen to its end: asks for more of what VK found.
    pub(super) fn continue_library_search(&mut self, ctx: &egui::Context) {
        if self.library_search_busy() {
            return;
        }
        if let Some(next) = self.library_search.next.take() {
            self.ask_library_search(ctx, Some(next));
        }
    }

    fn ask_library_search(&mut self, ctx: &egui::Context, more: Option<LibraryMore>) {
        let query = self.library_search.query.clone();
        let request = self.explore_request(ctx, more.is_some(), move |client, owner, canceled| {
            client.search_library(owner, &query, more.as_ref(), canceled)
        });
        self.library_search.failed = request.is_none();
        self.library_search.request = request;
    }

    pub(super) fn poll_library_search(&mut self, ctx: &egui::Context) {
        let Some(request) = &self.library_search.request else {
            return;
        };
        let Some(result) = request.answer() else {
            return;
        };
        let (owner, more) = (request.owner, request.more);
        self.library_search.request = None;
        if Some(owner) != self.session.as_ref().map(|session| session.profile.id) {
            return;
        }
        ctx.request_repaint();
        let state = &mut self.library_search;
        match result {
            Ok(page) => {
                crate::diagnostics::event(
                    "library search",
                    &format!("from VK tracks={} more={more}", page.tracks.len()),
                );
                let mut found = if more {
                    std::mem::take(&mut state.found)
                } else {
                    Vec::new()
                };
                let mut known: HashSet<_> = found.iter().map(Track::key).collect();
                let before = found.len();
                found.extend(
                    page.tracks
                        .into_iter()
                        .filter(|track| known.insert(track.key())),
                );
                found.truncate(MOST);
                // A continuation with nothing new would go on for ever.
                let goes_on = found.len() < MOST && (!more || found.len() > before);
                state.next = page.next.filter(|_| goes_on);
                state.found_for = state.query.clone();
                state.set_found(found);
            }
            Err(ApiError::Canceled) => {}
            Err(error @ (ApiError::Expired | ApiError::NoSession | ApiError::WrongAccount)) => {
                self.disconnect_session("library_search", error);
            }
            Err(_) => {
                crate::diagnostics::event("library search", "not by VK: reading the list");
                state.failed = true;
            }
        }
    }

    fn refresh_library_search(&mut self) {
        let stamp = self.library_search_stamp();
        if self.library_search.stamp == Some(stamp) {
            return;
        }
        let mut list = Vec::new();
        let mut own = 0;
        if !self.library_search.found.is_empty() {
            let base = self.library_base();
            let known: HashSet<_> = base.iter().map(Track::key).collect();
            let mut found = self
                .library_search
                .found
                .iter()
                .filter(|track| {
                    !known.contains(&track.key())
                        && !self.removed_from_library.contains(&track.key())
                })
                .peekable();
            if found.peek().is_some() {
                own = base.len();
                list = base.iter().chain(found).cloned().collect();
            }
        }
        self.library_search.list = list;
        self.library_search.own = own;
        self.library_search.stamp = Some(stamp);
    }
}
