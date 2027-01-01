//! Native playlist editing and removal, including VK's own cover upload flow.
use std::io::Cursor as ImageCursor;

use super::*;

pub const PLAYLIST_DESCRIPTION_MAX_CHARS: usize = 4096;
const COVER_MAX_BYTES: usize = 5 * 1024 * 1024;

#[derive(Clone, Debug)]
pub struct PlaylistEditDetails {
    pub playlist: AlbumRef,
    pub description: String,
    pub can_edit: bool,
    /// Includes removing a followed copy from the current account's library.
    pub can_delete: bool,
    pub is_following: bool,
    /// Whether other VK users see the playlist: VK's `no_discover`, which
    /// its own site calls "Make private" ("hide from other users"). Absent
    /// means visible, as on VK's site; `None` only when it can't be edited.
    pub discoverable: Option<bool>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum PlaylistCoverChange {
    #[default]
    Keep,
    Replace(Vec<u8>),
    Remove,
}

#[derive(Clone, Debug)]
pub struct PlaylistEditUpdate {
    pub title: String,
    pub description: String,
    pub discoverable: Option<bool>,
    pub cover: PlaylistCoverChange,
}

impl ApiClient {
    pub fn playlist_edit_details(
        &self,
        expected_owner: i64,
        target: &AlbumRef,
        canceled: &AtomicBool,
    ) -> Result<PlaylistEditDetails, ApiError> {
        self.playlist_manage_metadata(
            expected_owner,
            target,
            canceled,
            &mut |generation, method, params| {
                self.detail_request(expected_owner, generation, method, params, canceled)
            },
        )
        .map(|(_, details)| details)
    }

    /// The album's own cover at its largest (VK gives up to 2400 points),
    /// for a downloaded track's tag; rows carry only small copies.
    pub fn album_cover(
        &self,
        expected_owner: i64,
        album: &AlbumRef,
        canceled: &AtomicBool,
    ) -> Option<String> {
        self.playlist_edit_details(expected_owner, album, canceled)
            .ok()?
            .playlist
            .cover_url
    }

    pub fn edit_playlist(
        &self,
        expected_owner: i64,
        target: &AlbumRef,
        update: &PlaylistEditUpdate,
        canceled: &AtomicBool,
    ) -> Result<(), ApiError> {
        self.edit_playlist_request(
            expected_owner,
            target,
            update,
            canceled,
            |generation, method, params| {
                self.detail_request(expected_owner, generation, method, params, canceled)
            },
            |generation, url, bytes| {
                self.upload_playlist_cover(expected_owner, generation, url, bytes, canceled)
            },
        )
    }

    pub fn delete_playlist(
        &self,
        expected_owner: i64,
        target: &AlbumRef,
        canceled: &AtomicBool,
    ) -> Result<(), ApiError> {
        self.delete_playlist_request(
            expected_owner,
            target,
            canceled,
            |generation, method, params| {
                self.detail_request(expected_owner, generation, method, params, canceled)
            },
        )
    }

