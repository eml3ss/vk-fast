//! What is listened to, told to VK for its recommendations while the user has
//! that turned on. It watches the player rather than the buttons, so hot keys,
//! the tray and tracks that follow by themselves count alike.
use super::*;
use crate::vk::api::{ListeningEvent, Reason};
use std::time::{SystemTime, UNIX_EPOCH};

/// Events gather this long before they are sent: quick skips go together.
const GATHER: Duration = Duration::from_millis(1500);
/// The most of them in one request; the oldest give way.
const MOST: usize = 64;

/// The track VK was told of last.
#[derive(Clone, Debug, PartialEq)]
struct Heard {
    track: (i64, i64),
    playlist: Option<(i64, i64)>,
    /// Tells a track that starts again from the same one going on.
    turn: u64,
    began: i64,
    position: f64,
    paused: bool,
}

/// What the player does now.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Now {
    Plays((i64, i64), f64),
    Paused((i64, i64), f64),
    /// The track has ended and nothing follows, or the player was stopped.
    Silent(Reason),
    /// Something is on its way: nothing is known yet.
    Between,
}

#[derive(Default)]
pub(super) struct State {
    heard: Option<Heard>,
    turn: u64,
    /// Why the next track will begin, said by what leads to it.
    hint: Option<Reason>,
    reason: Option<Reason>,
    gathered: Vec<ListeningEvent>,
    due: Option<Instant>,
}

impl State {
    fn tell(&mut self, heard: &Heard, started: bool, reason: Reason, previous: Option<&Heard>) {
        if self.gathered.len() == MOST {
            self.gathered.remove(0);
        }
        self.gathered.push(ListeningEvent {
            started,
            track: heard.track,
            playlist: heard.playlist,
            position: heard.position.max(0.0) as u32,
            reason,
            began: heard.began,
            previous: previous.map(|previous| previous.track),
            previous_playlist: previous.and_then(|previous| previous.playlist),
        });
    }

    fn observe(&mut self, now: Now, playlist: Option<(i64, i64)>, clock: i64) {
        let same = |heard: &Heard, track, turn| heard.track == track && heard.turn == turn;
        match now {
            Now::Between => {}
            Now::Plays(track, position) => {
                let turn = self.turn;
                match self.heard.take() {
                    Some(mut heard) if same(&heard, track, turn) => {
                        heard.position = position;
                        if std::mem::take(&mut heard.paused) {
                            self.tell(&heard, true, Reason::Continue, None);
                        }
                        self.heard = Some(heard);
                    }
                    before => {
                        let reason = self.reason.take().unwrap_or(Reason::New);
                        if let Some(before) = before.as_ref().filter(|before| !before.paused) {
                            self.tell(before, false, reason, None);
                        }
                        let heard = Heard {
                            track,
                            playlist,
                            turn,
                            began: clock,
                            position,
                            paused: false,
                        };
                        self.tell(&heard, true, reason, before.as_ref());
                        self.heard = Some(heard);
                    }
                }
            }
            Now::Paused(track, position) => {
                let turn = self.turn;
                if let Some(mut heard) = self.heard.take() {
                    if same(&heard, track, turn) && !heard.paused {
                        heard.position = position;
                        heard.paused = true;
                        self.tell(&heard, false, Reason::Pause, None);
                    }
                    self.heard = Some(heard);
                }
            }
            Now::Silent(reason) => {
                self.hint = None;
                if let Some(heard) = self.heard.take().filter(|heard| !heard.paused) {
                    self.tell(&heard, false, reason, None);
                }
            }
        }
    }
}

impl MusicApp {
    /// The next track begins because of this.
    pub(super) fn listening_hint(&mut self, reason: Reason) {
        self.listening.hint = Some(reason);
    }

    /// Another track is about to take the player: where the one heard is now
    /// is known for the last time. In the tray nothing else asks for minutes.
    pub(super) fn listening_changes(&mut self) {
        self.listening.reason = self.listening.hint.take();
        self.listening_position();
    }

    pub(super) fn listening_position(&mut self) {
        if self.playback_pending.is_none()
            && self.resume_position.is_none()
            && let Some(heard) = &mut self.listening.heard
            && !heard.paused
            && self.playing.as_ref().map(Track::key) == Some(heard.track)
        {
            let position = self.player.snapshot().position;
            if position.is_finite() && position > 0.0 {
                heard.position = position;
            }
        }
    }

    /// The track plays from its start: again, if it is the one heard.
    pub(super) fn listening_starts(&mut self) {
        self.listening.turn = self.listening.turn.wrapping_add(1);
    }

    fn listening_now(&self) -> Now {
        // The device that plays counts it.
        if self.plays_elsewhere() {
            return Now::Silent(Reason::Stop);
        }
        let Some(track) = self.playing.as_ref().map(Track::key) else {
            return Now::Silent(Reason::Stop);
        };
        if self.playback_pending.is_some() || self.resume_position.is_some() {
            return Now::Between;
        }
        let snapshot = self.player.snapshot();
        // A file of this computer is no business of VK's.
        if crate::audio::local_music::is_local_key(track) {
            return Now::Silent(self.listening.reason.unwrap_or(Reason::Next));
        }
        match snapshot.state {
            PlaybackState::Playing => Now::Plays(track, snapshot.position),
            PlaybackState::Paused => Now::Paused(track, snapshot.position),
            PlaybackState::Ended if !self.shows_pause() => Now::Silent(Reason::Next),
            PlaybackState::Failed(_) if !self.shows_pause() => Now::Silent(Reason::Stop),
            _ => Now::Between,
        }
    }

    /// The playlist or album the queue is from.
    fn listening_playlist(&self) -> Option<(i64, i64)> {
        let origin = self.queue_origin.as_deref()?;
        let (kind, id) = origin.split_once(':')?;
        if !matches!(kind, "playlist" | "friend-playlist" | "album") {
            return None;
        }
        let (owner, id) = id.split_once('_')?;
        Some((owner.parse().ok()?, id.parse().ok()?))
    }

    pub(super) fn poll_listening(&mut self, ctx: &egui::Context) {
        if !self.share_listening || self.session.is_none() || self.demo {
            // Turned off: what was not sent yet is not sent at all.
            self.listening = State::default();
            return;
        }
        let clock = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |time| time.as_secs() as i64);
        let (now, playlist) = (self.listening_now(), self.listening_playlist());
        self.listening.observe(now, playlist, clock);
        if self.listening.gathered.is_empty() {
            return;
        }
        let at = Instant::now();
        let due = *self.listening.due.get_or_insert(at + GATHER);
        if at < due {
            ctx.request_repaint_after(due - at);
            return;
        }
        self.listening.due = None;
        let events = std::mem::take(&mut self.listening.gathered);
        self.send_listening(events);
    }

    /// Fire and forget: a failure never touches playback and is not repeated.
    fn send_listening(&mut self, events: Vec<ListeningEvent>) {
        let Some(session) = self.session.as_ref().filter(|_| !cfg!(test)) else {
            return;
        };
        let Some(client) = session.music.clone() else {
            return;
        };
        let owner = session.profile.id;
        if let Ok(worker) = thread::Builder::new()
            .name("vk-listening".into())
            .spawn(move || {
                let told = crate::vk::pace::background(|| {
                    client.track_events(owner, &events, &AtomicBool::new(false))
                });
                crate::diagnostics::event(
                    "listening",
                    &match told {
                        Ok(()) => format!("told of {} events", events.len()),
                        Err(_) => "failed".to_owned(),
                    },
                );
            })
        {
            self.workers.push(worker);
        }
    }
}

#[cfg(test)]
mod tests;
