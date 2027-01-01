//! Search: popular queries, hints, results by section and their
//! continuations.

use super::*;

pub(super) fn search_query(query: &str) -> Result<&str, ApiError> {
    let query = query.trim();
    if query.is_empty() || query.len() > 4096 || query.chars().any(char::is_control) {
        return Err(ApiError::Format);
    }
    Ok(query)
}

pub(super) fn query_text(value: &Value) -> Result<Option<String>, ApiError> {
    let value = value.as_str().ok_or(ApiError::Format)?;
    if value.len() > 8192 || value.chars().any(char::is_control) {
        return Err(ApiError::Format);
    }
    let value = html_escape::decode_html_entities(value)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    if value.len() > 4096 {
        return Err(ApiError::TooLarge);
    }
    Ok((!value.is_empty()).then_some(value))
}

pub(super) fn search_id(value: &Value) -> Option<String> {
    value
        .as_str()
        .map(str::to_owned)
        .or_else(|| number(value).map(|id| id.to_string()))
}

pub(super) fn parse_popular_queries(value: &Value) -> Result<Vec<String>, ApiError> {
    let sections = value["catalog"]["sections"]
        .as_array()
        .ok_or(ApiError::Format)?;
    let default = value["catalog"]["default_section"].as_str();
    let section = sections
        .iter()
        .find(|section| section["id"].as_str() == default)
        .or_else(|| sections.first())
        .ok_or(ApiError::Format)?;
    let blocks = section["blocks"].as_array().ok_or(ApiError::Format)?;
    let block = blocks
        .iter()
        .find(|block| {
            block["data_type"] == "search_suggestions"
                && block["title"].as_str().is_some_and(|title| {
                    matches!(
                        title.trim().to_lowercase().as_str(),
                        "популярные запросы"
                            | "popular searches"
                            | "popular queries"
                            | "popular requests"
                            | "trending searches"
                    )
                })
        })
        .ok_or(ApiError::Format)?;
    let ids = block["suggestions_ids"]
        .as_array()
        .ok_or(ApiError::Format)?;
    if ids.len() > 100 {
        return Err(ApiError::TooLarge);
    }
    let suggestions = value["suggestions"].as_array().ok_or(ApiError::Format)?;
    if suggestions.len() > 1000 {
        return Err(ApiError::TooLarge);
    }
    let pool: HashMap<_, _> = suggestions
        .iter()
        .filter_map(|suggestion| search_id(&suggestion["id"]).map(|id| (id, suggestion)))
        .collect();
    let mut queries = Vec::new();
    let mut seen = HashSet::new();
    for id in ids.iter().take(20) {
        let id = search_id(id).ok_or(ApiError::Format)?;
        let suggestion = pool.get(&id).ok_or(ApiError::Format)?;
        if let Some(query) = query_text(&suggestion["title"])?
            && seen.insert(query.to_lowercase())
        {
            queries.push(query);
        }
    }
    Ok(queries)
}

pub(super) fn parse_query_hints(value: &Value) -> Result<Vec<String>, ApiError> {
    let list = value["suggestions"].as_array().ok_or(ApiError::Format)?;
    if list.len() > 100 {
        return Err(ApiError::TooLarge);
    }
    let mut queries = Vec::new();
    let mut seen = HashSet::new();
    for item in list.iter().take(10) {
        if let Some(query) = query_text(item)?
            && seen.insert(query.to_lowercase())
        {
            queries.push(query);
        }
    }
    Ok(queries)
}

pub(super) type ParsedSearch = (SearchResults, HashMap<(i64, i64), StreamInfo>);

