//! A long list comes in parts: the next one as its end is scrolled to, and as
//! what plays from it runs out. All of it is read only for what needs all:
//! a sort, a search in it, a download.
use super::*;
use crate::{
    ui::spinner::{self, Spinner},
    vk::api::OwnerTracks,
};

#[cfg(test)]
mod tests;

/// Tracks read at a time.
pub(super) const PART: usize = 200;
/// And when the whole list is wanted: VK takes some seconds for so many.
const PART_OF_ALL: usize = 1000;
/// The next part is asked for this far before the end of the list comes up.
const AHEAD: f32 = 1200.0;
/// So many tracks to play after this one, the queue gets its next part.
const QUEUE_LOW: usize = 10;
/// The sign at the end of a list with more to come.
const SIGN_HEIGHT: f32 = 48.0;

#[derive(Clone, Debug, PartialEq)]
enum Source {
    Owner(i64),
    Collection(AlbumRef),
}

/// What is not read yet of a list.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Rest {
    /// The page's key and the queue's origin.
    key: String,
    source: Source,
    next: usize,
}

impl Rest {
    pub(super) fn of(key: &str, page: &DetailPage) -> Option<Self> {
        let (source, next) = match page {
            DetailPage::Owner(page) => (Source::Owner(page.creator.owner_id), page.next_track?),
            DetailPage::Album(page) | DetailPage::Playlist(page) => {
                (Source::Collection(page.album.clone()), page.next_track?)
            }
            DetailPage::Artist(_) => return None,
        };
        Some(Self {
            key: key.to_owned(),
            source,
            next,
        })
    }
}

struct Request {
    owner: i64,
    rest: Rest,
    canceled: Arc<AtomicBool>,
    receiver: Receiver<Result<OwnerTracks, ApiError>>,
}
cancel_on_drop!(Request);

/// What the user asked to do with all tracks of a list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum WithAll {
    PlayNext,
    Download,
}

#[derive(Default)]
pub(super) struct State {
    request: Option<Request>,
    /// What the queue has not got yet of the list it plays.
    queue: Option<Rest>,
    /// The list that could not go on, until it is asked to again.
    error: Option<(String, ApiError)>,
    waits: Option<(String, WithAll)>,
    /// The end of the open list is near.
    near: bool,
}

impl State {
    /// The queue goes on past the tracks it has.
    pub(super) fn queue_goes_on(&self) -> bool {
        self.queue.is_some()
    }

    pub(super) fn set_queue(&mut self, rest: Option<Rest>) {
        self.queue = rest;
    }

    /// The list `key` is another one now.
    pub(super) fn repoint(&mut self, key: &str, original: &AlbumRef) {
        if let Some(rest) = &mut self.queue
            && rest.key == key
        {
            rest.source = Source::Collection(original.clone());
        }
    }

    pub(super) fn error(&self, key: &str) -> Option<&ApiError> {
        self.error
            .as_ref()
            .filter(|(of, _)| of == key)
            .map(|(_, error)| error)
    }

    pub(super) fn forget_error(&mut self, key: &str) {
        self.error.take_if(|(of, _)| of == key);
    }
}

/// Adds to `tracks` those of `part` it does not have.
pub(super) fn add(tracks: &mut Vec<Track>, part: &[Track]) {
    let mut known: HashSet<_> = tracks.iter().map(Track::key).collect();
    tracks.extend(
        part.iter()
            .filter(|track| known.insert(track.key()))
            .cloned(),
    );
}

impl MusicApp {
    /// The queue starts from the list `key`: what the list has not read yet
    /// belongs to the queue too.
    pub(super) fn rest_of_queue(&self, key: &str, queue: Option<&[Track]>) -> Option<Rest> {
        let page = self.details.get(key)?;
        // A single track, say, was taken out of it.
        (queue?.len() == page.tracks().len()).then_some(())?;
        Rest::of(key, page)
    }

    pub(super) fn wait_for_all(&mut self, key: String, wish: WithAll) {
        self.list_tail.forget_error(&key);
        self.list_tail.waits = Some((key, wish));
    }

    /// The next track is among those the queue has not got yet: it starts as
    /// they come.
    pub(super) fn wait_for_queue(&mut self, ctx: &egui::Context) {
        if let Some(rest) = &self.list_tail.queue {
            let key = rest.key.clone();
            self.list_tail.forget_error(&key);
        }
        self.advance_on_load = true;
        ctx.request_repaint();
    }

