//! Tells VK what is listened to, for its recommendations: the player's events
//! of `stats.trackEvents`. Nothing depends on the answer, and what VK did not
//! take is not told again.
use super::*;

/// Why a track began or stopped.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reason {
    /// Chosen by the user.
    New,
    /// The one after, by itself or by the button.
    Next,
    Previous,
    Pause,
    /// On after a pause.
    Continue,
    Stop,
}

impl Reason {
    fn name(self) -> &'static str {
        match self {
            Self::New => "new",
            Self::Next => "next",
            Self::Previous => "prev",
            Self::Pause => "pause",
            Self::Continue => "continue",
            Self::Stop => "stop",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ListeningEvent {
    /// It began rather than stopped.
    pub started: bool,
    pub track: (i64, i64),
    /// The playlist or album it is played from.
    pub playlist: Option<(i64, i64)>,
    /// How far into the track this is, in seconds.
    pub position: u32,
    pub reason: Reason,
    /// When the track began, in Unix seconds.
    pub began: i64,
    /// The track before it and that one's playlist, when it follows another.
    pub previous: Option<(i64, i64)>,
    pub previous_playlist: Option<(i64, i64)>,
}

fn pair((owner, id): (i64, i64)) -> String {
    format!("{owner}_{id}")
}

/// The event as VK's players write it. Some fields are always the same there.
pub(super) fn event_json(event: &ListeningEvent, track_code: Option<&str>, uuid: i32) -> Value {
    let mut value = serde_json::json!({
        "e": if event.started { "music_start_playback" } else { "music_stop_playback" },
        "audio_id": pair(event.track),
        "source": "other",
        "streaming_type": "online",
        "duration": event.position,
        "repeat": "all",
        "state": "app",
        "uuid": uuid,
        "shuffle": 0,
        "reason": event.reason.name(),
        "start_time": event.began,
        "playback_started_at": event.position,
    });
    let mut add = |name: &str, text: Option<String>| {
        if let Some(text) = text {
            value[name] = Value::String(text);
        }
    };
    add("playlist_id", event.playlist.map(pair));
    add("track_code", track_code.map(str::to_owned));
    if event.started {
        add("prev_audio_id", event.previous.map(pair));
        add("prev_playlist_id", event.previous_playlist.map(pair));
    }
    value
}

impl ApiClient {
    pub fn track_events(
        &self,
        expected_owner: i64,
        events: &[ListeningEvent],
        canceled: &AtomicBool,
    ) -> Result<(), ApiError> {
        let generation = self.home_owner(expected_owner, canceled)?;
        let events: Vec<Value> = {
            let state = self.state.lock().map_err(|_| ApiError::Unverified)?;
            events
                .iter()
                .map(|event| {
                    let info = state.streams.get(&event.track);
                    let code = info.and_then(|info| info.track_code.as_deref());
                    let mut bytes = [0_u8; 4];
                    // Only tells the events apart: zero does no harm.
                    let _ = getrandom::fill(&mut bytes);
                    event_json(event, code, i32::from_le_bytes(bytes))
                })
                .collect()
        };
        self.detail_request(
            expected_owner,
            generation,
            "stats.trackEvents",
            vec![("events", Value::Array(events).to_string())],
            canceled,
        )?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn events_have_the_fields_vk_takes_and_no_keys() {
        let mut event = ListeningEvent {
            started: true,
            track: (-2001, 11),
            playlist: Some((-2000, 5)),
            position: 0,
            reason: Reason::Next,
            began: 1_700_000_000,
            previous: Some((42, 7)),
            previous_playlist: None,
        };
        let value = event_json(&event, Some("synthetic-code"), -5);
        assert_eq!(
            value,
            serde_json::json!({
                "e": "music_start_playback", "audio_id": "-2001_11", "source": "other",
                "streaming_type": "online", "duration": 0, "repeat": "all", "state": "app",
                "uuid": -5, "shuffle": 0, "reason": "next", "start_time": 1_700_000_000,
                "playback_started_at": 0, "playlist_id": "-2000_5",
                "track_code": "synthetic-code", "prev_audio_id": "42_7",
            })
        );
        event.started = false;
        event.position = 47;
        event.playlist = None;
        let value = event_json(&event, None, 1);
        assert_eq!(value["e"], "music_stop_playback");
        assert_eq!(value["duration"], 47);
        for absent in ["playlist_id", "track_code", "prev_audio_id"] {
            assert!(value.get(absent).is_none(), "{absent}");
        }
    }
}