pub(super) fn parse_search_tracks(value: &Value, offset: usize) -> Result<ParsedSearch, ApiError> {
    let rows = value["items"].as_array().ok_or(ApiError::Format)?;
    if rows.len() > 100 {
        return Err(ApiError::TooLarge);
    }
    // A single row VK formats differently is skipped, not the whole search.
    let mut seen = HashSet::new();
    let mut tracks = Vec::new();
    let mut streams = HashMap::new();
    for raw in rows {
        let Ok(mut track) = parse_track(raw) else {
            continue;
        };
        streams.insert(track.key(), stream_info(raw, track.key()));
        track.url = None;
        if seen.insert(track.key()) {
            tracks.push(track);
        }
    }
    let next_offset = offset.checked_add(rows.len()).ok_or(ApiError::TooLarge)?;
    let count = match value.get("count") {
        None => None,
        Some(value) => Some(value.as_u64().ok_or(ApiError::Format)?),
    };
    let has_more = !rows.is_empty()
        && next_offset < MAX_QUEUED_TRACKS
        && count.map_or(rows.len() == 100, |count| (next_offset as u64) < count);
    Ok((
        SearchResults {
            tracks,
            artists: Vec::new(),
            artist_images: HashMap::new(),
            albums: Vec::new(),
            playlists: Vec::new(),
            lyrics: Vec::new(),
            has_more,
            next_offset,
            more: SearchMoreState::default(),
            album_kinds: HashMap::new(),
        },
        streams,
    ))
}

pub(super) fn parse_search_artists(
    value: &Value,
) -> Result<(Vec<ArtistRef>, HashMap<String, String>), ApiError> {
    let rows = value["items"].as_array().ok_or(ApiError::Format)?;
    if rows.len() > 100 {
        return Err(ApiError::TooLarge);
    }
    let artists: Vec<_> = artists_from_object(&serde_json::json!({"artists": rows}))
        .into_iter()
        .take(12)
        .collect();
    let mut images = HashMap::new();
    for row in rows {
        if let Some(id) = row.get("id").and_then(search_id)
            && artists.iter().any(|artist| artist.id == id)
            && let Some(image) = artist_image(row)
        {
            images.entry(id).or_insert(image);
        }
    }
    Ok((artists, images))
}

pub(super) type AlbumKinds = HashMap<(i64, i64), crate::vk::artist_releases::Kind>;

/// Remembers a single or EP; albums and unmarked releases need no entry.
pub(super) fn note_album_kind(kinds: &mut AlbumKinds, album: &AlbumRef, value: &Value) {
    let kind = crate::vk::artist_releases::kind_of(value);
    if kind != crate::vk::artist_releases::Kind::Unknown {
        kinds.insert((album.owner_id, album.id), kind);
    }
}

pub(super) fn parse_search_albums(value: &Value) -> Result<(Vec<AlbumRef>, AlbumKinds), ApiError> {
    let rows = value["items"].as_array().ok_or(ApiError::Format)?;
    if rows.len() > 100 {
        return Err(ApiError::TooLarge);
    }
    let mut seen = HashSet::new();
    let mut kinds = HashMap::new();
    let albums = rows
        .iter()
        .filter_map(|row| Some((AlbumRef::from_value(row)?, row)))
        .filter(|(album, _)| seen.insert((album.owner_id, album.id)))
        .take(12)
        .map(|(album, row)| {
            note_album_kind(&mut kinds, &album, row);
            album
        })
        .collect();
    Ok((albums, kinds))
}

pub(super) fn parse_search_playlists(value: &Value) -> Result<Vec<UserPlaylist>, ApiError> {
    // The native search returns the same playlist metadata as getPlaylists,
    // including the original owner/id and temporary access key for opening it.
    // Unlike the library, a found playlist VK describes oddly is just skipped.
    let rows = value["items"].as_array().ok_or(ApiError::Format)?;
    if rows.len() > 100 {
        return Err(ApiError::TooLarge);
    }
    let mut single = value.clone();
    let mut seen = HashSet::new();
    let mut playlists = Vec::new();
    for row in rows {
        single["items"] = Value::Array(vec![row.clone()]);
        let Ok(page) = parse_user_playlists(&single) else {
            continue;
        };
        for playlist in page.items {
            if playlists.len() < 20 && seen.insert((playlist.album.owner_id, playlist.album.id)) {
                playlists.push(playlist);
            }
        }
    }
    Ok(playlists)
}

/// An opaque catalog id or cursor, as VK sent it.
pub(super) fn catalog_token(value: Option<&Value>) -> Option<String> {
    value
        .and_then(Value::as_str)
        .filter(|text| {
            !text.is_empty() && text.len() <= 4096 && !text.chars().any(char::is_control)
        })
        .map(str::to_owned)
}

