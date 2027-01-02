//! "Удалить из плейлиста": the row leaves the open playlist at once and a
//! notice offers Undo. VK is asked only after the notice ends, so Undo just
//! puts the row back and nothing is sent.
use super::*;
use std::sync::Weak;

/// How long the removal notice, and with it Undo, stays.
const UNDO_TIME: Duration = Duration::from_secs(5);
const WORKER: &str = "vk-playlist-remove";

#[derive(Clone)]
pub(super) struct Removal {
    owner: i64,
    playlist: AlbumRef,
    track: Track,
    index: usize,
    pub(super) until: Instant,
    /// Alive until VK answers the removal or it is given up.
    unsettled: Option<Arc<()>>,
}

impl Removal {
    fn is_from(&self, playlist: &AlbumRef) -> bool {
        (self.playlist.owner_id, self.playlist.id) == (playlist.owner_id, playlist.id)
    }
}

/// The removals an addition to the same playlist goes after.
pub(super) struct Earlier(Vec<Weak<()>>);

impl Earlier {
    /// For the addition's worker: returns once VK has answered them all.
    pub(super) fn wait(&self, canceled: &AtomicBool) {
        while self.0.iter().any(|removal| removal.strong_count() > 0)
            && !canceled.load(Ordering::Acquire)
        {
            thread::sleep(Duration::from_millis(20));
        }
    }
}

pub(super) struct Request {
    removal: Removal,
    unsettled: Weak<()>,
    canceled: Arc<AtomicBool>,
    receiver: Receiver<Result<(), ApiError>>,
}

#[derive(Default)]
pub(super) struct State {
    pub(super) pending: Option<Removal>,
    /// Removals past their Undo, sent one after another.
    waiting: std::collections::VecDeque<Removal>,
    request: Option<Request>,
}

impl State {
    /// Account changes drop an unsent removal and cancel a sent one.
    pub(super) fn reset(&mut self) {
        self.pending = None;
        self.waiting.clear();
        if let Some(request) = self.request.take() {
            request.canceled.store(true, Ordering::Release);
        }
    }
}

impl MusicApp {
    /// The open playlist a row can be removed from: the account's own or
    /// one VK lets it edit.
    pub(super) fn removable_playlist(&self, track: &Track) -> Option<AlbumRef> {
        if self.demo {
            return None;
        }
        let reference = &self.editable_own_playlist()?;
        let page = self.details.get(&self.page.detail_key()?)?;
        let DetailPage::Playlist(data) = page.as_ref() else {
            return None;
        };
        data.tracks
            .iter()
            .any(|row| row.key() == track.key())
            .then(|| reference.clone())
    }

    pub(super) fn remove_from_playlist(
        &mut self,
        ctx: &egui::Context,
        track: &Track,
        playlist: AlbumRef,
    ) {
        let Some(owner) = self.session.as_ref().map(|session| session.profile.id) else {
            return;
        };
        // An earlier removal is sent now; this one gets the notice.
        self.send_playlist_removal();
        let Some(index) = self.playlist_rows(&playlist, |tracks| {
            let index = tracks.iter().position(|row| row.key() == track.key())?;
            tracks.remove(index);
            Some(index)
        }) else {
            return;
        };
        let until = Instant::now() + UNDO_TIME;
        self.playlist_removal.pending = Some(Removal {
            owner,
            playlist,
            track: track.clone(),
            index,
            until,
            unsettled: Some(Arc::default()),
        });
        self.track_menu_notice = Some((
            self.language
                .text("Трек удалён из плейлиста", "Removed from playlist")
                .into(),
            until,
        ));
        ctx.request_repaint_after(UNDO_TIME);
    }

    /// Undo in the notice: the row returns to its place, VK is never asked.
    pub(super) fn undo_playlist_removal(&mut self) {
        if let Some(removal) = self.playlist_removal.pending.take() {
            self.restore_playlist_row(&removal, self.playlist_removal.waiting.len());
        }
    }

    /// The track is added back to the playlist VK was not asked to remove it
    /// from yet: it stays there, and nothing has to be sent.
    pub(super) fn take_back_playlist_removal(
        &mut self,
        playlist: &AlbumRef,
        track: (i64, i64),
    ) -> bool {
        let state = &mut self.playlist_removal;
        let same = |removal: &Removal| removal.is_from(playlist) && removal.track.key() == track;
        if state.pending.as_ref().is_some_and(same) {
            self.undo_playlist_removal();
            return true;
        }
        let Some(place) = state.waiting.iter().position(same) else {
            return false;
        };
        if let Some(removal) = state.waiting.remove(place) {
            self.restore_playlist_row(&removal, place);
        }
        true
    }