    /// The open list is of no use in parts now.
    fn open_list_needs_all(&self) -> bool {
        self.current_sort().active()
            || !self.filter.trim().is_empty()
            // Its rows can be moved, and it is added to, as a whole.
            || self.editable_own_playlist().is_some()
    }

    /// Collects the part that came and asks for the next one. Runs with the
    /// background tick: the queue goes on without the window.
    pub(super) fn poll_list_tail(&mut self, ctx: &egui::Context) {
        self.take_part(ctx);
        let near = std::mem::take(&mut self.list_tail.near);
        if self.list_tail.request.is_none()
            && !self.demo
            && let Some((rest, limit)) = self.wanted_part(near)
        {
            self.ask_for_part(ctx, rest, limit);
        }
    }

    /// Which part is read next, and how much of it. What plays goes first.
    fn wanted_part(&mut self, near: bool) -> Option<(Rest, usize)> {
        let goes_on = |state: &State, rest: &Rest| state.error(&rest.key).is_none();
        let low = self.advance_on_load
            || self
                .playing
                .as_ref()
                .is_some_and(|track| self.play_order.remaining_after(track.key()) < QUEUE_LOW);
        if low
            && let Some(rest) = &self.list_tail.queue
            && goes_on(&self.list_tail, rest)
        {
            return Some((rest.clone(), PART));
        }
        if let Some((key, _)) = &self.list_tail.waits {
            let rest = self
                .details
                .get(key)
                .and_then(|page| Rest::of(key, page))
                .filter(|rest| goes_on(&self.list_tail, rest));
            if rest.is_none() {
                self.list_tail.waits = None;
            }
            return rest.map(|rest| (rest, PART_OF_ALL));
        }
        if self.settings_open {
            return None;
        }
        let key = self.page.detail_key()?;
        let rest = Rest::of(&key, self.details.get(&key)?)?;
        if !goes_on(&self.list_tail, &rest) {
            None
        } else if self.open_list_needs_all() {
            Some((rest, PART_OF_ALL))
        } else {
            near.then_some((rest, PART))
        }
    }

    fn ask_for_part(&mut self, ctx: &egui::Context, rest: Rest, limit: usize) {
        let Some((owner, client)) = self
            .session
            .as_ref()
            .and_then(|session| Some((session.profile.id, session.music.clone()?)))
        else {
            return;
        };
        let canceled = Arc::new(AtomicBool::new(false));
        let worker_cancel = canceled.clone();
        let (sender, receiver) = mpsc::sync_channel(1);
        let ctx = self.repaint_target.with_context(ctx);
        let (source, next) = (rest.source.clone(), rest.next);
        self.workers.retain(|worker| !worker.is_finished());
        match thread::Builder::new()
            .name("vk-list-tail".into())
            .spawn(move || {
                let result = match &source {
                    Source::Owner(id) => {
                        client.owner_tracks(owner, *id, next, limit, &worker_cancel)
                    }
                    Source::Collection(album) => {
                        client.collection_tracks(owner, album, next, limit, &worker_cancel)
                    }
                };
                let _ = sender.send(result);
                ctx.request_repaint();
            }) {
            Ok(worker) => {
                self.workers.push(worker);
                self.list_tail.request = Some(Request {
                    owner,
                    rest,
                    canceled,
                    receiver,
                });
            }
            Err(_) => self.list_tail.error = Some((rest.key, ApiError::Network)),
        }
    }