/// A playlist of a catalog answer by its id in a block (`owner_id` and
/// `id`, then possibly an access key).
pub(super) fn catalog_playlist<'a>(value: &'a Value, id: &str) -> Option<&'a Value> {
    let mut parts = id.splitn(3, '_');
    let owner: i64 = parts.next()?.parse().ok()?;
    let id: i64 = parts.next()?.parse().ok()?;
    value["playlists"].as_array()?.iter().find(|playlist| {
        number(&playlist["owner_id"]) == Some(owner) && number(&playlist["id"]) == Some(id)
    })
}

pub(super) fn catalog_link<'a>(value: &'a Value, id: &str) -> Option<&'a Value> {
    value["links"]
        .as_array()?
        .iter()
        .find(|link| link["id"].as_str() == Some(id))
}

pub(super) fn block_ids<'a>(block: &'a Value, key: &str) -> impl Iterator<Item = &'a str> {
    block[key]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .take(200)
}

/// Which tab a catalog block of a search holds: albums (singles and EPs
/// among them) and playlists are both playlist blocks, told apart by their
/// playlists; artists are links to artist pages (curators are links too).
pub(super) fn search_block_kind(value: &Value, block: &Value) -> Option<SearchKind> {
    match block["data_type"].as_str()? {
        "music_playlists" => {
            let playlist =
                block_ids(block, "playlists_ids").find_map(|id| catalog_playlist(value, id))?;
            Some(match collection_kind(playlist) {
                CollectionKind::Album => SearchKind::Albums,
                CollectionKind::Playlist => SearchKind::Playlists,
            })
        }
        "links" => block_ids(block, "links_ids")
            .filter_map(|id| catalog_link(value, id))
            .any(|link| link["meta"]["content_type"] == "artist")
            .then_some(SearchKind::Artists),
        "music_audios" => {
            (block["layout"]["style"] == "found_by_lyrics").then_some(SearchKind::Lyrics)
        }
        _ => None,
    }
}

/// The "Show all" section of each tab in VK's search catalog: a heading
/// whose action opens a section, then the block it heads.
pub(super) fn parse_search_sections(value: &Value) -> SearchSections {
    let mut sections = SearchSections::default();
    let mut heading: Option<String> = None;
    for block in catalog_blocks(value) {
        if matches!(
            block["layout"]["name"].as_str(),
            Some("header" | "header_compact")
        ) {
            heading = block["actions"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|action| {
                    matches!(
                        action["action"]["type"].as_str(),
                        Some("open_section" | "switch_section")
                    )
                })
                .find_map(|action| catalog_token(action.get("section_id")));
            continue;
        }
        if block["data_type"] == "none" {
            continue;
        }
        if let Some(id) = heading.take()
            && let Some(kind) = search_block_kind(value, block)
            && sections.get(kind).is_none()
        {
            *sections.slot(kind) = Some(id);
        }
    }
    sections
}

type LyricsMatches = (Vec<LyricsMatch>, HashMap<(i64, i64), StreamInfo>);

/// The tracks of `blocks` VK found by their lyrics. The words themselves come
/// beside the tracks, by the track's id.
pub(super) fn parse_lyrics_matches<'a>(
    value: &Value,
    blocks: impl Iterator<Item = &'a Value>,
) -> LyricsMatches {
    let rows = |key: &str| value[key].as_array().into_iter().flatten().take(1000);
    let texts: HashMap<&str, &Value> = rows("texts")
        .filter_map(|row| Some((row["id"].as_str()?, &row["text"])))
        .collect();
    let audios: HashMap<(i64, i64), &Value> = rows("audios")
        .filter_map(|row| Some(((number(&row["owner_id"])?, number(&row["id"])?), row)))
        .collect();
    let mut found = Vec::new();
    let mut streams = HashMap::new();
    for id in blocks
        .filter(|block| search_block_kind(value, block) == Some(SearchKind::Lyrics))
        .flat_map(|block| block_ids(block, "audios_ids"))
    {
        let mut parts = id.splitn(3, '_').map(str::parse::<i64>);
        let (Some(Ok(owner)), Some(Ok(audio))) = (parts.next(), parts.next()) else {
            continue;
        };
        let key = (owner, audio);
        let Some(raw) = audios.get(&key) else {
            continue;
        };
        // Without its words it is just another track.
        let text = texts
            .get(id)
            .or_else(|| texts.get(format!("{owner}_{audio}").as_str()))
            .and_then(|text| words(text));
        let (Some(text), Ok(mut track)) = (text, parse_track(raw)) else {
            continue;
        };
        track.url = None;
        if streams.insert(key, stream_info(raw, key)).is_none() {
            found.push(LyricsMatch { track, text });
        }
    }
    (found, streams)
}

