//! My music against VK's own list. VK can answer that a track is back in the
//! library and still leave it out of the list: its row and filled heart would
//! stay here for good. So when VK counts fewer tracks than there are rows,
//! the whole list is read once, and what VK does not list goes.

use super::*;

type Key = (i64, i64);

/// VK gets this long to list what has just been added.
const SETTLE: Duration = Duration::from_secs(10);
/// The next try after VK did not give the list.
const RETRY: Duration = Duration::from_secs(5 * 60);

#[derive(Default)]
pub(super) struct State {
    not_before: Option<Instant>,
    request: Option<Request>,
    /// VK's count and the rows here once a check left them so.
    checked: Option<(usize, usize)>,
}

struct Request {
    owner: i64,
    /// The rows there were when VK was asked: later ones are not judged.
    rows: HashSet<Key>,
    canceled: Arc<AtomicBool>,
    receiver: Receiver<Result<HashSet<Key>, ApiError>>,
}

impl Drop for Request {
    fn drop(&mut self) {
        self.canceled.store(true, Ordering::Release);
    }
}

impl State {
    /// The library has just been changed: an answer on its way is about the
    /// old one.
    pub(super) fn library_changed(&mut self) {
        self.request = None;
        self.not_before = Some(Instant::now() + SETTLE);
    }
}

impl MusicApp {
    pub(super) fn check_library(&mut self, ctx: &egui::Context) {
        if self.library_check.request.is_some() {
            self.poll_library_check(ctx);
            return;
        }
        let rows = self.library.tracks.len();
        let Some(total) = self.library.total.filter(|total| *total < rows) else {
            return;
        };
        if self.demo
            || !self.vk_connected()
            || self.pending.is_some()
            || self.like_request.is_some()
            || self.library_check.checked == Some((total, rows))
        {
            return;
        }
        if let Some(until) = self.library_check.not_before {
            let left = until.saturating_duration_since(Instant::now());
            if !left.is_zero() {
                ctx.request_repaint_after(left);
                return;
            }
        }
        let Some(session) = &self.session else { return };
        let Some(client) = session.music.clone() else {
            return;
        };
        let owner = session.profile.id;
        let canceled = Arc::new(AtomicBool::new(false));
        let worker_cancel = canceled.clone();
        let (sender, receiver) = mpsc::sync_channel(1);
        let worker_ctx = self.repaint_target.with_context(ctx);
        self.library_check.not_before = Some(Instant::now() + RETRY);
        self.workers.retain(|worker| !worker.is_finished());
        if let Ok(worker) = thread::Builder::new()
            .name("vk-library-check".into())
            .spawn(move || {
                let listed =
                    crate::vk::pace::background(|| client.library_keys(owner, &worker_cancel));
                let _ = sender.send(listed);
                worker_ctx.request_repaint();
            })
        {
            self.workers.push(worker);
            self.library_check.request = Some(Request {
                owner,
                rows: self.library.tracks.iter().map(Track::key).collect(),
                canceled,
                receiver,
            });
        }
    }

    fn poll_library_check(&mut self, ctx: &egui::Context) {
        let Some(request) = &self.library_check.request else {
            return;
        };
        let result = match request.receiver.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => Err(ApiError::Network),
        };
        let Some(request) = self.library_check.request.take() else {
            return;
        };
        if self
            .session
            .as_ref()
            .is_none_or(|session| session.profile.id != request.owner)
        {
            return;
        }
        // Without the whole list nothing is known: it is asked for later.
        let Ok(listed) = result else { return };
        let gone: Vec<_> = self
            .library
            .tracks
            .iter()
            .map(Track::key)
            .filter(|key| request.rows.contains(key) && !listed.contains(key))
            .collect();
        if !gone.is_empty() {
            crate::diagnostics::event(
                "library",
                &format!("unlisted_rows_dropped count={}", gone.len()),
            );
            self.detach_library_queue();
            let gone = self.library.take_rows(&gone);
            self.unlike_gone(ctx, gone);
        }
        let rows = self.library.tracks.len();
        self.library_check.checked = self.library.total.map(|total| (total, rows));
        ctx.request_repaint();
    }

    /// VK's list has no such rows: their hearts are empty everywhere.
    pub(super) fn unlike_gone(&mut self, ctx: &egui::Context, gone: Vec<Track>) {
        let keys = |track: &Track| [Some(track.key()), track.library_source_key];
        // Another copy of the same track keeps the heart of its source.
        let kept: HashSet<_> = self
            .library
            .tracks
            .iter()
            .flat_map(keys)
            .flatten()
            .collect();
        let mut gone: HashSet<_> = gone.iter().flat_map(keys).flatten().collect();
        for (alias, owned) in &self.like_aliases {
            if gone.contains(owned) {
                gone.insert(*alias);
            }
        }
        gone.retain(|key| !kept.contains(key));
        self.like_aliases
            .retain(|alias, owned| !gone.contains(alias) && !gone.contains(owned));
        self.update_known_tracks(|track| {
            if gone.contains(&track.key())
                || track
                    .library_source_key
                    .is_some_and(|key| gone.contains(&key))
            {
                track.library_liked = Some(false);
            }
        });
        self.track_view_cache.invalidate();
        self.save_library(ctx);
        self.save_recent(ctx);
        self.synchronize_order();
    }
}

#[cfg(test)]
mod tests;
