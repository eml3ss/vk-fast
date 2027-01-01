//! VK Mix and the mixes by track, playlist and catalog: settings,
//! tuning and continuation batches.

use super::*;

/// How many times one mix continuation asks VK while it repeats the batch
/// it just sent, and the pause before asking again.
pub(super) const MIX_ASKS: usize = 2;

#[cfg(not(any(test, feature = "testing")))]
pub(super) const MIX_REPEAT_PAUSE: Duration = Duration::from_millis(1500);

#[cfg(any(test, feature = "testing"))]
pub(super) const MIX_REPEAT_PAUSE: Duration = Duration::from_millis(1);

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum MixSource {
    #[default]
    Personal,
    Track((i64, i64)),
    Playlist((i64, i64)),
    /// A Home catalog tile; its parameters travel with the request.
    Catalog(u64),
    /// VK Mix with the user's settings; the id is the tuning's own.
    Tuned(u64),
}

impl MixSource {
    pub(super) fn params(self) -> Vec<(&'static str, String)> {
        match self {
            Self::Personal => vec![("mix_id", "vk_mix".into())],
            Self::Track((owner, audio)) => vec![
                ("mix_id", "track_mix".into()),
                ("entity_id", format!("{owner}_{audio}")),
            ],
            Self::Playlist((owner, playlist)) => vec![
                ("mix_id", "playlist_mix".into()),
                ("entity_id", format!("{owner}_{playlist}")),
            ],
            Self::Catalog(_) | Self::Tuned(_) => Vec::new(),
        }
    }
}

// No Debug: web tokens are credentials and only live in this verified client.
#[derive(Clone)]
pub(super) struct MixSession {
    pub(super) token: Zeroizing<String>,
    pub(super) expires: i64,
    pub(super) api_host: &'static str,
    pub(super) previous_batch: Vec<(i64, i64)>,
    pub(super) previous_source: MixSource,
}

impl MixSession {
    /// A session that starts its mixes anew.
    pub(super) fn with_token(token: Zeroizing<String>) -> Self {
        Self {
            token,
            expires: now() + 3600,
            api_host: tokens::API_HOST,
            previous_batch: Vec::new(),
            previous_source: MixSource::Personal,
        }
    }
}

pub(super) fn parse_mix_settings(text: &str) -> Result<MixSettings, ApiError> {
    let value: Value = serde_json::from_str(text).map_err(|_| ApiError::Format)?;
    if let Some(error) = value.get("error") {
        return Err(method_error("audio.getStreamMixSettings", error));
    }
    let settings = value
        .get("response")
        .ok_or(ApiError::Format)?
        .get("settings");
    let Some(settings) = settings.filter(|settings| !settings.is_null()) else {
        return Ok(MixSettings::default());
    };
    let text = |value: &Value, key: &str, limit: usize| {
        value
            .get(key)
            .and_then(|value| {
                value
                    .as_str()
                    .map(str::to_owned)
                    .or_else(|| number(value).map(|n| n.to_string()))
            })
            .map(|text| html_escape::decode_html_entities(text.trim()).into_owned())
            .filter(|text| {
                !text.is_empty() && text.len() <= limit && !text.chars().any(char::is_control)
            })
    };
    let categories = settings
        .get("mix_categories")
        .and_then(Value::as_array)
        .ok_or(ApiError::Format)?
        .iter()
        .take(16)
        .filter_map(|category| {
            let pictured = category.get("type").and_then(Value::as_str)
                == Some("pictured_button_horizontal_group");
            let options: Vec<MixOption> = category
                .get("options")?
                .as_array()?
                .iter()
                .take(64)
                .filter_map(|option| {
                    let icon_url = if pictured {
                        option
                            .get("icon")
                            .and_then(Value::as_str)
                            .and_then(valid_cover_url)
                    } else {
                        None
                    };
                    Some(MixOption {
                        id: text(option, "id", 256)?,
                        title: text(option, "title", 256)?,
                        selected: option
                            .get("selected")
                            .and_then(Value::as_bool)
                            .unwrap_or(false),
                        icon_url,
                    })
                })
                .collect();
            // VK's app API also sends an untitled group (activities) that
            // VK's own settings dialog doesn't show; only titled groups count.
            (!options.is_empty()).then(|| {
                Some(MixCategory {
                    id: text(category, "id", 256)?,
                    title: text(category, "title", 256)?,
                    pictured,
                    options,
                })
            })?
        })
        .collect();
    Ok(MixSettings {
        mix_id: String::new(),
        title: text(settings, "title", 512).unwrap_or_default(),
        subtitle: text(settings, "subtitle", 1024).unwrap_or_default(),
        categories,
    })
}

