//! Single tracks: metadata, lyrics, linked tracks, broadcast status
//! and checks that a track or album page still exists.

use super::*;

impl ApiClient {
    /// Resolve canonical artist/album references for an older cached track.
    /// The returned row never exposes its temporary playback URL to the UI.
    pub fn track_metadata(
        &self,
        expected_owner: i64,
        key: (i64, i64),
        canceled: &AtomicBool,
    ) -> Result<Track, ApiError> {
        self.tracks_metadata(expected_owner, &[key], canceled)?
            .pop()
            .ok_or(ApiError::Format)
    }

    /// Show the playing track on the account's page ("broadcast to status"),
    /// or clear it with `None`. Only sent while the user has it enabled.
    pub fn set_broadcast(
        &self,
        expected_owner: i64,
        key: Option<(i64, i64)>,
        canceled: &AtomicBool,
    ) -> Result<(), ApiError> {
        let mut params = Vec::new();
        if let Some(key) = key {
            if key.0 == 0 || key.1 <= 0 {
                return Err(ApiError::Format);
            }
            params.push(("audio", format!("{}_{}", key.0, key.1)));
        }
        let generation = self.home_owner(expected_owner, canceled)?;
        self.detail_request(
            expected_owner,
            generation,
            "audio.setBroadcast",
            params,
            canceled,
        )?;
        Ok(())
    }

    /// Lyrics use the exact audio identity and the existing verified web session.
    pub fn track_lyrics(
        &self,
        expected_owner: i64,
        key: (i64, i64),
        canceled: &AtomicBool,
    ) -> Result<Value, ApiError> {
        if key.0 == 0 || key.0.checked_abs().is_none() || key.1 <= 0 {
            return Err(ApiError::Format);
        }
        let generation = self.home_owner(expected_owner, canceled)?;
        self.detail_request(
            expected_owner,
            generation,
            "audio.getLyrics",
            vec![("audio_id", format!("{}_{}", key.0, key.1))],
            canceled,
        )
    }

    /// Bounded metadata hydration for older cache rows. It preserves requested
    /// identities/order and never advances the library's delivery cursor.
    pub fn tracks_metadata(
        &self,
        expected_owner: i64,
        keys: &[(i64, i64)],
        canceled: &AtomicBool,
    ) -> Result<Vec<Track>, ApiError> {
        self.tracks_metadata_request(
            expected_owner,
            keys,
            canceled,
            |generation, method, params| {
                self.detail_request(expected_owner, generation, method, params, canceled)
            },
        )
    }

    /// A track opened by its link. VK gives a track of a closed profile
    /// only with the hash the link carries (as its site does), so the hash
    /// is kept as the track's access key: it then goes with the metadata
    /// request and with every later request for the track's audio.
    pub fn linked_track(
        &self,
        expected_owner: i64,
        key: (i64, i64),
        access_key: Option<&str>,
        canceled: &AtomicBool,
    ) -> Result<Track, ApiError> {
        self.linked_track_request(
            expected_owner,
            key,
            access_key,
            canceled,
            |generation, method, params| {
                self.detail_request(expected_owner, generation, method, params, canceled)
            },
        )
    }