    /// Something is about to be added to the playlist: what was removed from
    /// it before goes to VK first. The same recording can have another ID,
    /// and a late removal would take the added track away.
    pub(super) fn settle_playlist_removals(&mut self, playlist: &AlbumRef) -> Earlier {
        let state = &self.playlist_removal;
        if state.pending.as_ref().is_some_and(|r| r.is_from(playlist)) {
            self.send_playlist_removal();
        }
        let state = &self.playlist_removal;
        let sent = state.request.iter();
        let sent = sent.filter(|request| request.removal.is_from(playlist));
        let waiting = state.waiting.iter().filter(|r| r.is_from(playlist));
        Earlier(
            sent.map(|request| request.unsettled.clone())
                .chain(waiting.filter_map(|r| r.unsettled.as_ref().map(Arc::downgrade)))
                .collect(),
        )
    }

    /// Sends the removal once its notice has ended. Runs without the window.
    pub(super) fn poll_playlist_removal(&mut self, ctx: &egui::Context) {
        if let Some(request) = &self.playlist_removal.request {
            let result = match request.receiver.try_recv() {
                Ok(result) => Some(result),
                Err(TryRecvError::Empty) => None,
                Err(TryRecvError::Disconnected) => Some(Err(ApiError::Network)),
            };
            if let Some(result) = result {
                let request = self.playlist_removal.request.take().unwrap();
                let current = self.session.as_ref().map(|session| session.profile.id)
                    == Some(request.removal.owner);
                if current && !request.canceled.load(Ordering::Acquire) {
                    match result {
                        Ok(()) => self.load_playlists(ctx, true),
                        Err(ApiError::Canceled) => {}
                        Err(error) => {
                            self.restore_playlist_row(&request.removal, 0);
                            self.track_menu_error = Some(error);
                        }
                    }
                }
            }
        }
        if self
            .playlist_removal
            .pending
            .as_ref()
            .is_some_and(|removal| Instant::now() >= removal.until)
        {
            self.send_playlist_removal();
        } else {
            self.send_waiting_removal();
        }
    }

    /// Ends the Undo of the last removal and sends it, after the ones still
    /// on their way.
    fn send_playlist_removal(&mut self) {
        let ended = self.playlist_removal.pending.take();
        self.playlist_removal.waiting.extend(ended);
        self.send_waiting_removal();
    }

    /// The application is closing: every removal is sent, in order. The last
    /// one is awaited with the other workers.
    pub(super) fn send_all_playlist_removals(&mut self) {
        let ended = self.playlist_removal.pending.take();
        self.playlist_removal.waiting.extend(ended);
        while !self.playlist_removal.waiting.is_empty() {
            for worker in self
                .workers
                .extract_if(.., |worker| worker.thread().name() == Some(WORKER))
            {
                let _ = worker.join();
            }
            self.playlist_removal.request = None;
            self.send_waiting_removal();
        }
    }

    fn send_waiting_removal(&mut self) {
        if self.playlist_removal.request.is_some() {
            return;
        }
        let Some(mut removal) = self.playlist_removal.waiting.pop_front() else {
            return;
        };
        let client = self
            .session
            .as_ref()
            .filter(|session| session.profile.id == removal.owner)
            .and_then(|session| session.music.clone());
        let Some(client) = client else {
            self.restore_playlist_row(&removal, 0);
            return;
        };
        let canceled = Arc::new(AtomicBool::new(false));
        let worker_cancel = canceled.clone();
        let (sender, receiver) = mpsc::sync_channel(1);
        let repaint = self.repaint_target.clone();
        let (owner, playlist, key) = (removal.owner, removal.playlist.clone(), removal.track.key());
        // The worker's own: on exit nobody takes its answer.
        let settled = removal.unsettled.take();
        let unsettled = settled.as_ref().map(Arc::downgrade).unwrap_or_default();
        self.workers.retain(|worker| !worker.is_finished());
        match thread::Builder::new().name(WORKER.into()).spawn(move || {
            let result = client.remove_from_playlist(owner, &playlist, key, &worker_cancel);
            let _ = sender.send(result);
            drop(settled);
            repaint.request_repaint();
        }) {
            Ok(worker) => {
                self.workers.push(worker);
                self.playlist_removal.request = Some(Request {
                    removal,
                    unsettled,
                    canceled,
                    receiver,
                });
            }
            Err(_) => {
                self.restore_playlist_row(&removal, 0);
                self.track_menu_error = Some(ApiError::Network);
            }
        }
    }