pub(super) fn parse_mix_page(text: &str) -> Result<HomeTracks, ApiError> {
    let value: Value = serde_json::from_str(text).map_err(|_| ApiError::Format)?;
    if let Some(error) = value.get("error") {
        return Err(method_error("audio.getStreamMixAudios", error));
    }
    let audios = value
        .get("response")
        .and_then(Value::as_array)
        .ok_or(ApiError::Format)?;
    home_tracks(audios)
}

impl ApiClient {
    /// VK's real continuous personalized stream. Its current browser client
    /// repeats getStreamMixAudios(mix_id="vk_mix") without a remote cursor;
    /// each call appends the server's next batch. This has no library fallback.
    /// Sources: current VK web chunks c7995f35.54855bb3.js (fetchNext),
    /// common.1151d726.js (AudioApi/API_VERSION), and core_spa_vk.c13d3121.js
    /// (webToken and the official web_token transport).
    pub fn vk_mix(&self, expected_owner: i64, canceled: &AtomicBool) -> Result<MixPage, ApiError> {
        self.stream_mix_request(
            expected_owner,
            MixSource::Personal,
            canceled,
            |session, params| self.request_stream_mix(session, params),
        )
    }

    /// VK Mix with the choices from its settings dialog. VK's web player sends
    /// them as `options` with every batch of the same tuned stream.
    pub fn vk_mix_tuned(
        &self,
        expected_owner: i64,
        tuning: &MixTuning,
        canceled: &AtomicBool,
    ) -> Result<MixPage, ApiError> {
        let options = tuning.options();
        self.stream_mix_request(
            expected_owner,
            MixSource::Tuned(tuning.id),
            canceled,
            |session, _| {
                self.request_stream_mix(
                    session,
                    vec![
                        ("mix_id", tuning.mix_id.clone()),
                        ("options", options.clone()),
                    ],
                )
            },
        )
    }

    /// The categories and options of VK Mix's settings dialog. VK's web
    /// player asks `audio.getStreamMixSettings` with its catalog mix id; the
    /// tunable VK Mix is `common` (Home's genre mixes tune the same stream),
    /// with `vk_mix` as the fallback.
    pub fn vk_mix_settings(
        &self,
        expected_owner: i64,
        canceled: &AtomicBool,
    ) -> Result<MixSettings, ApiError> {
        let mut last = MixSettings::default();
        for mix_id in ["common", "vk_mix"] {
            let settings = self.stream_mix_settings(expected_owner, mix_id, canceled)?;
            crate::diagnostics::event(
                "vk-mix",
                &format!(
                    "settings mix_id={mix_id} categories={}",
                    settings.categories.len()
                ),
            );
            if !settings.categories.is_empty() {
                return Ok(settings);
            }
            last = settings;
        }
        Ok(last)
    }