    pub(super) fn linked_track_request(
        &self,
        expected_owner: i64,
        key: (i64, i64),
        access_key: Option<&str>,
        canceled: &AtomicBool,
        request: impl FnOnce(u64, &'static str, Vec<(&'static str, String)>) -> Result<Value, ApiError>,
    ) -> Result<Track, ApiError> {
        if let Some(access_key) = access_key {
            if access_key.is_empty()
                || access_key.len() > 64
                || !access_key.bytes().all(|byte| byte.is_ascii_alphanumeric())
            {
                return Err(ApiError::Format);
            }
            let generation = self.home_owner(expected_owner, canceled)?;
            let info = StreamInfo {
                access_key: Some(Zeroizing::new(access_key.to_owned())),
                ..StreamInfo::default()
            };
            self.commit_home_streams(
                expected_owner,
                generation,
                HashMap::from([(key, info)]),
                canceled,
            )?;
        }
        self.tracks_metadata_request(expected_owner, &[key], canceled, request)?
            .into_iter()
            .next()
            .ok_or(ApiError::NoStream)
    }

    pub(super) fn tracks_metadata_request(
        &self,
        expected_owner: i64,
        keys: &[(i64, i64)],
        canceled: &AtomicBool,
        request: impl FnOnce(u64, &'static str, Vec<(&'static str, String)>) -> Result<Value, ApiError>,
    ) -> Result<Vec<Track>, ApiError> {
        if keys.is_empty() || keys.len() > 100 || keys.iter().any(|key| key.0 == 0 || key.1 <= 0) {
            return Err(ApiError::Format);
        }
        let generation = self.home_owner(expected_owner, canceled)?;
        // With each row's access key: without it VK withholds many tracks
        // the account can still see, such as ones from others' playlists.
        let mut audios = Vec::with_capacity(keys.len());
        for key in keys {
            audios.push(
                match self.playlist_audio_id(expected_owner, generation, *key, canceled) {
                    Err(ApiError::Format) => format!("{}_{}", key.0, key.1),
                    other => other?,
                },
            );
        }
        let value = request(
            generation,
            "audio.getById",
            vec![("audios", audios.join(","))],
        )?;
        let list = value.as_array().ok_or(ApiError::Format)?;
        let requested: HashSet<_> = keys.iter().copied().collect();
        let rows: Vec<_> = list
            .iter()
            .filter(|row| {
                row.get("owner_id")
                    .and_then(number)
                    .zip(row.get("id").and_then(number))
                    .is_some_and(|key| requested.contains(&key))
            })
            .cloned()
            .collect();
        let (tracks, streams) = home_tracks(&rows)?;
        let mut pool: HashMap<_, _> = tracks
            .into_iter()
            .map(|mut track| {
                track.url = None;
                (track.key(), track)
            })
            .collect();
        let tracks = keys.iter().filter_map(|key| pool.remove(key)).collect();
        self.commit_home_streams(expected_owner, generation, streams, canceled)?;
        Ok(tracks)
    }

    /// Confirm the exact public link identity without resolving an audio URL.
    /// Only a successful empty response establishes absence; errors stay unknown.
    pub fn verify_track_page(
        &self,
        expected_owner: i64,
        key: (i64, i64),
        canceled: &AtomicBool,
    ) -> Result<bool, ApiError> {
        self.verify_track_page_request(
            expected_owner,
            key,
            canceled,
            |generation, method, params| {
                self.detail_request(expected_owner, generation, method, params, canceled)
            },
        )
    }

    pub(super) fn verify_track_page_request(
        &self,
        expected_owner: i64,
        key: (i64, i64),
        canceled: &AtomicBool,
        request: impl FnOnce(u64, &'static str, Vec<(&'static str, String)>) -> Result<Value, ApiError>,
    ) -> Result<bool, ApiError> {
        if key.0 == 0 || key.1 <= 0 {
            return Err(ApiError::Format);
        }
        let generation = self.home_owner(expected_owner, canceled)?;
        let value = request(
            generation,
            "audio.getById",
            vec![("audios", format!("{}_{}", key.0, key.1))],
        )?;
        // This validates account/generation/cancellation without adding streams.
        self.commit_home_streams(expected_owner, generation, HashMap::new(), canceled)?;
        let rows = value.as_array().ok_or(ApiError::Format)?;
        if rows.is_empty() {
            return Ok(false);
        }
        if rows.len() != 1 || parse_track(&rows[0])?.key() != key {
            return Err(ApiError::Format);
        }
        Ok(true)
    }

    /// Read only the album's metadata, without private access keys, track pages
    /// or creator lookups. A matching response confirms this link's identity.
    pub fn verify_album_page(
        &self,
        expected_owner: i64,
        album_owner: i64,
        album_id: i64,
        canceled: &AtomicBool,
    ) -> Result<bool, ApiError> {
        self.verify_album_page_request(
            expected_owner,
            album_owner,
            album_id,
            canceled,
            |generation, method, params| {
                self.detail_request(expected_owner, generation, method, params, canceled)
            },
        )
    }

    pub(super) fn verify_album_page_request(
        &self,
        expected_owner: i64,
        album_owner: i64,
        album_id: i64,
        canceled: &AtomicBool,
        request: impl FnOnce(u64, &'static str, Vec<(&'static str, String)>) -> Result<Value, ApiError>,
    ) -> Result<bool, ApiError> {
        if album_owner == 0 || album_id <= 0 {
            return Err(ApiError::Format);
        }
        let generation = self.home_owner(expected_owner, canceled)?;
        let value = request(
            generation,
            "audio.getPlaylistById",
            vec![
                ("owner_id", album_owner.to_string()),
                ("playlist_id", album_id.to_string()),
            ],
        )?;
        self.commit_home_streams(expected_owner, generation, HashMap::new(), canceled)?;
        let source = value.get("playlist").unwrap_or(&value);
        if source.is_null()
            || source.as_object().is_some_and(|value| value.is_empty())
            || source.as_array().is_some_and(|value| value.is_empty())
        {
            return Ok(false);
        }
        let album = AlbumRef::from_value(source).ok_or(ApiError::Format)?;
        if (album.owner_id, album.id) != (album_owner, album_id) {
            return Err(ApiError::Format);
        }
        Ok(true)
    }
}

#[cfg(test)]
mod tests;
