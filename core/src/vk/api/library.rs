//! «My music»: pages of the library, its total, and adding, removing
//! and restoring tracks.

use super::*;

#[derive(Clone, Copy)]
pub(super) enum LibraryAction {
    Add,
    Remove,
    RemoveSource,
    Restore,
}

impl LibraryAction {
    pub(super) fn method(self) -> &'static str {
        match self {
            Self::Add => "audio.add",
            Self::Remove | Self::RemoveSource => "audio.delete",
            Self::Restore => "audio.restore",
        }
    }
}

pub(super) fn parse_library_add(value: &Value, owner: i64) -> Result<(i64, i64), ApiError> {
    // Current first-party API returns an items array; retain compatibility with
    // the older public method's integer response without accepting boolean 1.
    let id = value
        .get("items")
        .and_then(Value::as_array)
        .filter(|items| items.len() == 1)
        .and_then(|items| items[0].get("new_audio_id"))
        .and_then(number)
        .or_else(|| number(value))
        .filter(|id| *id > 0)
        .ok_or(ApiError::Format)?;
    if owner <= 0 {
        return Err(ApiError::WrongAccount);
    }
    Ok((owner, id))
}

pub(super) fn parse_library_remove(
    value: &Value,
    owner: i64,
    requested: (i64, i64),
) -> Result<Vec<(i64, i64)>, ApiError> {
    if owner <= 0 || requested.0 != owner || requested.1 <= 0 {
        return Err(ApiError::WrongAccount);
    }
    if number(value) == Some(1) {
        return Ok(vec![requested]);
    }
    let removed = parse_library_source_remove(value, owner)?;
    if !removed.contains(&requested) {
        return Err(ApiError::Format);
    }
    Ok(removed)
}

pub(super) fn parse_library_source_remove(
    value: &Value,
    owner: i64,
) -> Result<Vec<(i64, i64)>, ApiError> {
    if owner <= 0 {
        return Err(ApiError::WrongAccount);
    }
    let ids = value
        .get("audio_ids")
        .and_then(Value::as_array)
        .filter(|ids| ids.len() <= 100)
        .ok_or(ApiError::Format)?;
    let mut seen = HashSet::new();
    let mut removed = Vec::new();
    for value in ids {
        let key = value
            .as_str()
            .and_then(parse_release_key)
            .ok_or(ApiError::Format)?;
        if key.0 != owner {
            return Err(ApiError::WrongAccount);
        }
        if seen.insert(key) {
            removed.push(key);
        }
    }
    if removed.is_empty() {
        return Err(ApiError::Format);
    }
    Ok(removed)
}

pub(super) fn parse_library_restore(
    value: &Value,
    owned: (i64, i64),
) -> Result<(i64, i64), ApiError> {
    if number(value) == Some(1)
        || value == &Value::Bool(true)
        || (value.get("owner_id").and_then(number) == Some(owned.0)
            && value.get("id").and_then(number) == Some(owned.1))
    {
        Ok(owned)
    } else {
        Err(ApiError::Format)
    }
}

impl ApiClient {
    /// Read one library page (the initial library normally contains 100).
    pub fn page(&self, owner_id: i64, offset: usize) -> Result<AudioPage, ApiError> {
        self.page_via_api(owner_id, offset, LOGICAL_PAGE_SIZE)
    }

    pub(super) fn page_via_api(
        &self,
        owner_id: i64,
        offset: usize,
        limit: usize,
    ) -> Result<AudioPage, ApiError> {
        let canceled = AtomicBool::new(false);
        let generation = self.home_owner(owner_id, &canceled)?;
        let value = self.detail_request(
            owner_id,
            generation,
            "audio.get",
            vec![
                ("owner_id", owner_id.to_string()),
                ("offset", offset.to_string()),
                ("count", limit.to_string()),
            ],
            &canceled,
        )?;
        let (page, streams) = parse_audio_get_page(&value, offset)?;
        self.commit_home_streams(owner_id, generation, streams, &canceled)?;
        if offset == 0
            && !crate::TESTING
            && let Some(total) = page.count
        {
            let _ = crate::storage::library_cache::save_total(owner_id, total);
        }
        Ok(page)
    }

    /// Return one logical page of up to `LOGICAL_PAGE_SIZE` tracks.
    pub fn page_batch(
        &self,
        owner_id: i64,
        offset: usize,
        limit: usize,
    ) -> Result<AudioPage, ApiError> {
        if !(1..=LOGICAL_PAGE_SIZE).contains(&limit) {
            return Err(ApiError::Pagination);
        }
        self.page_via_api(owner_id, offset, limit)
    }