    pub(super) fn playlist_manage_metadata(
        &self,
        expected_owner: i64,
        target: &AlbumRef,
        canceled: &AtomicBool,
        request: &mut impl FnMut(
            u64,
            &'static str,
            Vec<(&'static str, String)>,
        ) -> Result<Value, ApiError>,
    ) -> Result<(u64, PlaylistEditDetails), ApiError> {
        if target.owner_id == 0 || target.owner_id.checked_abs().is_none() || target.id <= 0 {
            return Err(ApiError::Format);
        }
        let generation = self.home_owner(expected_owner, canceled)?;
        let mut params = vec![
            ("owner_id", target.owner_id.to_string()),
            ("playlist_id", target.id.to_string()),
        ];
        if let Some(access_key) = &target.access_key {
            params.push(("access_key", access_key.clone()));
        }
        let value = request(generation, "audio.getPlaylistById", params)?;
        self.commit_home_streams(expected_owner, generation, HashMap::new(), canceled)?;
        let source = value.get("playlist").unwrap_or(&value);
        let mut playlist = AlbumRef::from_value(source).ok_or(ApiError::Format)?;
        if playlist.owner_id != target.owner_id || playlist.id != target.id {
            return Err(ApiError::Format);
        }
        playlist.title = home_text(&playlist.title, 4096);
        let permission = |key| {
            native_bool(source.get("permissions").and_then(|value| value.get(key))) == Some(true)
        };
        // The native following service removes the current user's followed
        // identity with audio.deletePlaylist even when permissions.delete is
        // false. Never substitute the original creator's identity here.
        let own_followed_copy = playlist.owner_id == expected_owner
            && native_bool(source.get("is_following")) == Some(true);
        let can_edit = playlist_can_add_tracks(source);
        let details = PlaylistEditDetails {
            playlist,
            description: playlist_description(source.get("description")).unwrap_or_default(),
            can_edit,
            can_delete: permission("delete") || own_followed_copy,
            is_following: native_bool(source.get("is_following")) == Some(true),
            discoverable: can_edit.then(|| native_bool(source.get("no_discover")) != Some(true)),
        };
        Ok((generation, details))
    }

    fn edit_playlist_request(
        &self,
        expected_owner: i64,
        target: &AlbumRef,
        update: &PlaylistEditUpdate,
        canceled: &AtomicBool,
        mut request: impl FnMut(
            u64,
            &'static str,
            Vec<(&'static str, String)>,
        ) -> Result<Value, ApiError>,
        mut upload: impl FnMut(u64, &str, &[u8]) -> Result<Value, ApiError>,
    ) -> Result<(), ApiError> {
        let title = update.title.trim();
        if title.is_empty()
            || title.chars().count() > PLAYLIST_TITLE_MAX_CHARS
            || title.chars().any(char::is_control)
            || update.description.chars().count() > PLAYLIST_DESCRIPTION_MAX_CHARS
            || update
                .description
                .chars()
                .any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t'))
        {
            return Err(ApiError::Format);
        }
        if let PlaylistCoverChange::Replace(bytes) = &update.cover {
            validate_cover(bytes)?;
        }
        let (generation, details) =
            self.playlist_manage_metadata(expected_owner, target, canceled, &mut request)?;
        if !details.can_edit || (update.discoverable.is_some() && details.discoverable.is_none()) {
            return Err(ApiError::Rejected);
        }
        let mut params = vec![
            ("owner_id", target.owner_id.to_string()),
            ("playlist_id", target.id.to_string()),
            ("title", title.into()),
            ("description", update.description.clone()),
        ];
        if let Some(discoverable) = update.discoverable {
            params.push(("no_discover", if discoverable { "0" } else { "1" }.into()));
        }
        // Omitting audio_ids preserves the list of tracks. An empty audio_ids
        // value in a metadata-only editor must not accidentally erase it.
        let edited = request(generation, "audio.editPlaylist", params)?;
        self.commit_home_streams(expected_owner, generation, HashMap::new(), canceled)?;
        mutation_succeeded(&edited)?;
        match &update.cover {
            PlaylistCoverChange::Keep => {}
            PlaylistCoverChange::Remove => {
                let result = request(
                    generation,
                    "audio.deletePlaylistCoverPhoto",
                    vec![
                        ("owner_id", target.owner_id.to_string()),
                        ("playlist_id", target.id.to_string()),
                    ],
                )?;
                self.commit_home_streams(expected_owner, generation, HashMap::new(), canceled)?;
                mutation_succeeded(&result)?;
            }
            PlaylistCoverChange::Replace(bytes) => {
                let server = request(
                    generation,
                    "photos.getAudioPlaylistCoverUploadServer",
                    vec![("owner_id", target.owner_id.to_string())],
                )?;
                self.commit_home_streams(expected_owner, generation, HashMap::new(), canceled)?;
                let url = server
                    .get("upload_url")
                    .or_else(|| server.get("fallback_upload_url"))
                    .and_then(Value::as_str)
                    .filter(|url| valid_upload_url(url))
                    .ok_or(ApiError::Format)?;
                let uploaded = upload(generation, url, bytes)?;
                self.commit_home_streams(expected_owner, generation, HashMap::new(), canceled)?;
                if !uploaded.is_object()
                    || uploaded.as_object().is_none_or(|object| object.is_empty())
                    || uploaded.get("error_code").is_some()
                    || uploaded.get("error").is_some()
                {
                    return Err(ApiError::Rejected);
                }
                let photo = request(
                    generation,
                    "photos.saveAudioPlaylistCover",
                    vec![
                        ("owner_id", target.owner_id.to_string()),
                        ("response_json", uploaded.to_string()),
                    ],
                )?;
                self.commit_home_streams(expected_owner, generation, HashMap::new(), canceled)?;
                let hash = photo
                    .get("hash")
                    .and_then(Value::as_str)
                    .filter(|hash| !hash.is_empty() && hash.len() <= 65536)
                    .ok_or(ApiError::Format)?;
                let image = photo
                    .get("photo")
                    .filter(|value| value.is_object() || value.is_array())
                    .ok_or(ApiError::Format)?;
                let result = request(
                    generation,
                    "audio.setPlaylistCoverPhoto",
                    vec![
                        ("hash", hash.into()),
                        ("photo", image.to_string()),
                        ("playlist_id", target.id.to_string()),
                        ("playlist_owner_id", target.owner_id.to_string()),
                    ],
                )?;
                self.commit_home_streams(expected_owner, generation, HashMap::new(), canceled)?;
                if !result.is_object() {
                    return Err(ApiError::Format);
                }
            }
        }
        Ok(())
    }

    fn delete_playlist_request(
        &self,
        expected_owner: i64,
        target: &AlbumRef,
        canceled: &AtomicBool,
        mut request: impl FnMut(
            u64,
            &'static str,
            Vec<(&'static str, String)>,
        ) -> Result<Value, ApiError>,
    ) -> Result<(), ApiError> {
        let (generation, details) =
            self.playlist_manage_metadata(expected_owner, target, canceled, &mut request)?;
        if !details.can_delete {
            return Err(ApiError::Rejected);
        }
        let result = request(
            generation,
            "audio.deletePlaylist",
            vec![
                ("owner_id", target.owner_id.to_string()),
                ("playlist_id", target.id.to_string()),
            ],
        )?;
        self.commit_home_streams(expected_owner, generation, HashMap::new(), canceled)?;
        mutation_succeeded(&result)
    }

    fn upload_playlist_cover(
        &self,
        owner: i64,
        generation: u64,
        url: &str,
        bytes: &[u8],
        canceled: &AtomicBool,
    ) -> Result<Value, ApiError> {
        validate_cover(bytes)?;
        if !valid_upload_url(url) {
            return Err(ApiError::Format);
        }
        self.commit_home_streams(owner, generation, HashMap::new(), canceled)?;
        let mut random = [0u8; 16];
        getrandom::fill(&mut random).map_err(|_| ApiError::Network)?;
        let boundary = format!(
            "vk-fast-{}",
            random
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect::<String>()
        );
        let mut data = format!("--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"cover.jpg\"\r\nContent-Type: image/jpeg\r\n\r\n").into_bytes();
        data.extend_from_slice(bytes);
        data.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
        // This client has no cookie jar. The upload receives only the chosen
        // image, without the website cookies or API token. Redirects are off.
        let response = self
            .http
            .post(url)
            .header(
                CONTENT_TYPE,
                format!("multipart/form-data; boundary={boundary}"),
            )
            .body(data)
            .send_vk("playlist cover upload")
            .map_err(network)?;
        let text = body(response)?;
        self.commit_home_streams(owner, generation, HashMap::new(), canceled)?;
        serde_json::from_str(&text).map_err(|_| ApiError::Format)
    }
}

pub(super) fn native_bool(value: Option<&Value>) -> Option<bool> {
    match value? {
        Value::Bool(value) => Some(*value),
        Value::Number(value) if value.as_u64() == Some(0) => Some(false),
        Value::Number(value) if value.as_u64() == Some(1) => Some(true),
        _ => None,
    }
}

pub(super) fn mutation_succeeded(value: &Value) -> Result<(), ApiError> {
    if native_bool(Some(value)) == Some(true) || native_bool(value.get("success")) == Some(true) {
        Ok(())
    } else {
        Err(ApiError::Rejected)
    }
}

pub(super) fn valid_upload_url(value: &str) -> bool {
    reqwest::Url::parse(value).is_ok_and(|url| {
        url.scheme() == "https"
            && url.username().is_empty()
            && url.password().is_none()
            && url.port().is_none_or(|port| port == 443)
            && url.fragment().is_none()
            && url.host_str().is_some_and(|host| {
                ["vk.ru", "vk.com", "userapi.com", "vkuserphoto.ru"]
                    .iter()
                    .any(|base| {
                        host == *base
                            || host
                                .strip_suffix(base)
                                .is_some_and(|prefix| prefix.ends_with('.'))
                    })
            })
    })
}

fn validate_cover(bytes: &[u8]) -> Result<(), ApiError> {
    if bytes.len() > COVER_MAX_BYTES {
        return Err(ApiError::TooLarge);
    }
    if image::guess_format(bytes).ok() != Some(image::ImageFormat::Jpeg) {
        return Err(ApiError::Format);
    }
    let (width, height) =
        image::ImageReader::with_format(ImageCursor::new(bytes), image::ImageFormat::Jpeg)
            .into_dimensions()
            .map_err(|_| ApiError::Format)?;
    if !(300..=7000).contains(&width) || !(300..=7000).contains(&height) {
        return Err(ApiError::Format);
    }
    Ok(())
}

pub(super) fn parse_playlist_add(
    value: &Value,
    owner: i64,
) -> Result<((i64, i64), Option<String>), ApiError> {
    let item = value
        .as_array()
        .filter(|rows| rows.len() == 1)
        .and_then(|rows| rows.first())
        .ok_or(ApiError::Format)?;
    let id = item
        .get("audio_id")
        .and_then(number)
        .filter(|id| *id > 0)
        .ok_or(ApiError::Format)?;
    if item
        .get("owner_id")
        .is_some_and(|returned| number(returned) != Some(owner))
    {
        return Err(ApiError::Format);
    }
    let track_code = item
        .get("track_code")
        .and_then(Value::as_str)
        .filter(|code| {
            !code.is_empty() && code.len() <= 16_384 && !code.chars().any(char::is_control)
        })
        .map(str::to_owned);
    Ok(((owner, id), track_code))
}

impl ApiClient {
    /// Create an empty playlist in the verified account. The native service
    /// takes title/description/audio_ids and has no verified privacy switch.
    /// This mutation is sent once; an ambiguous network result is not retried.
    pub fn create_playlist(
        &self,
        expected_owner: i64,
        title: &str,
        canceled: &AtomicBool,
    ) -> Result<UserPlaylist, ApiError> {
        self.create_playlist_request(
            expected_owner,
            title,
            canceled,
            |generation, method, params| {
                self.detail_request(expected_owner, generation, method, params, canceled)
            },
        )
    }

    pub(super) fn create_playlist_request(
        &self,
        expected_owner: i64,
        title: &str,
        canceled: &AtomicBool,
        mut request: impl FnMut(
            u64,
            &'static str,
            Vec<(&'static str, String)>,
        ) -> Result<Value, ApiError>,
    ) -> Result<UserPlaylist, ApiError> {
        let title = title.trim();
        if title.is_empty()
            || title.chars().count() > PLAYLIST_TITLE_MAX_CHARS
            || title.chars().any(char::is_control)
        {
            return Err(ApiError::Format);
        }
        let generation = self.home_owner(expected_owner, canceled)?;
        // Match first-party audio/playlists.createFx. New playlists are empty;
        // neither the current queue nor library is implicitly copied into one.
        let response = request(
            generation,
            "audio.createPlaylist",
            vec![
                ("owner_id", expected_owner.to_string()),
                ("title", title.into()),
                ("description", String::new()),
                ("audio_ids", String::new()),
            ],
        )?;
        self.commit_home_streams(expected_owner, generation, HashMap::new(), canceled)?;
        let returned_owner = response.get("owner_id").and_then(number);
        if returned_owner.is_some_and(|owner| owner != expected_owner) {
            return Err(ApiError::WrongAccount);
        }
        if returned_owner != Some(expected_owner)
            || response.get("id").and_then(number).is_none_or(|id| id <= 0)
        {
            return Err(ApiError::Format);
        }
        // Parse the direct native response without inventing edit permission.
        // A subsequent sidebar refresh supplies it if creation omitted it.
        let mut parsed = parse_user_playlists(&serde_json::json!({"items": [response]}))?;
        parsed.items.pop().ok_or(ApiError::Format)
    }

    /// Append one audio using VK's own playlist-owning API. The returned ID
    /// belongs to the target playlist owner and can differ from the source.
    /// Permissions are read afresh before this non-retried mutation.
    pub fn add_to_playlist(
        &self,
        expected_owner: i64,
        playlist: &AlbumRef,
        source: (i64, i64),
        canceled: &AtomicBool,
    ) -> Result<(i64, i64), ApiError> {
        self.add_to_playlist_request(
            expected_owner,
            playlist,
            source,
            canceled,
            |generation, method, params| {
                self.detail_request(expected_owner, generation, method, params, canceled)
            },
        )
    }

    pub(super) fn add_to_playlist_request(
        &self,
        expected_owner: i64,
        playlist: &AlbumRef,
        source: (i64, i64),
        canceled: &AtomicBool,
        mut request: impl FnMut(
            u64,
            &'static str,
            Vec<(&'static str, String)>,
        ) -> Result<Value, ApiError>,
    ) -> Result<(i64, i64), ApiError> {
        if playlist.owner_id == 0
            || playlist.owner_id.checked_abs().is_none()
            || playlist.id <= 0
            || source.0 == 0
            || source.0.checked_abs().is_none()
            || source.1 <= 0
        {
            return Err(ApiError::Format);
        }
        let generation = self.home_owner(expected_owner, canceled)?;
        self.confirm_editable_playlist(
            expected_owner,
            generation,
            playlist,
            canceled,
            &mut request,
        )?;
        let access_raw_id = self.playlist_audio_id(expected_owner, generation, source, canceled)?;
        // Match MusicPlaylistAudiosOwningService.add exactly: source access ID
        // goes in audio_ids, not a separate access_key or an audio.add call.
        let response = request(
            generation,
            "audio.addToPlaylist",
            vec![
                ("owner_id", playlist.owner_id.to_string()),
                ("playlist_id", playlist.id.to_string()),
                ("audio_ids", access_raw_id),
            ],
        )?;
        self.commit_home_streams(expected_owner, generation, HashMap::new(), canceled)?;
        let (owned, track_code) = parse_playlist_add(&response, playlist.owner_id)?;
        if let Some(track_code) = track_code {
            let mut info = self
                .state
                .lock()
                .map_err(|_| ApiError::Unverified)?
                .streams
                .get(&owned)
                .cloned()
                .unwrap_or_default();
            info.track_code = Some(track_code);
            self.commit_home_streams(
                expected_owner,
                generation,
                HashMap::from([(owned, info)]),
                canceled,
            )?;
        }
        Ok(owned)
    }

    /// Reads the playlist afresh: tracks change only where VK allows it now.
    pub(super) fn confirm_editable_playlist(
        &self,
        expected_owner: i64,
        generation: u64,
        playlist: &AlbumRef,
        canceled: &AtomicBool,
        request: &mut impl FnMut(
            u64,
            &'static str,
            Vec<(&'static str, String)>,
        ) -> Result<Value, ApiError>,
    ) -> Result<(), ApiError> {
        let mut identity = vec![
            ("owner_id", playlist.owner_id.to_string()),
            ("playlist_id", playlist.id.to_string()),
        ];
        if let Some(access_key) = &playlist.access_key {
            identity.push(("access_key", access_key.clone()));
        }
        let metadata = request(generation, "audio.getPlaylistById", identity)?;
        self.commit_home_streams(expected_owner, generation, HashMap::new(), canceled)?;
        let fresh = metadata.get("playlist").unwrap_or(&metadata);
        let returned = AlbumRef::from_value(fresh).ok_or(ApiError::Format)?;
        if returned.owner_id != playlist.owner_id || returned.id != playlist.id {
            return Err(ApiError::Format);
        }
        if !playlist_can_add_tracks(fresh) {
            return Err(ApiError::Rejected);
        }
        Ok(())
    }

    /// The native audio_ids value: raw ID plus the stream's access key.
    pub(super) fn playlist_audio_id(
        &self,
        expected_owner: i64,
        generation: u64,
        source: (i64, i64),
        canceled: &AtomicBool,
    ) -> Result<String, ApiError> {
        let state = self.state.lock().map_err(|_| ApiError::Unverified)?;
        if canceled.load(Ordering::Acquire) {
            return Err(ApiError::Canceled);
        }
        if state.verified_owner != Some(expected_owner) || state.generation != generation {
            return Err(ApiError::Unverified);
        }
        let raw_id = format!("{}_{}", source.0, source.1);
        if let Some(key) = state
            .streams
            .get(&source)
            .and_then(|info| info.access_key.as_ref())
            .filter(|key| !key.is_empty())
        {
            // audio_ids is a comma-separated native API field. An opaque
            // access key must never introduce another audio identity.
            if key.len() > 16_384
                || key.chars().any(|character| {
                    character == ',' || character.is_whitespace() || character.is_control()
                })
            {
                return Err(ApiError::Format);
            }
            Ok(format!("{raw_id}_{}", key.as_str()))
        } else {
            Ok(raw_id)
        }
    }

    /// Remove one audio from an editable playlist, as VK's own playlist
    /// owning service does with the row's access ID.
    pub fn remove_from_playlist(
        &self,
        expected_owner: i64,
        playlist: &AlbumRef,
        audio: (i64, i64),
        canceled: &AtomicBool,
    ) -> Result<(), ApiError> {
        self.remove_from_playlist_request(
            expected_owner,
            playlist,
            audio,
            canceled,
            |generation, method, params| {
                self.detail_request(expected_owner, generation, method, params, canceled)
            },
        )
    }

    pub(super) fn remove_from_playlist_request(
        &self,
        expected_owner: i64,
        playlist: &AlbumRef,
        audio: (i64, i64),
        canceled: &AtomicBool,
        mut request: impl FnMut(
            u64,
            &'static str,
            Vec<(&'static str, String)>,
        ) -> Result<Value, ApiError>,
    ) -> Result<(), ApiError> {
        if playlist.owner_id == 0
            || playlist.owner_id.checked_abs().is_none()
            || playlist.id <= 0
            || audio.0 == 0
            || audio.0.checked_abs().is_none()
            || audio.1 <= 0
        {
            return Err(ApiError::Format);
        }
        let generation = self.home_owner(expected_owner, canceled)?;
        self.confirm_editable_playlist(
            expected_owner,
            generation,
            playlist,
            canceled,
            &mut request,
        )?;
        let audio_ids = self.playlist_audio_id(expected_owner, generation, audio, canceled)?;
        let response = request(
            generation,
            "audio.removeFromPlaylist",
            vec![
                ("owner_id", playlist.owner_id.to_string()),
                ("playlist_id", playlist.id.to_string()),
                ("audio_ids", audio_ids),
            ],
        )?;
        self.commit_home_streams(expected_owner, generation, HashMap::new(), canceled)?;
        // VK's own client ignores this reply; only an explicit refusal fails.
        if playlist_manage::native_bool(Some(&response)) == Some(false)
            || playlist_manage::native_bool(response.get("success")) == Some(false)
        {
            return Err(ApiError::Rejected);
        }
        Ok(())
    }

    /// Move one audio next to a neighbour, as VK's audio.reorder does: in
    /// My music, or with `playlist` inside the account's own playlist.
    /// `after` places it behind that audio, otherwise in front of `before`.
    pub fn reorder_audio(
        &self,
        expected_owner: i64,
        audio: (i64, i64),
        playlist: Option<&AlbumRef>,
        neighbour: Neighbour,
        canceled: &AtomicBool,
    ) -> Result<(), ApiError> {
        self.reorder_audio_request(
            expected_owner,
            audio,
            playlist,
            neighbour,
            canceled,
            |generation, method, params| {
                self.detail_request(expected_owner, generation, method, params, canceled)
            },
        )
    }

    pub(super) fn reorder_audio_request(
        &self,
        expected_owner: i64,
        audio: (i64, i64),
        playlist: Option<&AlbumRef>,
        neighbour: Neighbour,
        canceled: &AtomicBool,
        mut request: impl FnMut(
            u64,
            &'static str,
            Vec<(&'static str, String)>,
        ) -> Result<Value, ApiError>,
    ) -> Result<(), ApiError> {
        let (side, other) = match neighbour {
            Neighbour::After(key) => ("after", key),
            Neighbour::Before(key) => ("before", key),
        };
        if expected_owner <= 0
            || audio.0 == 0
            || audio.0.checked_abs().is_none()
            || audio.1 <= 0
            || other.1 <= 0
            || other == audio
        {
            return Err(ApiError::Format);
        }
        if let Some(playlist) = playlist {
            // Only the account's own playlists: VK takes no playlist owner.
            if playlist.owner_id != expected_owner || playlist.id <= 0 {
                return Err(ApiError::WrongAccount);
            }
        } else if audio.0 != expected_owner {
            return Err(ApiError::WrongAccount);
        }
        let generation = self.home_owner(expected_owner, canceled)?;
        if let Some(playlist) = playlist {
            self.confirm_editable_playlist(
                expected_owner,
                generation,
                playlist,
                canceled,
                &mut request,
            )?;
        }
        let mut params = vec![
            ("audio_id", audio.1.to_string()),
            ("owner_id", audio.0.to_string()),
        ];
        if let Some(playlist) = playlist {
            params.push(("playlist_id", playlist.id.to_string()));
        }
        params.push((side, other.1.to_string()));
        let response = request(generation, "audio.reorder", params)?;
        self.commit_home_streams(expected_owner, generation, HashMap::new(), canceled)?;
        if playlist_manage::native_bool(Some(&response)) == Some(false)
            || playlist_manage::native_bool(response.get("success")) == Some(false)
        {
            return Err(ApiError::Rejected);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