    pub(super) fn stream_mix_settings(
        &self,
        expected_owner: i64,
        mix_id: &str,
        canceled: &AtomicBool,
    ) -> Result<MixSettings, ApiError> {
        let generation = self.home_owner(expected_owner, canceled)?;
        let cached = {
            let state = self.state.lock().map_err(|_| ApiError::Unverified)?;
            if state.verified_owner != Some(expected_owner) || state.generation != generation {
                return Err(ApiError::Unverified);
            }
            state
                .mix
                .as_ref()
                .filter(|mix| mix.expires > now() + 60)
                .cloned()
        };
        let session = match cached {
            Some(session) => session,
            None => self.fetch_mix_session(expected_owner, canceled)?,
        };
        if canceled.load(Ordering::Acquire) {
            return Err(ApiError::Canceled);
        }
        let response = self.post_api_method(
            &session,
            "audio.getStreamMixSettings",
            &[("mix_id", mix_id), ("access_token", session.token.as_str())],
        )?;
        if response.status().is_redirection() {
            self.forget_mix_session(expected_owner, generation, &session);
            return Err(ApiError::TokenExpired);
        }
        let text = token_body(response)?;
        let mut settings = parse_mix_settings(&text).inspect_err(|error| {
            if *error == ApiError::TokenExpired {
                self.forget_mix_session(expected_owner, generation, &session);
            }
        })?;
        settings.mix_id = mix_id.to_owned();
        Ok(settings)
    }

    /// Current first-party Track mix identity sends its source type separately
    /// from OwnedIdentity.rawId: mix_id=track_mix, entity_id=owner_id_audio_id.
    pub fn track_mix(
        &self,
        expected_owner: i64,
        source: (i64, i64),
        canceled: &AtomicBool,
    ) -> Result<MixPage, ApiError> {
        if source.0 == 0 || source.0.checked_abs().is_none() || source.1 <= 0 {
            return Err(ApiError::Format);
        }
        self.stream_mix_request(
            expected_owner,
            MixSource::Track(source),
            canceled,
            |session, params| self.request_stream_mix(session, params),
        )
    }

    /// VK's native continuous playlist radio. The first-party playlist source
    /// uses its displayed data identity, not an access key or an audio ID:
    /// mix_id=playlist_mix, entity_id=owner_id_playlist_id.
    pub fn playlist_mix(
        &self,
        expected_owner: i64,
        playlist: &AlbumRef,
        canceled: &AtomicBool,
    ) -> Result<MixPage, ApiError> {
        if playlist.owner_id == 0 || playlist.owner_id.checked_abs().is_none() || playlist.id <= 0 {
            return Err(ApiError::Format);
        }
        self.stream_mix_request(
            expected_owner,
            MixSource::Playlist((playlist.owner_id, playlist.id)),
            canceled,
            |session, params| self.request_stream_mix(session, params),
        )
    }

    /// Genre, mood and artist mixes advertised by VK's catalog Home. `session`
    /// is the first-party player's random mix id, reused for every batch.
    pub fn catalog_mix(
        &self,
        expected_owner: i64,
        mix: &CatalogMix,
        session: u64,
        canceled: &AtomicBool,
    ) -> Result<MixPage, ApiError> {
        self.stream_mix_request(
            expected_owner,
            MixSource::Catalog(session),
            canceled,
            |token, _| self.request_stream_mix(token, mix.params(session)),
        )
    }