/// A piece of lyrics on one line.
fn words(value: &Value) -> Option<String> {
    let text = value.as_str().filter(|text| text.len() <= 8192)?;
    let text = html_escape::decode_html_entities(text)
        .split(|c: char| c.is_whitespace() || c.is_control())
        .filter(|word| !word.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
        .replace("...", "…");
    (!text.is_empty()).then_some(text)
}

/// The blocks of a search's catalog.
fn catalog_blocks(value: &Value) -> impl Iterator<Item = &Value> {
    value
        .pointer("/catalog/sections")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|section| section["blocks"].as_array())
        .flatten()
}

/// A page of a search tab's "Show all" section.
pub(super) fn parse_search_section(
    value: &Value,
    kind: SearchKind,
) -> Result<SearchMore, ApiError> {
    let section = value.get("section").ok_or(ApiError::Format)?;
    let blocks = section["blocks"].as_array().ok_or(ApiError::Format)?;
    let mut page = SearchMore {
        next: catalog_token(section.get("next_from")),
        ..SearchMore::default()
    };
    for block in blocks {
        match (kind, block["data_type"].as_str()) {
            (SearchKind::Artists, Some("links")) => {
                for link in block_ids(block, "links_ids").filter_map(|id| catalog_link(value, id)) {
                    if let Some(found) = artist_link(link) {
                        if let Some(image) = found.image_url {
                            page.artist_images.insert(found.artist.id.clone(), image);
                        }
                        page.artists.push(found.artist);
                    }
                }
            }
            (SearchKind::Albums | SearchKind::Playlists, Some("music_playlists")) => {
                for playlist in
                    block_ids(block, "playlists_ids").filter_map(|id| catalog_playlist(value, id))
                {
                    let album = collection_kind(playlist) == CollectionKind::Album;
                    if kind == SearchKind::Albums && album {
                        if let Some(album) = AlbumRef::from_value(playlist) {
                            note_album_kind(&mut page.album_kinds, &album, playlist);
                            page.albums.push(album);
                        }
                    } else if kind == SearchKind::Playlists && !album {
                        let single = serde_json::json!({"items": [playlist]});
                        if let Ok(found) = parse_user_playlists(&single) {
                            page.playlists.extend(found.items);
                        }
                    }
                }
            }
            _ => {}
        }
    }
    Ok(page)
}

/// An optional search section: account and cancellation errors still stop
/// the search, anything else leaves only that section empty.
pub(super) fn search_section<T>(
    result: Result<Value, ApiError>,
    parse: impl FnOnce(&Value) -> Result<T, ApiError>,
) -> Result<Option<T>, ApiError> {
    match result.and_then(|value| parse(&value)) {
        Ok(section) => Ok(Some(section)),
        Err(
            error @ (ApiError::Canceled
            | ApiError::NoSession
            | ApiError::Expired
            | ApiError::TokenExpired
            | ApiError::WrongAccount
            | ApiError::Unverified),
        ) => Err(error),
        Err(_) => {
            crate::diagnostics::event("search", "optional_section_skipped");
            Ok(None)
        }
    }
}