    /// Up to 100 library tracks just before `before` (the library's end when
    /// `None`), with where they start. Reversed lists read the library from
    /// its end this way, independent of the website continuation.
    pub fn library_tail(
        &self,
        owner_id: i64,
        before: Option<usize>,
        canceled: &AtomicBool,
    ) -> Result<(usize, Vec<Track>), ApiError> {
        let end = match before {
            Some(end) => end,
            None => self.library_count(owner_id, canceled)?,
        };
        let start = end.saturating_sub(100);
        if start == end {
            return Ok((start, Vec::new()));
        }
        let generation = self.home_owner(owner_id, canceled)?;
        let value = self.detail_request(
            owner_id,
            generation,
            "audio.get",
            vec![
                ("owner_id", owner_id.to_string()),
                ("offset", start.to_string()),
                ("count", (end - start).to_string()),
            ],
            canceled,
        )?;
        let rows = value
            .get("items")
            .and_then(Value::as_array)
            .ok_or(ApiError::Format)?;
        let (mut tracks, streams) = home_tracks(rows)?;
        self.commit_home_streams(owner_id, generation, streams, canceled)?;
        for track in &mut tracks {
            track.url = None;
        }
        Ok((start, tracks))
    }

    /// Read the account's catalog total without downloading its track list or
    /// consuming the UI's opaque website continuation.
    pub fn library_count(&self, owner_id: i64, canceled: &AtomicBool) -> Result<usize, ApiError> {
        self.library_count_request(owner_id, canceled, |generation, params| {
            self.detail_request(owner_id, generation, "audio.get", params, canceled)
        })
    }