    pub(super) fn request_stream_mix(
        &self,
        session: &MixSession,
        params: Vec<(&'static str, String)>,
    ) -> Result<Zeroizing<String>, ApiError> {
        let mut form: Vec<_> = params
            .iter()
            .map(|(key, value)| (*key, value.as_str()))
            .collect();
        form.push(("access_token", session.token.as_str()));
        let response = self.post_api_method(session, "audio.getStreamMixAudios", &form)?;
        if response.status().is_redirection() {
            return Err(ApiError::TokenExpired);
        }
        token_body(response)
    }

    pub(super) fn stream_mix_request(
        &self,
        expected_owner: i64,
        source: MixSource,
        canceled: &AtomicBool,
        request: impl Fn(
            &MixSession,
            Vec<(&'static str, String)>,
        ) -> Result<Zeroizing<String>, ApiError>,
    ) -> Result<MixPage, ApiError> {
        let generation = self.home_owner(expected_owner, canceled)?;
        let deadline = Instant::now() + Duration::from_secs(20);
        let _mix = loop {
            if canceled.load(Ordering::Acquire) {
                return Err(ApiError::Canceled);
            }
            match self.mix_gate.try_lock() {
                Ok(guard) => break guard,
                Err(TryLockError::Poisoned(_)) => return Err(ApiError::Pagination),
                Err(TryLockError::WouldBlock) if Instant::now() < deadline => {
                    thread::sleep(Duration::from_millis(10));
                }
                Err(TryLockError::WouldBlock) => return Err(ApiError::Timeout),
            }
        };
        let cached = {
            let state = self.state.lock().map_err(|_| ApiError::Unverified)?;
            if state.verified_owner != Some(expected_owner) || state.generation != generation {
                return Err(ApiError::Unverified);
            }
            state
                .mix
                .as_ref()
                .filter(|mix| mix.expires > now() + 60)
                .cloned()
        };
        let mut session = match cached {
            Some(session) => session,
            None => self.fetch_mix_session(expected_owner, canceled)?,
        };
        if canceled.load(Ordering::Acquire) {
            return Err(ApiError::Canceled);
        }
        if session.previous_source != source {
            session.previous_batch.clear();
        }
        // VK now and then answers a continuation with the batch it just sent;
        // its own player simply asks again, so one more request follows.
        let mut asked = 0;
        let mut renewed = false;
        let (mut tracks, streams, keys) = loop {
            asked += 1;
            let answer = request(&session, source.params()).and_then(|text| parse_mix_page(&text));
            if canceled.load(Ordering::Acquire) {
                return Err(ApiError::Canceled);
            }
            let (tracks, streams) = match answer {
                Err(ApiError::TokenExpired) => {
                    self.forget_mix_session(expected_owner, generation, &session);
                    if renewed {
                        return Err(ApiError::TokenExpired);
                    }
                    // As other reads do: once more, with a renewed token.
                    renewed = true;
                    asked -= 1;
                    let fresh = self.fetch_mix_session(expected_owner, canceled)?;
                    session.token = fresh.token;
                    session.expires = fresh.expires;
                    continue;
                }
                other => other?,
            };
            let keys: Vec<_> = tracks.iter().map(Track::key).collect();
            if keys.is_empty() || keys != session.previous_batch {
                break (tracks, streams, keys);
            }
            crate::diagnostics::event("mix", &format!("repeated batch attempt={asked}"));
            if asked >= MIX_ASKS {
                return Err(ApiError::Pagination);
            }
            thread::sleep(MIX_REPEAT_PAUSE);
            if canceled.load(Ordering::Acquire) {
                return Err(ApiError::Canceled);
            }
        };
        // Only reload credentials and media URLs in `state.streams` are used for
        // playback. Public queue rows do not carry a short-lived media URL.
        for track in &mut tracks {
            track.url = None;
        }
        session.previous_batch = keys;
        session.previous_source = source;
        self.commit_home_streams(expected_owner, generation, streams, canceled)?;
        let mut state = self.state.lock().map_err(|_| ApiError::Unverified)?;
        if canceled.load(Ordering::Acquire) {
            return Err(ApiError::Canceled);
        }
        if state.verified_owner != Some(expected_owner) || state.generation != generation {
            return Err(ApiError::Unverified);
        }
        state.mix = Some(session);
        Ok(MixPage {
            has_more: !tracks.is_empty(),
            tracks,
        })
    }

    pub(super) fn forget_mix_session(&self, owner: i64, generation: u64, rejected: &MixSession) {
        if let Ok(mut state) = self.state.lock()
            && state.verified_owner == Some(owner)
            && state.generation == generation
            && state.mix.as_ref().is_some_and(|session| {
                session.token == rejected.token && session.api_host == rejected.api_host
            })
        {
            state.mix = None;
            state.token_needs_refresh = true;
        }
    }

    pub(super) fn fetch_mix_session(
        &self,
        owner: i64,
        canceled: &AtomicBool,
    ) -> Result<MixSession, ApiError> {
        if canceled.load(Ordering::Acquire) {
            return Err(ApiError::Canceled);
        }
        let needs_refresh = self
            .state
            .lock()
            .ok()
            .is_some_and(|state| state.token_needs_refresh);
        if needs_refresh {
            return self.renew_or_confirm(owner);
        }
        self.current_token_session()
            .map(|tokens| MixSession::with_token(tokens.access_token))
    }
}

#[cfg(test)]
mod tests;