impl ApiClient {
    /// Suggestions from VK's explicit popular-search block, never local history.
    pub fn search_popular(
        &self,
        owner: i64,
        canceled: &AtomicBool,
    ) -> Result<Vec<String>, ApiError> {
        let generation = self.home_owner(owner, canceled)?;
        let response = self.detail_request(
            owner,
            generation,
            "catalog.getAudioSearch",
            vec![("query", String::new()), ("need_blocks", "1".into())],
            canceled,
        )?;
        parse_popular_queries(&response)
    }

    pub fn search_hints(
        &self,
        owner: i64,
        query: &str,
        canceled: &AtomicBool,
    ) -> Result<Vec<String>, ApiError> {
        let generation = self.home_owner(owner, canceled)?;
        let query = search_query(query)?;
        // The current native method rejects count=100; its website limit is 10.
        let response = self.detail_request(
            owner,
            generation,
            "audio.getSearchSuggestions",
            vec![("query", query.into()), ("count", "10".into())],
            canceled,
        )?;
        parse_query_hints(&response)
    }

    pub fn search(
        &self,
        owner: i64,
        query: &str,
        offset: usize,
        canceled: &AtomicBool,
    ) -> Result<SearchResults, ApiError> {
        self.search_with_preview(owner, query, offset, canceled, &|_| {})
    }

    /// The same search, handing the found tracks and artists to `preview`
    /// as soon as both are back, before albums and playlists are asked for.
    pub fn search_with_preview(
        &self,
        owner: i64,
        query: &str,
        offset: usize,
        canceled: &AtomicBool,
        preview: &(dyn Fn(SearchResults) + Sync),
    ) -> Result<SearchResults, ApiError> {
        self.search_request(
            owner,
            query,
            offset,
            canceled,
            preview,
            |generation, method, params| {
                self.detail_request(owner, generation, method, params, canceled)
            },
        )
    }

