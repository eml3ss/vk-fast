//! Catalog pages: artists, albums, playlists, their creators,
//! descriptions and statistics.

use super::*;

pub(super) fn exact_artist(value: &Value, name: &str) -> Result<ArtistRef, ApiError> {
    let rows = value
        .get("items")
        .and_then(Value::as_array)
        .ok_or(ApiError::Format)?;
    // Only the very same name counts, letter case included.
    let name = name.trim();
    let mut matches = rows
        .iter()
        .filter_map(|value| artists_from_object(&serde_json::json!({"main_artists":[value]})).pop())
        .filter(|artist| artist.name.trim() == name);
    let artist = matches.next().ok_or(ApiError::NoStream)?;
    if matches.any(|other| other.id != artist.id) {
        return Err(ApiError::Format);
    }
    Ok(artist)
}

pub(super) fn artist_image(value: &Value) -> Option<String> {
    value
        .get("photo")
        .and_then(Value::as_array)?
        .iter()
        .filter_map(|photo| {
            let url = photo
                .get("url")
                .and_then(Value::as_str)
                .and_then(valid_cover_url)?;
            let width = photo.get("width").and_then(Value::as_u64).unwrap_or(0);
            Some((width, url))
        })
        .max_by_key(|(width, _)| *width)
        .map(|(_, url)| url)
}

pub(super) fn parse_artist_page(
    value: &Value,
    reference: &ArtistRef,
) -> Result<ParsedArtist, ApiError> {
    let sections = value
        .get("catalog")
        .and_then(|v| v.get("sections"))
        .and_then(Value::as_array)
        .ok_or(ApiError::Format)?;
    let default = value["catalog"]["default_section"].as_str();
    let section = sections
        .iter()
        .find(|s| s["id"].as_str() == default)
        .or_else(|| sections.first())
        .ok_or(ApiError::Format)?;
    let blocks = section
        .get("blocks")
        .and_then(Value::as_array)
        .ok_or(ApiError::Format)?;
    // The banner's explicit references identify the requested artist; related
    // artist cards and editorial playlists must not become this artist's data.
    let banner = blocks.iter().find(|block| block["data_type"] == "artist");
    let ids = banner
        .and_then(|b| b.get("artists_ids"))
        .and_then(Value::as_array)
        .ok_or(ApiError::Format)?;
    let raw_artist = value
        .get("artists")
        .and_then(Value::as_array)
        .and_then(|artists| {
            artists.iter().find(|artist| {
                let Some(id) = artist.get("id") else {
                    return false;
                };
                let id_text = id
                    .as_str()
                    .map(str::to_owned)
                    .or_else(|| number(id).map(|id| id.to_string()));
                ids.iter().any(|candidate| candidate == id)
                    && (id_text.as_deref() == Some(reference.id.as_str())
                        || artist.get("domain").and_then(Value::as_str)
                            == Some(reference.id.as_str()))
            })
        })
        .ok_or(ApiError::Format)?;
    let artist = artists_from_object(&serde_json::json!({"main_artists":[raw_artist]}))
        .pop()
        .ok_or(ApiError::Format)?;
    let audio_block = blocks
        .iter()
        .find(|block| block["data_type"] == "music_audios");
    let order = audio_block
        .and_then(|block| block.get("audios_ids"))
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let audio_pool: HashMap<_, _> = value
        .get("audios")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|raw| {
            raw.get("owner_id")
                .and_then(number)
                .zip(raw.get("id").and_then(number))
                .map(|(owner, id)| (format!("{owner}_{id}"), raw))
        })
        .collect();
    let ordered: Vec<_> = order
        .iter()
        .filter_map(Value::as_str)
        .filter_map(|id| audio_pool.get(id).copied().cloned())
        .collect();
    if ordered.len() != order.len() {
        return Err(ApiError::Format);
    }
    let (mut tracks, streams) = home_tracks(&ordered)?;
    for track in &mut tracks {
        track.url = None;
    }
    let release_block = blocks.iter().find(|block| {
        block["data_type"] == "music_playlists" && block["layout"]["style"] == "artist_releases"
    });
    let order = release_block
        .and_then(|block| block.get("playlists_ids"))
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let album_pool: HashMap<_, _> = value
        .get("playlists")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(crate::vk::artist_releases::Release::from_value)
        .map(|release| {
            (
                format!("{}_{}", release.album.owner_id, release.album.id),
                release,
            )
        })
        .collect();
    let latest_releases: Vec<_> = order
        .iter()
        .filter_map(Value::as_str)
        .filter_map(|id| album_pool.get(id).cloned())
        .collect();
    let related = related_artists(value, blocks, &artist);
    let featuring = crate::vk::artist_catalog::featuring_ids(blocks)
        .iter()
        .filter_map(|id| album_pool.get(id.as_str()).cloned())
        .collect();
    let popular_source = crate::vk::artist_catalog::popular_tracks_source(blocks, Some(raw_artist));
    Ok((
        ArtistPage {
            artist,
            image_url: artist_image(raw_artist),
            tracks,
            popular_source,
            discography: latest_releases.clone(),
            latest_releases,
            releases_error: None,
            releases_pending: false,
            related,
            featuring,
        },
        streams,
    ))
}