    /// A page just loaded still lists the tracks VK was not asked to remove
    /// yet, or was asked only now.
    pub(super) fn hide_playlist_removals(&mut self, page: &str) {
        let state = &self.playlist_removal;
        let removals: Vec<_> = state
            .request
            .iter()
            .map(|request| &request.removal)
            .chain(&state.waiting)
            .chain(&state.pending)
            .map(|removal| (removal.playlist.clone(), removal.track.key()))
            .filter(|(playlist, _)| {
                MusicPage::Playlist(playlist.clone())
                    .detail_key()
                    .as_deref()
                    == Some(page)
            })
            .collect();
        for (playlist, key) in removals {
            self.playlist_rows(&playlist, |tracks| {
                let index = tracks.iter().position(|row| row.key() == key)?;
                tracks.remove(index);
                Some(())
            });
        }
    }

    /// Puts a row back among the ones still there. The waiting removals from
    /// `later` on and the one with Undo came after it.
    fn restore_playlist_row(&mut self, removal: &Removal, later: usize) {
        let mut place = removal.index;
        let state = &mut self.playlist_removal;
        let later = state.waiting.iter_mut().skip(later);
        for other in later.chain(&mut state.pending) {
            if !other.is_from(&removal.playlist) {
                continue;
            }
            if other.index < place {
                place -= 1;
            } else {
                other.index += 1;
            }
        }
        self.playlist_rows(&removal.playlist, |tracks| {
            if tracks.iter().any(|row| row.key() == removal.track.key()) {
                return None;
            }
            tracks.insert(place.min(tracks.len()), removal.track.clone());
            Some(())
        });
    }