    pub(super) fn search_request(
        &self,
        owner: i64,
        query: &str,
        offset: usize,
        canceled: &AtomicBool,
        preview: &(dyn Fn(SearchResults) + Sync),
        request: impl Fn(u64, &'static str, Vec<(&'static str, String)>) -> Result<Value, ApiError>
        + Sync,
    ) -> Result<SearchResults, ApiError> {
        let generation = self.home_owner(owner, canceled)?;
        let query = search_query(query)?;
        if offset >= MAX_QUEUED_TRACKS {
            return Err(ApiError::TooLarge);
        }
        let section = |method: &'static str, count: &str, offset: usize| {
            request(
                generation,
                method,
                vec![
                    ("q", query.into()),
                    ("count", count.into()),
                    ("offset", offset.to_string()),
                ],
            )
        };
        if offset > 0 {
            let (page, streams) =
                parse_search_tracks(&section("audio.search", "100", offset)?, offset)?;
            self.commit_home_streams(owner, generation, streams, canceled)?;
            return Ok(page);
        }
        let join = |handle: thread::ScopedJoinHandle<'_, Result<Value, ApiError>>| {
            handle.join().unwrap_or(Err(ApiError::Network))
        };
        // Tracks and artists go out first, together; albums and playlists
        // follow once they are back. VK takes three requests a second
        // (`pace`), so the later two would wait for their turn anyway,
        // and the first results (the popup under the search field shows
        // them while albums and playlists load) are not held up by them.
        let (tracks, artists) = thread::scope(|scope| {
            let artists = scope.spawn(|| section("audio.searchArtists", "12", 0));
            let tracks = section("audio.search", "100", 0);
            (tracks, join(artists))
        });
        let (mut page, streams) = parse_search_tracks(&tracks?, 0)?;
        // Artists, albums and playlists only add to the found tracks: one of
        // them failing or carrying an unexpected row must not hide the rest.
        if let Some(artists) = search_section(artists, parse_search_artists)? {
            (page.artists, page.artist_images) = artists;
            // VK found none: the tab has nothing to go on asking for. One
            // that failed instead still asks when it is opened.
            if page.artists.is_empty() {
                page.more.artists = SearchCursor::Done;
            }
        }
        // The tracks are playable from the preview already.
        self.commit_home_streams(owner, generation, streams, canceled)?;
        preview(page.clone());
        if canceled.load(Ordering::Acquire) {
            return Err(ApiError::Canceled);
        }
        // VK finds words in lyrics only in its search page's catalog, which
        // names the "Show all" sections of the tabs as well.
        let (albums, playlists, catalog) = thread::scope(|scope| {
            let albums = scope.spawn(|| section("audio.searchAlbums", "12", 0));
            let catalog = scope.spawn(|| {
                let params = vec![("query", query.into()), ("need_blocks", "1".into())];
                request(generation, "catalog.getAudioSearch", params)
            });
            let playlists = section("audio.searchPlaylists", "20", 0);
            (join(albums), playlists, join(catalog))
        });
        if let Some((albums, kinds)) = search_section(albums, parse_search_albums)? {
            page.albums = albums;
            page.album_kinds = kinds;
            if page.albums.is_empty() {
                page.more.albums = SearchCursor::Done;
            }
        }
        if let Some(playlists) = search_section(playlists, parse_search_playlists)? {
            page.playlists = playlists;
            if page.playlists.is_empty() {
                page.more.playlists = SearchCursor::Done;
            }
        }
        let mut streams = HashMap::new();
        if let Some((sections, (lyrics, links))) = search_section(catalog, |catalog| {
            let lyrics = parse_lyrics_matches(catalog, catalog_blocks(catalog));
            Ok((parse_search_sections(catalog), lyrics))
        })? {
            page.lyrics = lyrics;
            streams = links;
            if sections.get(SearchKind::Lyrics).is_none() {
                page.more.lyrics = SearchCursor::Done;
            }
            page.more.sections = Some(sections);
        }
        // Still the same account and session as when the search began.
        self.commit_home_streams(owner, generation, streams, canceled)?;
        Ok(page)
    }

    /// The next page of a search tab, the way VK's search page shows more
    /// after "Show all": the search's own catalog names the tab's section
    /// (asked once per search, then kept in `sections`), and the section
    /// pages on by its cursor.
    pub fn search_more(
        &self,
        owner: i64,
        query: &str,
        kind: SearchKind,
        sections: Option<SearchSections>,
        cursor: Option<&str>,
        canceled: &AtomicBool,
    ) -> Result<SearchMore, ApiError> {
        self.search_more_request(
            owner,
            query,
            kind,
            sections,
            cursor,
            canceled,
            |generation, method, params| {
                self.detail_request(owner, generation, method, params, canceled)
            },
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn search_more_request(
        &self,
        owner: i64,
        query: &str,
        kind: SearchKind,
        sections: Option<SearchSections>,
        cursor: Option<&str>,
        canceled: &AtomicBool,
        request: impl Fn(u64, &'static str, Vec<(&'static str, String)>) -> Result<Value, ApiError>,
    ) -> Result<SearchMore, ApiError> {
        let generation = self.home_owner(owner, canceled)?;
        let query = search_query(query)?;
        let sections = match sections {
            Some(sections) => sections,
            None => parse_search_sections(&request(
                generation,
                "catalog.getAudioSearch",
                vec![("query", query.into()), ("need_blocks", "1".into())],
            )?),
        };
        let Some(section) = sections.get(kind).map(str::to_owned) else {
            crate::diagnostics::event("search", &format!("no_show_all kind={kind:?}"));
            return Ok(SearchMore {
                sections,
                ..SearchMore::default()
            });
        };
        let mut params = vec![
            ("section_id", section),
            ("need_blocks", "1".into()),
            ("extended", "1".into()),
        ];
        if let Some(cursor) = cursor {
            params.push(("start_from", cursor.into()));
        }
        let value = request(generation, "catalog.getSection", params)?;
        let mut page = parse_search_section(&value, kind)?;
        page.sections = sections;
        let mut streams = HashMap::new();
        if kind == SearchKind::Lyrics {
            let blocks = value["section"]["blocks"].as_array().into_iter().flatten();
            (page.lyrics, streams) = parse_lyrics_matches(&value, blocks);
        }
        // Still the same account and session as when the search began.
        self.commit_home_streams(owner, generation, streams, canceled)?;
        Ok(page)
    }
}

#[cfg(test)]
mod tests;