/// VK's related-artists block: a `links` block whose own URL ends in
/// `/related`, holding artist links (`vk.ru/artist/<id or domain>`). Official
/// community pages are separate `links` blocks and never become artists.
pub(super) fn related_artists(
    value: &Value,
    blocks: &[Value],
    artist: &ArtistRef,
) -> Vec<RelatedArtist> {
    let Some(block) = blocks.iter().find(|block| {
        block["data_type"] == "links"
            && block["url"]
                .as_str()
                .and_then(|url| reqwest::Url::parse(url).ok())
                .is_some_and(|url| url.path().ends_with("/related"))
    }) else {
        return Vec::new();
    };
    let links = value["links"].as_array().map_or(&[][..], Vec::as_slice);
    let mut seen = HashSet::new();
    block["links_ids"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .filter_map(|id| links.iter().find(|link| link["id"].as_str() == Some(id)))
        .filter_map(artist_link)
        .filter(|found| found.artist.id != artist.id && seen.insert(found.artist.id.clone()))
        .take(24)
        .collect()
}

/// A catalog link to an artist page (`vk.ru/artist/<id or domain>`).
pub(super) fn artist_link(link: &Value) -> Option<RelatedArtist> {
    if link["meta"]["content_type"] != "artist" {
        return None;
    }
    let url = reqwest::Url::parse(link["url"].as_str()?).ok()?;
    if url.scheme() != "https"
        || !matches!(
            url.host_str(),
            Some("vk.ru" | "vk.com" | "m.vk.ru" | "m.vk.com")
        )
    {
        return None;
    }
    let mut path = url.path_segments()?;
    let id = (path.next() == Some("artist")).then(|| path.next())??;
    let name = link["title"].as_str()?.trim();
    if !valid_artist_id(id) || name.is_empty() {
        return None;
    }
    let image_url = link["image"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|image| {
            let width = number(&image["width"])?;
            Some((width, valid_cover_url(image["url"].as_str()?)?))
        })
        .min_by_key(|(width, _)| (width - 160).abs())
        .map(|(_, url)| url);
    Some(RelatedArtist {
        artist: ArtistRef {
            id: id.to_owned(),
            name: name.chars().take(256).collect(),
        },
        image_url,
    })
}

pub(super) struct UserPlaylistPage {
    pub(super) items: Vec<UserPlaylist>,
    pub(super) received: usize,
    pub(super) total: Option<usize>,
}

impl UserPlaylistPage {
    pub(super) fn next_offset(&self, offset: usize) -> Option<usize> {
        // VK's count includes playlist slots that are no longer visible to
        // this account. Offset addresses requested slots, not surviving rows.
        let next = offset + 100;
        if self.received == 0
            || self.total.is_some_and(|total| next >= total)
            || (self.total.is_none() && self.received < 100)
        {
            None
        } else {
            Some(next)
        }
    }
}

pub(super) fn parse_user_playlists(value: &Value) -> Result<UserPlaylistPage, ApiError> {
    let rows = value
        .get("items")
        .and_then(Value::as_array)
        .ok_or(ApiError::Format)?;
    if rows.len() > 100 {
        return Err(ApiError::TooLarge);
    }
    let total = match value.get("count") {
        None | Some(Value::Null) => None,
        Some(value) => Some(
            value
                .as_u64()
                .and_then(|count| usize::try_from(count).ok())
                .ok_or(ApiError::Format)?,
        ),
    };
    let mut seen = HashSet::new();
    let mut items = Vec::new();
    for row in rows {
        let mut album = AlbumRef::from_value(row).ok_or(ApiError::Format)?;
        album.title = home_text(&album.title, 4096);
        if album.title.is_empty() {
            return Err(ApiError::Format);
        }
        if !seen.insert((album.owner_id, album.id)) {
            continue;
        }
        let subtitle = ["subtitle", "subTitle", "description"]
            .into_iter()
            .filter_map(|key| row.get(key).and_then(Value::as_str))
            .map(|text| home_text(text, 512))
            .find(|text| !text.is_empty())
            .unwrap_or_default();
        let track_count = row
            .get("count")
            .and_then(Value::as_u64)
            .and_then(|count| usize::try_from(count).ok());
        items.push(UserPlaylist {
            kind: collection_kind(row),
            byline: if collection_kind(row) == CollectionKind::Album {
                artists_from_object(row)
                    .into_iter()
                    .map(|artist| artist.name)
                    .collect::<Vec<_>>()
                    .join(", ")
            } else {
                playlist_creator_id(row)
                    .and_then(|owner| {
                        playlist_creator_from_lookup(row, owner)
                            .or_else(|| playlist_creator_from_lookup(value, owner))
                    })
                    .map_or_else(String::new, |creator| creator.name)
            },
            original: playlist_follow::original_reference(row, &album)?,
            album,
            subtitle,
            track_count,
            can_add_tracks: playlist_can_add_tracks(row),
            release: crate::vk::artist_releases::kind_of(row),
        });
    }
    Ok(UserPlaylistPage {
        items,
        received: rows.len(),
        total,
    })
}

pub(super) fn playlist_can_add_tracks(value: &Value) -> bool {
    let enabled = |value: Option<&Value>| {
        value.is_some_and(|value| value == &Value::Bool(true) || value.as_u64() == Some(1))
    };
    collection_kind(value) == CollectionKind::Playlist
        && value.get("id").and_then(number).is_some_and(|id| id > 0)
        && value
            .get("owner_id")
            .and_then(number)
            .is_some_and(|owner| owner != 0 && owner.checked_abs().is_some())
        && enabled(
            value
                .get("permissions")
                .and_then(|permissions| permissions.get("edit")),
        )
        && !enabled(value.get("is_following"))
        && !enabled(value.get("is_album"))
        && !matches!(
            value.get("type").and_then(Value::as_str),
            Some("album" | "single")
        )
        && value
            .get("type")
            .and_then(Value::as_u64)
            .is_none_or(|kind| kind == 0)
}

pub(super) fn parse_album_page(value: &Value, reference: &AlbumRef) -> Result<AlbumPage, ApiError> {
    let source = match value.get("playlist") {
        Some(source) if source.is_object() => source,
        Some(_) => return Err(ApiError::Format),
        None => value,
    };
    let mut album = AlbumRef::from_value(source).ok_or(ApiError::Format)?;
    if album.id != reference.id || album.owner_id != reference.owner_id {
        return Err(ApiError::Format);
    }
    album.access_key = album.access_key.or_else(|| reference.access_key.clone());
    album.cover_url = album.cover_url.or_else(|| reference.cover_url.clone());
    Ok(AlbumPage {
        unfinished: false,
        next_track: None,
        album,
        artists: artists_from_object(source),
        year: source
            .get("year")
            .and_then(Value::as_u64)
            .and_then(|year| u32::try_from(year).ok())
            .filter(|year| *year > 0),
        description: playlist_description(source.get("description")),
        creator: playlist_creator_id(source)
            .and_then(|owner_id| playlist_creator_from_lookup(value, owner_id)),
        tracks: Vec::new(),
        total_tracks: source
            .get("count")
            .and_then(Value::as_u64)
            .and_then(|count| usize::try_from(count).ok()),
        stats: album_stats(source),
        kind: crate::vk::artist_releases::kind_of(source),
    })
}

pub(super) fn playlist_creator_id(playlist: &Value) -> Option<i64> {
    let valid = |owner_id: i64| owner_id != 0 && owner_id.checked_abs().is_some();
    playlist
        .get("original")
        .and_then(|original| original.get("owner_id"))
        .and_then(number)
        .filter(|owner_id| valid(*owner_id))
        .or_else(|| {
            playlist
                .get("owner_id")
                .and_then(number)
                .filter(|owner_id| valid(*owner_id))
        })
}

pub(super) fn playlist_creator_from_lookup(
    value: &Value,
    owner_id: i64,
) -> Option<PlaylistCreator> {
    let creator = |record: &Value| {
        let id = record.get("id").and_then(number)?;
        if Some(id) != owner_id.checked_abs() {
            return None;
        }
        let name = if owner_id > 0 {
            ["first_name", "last_name"]
                .into_iter()
                .filter_map(|key| record.get(key).and_then(Value::as_str))
                .map(|name| home_text(name, 256))
                .filter(|name| !name.is_empty())
                .collect::<Vec<_>>()
                .join(" ")
        } else {
            home_text(record.get("name").and_then(Value::as_str)?, 512)
        };
        let name = name.chars().take(512).collect::<String>();
        (!name.is_empty()).then_some(PlaylistCreator { owner_id, name })
    };
    let side_tables: &[&str] = if owner_id > 0 {
        &["profiles", "users"]
    } else {
        &["groups"]
    };
    for key in side_tables {
        if let Some(found) = value
            .get(key)
            .and_then(Value::as_array)
            .and_then(|rows| rows.iter().find_map(creator))
        {
            return Some(found);
        }
    }
    if let Some(found) = value
        .as_array()
        .and_then(|rows| rows.iter().find_map(creator))
    {
        return Some(found);
    }
    value
        .get("owner")
        .or_else(|| {
            value
                .get("playlist")
                .and_then(|playlist| playlist.get("owner"))
        })
        .and_then(|owner| {
            owner
                .get(if owner_id > 0 { "user" } else { "group" })
                .or(Some(owner))
        })
        .and_then(creator)
}

/// Extract display text only. Native playlist descriptions can contain HTML;
/// keep their paragraphs without making links or page code executable in egui.
pub(super) fn playlist_description(value: Option<&Value>) -> Option<String> {
    const INPUT_LIMIT: usize = 16_384;
    const OUTPUT_LIMIT: usize = 4096;
    let source = value?.as_str()?;
    let mut plain = String::new();
    let mut tag = String::new();
    let mut inside_tag = false;
    let mut quoted = None;
    let mut hidden = None;
    let mut characters = source.chars().take(INPUT_LIMIT).peekable();
    while let Some(character) = characters.next() {
        if inside_tag {
            if tag.starts_with("!--") {
                if character == '>' && tag.ends_with("--") {
                    tag.clear();
                    inside_tag = false;
                } else {
                    tag.push(character);
                }
                continue;
            }
            match character {
                '"' | '\'' if quoted == Some(character) => quoted = None,
                '"' | '\'' if quoted.is_none() => quoted = Some(character),
                '>' if quoted.is_none() && (!tag.starts_with("!--") || tag.ends_with("--")) => {
                    let name = tag.trim_start();
                    let closing = name.starts_with('/');
                    let name: String = name
                        .trim_start_matches('/')
                        .trim_start()
                        .chars()
                        .take_while(char::is_ascii_alphanumeric)
                        .collect::<String>()
                        .to_ascii_lowercase();
                    if matches!(name.as_str(), "script" | "style") {
                        if closing && hidden.as_deref() == Some(name.as_str()) {
                            hidden = None;
                        } else if !closing && hidden.is_none() {
                            hidden = Some(name.clone());
                        }
                    } else if hidden.is_none()
                        && matches!(
                            name.as_str(),
                            "br" | "p"
                                | "div"
                                | "li"
                                | "ul"
                                | "ol"
                                | "section"
                                | "blockquote"
                                | "pre"
                        )
                    {
                        let previous = plain
                            .chars()
                            .rev()
                            .find(|character| !matches!(character, ' ' | '\t'));
                        if name == "br" || previous.is_some_and(|character| character != '\n') {
                            plain.push('\n');
                        }
                    }
                    tag.clear();
                    inside_tag = false;
                    continue;
                }
                _ => (),
            }
            tag.push(character);
        } else if character == '<'
            && characters
                .peek()
                .is_some_and(|next| next.is_ascii_alphabetic() || matches!(next, '/' | '!'))
        {
            inside_tag = true;
            quoted = None;
            tag.clear();
        } else if hidden.is_none()
            && (!character.is_control() || matches!(character, '\n' | '\r' | '\t'))
        {
            plain.push(character);
        }
    }
    let decoded = html_escape::decode_html_entities(&plain);
    let normalized = decoded.replace("\r\n", "\n").replace('\r', "\n");
    let lines: Vec<_> = normalized
        .lines()
        .map(|line| line.split_whitespace().collect::<Vec<_>>().join(" "))
        .collect();
    let description: String = lines.join("\n").trim().chars().take(OUTPUT_LIMIT).collect();
    (!description.is_empty()).then_some(description)
}

pub(super) fn album_stats(value: &Value) -> AlbumStats {
    let timestamp = |key| {
        value
            .get(key)
            .and_then(|value| {
                value
                    .as_i64()
                    .or_else(|| value.as_str().and_then(|value| value.parse().ok()))
            })
            .filter(|value| (1..=253_402_300_799).contains(value))
    };
    // The first-party playlist entity maps exactly plays/create_time/update_time
    // to playsCount/createdAt/updatedAt (683ba166.9b4ba9aa.js).
    AlbumStats {
        plays: value.get("plays").and_then(|value| {
            value
                .as_u64()
                .or_else(|| value.as_str().and_then(|value| value.parse().ok()))
        }),
        created_at: timestamp("create_time"),
        updated_at: timestamp("update_time"),
    }
}

/// Rows of an album or playlist asked for at a time. Requests go three a
/// second, so a long list has to fit in few of them.
const COLLECTION_ROWS: usize = 1000;

/// The first of them, asked for alone where someone waits to see the list: VK
/// answers 20 rows in a fifth of a second and 1000 in over three.
const COLLECTION_ROWS_FIRST: usize = 20;

/// The same after a reply that was too large to accept.
const COLLECTION_ROWS_SMALL: usize = 100;

fn collection_identity(album: &AlbumRef) -> Vec<(&'static str, String)> {
    vec![
        ("owner_id", album.owner_id.to_string()),
        ("playlist_id", album.id.to_string()),
        ("access_key", album.access_key.clone().unwrap_or_default()),
    ]
}

impl ApiClient {
    /// Current first-party catalog.getAudioArtist returns the canonical banner,
    /// popular block and release references independently of library pagination.
    pub fn artist_page(
        &self,
        expected_owner: i64,
        reference: &ArtistRef,
        canceled: &AtomicBool,
    ) -> Result<ArtistPage, ApiError> {
        self.artist_page_progressive(expected_owner, reference, canceled, |_| {})
    }

    /// An artist's popular tracks, as their page has them, without waiting for
    /// the rest of the page.
    pub fn artist_tracks(
        &self,
        expected_owner: i64,
        reference: &ArtistRef,
        canceled: &AtomicBool,
    ) -> Result<Vec<Track>, ApiError> {
        self.artist_top(expected_owner, reference, canceled)
            .map(|(_, _, page)| page.tracks)
    }

    /// The first response of an artist's page, raw and read.
    fn artist_top(
        &self,
        expected_owner: i64,
        reference: &ArtistRef,
        canceled: &AtomicBool,
    ) -> Result<(u64, Value, ArtistPage), ApiError> {
        let generation = self.home_owner(expected_owner, canceled)?;
        let reference = if reference.id.is_empty() {
            if reference.name.trim().is_empty() || reference.name.len() > 4096 {
                return Err(ApiError::Format);
            }
            let result = self.detail_request(
                expected_owner,
                generation,
                "audio.searchArtists",
                vec![("q", reference.name.clone()), ("count", "20".into())],
                canceled,
            )?;
            exact_artist(&result, &reference.name)?
        } else if valid_artist_id(&reference.id) {
            reference.clone()
        } else {
            return Err(ApiError::Format);
        };
        let value = self.detail_request(
            expected_owner,
            generation,
            "catalog.getAudioArtist",
            vec![
                ("artist_id", reference.id.clone()),
                ("need_blocks", "1".into()),
            ],
            canceled,
        )?;
        let (page, streams) = parse_artist_page(&value, &reference)?;
        self.commit_home_streams(expected_owner, generation, streams, canceled)?;
        Ok((generation, value, page))
    }

    /// Like `artist_page`, but hands over the first response (banner, popular
    /// tracks, latest releases, related artists) before the discography's
    /// continuation requests, so the page can appear immediately, and then
    /// the page again as each discography reply adds to it.
    pub fn artist_page_progressive(
        &self,
        expected_owner: i64,
        reference: &ArtistRef,
        canceled: &AtomicBool,
        mut partial: impl FnMut(ArtistPage),
    ) -> Result<ArtistPage, ApiError> {
        let (generation, value, mut page) = self.artist_top(expected_owner, reference, canceled)?;
        partial(ArtistPage {
            releases_pending: true,
            ..page.clone()
        });
        // The discography shows as its pages arrive, not after the last.
        let loaded = crate::vk::artist_catalog::load_progressive(
            &mut page,
            &value,
            canceled,
            |method, params| {
                self.detail_request(expected_owner, generation, method, params, canceled)
            },
            |so_far| {
                partial(ArtistPage {
                    releases_pending: true,
                    ..so_far.clone()
                })
            },
        );
        if let Err(error) = loaded {
            if matches!(
                error,
                ApiError::Canceled | ApiError::WrongAccount | ApiError::Unverified
            ) {
                return Err(error);
            }
            page.releases_error = Some(error);
        }
        // The rest of "Appears on"; what the first response held stays if
        // this fails. The full discography shows meanwhile.
        partial(ArtistPage {
            releases_pending: true,
            ..page.clone()
        });
        match crate::vk::artist_catalog::load_featuring(
            &mut page,
            &value,
            canceled,
            |method, params| {
                self.detail_request(expected_owner, generation, method, params, canceled)
            },
        ) {
            Err(error @ (ApiError::Canceled | ApiError::WrongAccount | ApiError::Unverified)) => {
                return Err(error);
            }
            Err(error) => crate::diagnostics::event(
                "artist",
                &format!("featuring releases incomplete: {error:?}"),
            ),
            Ok(()) => {}
        }
        Ok(page)
    }

    /// Loads the full list of an artist's popular tracks on demand, reusing
    /// any tracks and continuation references already parsed from the artist
    /// page unless `force_reload` is set.
    #[allow(clippy::too_many_arguments)]
    pub fn artist_popular_tracks_progressive(
        &self,
        expected_owner: i64,
        reference: &ArtistRef,
        source: &crate::vk::artist_catalog::PopularTracksSource,
        initial: Vec<Track>,
        force_reload: bool,
        canceled: &AtomicBool,
        mut partial: impl FnMut(Vec<Track>),
    ) -> Result<Vec<Track>, ApiError> {
        let generation = self.home_owner(expected_owner, canceled)?;
        let artist_id = if reference.id.is_empty() {
            if reference.name.trim().is_empty() || reference.name.len() > 4096 {
                return Err(ApiError::Format);
            }
            let result = self.detail_request(
                expected_owner,
                generation,
                "audio.searchArtists",
                vec![("q", reference.name.clone()), ("count", "20".into())],
                canceled,
            )?;
            exact_artist(&result, &reference.name)?.id
        } else if valid_artist_id(&reference.id) {
            reference.id.clone()
        } else {
            return Err(ApiError::Format);
        };
        crate::vk::artist_catalog::load_popular_tracks_progressive(
            &artist_id,
            source,
            initial,
            force_reload,
            canceled,
            |method, params| {
                self.detail_request(expected_owner, generation, method, params, canceled)
            },
            |raw_batch| {
                let (tracks, streams) = home_tracks(raw_batch)?;
                self.commit_home_streams(expected_owner, generation, streams, canceled)?;
                Ok(tracks)
            },
            |so_far| partial(so_far.to_vec()),
        )
    }

    /// Read the current account's created and saved playlists. The default
    /// endpoint list deliberately has no `owned` filter: followed references
    /// may belong to a different owner while still being in this library.
    pub fn playlists(
        &self,
        expected_owner: i64,
        canceled: &AtomicBool,
    ) -> Result<Vec<UserPlaylist>, ApiError> {
        const MAX_PLAYLISTS: usize = 10_000;
        let generation = self.home_owner(expected_owner, canceled)?;
        let revision = self.playlist_follow_revision(expected_owner, generation, canceled)?;
        let mut playlists = Vec::new();
        let mut seen = HashSet::new();
        let mut offset = 0;
        loop {
            if offset >= MAX_PLAYLISTS {
                return Err(ApiError::TooLarge);
            }
            let response = self.detail_request(
                expected_owner,
                generation,
                "audio.getPlaylists",
                vec![
                    ("owner_id", expected_owner.to_string()),
                    ("count", "100".into()),
                    ("offset", offset.to_string()),
                    ("extended", "1".into()),
                ],
                canceled,
            )?;
            let page = parse_user_playlists(&response)?;
            let next_offset = page.next_offset(offset);
            let before = playlists.len();
            for playlist in page.items {
                if seen.insert((playlist.album.owner_id, playlist.album.id)) {
                    playlists.push(playlist);
                }
            }
            if page.received > 0 && playlists.len() == before {
                return Err(ApiError::Pagination);
            }
            let Some(next_offset) = next_offset else {
                self.cache_followed_playlists(
                    expected_owner,
                    generation,
                    revision,
                    &playlists,
                    canceled,
                )?;
                return Ok(playlists);
            };
            offset = next_offset;
        }
    }

    /// Fetch official album metadata plus every track, with a bounded cursor
    /// walk. Access keys stay in memory and are sent only to VK's own API host.
    pub fn album_page(
        &self,
        expected_owner: i64,
        reference: &AlbumRef,
        canceled: &AtomicBool,
    ) -> Result<AlbumPage, ApiError> {
        self.collection_page(expected_owner, reference, canceled, usize::MAX, None)
            .map(|(page, _)| page)
    }

    /// Up to `limit` tracks of an album or playlist from `offset`, as
    /// `AlbumPage::next_track` tells it.
    pub fn collection_tracks(
        &self,
        expected_owner: i64,
        reference: &AlbumRef,
        offset: usize,
        limit: usize,
        canceled: &AtomicBool,
    ) -> Result<OwnerTracks, ApiError> {
        if !(1..=COLLECTION_ROWS).contains(&limit) {
            return Err(ApiError::Pagination);
        }
        let generation = self.home_owner(expected_owner, canceled)?;
        let mut params = collection_identity(reference);
        params.extend([("count", limit.to_string()), ("offset", offset.to_string())]);
        let value =
            self.detail_request(expected_owner, generation, "audio.get", params, canceled)?;
        let rows = value
            .get("items")
            .and_then(Value::as_array)
            .ok_or(ApiError::Format)?;
        let (mut tracks, streams) = home_tracks(rows)?;
        self.commit_home_streams(expected_owner, generation, streams, canceled)?;
        for track in &mut tracks {
            track.url = None;
        }
        Ok(OwnerTracks {
            tracks,
            given: rows.len(),
            total: value
                .get("count")
                .and_then(Value::as_u64)
                .and_then(|count| usize::try_from(count).ok()),
        })
    }

    /// Only a release's own title, as its page shows it. Track rows can
    /// name an EP or single "Unnamed" or after one of its versions.
    pub fn collection_title(
        &self,
        expected_owner: i64,
        reference: &AlbumRef,
        canceled: &AtomicBool,
    ) -> Result<Option<String>, ApiError> {
        self.collection_title_request(
            expected_owner,
            reference,
            canceled,
            |generation, method, params| {
                self.detail_request(expected_owner, generation, method, params, canceled)
            },
        )
    }

    pub(super) fn collection_title_request(
        &self,
        expected_owner: i64,
        reference: &AlbumRef,
        canceled: &AtomicBool,
        request: impl FnOnce(u64, &'static str, Vec<(&'static str, String)>) -> Result<Value, ApiError>,
    ) -> Result<Option<String>, ApiError> {
        if reference.owner_id == 0 || reference.id <= 0 {
            return Err(ApiError::Format);
        }
        let generation = self.home_owner(expected_owner, canceled)?;
        let mut params = vec![
            ("owner_id", reference.owner_id.to_string()),
            ("playlist_id", reference.id.to_string()),
        ];
        if let Some(key) = reference.access_key.as_ref().filter(|key| !key.is_empty()) {
            params.push(("access_key", key.clone()));
        }
        let value = request(generation, "audio.getPlaylistById", params)?;
        self.commit_home_streams(expected_owner, generation, HashMap::new(), canceled)?;
        let source = value.get("playlist").unwrap_or(&value);
        let returned = AlbumRef::from_value(source).ok_or(ApiError::Format)?;
        if returned.owner_id != reference.owner_id || returned.id != reference.id {
            return Err(ApiError::Format);
        }
        let decoded = html_escape::decode_html_entities(returned.title.trim());
        let title = crate::model::clean_album_title(&decoded).to_owned();
        Ok((!title.is_empty() && !title.eq_ignore_ascii_case("unnamed")).then_some(title))
    }

    /// Like `album_page`, plus whether VK calls the collection an album or
    /// single: a `/music/playlist/` link can point at either. `first` gets the
    /// page with its first tracks while the rest of a longer list load. Of a
    /// list too long for one more reply only about `enough` tracks are read:
    /// `AlbumPage::next_track` tells where the others begin.
    pub fn collection_page(
        &self,
        expected_owner: i64,
        reference: &AlbumRef,
        canceled: &AtomicBool,
        enough: usize,
        mut first: Option<&mut dyn FnMut(AlbumPage, CollectionKind)>,
    ) -> Result<(AlbumPage, CollectionKind), ApiError> {
        if reference.owner_id == 0 || reference.id == 0 {
            return Err(ApiError::Format);
        }
        let generation = self.home_owner(expected_owner, canceled)?;
        let mut metadata_params = collection_identity(reference);
        // First-party getPlaylistByIdExtended asks for owner side tables using
        // extra_fields, not a different method or the public extended flag.
        metadata_params.push(("extra_fields", "owner,duration".into()));
        let value = self.detail_request(
            expected_owner,
            generation,
            "audio.getPlaylistById",
            metadata_params,
            canceled,
        )?;
        let mut page = parse_album_page(&value, reference)?;
        let source = value.get("playlist").unwrap_or(&value);
        let kind = collection_kind(source);
        if page.creator.is_none() && kind == CollectionKind::Playlist {
            page.creator = self.playlist_creator(expected_owner, generation, &value, canceled)?;
        }
        self.collection_tracks_request(
            expected_owner,
            generation,
            &mut page,
            (enough, canceled),
            |params| self.detail_request(expected_owner, generation, "audio.get", params, canceled),
            first.as_mut().map(|first| |page| first(page, kind)),
        )?;
        Ok((page, kind))
    }

    /// Reads the tracks of the album or playlist into `page`, however many
    /// rows VK puts in one reply: all of them, or of a long list `enough`. With `first`, a longer list starts with a
    /// few rows, handed over as an unfinished page.
    pub(super) fn collection_tracks_request(
        &self,
        expected_owner: i64,
        generation: u64,
        page: &mut AlbumPage,
        (enough, canceled): (usize, &AtomicBool),
        mut request: impl FnMut(Vec<(&'static str, String)>) -> Result<Value, ApiError>,
        mut first: Option<impl FnMut(AlbumPage)>,
    ) -> Result<(), ApiError> {
        // A list barely longer than that comes whole as fast.
        let long = page
            .total_tracks
            .is_none_or(|total| total > COLLECTION_ROWS_FIRST * 2);
        let mut asked = if first.is_some() && long {
            COLLECTION_ROWS_FIRST
        } else {
            COLLECTION_ROWS
        };
        let mut offset = 0;
        let mut seen = HashSet::new();
        let mut starts = HashSet::new();
        loop {
            if canceled.load(Ordering::Acquire) {
                return Err(ApiError::Canceled);
            }
            if offset >= MAX_QUEUED_TRACKS {
                return Err(ApiError::TooLarge);
            }
            let mut params = collection_identity(&page.album);
            params.extend([("count", asked.to_string()), ("offset", offset.to_string())]);
            let response = match request(params) {
                Err(ApiError::TooLarge) if asked > COLLECTION_ROWS_SMALL => {
                    asked = COLLECTION_ROWS_SMALL;
                    continue;
                }
                response => response?,
            };
            let rows = response
                .get("items")
                .and_then(Value::as_array)
                .ok_or(ApiError::Format)?;
            let (tracks, streams) = home_tracks(rows)?;
            let before = page.tracks.len();
            let sent_before = tracks
                .first()
                .is_some_and(|first| !starts.insert(first.key()));
            for mut track in tracks {
                if seen.insert(track.key()) {
                    track.url = None;
                    page.tracks.push(track);
                }
            }
            self.commit_home_streams(expected_owner, generation, streams, canceled)?;
            offset += rows.len();
            let count = response.get("count").and_then(Value::as_u64);
            page.observe_track_count(count.and_then(|count| usize::try_from(count).ok()));
            if rows.is_empty() || count.is_some_and(|count| offset as u64 >= count) {
                return Ok(());
            }
            // A short page is not the end: VK may limit one reply. The list
            // ends where nothing new comes, also when VK counts rows it does
            // not send. An earlier page again while more is left is an error.
            if page.tracks.len() == before {
                let more = count.is_some() || rows.len() >= asked;
                return if more && sent_before {
                    Err(ApiError::Pagination)
                } else {
                    Ok(())
                };
            }
            if let Some(mut first) = first.take() {
                first(AlbumPage {
                    unfinished: true,
                    ..page.clone()
                });
                asked = COLLECTION_ROWS;
            }
            // What is left fits in one reply, or there is more of it than
            // anybody may ever look at.
            let left = count.map_or(usize::MAX, |count| count as usize - offset);
            if left > COLLECTION_ROWS {
                let wanted = enough.saturating_sub(page.tracks.len());
                if wanted == 0 {
                    page.next_track = Some(offset);
                    return Ok(());
                }
                if asked > COLLECTION_ROWS_SMALL {
                    asked = wanted.clamp(COLLECTION_ROWS_SMALL, COLLECTION_ROWS);
                }
            } else if asked > COLLECTION_ROWS_SMALL {
                asked = COLLECTION_ROWS;
            }
        }
    }

    pub(super) fn playlist_creator(
        &self,
        expected_owner: i64,
        generation: u64,
        metadata: &Value,
        canceled: &AtomicBool,
    ) -> Result<Option<PlaylistCreator>, ApiError> {
        self.playlist_creator_request(
            expected_owner,
            generation,
            metadata,
            canceled,
            |method, params| {
                self.detail_request(expected_owner, generation, method, params, canceled)
            },
        )
    }

    pub(super) fn playlist_creator_request(
        &self,
        expected_owner: i64,
        generation: u64,
        metadata: &Value,
        canceled: &AtomicBool,
        request: impl FnOnce(&'static str, Vec<(&'static str, String)>) -> Result<Value, ApiError>,
    ) -> Result<Option<PlaylistCreator>, ApiError> {
        self.commit_home_streams(expected_owner, generation, HashMap::new(), canceled)?;
        let Some(owner_id) = playlist_creator_id(metadata.get("playlist").unwrap_or(metadata))
        else {
            return Ok(None);
        };
        let (method, params) = if owner_id > 0 {
            ("users.get", vec![("user_ids", owner_id.to_string())])
        } else {
            let Some(group_id) = owner_id.checked_abs() else {
                return Ok(None);
            };
            ("groups.getById", vec![("group_ids", group_id.to_string())])
        };
        let result = request(method, params);
        self.commit_home_streams(expected_owner, generation, HashMap::new(), canceled)?;
        match result {
            Ok(value) => Ok(playlist_creator_from_lookup(&value, owner_id)),
            Err(error @ (ApiError::WrongAccount | ApiError::Canceled | ApiError::Unverified)) => {
                Err(error)
            }
            // A missing optional owner name must not prevent playback.
            Err(_) => Ok(None),
        }
    }
}

#[cfg(test)]
mod tests;