    /// Edits the rows of a loaded playlist page and its reported count.
    fn playlist_rows<T>(
        &mut self,
        playlist: &AlbumRef,
        edit: impl FnOnce(&mut Vec<Track>) -> Option<T>,
    ) -> Option<T> {
        let key = MusicPage::Playlist(playlist.clone()).detail_key()?;
        let page = self.details.get_mut(&key)?;
        let DetailPage::Playlist(data) = Arc::make_mut(page) else {
            return None;
        };
        let before = data.tracks.len();
        let result = edit(&mut data.tracks)?;
        let after = data.tracks.len();
        if let Some(total) = &mut data.total_tracks {
            *total = (*total + after).saturating_sub(before);
        }
        self.track_view_cache.invalidate();
        Some(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::tests::{page, search_test_app};
    use crate::vk::api::{AlbumPage, AlbumStats};

    fn open_playlist(app: &mut MusicApp, ids: &[i64]) -> AlbumRef {
        app.demo = false;
        let album = AlbumRef {
            owner_id: 42,
            id: 7,
            title: "Mine".into(),
            access_key: None,
            cover_url: None,
        };
        app.page = MusicPage::Playlist(album.clone());
        app.editable_playlists.push(album.clone());
        app.details.insert(
            app.page.detail_key().unwrap(),
            Arc::new(DetailPage::Playlist(AlbumPage {
                unfinished: false,
                next_track: None,
                kind: Default::default(),
                album: album.clone(),
                artists: Vec::new(),
                year: None,
                description: None,
                creator: None,
                tracks: page(ids.len(), ids).items,
                total_tracks: Some(ids.len()),
                stats: AlbumStats::default(),
            })),
        );
        album
    }

    /// Signed in with a client of another account, which refuses to send
    /// anything for this one.
    fn connect(app: &mut MusicApp) {
        app.library.exhausted = true;
        app.session.as_mut().unwrap().music = Some(ApiClient::synthetic_for(43));
    }

    fn rows(app: &MusicApp) -> (Vec<i64>, Option<usize>) {
        let DetailPage::Playlist(data) = app.details[&app.page.detail_key().unwrap()].as_ref()
        else {
            panic!()
        };
        (
            data.tracks.iter().map(|track| track.id).collect(),
            data.total_tracks,
        )
    }

    #[test]
    fn removal_waits_for_the_notice_and_undo_puts_the_row_back_without_vk() {
        let ctx = egui::Context::default();
        let mut app = search_test_app(&ctx);
        let album = open_playlist(&mut app, &[1, 2, 3]);
        let track = page(3, &[1, 2, 3]).items.remove(1);
        assert_eq!(app.removable_playlist(&track), Some(album.clone()));
        app.remove_from_playlist(&ctx, &track, album.clone());
        assert_eq!(rows(&app), (vec![1, 3], Some(2)));
        let until = app.playlist_removal.pending.as_ref().unwrap().until;
        assert_eq!(app.track_menu_notice.as_ref().unwrap().1, until);
        assert!(app.removable_playlist(&track).is_none());
        // Polling before the deadline sends nothing.
        app.poll_playlist_removal(&ctx);
        assert!(app.playlist_removal.request.is_none() && app.workers.is_empty());
        app.undo_playlist_removal();
        assert_eq!(rows(&app), (vec![1, 2, 3], Some(3)));
        assert!(app.playlist_removal.pending.is_none());
        assert!(app.workers.is_empty(), "Undo never reaches VK");
    }

    #[test]
    fn followed_playlists_listed_under_the_account_offer_no_removal_or_drag() {
        let ctx = egui::Context::default();
        let mut app = search_test_app(&ctx);
        let album = open_playlist(&mut app, &[1, 2]);
        let track = page(2, &[1, 2]).items.remove(0);
        assert_eq!(app.removable_playlist(&track), Some(album));
        // VK lists a followed playlist under the account's own ID, but
        // without edit rights: it is someone else's playlist.
        app.editable_playlists.clear();
        assert!(app.own_playlist().is_some());
        assert!(app.editable_own_playlist().is_none());
        assert!(app.removable_playlist(&track).is_none());
        assert!(!app.playlist_reorderable());
    }

    #[test]
    fn failed_or_signed_out_removals_return_the_row_and_reset_drops_them() {
        let ctx = egui::Context::default();
        let mut app = search_test_app(&ctx);
        let album = open_playlist(&mut app, &[1, 2, 3]);
        let track = page(3, &[1, 2, 3]).items.remove(0);
        app.remove_from_playlist(&ctx, &track, album.clone());
        let removal = app.playlist_removal.pending.take().unwrap();
        let (sender, receiver) = mpsc::sync_channel(1);
        sender.send(Err(ApiError::Network)).ok().unwrap();
        app.playlist_removal.request = Some(Request {
            removal: removal.clone(),
            unsettled: Weak::new(),
            canceled: Arc::new(AtomicBool::new(false)),
            receiver,
        });
        app.poll_playlist_removal(&ctx);
        assert_eq!(rows(&app), (vec![1, 2, 3], Some(3)));
        assert_eq!(app.track_menu_error, Some(ApiError::Network));
        // The test session has no VK client: sending restores the row.
        app.remove_from_playlist(&ctx, &track, album);
        app.playlist_removal.pending.as_mut().unwrap().until = Instant::now();
        app.poll_playlist_removal(&ctx);
        assert_eq!(rows(&app), (vec![1, 2, 3], Some(3)));
        app.playlist_removal.pending = Some(removal);
        app.reset();
        assert!(app.playlist_removal.pending.is_none());
    }

    /// Three tracks removed one right after another, VK still busy with the
    /// first: the second waits for its turn (here it cannot be sent, so its
    /// row returns) instead of being forgotten.
    #[test]
    fn a_removal_waiting_for_an_earlier_one_is_not_forgotten() {
        let ctx = egui::Context::default();
        let mut app = search_test_app(&ctx);
        let album = open_playlist(&mut app, &[1, 2, 3]);
        app.session.as_mut().unwrap().music = None;
        let tracks = page(3, &[1, 2, 3]).items;
        app.remove_from_playlist(&ctx, &tracks[0], album.clone());
        let removal = app.playlist_removal.pending.take().unwrap();
        let (sender, receiver) = mpsc::sync_channel(1);
        app.playlist_removal.request = Some(Request {
            removal,
            unsettled: Weak::new(),
            canceled: Arc::default(),
            receiver,
        });
        app.remove_from_playlist(&ctx, &tracks[1], album.clone());
        app.remove_from_playlist(&ctx, &tracks[2], album);
        assert_eq!(rows(&app).0, Vec::<i64>::new());
        sender.send(Ok(())).unwrap();
        app.poll_playlist_removal(&ctx);
        assert_eq!(rows(&app).0, [2]);
        assert!(app.playlist_removal.pending.is_some(), "the third has Undo");
    }

    /// A reload of the playlist still lists a track whose removal VK has not
    /// been asked for yet.
    #[test]
    fn a_reload_during_undo_does_not_bring_the_row_back() {
        let ctx = egui::Context::default();
        let mut app = search_test_app(&ctx);
        let album = open_playlist(&mut app, &[1, 2, 3]);
        let key = app.page.detail_key().unwrap();
        let fresh = app.details[&key].as_ref().clone();
        let track = page(3, &[1, 2, 3]).items.remove(1);
        app.remove_from_playlist(&ctx, &track, album);
        let (sender, receiver) = mpsc::sync_channel(1);
        sender.send(Ok(fresh)).ok().unwrap();
        app.detail_request = Some(DetailRequest {
            owner: 42,
            key,
            canceled: Arc::default(),
            receiver,
        });
        app.poll_detail(&ctx);
        assert_eq!(rows(&app), (vec![1, 3], Some(2)));
        app.undo_playlist_removal();
        assert_eq!(rows(&app), (vec![1, 2, 3], Some(3)));
    }

    /// VK was not asked for the removal yet: adding the track back just
    /// keeps it, as Undo does.
    #[test]
    fn a_track_added_back_before_its_removal_is_sent_stays() {
        let ctx = egui::Context::default();
        let mut app = search_test_app(&ctx);
        let album = open_playlist(&mut app, &[1, 2, 3]);
        connect(&mut app);
        let tracks = page(3, &[1, 2, 3]).items;
        // One still offers Undo, one waits for an earlier removal.
        let (_busy, receiver) = mpsc::sync_channel(1);
        app.remove_from_playlist(&ctx, &tracks[2], album.clone());
        let removal = app.playlist_removal.pending.take().unwrap();
        app.playlist_removal.request = Some(Request {
            removal,
            unsettled: Weak::new(),
            canceled: Arc::default(),
            receiver,
        });
        app.remove_from_playlist(&ctx, &tracks[0], album.clone());
        app.remove_from_playlist(&ctx, &tracks[1], album.clone());
        for track in &tracks[..2] {
            app.add_track_to_playlist(&ctx, track.clone(), album.clone());
            assert!(app.playlist_add_request.is_none(), "nothing to ask VK for");
        }
        assert_eq!(rows(&app), (vec![1, 2], Some(2)));
        assert!(app.playlist_removal.pending.is_none());
        assert!(app.playlist_removal.waiting.is_empty());
    }

    /// The same recording may come back under another ID, or while VK is
    /// already removing it: what was pressed last is sent last.
    #[test]
    fn an_addition_waits_for_the_removals_pressed_before_it() {
        let ctx = egui::Context::default();
        let mut app = search_test_app(&ctx);
        let album = open_playlist(&mut app, &[1, 2, 3]);
        connect(&mut app);
        let tracks = page(3, &[1, 2, 3]).items;
        // VK is busy with the first removal, the second still offers Undo.
        app.remove_from_playlist(&ctx, &tracks[0], album.clone());
        let mut removal = app.playlist_removal.pending.take().unwrap();
        let busy = removal.unsettled.take().unwrap();
        let (sender, receiver) = mpsc::sync_channel(1);
        app.playlist_removal.request = Some(Request {
            removal,
            unsettled: Arc::downgrade(&busy),
            canceled: Arc::default(),
            receiver,
        });
        app.remove_from_playlist(&ctx, &tracks[1], album.clone());
        // Another playlist does not wait.
        let mut elsewhere = album.clone();
        elsewhere.id = 8;
        assert!(app.settle_playlist_removals(&elsewhere).0.is_empty());
        assert!(app.playlist_removal.pending.is_some(), "Undo stays");
        app.add_track_to_playlist(&ctx, tracks[0].clone(), album);
        assert!(app.playlist_removal.pending.is_none(), "goes first");
        // The client belongs to another account: it refuses at once, so an
        // answer means the addition did not wait.
        let added = |app: &MusicApp, time| {
            let request = app.playlist_add_request.as_ref().unwrap();
            request.receiver.recv_timeout(time).is_ok()
        };
        assert!(!added(&app, Duration::from_millis(100)));
        sender.send(Ok(())).unwrap();
        drop(busy);
        assert!(
            !added(&app, Duration::from_millis(100)),
            "the second is left"
        );
        app.poll_playlist_removal(&ctx);
        assert!(added(&app, Duration::from_secs(10)));
    }
}