    fn take_part(&mut self, ctx: &egui::Context) {
        let Some(request) = &self.list_tail.request else {
            return;
        };
        let result = match request.receiver.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => Err(ApiError::Network),
        };
        let request = self.list_tail.request.take().expect("looked at above");
        if self
            .session
            .as_ref()
            .is_none_or(|session| session.profile.id != request.owner)
        {
            return;
        }
        ctx.request_repaint();
        let rest = &request.rest;
        match result {
            Ok(part) => {
                let next = part.next(rest.next);
                self.add_part_to_page(rest, &part, next);
                self.add_part_to_queue(ctx, rest, &part.tracks, next);
                self.list_tail.forget_error(&rest.key);
                if next.is_none()
                    && let Some((key, wish)) =
                        self.list_tail.waits.take_if(|(key, _)| *key == rest.key)
                    && let Some(page) = self.details.get(&key).cloned()
                {
                    match wish {
                        WithAll::PlayNext => self.play_list_next(ctx, page.tracks()),
                        WithAll::Download => self.download_list(ctx, page.tracks()),
                    }
                }
            }
            Err(error @ ApiError::WrongAccount) => {
                self.reset();
                self.auth_error = Some(UiError::Music(error));
            }
            Err(ApiError::Canceled) => {}
            Err(error) => {
                if self.list_tail.queue.as_ref() == Some(rest) {
                    self.advance_on_load = false;
                }
                self.list_tail.waits.take_if(|(key, _)| *key == rest.key);
                self.list_tail.error = Some((rest.key.clone(), error));
            }
        }
    }

    /// A page read again meanwhile goes on from another place: the part is
    /// not for it.
    fn add_part_to_page(&mut self, rest: &Rest, part: &OwnerTracks, next: Option<usize>) {
        let goes_on = |page: &Arc<DetailPage>| Rest::of(&rest.key, page).as_ref() == Some(rest);
        let Some(page) = self.details.get_mut(&rest.key).filter(|page| goes_on(page)) else {
            return;
        };
        match Arc::make_mut(page) {
            DetailPage::Owner(page) => {
                add(&mut page.tracks, &part.tracks);
                page.next_track = next;
                page.track_total = part
                    .total
                    .or(page.track_total)
                    .map(|total| total.max(page.tracks.len()));
            }
            DetailPage::Album(page) | DetailPage::Playlist(page) => {
                add(&mut page.tracks, &part.tracks);
                page.next_track = next;
            }
            DetailPage::Artist(_) => {}
        }
        self.hide_playlist_removals(&rest.key);
        self.apply_playlist_dates();
    }

    fn add_part_to_queue(
        &mut self,
        ctx: &egui::Context,
        rest: &Rest,
        tracks: &[Track],
        next: Option<usize>,
    ) {
        let Some(own) = self.list_tail.queue.as_mut().filter(|own| *own == rest) else {
            return;
        };
        match next {
            Some(next) => own.next = next,
            None => self.list_tail.queue = None,
        }
        if let Some(queue) = &mut self.play_queue {
            add(queue, tracks);
        }
        let keys = self.playback_keys();
        let current = self.playing.as_ref().map(Track::key).or(self.selected);
        self.play_order.complete_source(&keys, current);
        if std::mem::take(&mut self.advance_on_load) {
            self.advance_track(ctx, false);
        }
    }

    /// Under the rows of the open list: the sign that more is on its way, and
    /// what went wrong with it. Says that the end is near.
    pub(super) fn list_end(&mut self, ui: &mut egui::Ui) {
        let Some(key) = self.page.detail_key() else {
            return;
        };
        let Some(page) = self.details.get(&key) else {
            return;
        };
        let arriving = page.unfinished() && self.detail_request.is_some();
        if !arriving && Rest::of(&key, page).is_none() {
            return;
        }
        if let Some(error) = self.list_tail.error(&key) {
            let text = error.localized(self.language);
            ui.add_space(12.0);
            let retry = theme::inset_heading(ui, |ui| {
                ui.add(egui::Label::new(RichText::new(text).color(theme::error())).wrap());
                ui.add_space(6.0);
                ui.button(self.language.text("Повторить", "Retry"))
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .clicked()
            });
            if retry {
                self.list_tail.forget_error(&key);
                self.list_tail.near = true;
                ui.ctx().request_repaint();
            }
            return;
        }
        let (row, _) = ui.allocate_exact_size(
            egui::vec2(ui.available_width(), SIGN_HEIGHT),
            Sense::hover(),
        );
        if ui.is_rect_visible(row) {
            let place =
                egui::Rect::from_center_size(row.center(), egui::Vec2::splat(spinner::SIZE));
            Spinner::new().paint_at(ui, place);
        }
        if !arriving
            && row.top() < ui.clip_rect().bottom() + AHEAD
            && self.list_tail.request.is_none()
        {
            self.list_tail.near = true;
            if self.vk_connected() {
                ui.ctx().request_repaint();
            }
        }
    }
}