    pub(super) fn library_count_request(
        &self,
        owner_id: i64,
        canceled: &AtomicBool,
        request: impl FnOnce(u64, Vec<(&'static str, String)>) -> Result<Value, ApiError>,
    ) -> Result<usize, ApiError> {
        let generation = self.home_owner(owner_id, canceled)?;
        let response = request(
            generation,
            vec![
                ("owner_id", owner_id.to_string()),
                ("count", "1".into()),
                ("offset", "0".into()),
            ],
        )?;
        let count = response
            .get("count")
            .and_then(Value::as_u64)
            .and_then(|count| usize::try_from(count).ok())
            .ok_or(ApiError::Format)?;
        self.commit_home_streams(owner_id, generation, HashMap::new(), canceled)?;
        Ok(count)
    }

    /// Every row VK lists in My music. Fails when the list changed while it
    /// was read: only the whole of it proves that a track is not there.
    pub fn library_keys(
        &self,
        owner_id: i64,
        canceled: &AtomicBool,
    ) -> Result<HashSet<(i64, i64)>, ApiError> {
        self.library_keys_request(owner_id, canceled, |generation, offset| {
            self.detail_request(
                owner_id,
                generation,
                "audio.get",
                vec![
                    ("owner_id", owner_id.to_string()),
                    ("offset", offset.to_string()),
                    ("count", LOGICAL_PAGE_SIZE.to_string()),
                ],
                canceled,
            )
        })
    }

    pub(super) fn library_keys_request(
        &self,
        owner_id: i64,
        canceled: &AtomicBool,
        mut request: impl FnMut(u64, usize) -> Result<Value, ApiError>,
    ) -> Result<HashSet<(i64, i64)>, ApiError> {
        let generation = self.home_owner(owner_id, canceled)?;
        let mut keys = HashSet::new();
        let mut total = None;
        loop {
            let page = request(generation, keys.len())?;
            self.commit_home_streams(owner_id, generation, HashMap::new(), canceled)?;
            let count = page
                .get("count")
                .and_then(Value::as_u64)
                .and_then(|count| usize::try_from(count).ok())
                .ok_or(ApiError::Format)?;
            let rows = page
                .get("items")
                .and_then(Value::as_array)
                .ok_or(ApiError::Format)?;
            if *total.get_or_insert(count) != count {
                return Err(ApiError::Pagination);
            }
            for row in rows {
                let id = |field| row.get(field).and_then(number).ok_or(ApiError::Format);
                if !keys.insert((id("owner_id")?, id("id")?)) {
                    return Err(ApiError::Pagination);
                }
            }
            if keys.len() == count {
                return Ok(keys);
            }
            if rows.is_empty() || keys.len() > count {
                return Err(ApiError::Pagination);
            }
        }
    }

    /// Add a source audio to My Music. VK may allocate a different ID for the
    /// owned copy; callers must retain this exact source-to-owned association.
    pub fn add_to_library(
        &self,
        expected_owner: i64,
        source: (i64, i64),
        canceled: &AtomicBool,
    ) -> Result<(i64, i64), ApiError> {
        let response = self.library_action_request(
            expected_owner,
            source,
            LibraryAction::Add,
            canceled,
            |generation, method, params| {
                self.detail_request(expected_owner, generation, method, params, canceled)
            },
        )?;
        parse_library_add(&response, expected_owner)
    }

    /// Remove an owned audio. The native API can return several deleted copies,
    /// so every confirmed identity is returned for local library reconciliation.
    pub fn remove_from_library(
        &self,
        expected_owner: i64,
        owned: (i64, i64),
        canceled: &AtomicBool,
    ) -> Result<Vec<(i64, i64)>, ApiError> {
        let response = self.library_action_request(
            expected_owner,
            owned,
            LibraryAction::Remove,
            canceled,
            |generation, method, params| {
                self.detail_request(expected_owner, generation, method, params, canceled)
            },
        )?;
        parse_library_remove(&response, expected_owner, owned)
    }

    /// VK's own owning service also deletes by original source identity. This
    /// handles saved copies with no canonical release ID, after independently
    /// confirming membership in a fresh authenticated metadata response.
    pub fn remove_source_from_library(
        &self,
        expected_owner: i64,
        source: (i64, i64),
        canceled: &AtomicBool,
    ) -> Result<Vec<(i64, i64)>, ApiError> {
        self.remove_source_from_library_request(
            expected_owner,
            source,
            canceled,
            || self.track_metadata(expected_owner, source, canceled),
            |generation, method, params| {
                self.detail_request(expected_owner, generation, method, params, canceled)
            },
        )
    }

    pub(super) fn remove_source_from_library_request(
        &self,
        expected_owner: i64,
        source: (i64, i64),
        canceled: &AtomicBool,
        metadata: impl FnOnce() -> Result<Track, ApiError>,
        request: impl FnOnce(u64, &'static str, Vec<(&'static str, String)>) -> Result<Value, ApiError>,
    ) -> Result<Vec<(i64, i64)>, ApiError> {
        if source.0 == 0 || source.1 <= 0 {
            return Err(ApiError::Format);
        }
        let generation = self.home_owner(expected_owner, canceled)?;
        let fresh = metadata()?;
        self.commit_home_streams(expected_owner, generation, HashMap::new(), canceled)?;
        if fresh.key() != source || fresh.library_liked != Some(true) {
            return Err(ApiError::Rejected);
        }
        let response = self.library_action_request(
            expected_owner,
            source,
            LibraryAction::RemoveSource,
            canceled,
            request,
        )?;
        parse_library_source_remove(&response, expected_owner)
    }

    /// Re-add a just-removed owned track without duplicating it. VK's own
    /// owning service uses audio.restore before attempting audio.add again.
    pub fn restore_to_library(
        &self,
        expected_owner: i64,
        owned: (i64, i64),
        canceled: &AtomicBool,
    ) -> Result<(i64, i64), ApiError> {
        let response = self.library_action_request(
            expected_owner,
            owned,
            LibraryAction::Restore,
            canceled,
            |generation, method, params| {
                self.detail_request(expected_owner, generation, method, params, canceled)
            },
        )?;
        parse_library_restore(&response, owned)
    }

    pub(super) fn library_action_request(
        &self,
        expected_owner: i64,
        key: (i64, i64),
        action: LibraryAction,
        canceled: &AtomicBool,
        request: impl FnOnce(u64, &'static str, Vec<(&'static str, String)>) -> Result<Value, ApiError>,
    ) -> Result<Value, ApiError> {
        if expected_owner <= 0 || key.0 == 0 || key.1 <= 0 {
            return Err(ApiError::Format);
        }
        if matches!(action, LibraryAction::Remove | LibraryAction::Restore)
            && key.0 != expected_owner
        {
            return Err(ApiError::WrongAccount);
        }
        let generation = self.home_owner(expected_owner, canceled)?;
        let mut params = vec![
            ("audio_id", key.1.to_string()),
            ("owner_id", key.0.to_string()),
        ];
        {
            let state = self.state.lock().map_err(|_| ApiError::Unverified)?;
            if canceled.load(Ordering::Acquire) {
                return Err(ApiError::Canceled);
            }
            if state.verified_owner != Some(expected_owner) || state.generation != generation {
                return Err(ApiError::Unverified);
            }
            if let Some(info) = state.streams.get(&key) {
                if !matches!(action, LibraryAction::Restore)
                    && let Some(access_key) = &info.access_key
                {
                    params.push(("access_key", access_key.to_string()));
                }
                if matches!(action, LibraryAction::Add)
                    && let Some(track_code) = &info.track_code
                {
                    params.push(("track_code", track_code.clone()));
                }
            }
        }
        // No automatic retry: these requests change the account's library.
        let response = request(generation, action.method(), params)?;
        self.commit_home_streams(expected_owner, generation, HashMap::new(), canceled)?;
        Ok(response)
    }
}

#[cfg(test)]
mod tests;
