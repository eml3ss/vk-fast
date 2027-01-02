//! Public data the client returns: home, mixes, search, artist,
//! album and playlist pages.

use super::*;

/// Server-provided Home playlist metadata. Access keys stay in memory only.
/// This deliberately does not label a regular playlist as VK Mix.
#[derive(Clone)]
pub struct HomeCollection {
    pub id: String,
    pub owner_id: i64,
    pub playlist_id: i64,
    pub title: String,
    pub subtitle: String,
    pub cover_url: Option<String>,
    pub access_key: Option<Zeroizing<String>>,
}

impl HomeCollection {
    pub fn key(&self) -> (i64, i64) {
        (self.owner_id, self.playlist_id)
    }

    /// The playlist it is, to open or play.
    pub fn playlist(&self) -> AlbumRef {
        AlbumRef {
            id: self.playlist_id,
            owner_id: self.owner_id,
            title: self.title.clone(),
            access_key: self.access_key.as_ref().map(|key| key.to_string()),
            cover_url: self.cover_url.clone(),
        }
    }
}

pub(super) struct ParsedHome {
    pub(super) collections: Vec<HomeCollection>,
    pub(super) streams: HashMap<(i64, i64), StreamInfo>,
}

pub(super) type HomeTracks = (Vec<Track>, HashMap<(i64, i64), StreamInfo>);

pub(super) type ParsedArtist = (ArtistPage, HashMap<(i64, i64), StreamInfo>);

/// VK Mix settings as VK's own "Configure VK Mix" dialog shows them:
/// categories such as mood, familiarity and language, each with options.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MixSettings {
    /// The stream these settings belong to; tuned batches use the same id.
    pub mix_id: String,
    pub title: String,
    pub subtitle: String,
    pub categories: Vec<MixCategory>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MixCategory {
    pub id: String,
    pub title: String,
    /// True when VK marks the group as `pictured_button_horizontal_group`
    /// (moods), where each option has its own icon tile.
    pub pictured: bool,
    pub options: Vec<MixOption>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MixOption {
    pub id: String,
    pub title: String,
    /// The option VK currently applies to this account's mix.
    pub selected: bool,
    /// Validated HTTPS URL of VK's option icon (Lottie JSON with embedded PNG
    /// or a direct image), populated only for pictured categories.
    pub icon_url: Option<String>,
}

/// One tuned VK Mix: like VK's player, a random 13-digit id for this set of
/// choices, sent with every batch, and one option per category.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MixTuning {
    pub mix_id: String,
    pub id: u64,
    pub choices: Vec<MixChoice>,
}

/// The option picked in one category, with the name VK shows for it.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct MixChoice {
    pub category: String,
    pub option: String,
    pub title: String,
}

impl MixTuning {
    /// `{"id":<id>,"<category>":["<option>"],...}`, as VK's web player sends.
    pub(super) fn options(&self) -> String {
        let mut object = serde_json::Map::new();
        object.insert("id".into(), Value::from(self.id));
        for choice in &self.choices {
            object.insert(
                choice.category.clone(),
                Value::from(vec![choice.option.clone()]),
            );
        }
        Value::Object(object).to_string()
    }
}

/// One fresh server-selected batch from the personalized VK Mix stream.
pub struct MixPage {
    pub tracks: Vec<Track>,
    pub has_more: bool,
}

/// Search is independent of the library and keeps temporary media links in memory.
#[derive(Clone, Default)]
pub struct SearchResults {
    pub tracks: Vec<Track>,
    pub artists: Vec<ArtistRef>,
    pub artist_images: HashMap<String, String>,
    pub albums: Vec<AlbumRef>,
    pub playlists: Vec<UserPlaylist>,
    /// Tracks with the words searched for in their lyrics.
    pub lyrics: Vec<LyricsMatch>,
    pub has_more: bool,
    pub next_offset: usize,
    /// How far the tabs other than the tracks' have gone through VK's "Show
    /// all" of this search.
    pub more: SearchMoreState,
    /// Which found albums VK marks as singles or EPs.
    pub album_kinds: HashMap<(i64, i64), crate::vk::artist_releases::Kind>,
}

/// A track found by its lyrics, and the words around what was searched for.
#[derive(Clone)]
pub struct LyricsMatch {
    pub track: Track,
    pub text: String,
}

/// A search tab VK continues past its first results, as its "Show all".
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SearchKind {
    Artists,
    Albums,
    Playlists,
    Lyrics,
}

/// The "Show all" sections of one search, as VK's own search page has
/// them. Their ids are opaque and live only in memory.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SearchSections {
    pub(super) artists: Option<String>,
    pub(super) albums: Option<String>,
    pub(super) playlists: Option<String>,
    pub(super) lyrics: Option<String>,
}

impl SearchSections {
    pub(super) fn get(&self, kind: SearchKind) -> Option<&str> {
        match kind {
            SearchKind::Artists => self.artists.as_deref(),
            SearchKind::Albums => self.albums.as_deref(),
            SearchKind::Playlists => self.playlists.as_deref(),
            SearchKind::Lyrics => self.lyrics.as_deref(),
        }
        .filter(|id| !id.is_empty())
    }

    pub(super) fn slot(&mut self, kind: SearchKind) -> &mut Option<String> {
        match kind {
            SearchKind::Artists => &mut self.artists,
            SearchKind::Albums => &mut self.albums,
            SearchKind::Playlists => &mut self.playlists,
            SearchKind::Lyrics => &mut self.lyrics,
        }
    }
}

/// Where a tab's "Show all" goes on.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum SearchCursor {
    /// Not asked yet: the first page of the section comes next.
    #[default]
    Start,
    Next(String),
    Done,
}

#[derive(Clone, Debug, Default)]
pub struct SearchMoreState {
    pub sections: Option<SearchSections>,
    pub artists: SearchCursor,
    pub albums: SearchCursor,
    pub playlists: SearchCursor,
    pub lyrics: SearchCursor,
}

impl SearchMoreState {
    pub fn cursor(&self, kind: SearchKind) -> &SearchCursor {
        match kind {
            SearchKind::Artists => &self.artists,
            SearchKind::Albums => &self.albums,
            SearchKind::Playlists => &self.playlists,
            SearchKind::Lyrics => &self.lyrics,
        }
    }

    pub fn cursor_mut(&mut self, kind: SearchKind) -> &mut SearchCursor {
        match kind {
            SearchKind::Artists => &mut self.artists,
            SearchKind::Albums => &mut self.albums,
            SearchKind::Playlists => &mut self.playlists,
            SearchKind::Lyrics => &mut self.lyrics,
        }
    }
}

/// One more page of a search tab, from VK's "Show all" section.
#[derive(Clone, Default)]
pub struct SearchMore {
    pub sections: SearchSections,
    pub artists: Vec<ArtistRef>,
    pub artist_images: HashMap<String, String>,
    pub albums: Vec<AlbumRef>,
    pub playlists: Vec<UserPlaylist>,
    pub lyrics: Vec<LyricsMatch>,
    pub album_kinds: HashMap<(i64, i64), crate::vk::artist_releases::Kind>,
    /// Where the section goes on; `None` once VK has no more.
    pub next: Option<String>,
}

impl SearchResults {
    /// Adds a page of a tab, skipping what is already shown, and moves the
    /// tab's cursor on. A page that adds nothing ends the tab, so a section
    /// that repeats itself cannot keep asking.
    pub fn extend_with(&mut self, kind: SearchKind, page: SearchMore) -> usize {
        self.more.sections = Some(page.sections);
        let added = match kind {
            SearchKind::Artists => {
                let mut seen: HashSet<_> = self.artists.iter().map(|a| a.id.clone()).collect();
                let before = self.artists.len();
                for artist in page.artists {
                    if self.artists.len() < MAX_SEARCH_TAB && seen.insert(artist.id.clone()) {
                        self.artists.push(artist);
                    }
                }
                for (id, image) in page.artist_images {
                    self.artist_images.entry(id).or_insert(image);
                }
                self.artists.len() - before
            }
            SearchKind::Albums => {
                self.album_kinds.extend(page.album_kinds);
                let mut seen: HashSet<_> = self.albums.iter().map(|a| (a.owner_id, a.id)).collect();
                let before = self.albums.len();
                for album in page.albums {
                    if self.albums.len() < MAX_SEARCH_TAB && seen.insert((album.owner_id, album.id))
                    {
                        self.albums.push(album);
                    }
                }
                self.albums.len() - before
            }
            SearchKind::Playlists => {
                let mut seen: HashSet<_> = self
                    .playlists
                    .iter()
                    .map(|p| (p.album.owner_id, p.album.id))
                    .collect();
                let before = self.playlists.len();
                for playlist in page.playlists {
                    if self.playlists.len() < MAX_SEARCH_TAB
                        && seen.insert((playlist.album.owner_id, playlist.album.id))
                    {
                        self.playlists.push(playlist);
                    }
                }
                self.playlists.len() - before
            }
            SearchKind::Lyrics => {
                let mut seen: HashSet<_> = self.lyrics.iter().map(|m| m.track.key()).collect();
                let before = self.lyrics.len();
                for found in page.lyrics {
                    if self.lyrics.len() < MAX_SEARCH_TAB && seen.insert(found.track.key()) {
                        self.lyrics.push(found);
                    }
                }
                self.lyrics.len() - before
            }
        };
        let full = self.found(kind) >= MAX_SEARCH_TAB;
        // The section's first page repeats what the search showed already:
        // only a later page that adds nothing ends the tab.
        let first = *self.more.cursor(kind) == SearchCursor::Start;
        *self.more.cursor_mut(kind) = match page.next {
            Some(next) if (added > 0 || first) && !full => SearchCursor::Next(next),
            _ => SearchCursor::Done,
        };
        added
    }

    /// How much its tab has so far.
    pub fn found(&self, kind: SearchKind) -> usize {
        match kind {
            SearchKind::Artists => self.artists.len(),
            SearchKind::Albums => self.albums.len(),
            SearchKind::Playlists => self.playlists.len(),
            SearchKind::Lyrics => self.lyrics.len(),
        }
    }
}

/// A search tab stops growing here, however much more VK has.
pub const MAX_SEARCH_TAB: usize = 1000;

/// Public artist data returned by VK's own catalog. No synthesized library page.
#[derive(Clone)]
pub struct ArtistPage {
    pub artist: ArtistRef,
    pub image_url: Option<String>,
    pub tracks: Vec<Track>,
    pub popular_source: crate::vk::artist_catalog::PopularTracksSource,
    pub latest_releases: Vec<crate::vk::artist_releases::Release>,
    pub discography: Vec<crate::vk::artist_releases::Release>,
    pub releases_error: Option<ApiError>,
    /// The banner, popular tracks and latest releases are shown while the
    /// full discography is still loading.
    pub releases_pending: bool,
    /// VK's "You may also like" artists, in VK's order.
    pub related: Vec<RelatedArtist>,
    /// Others' releases the artist appears on ("Appears on"), in VK's order.
    pub featuring: Vec<crate::vk::artist_releases::Release>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RelatedArtist {
    pub artist: ArtistRef,
    pub image_url: Option<String>,
}

/// Where a moved audio goes: behind one audio or in front of another.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Neighbour {
    After((i64, i64)),
    Before((i64, i64)),
}

#[derive(Clone)]
pub struct AlbumPage {
    pub album: AlbumRef,
    pub artists: Vec<ArtistRef>,
    pub year: Option<u32>,
    pub description: Option<String>,
    pub creator: Option<PlaylistCreator>,
    pub tracks: Vec<Track>,
    /// VK's reported count, independent of the rows successfully returned.
    pub total_tracks: Option<usize>,
    pub stats: AlbumStats,
    /// Album, single or EP, as VK marks the release (`album.type`).
    pub kind: crate::vk::artist_releases::Kind,
    /// Only the first of `tracks` are here yet; more are on their way.
    pub unfinished: bool,
    /// Where the tracks after these begin, in VK's rows, if there are more
    /// that nobody has asked for yet (`ApiClient::collection_tracks`).
    pub next_track: Option<usize>,
}

impl AlbumPage {
    pub fn confirmed_empty(&self) -> bool {
        self.tracks.is_empty() && self.total_tracks == Some(0)
    }

    pub(super) fn observe_track_count(&mut self, count: Option<usize>) {
        // An empty/incomplete items response does not erase a positive count
        // supplied by playlist metadata. Absence is established only by zero.
        if let Some(count) = count {
            self.total_tracks = Some(self.total_tracks.unwrap_or(0).max(count));
        }
        if !self.tracks.is_empty() {
            self.total_tracks = Some(self.total_tracks.unwrap_or(0).max(self.tracks.len()));
        }
    }
}

/// The person or community that owns the original playlist, independent of
/// musical artists and of a saved copy's local playback identity.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlaylistCreator {
    pub owner_id: i64,
    pub name: String,
}

/// Playlists returned by the current account's library. References and access
/// keys remain in memory and are never substituted with Home recommendations.
#[derive(Clone)]
pub struct UserPlaylist {
    pub album: AlbumRef,
    pub kind: CollectionKind,
    pub byline: String,
    /// Server-provided source of a followed copy; never guessed from its title.
    pub original: Option<AlbumRef>,
    pub subtitle: String,
    pub track_count: Option<usize>,
    /// Native edit permission, never inferred from a followed copy's local ID.
    pub can_add_tracks: bool,
    /// An album's own kind (album, single or EP) when VK says it.
    pub release: crate::vk::artist_releases::Kind,
}

#[derive(Clone, Copy, Default, Debug, PartialEq, Eq, Hash)]
pub enum CollectionKind {
    #[default]
    Playlist,
    Album,
}

pub(super) fn collection_kind(value: &Value) -> CollectionKind {
    let album = value
        .get("is_album")
        .is_some_and(|value| value.as_bool() == Some(true) || value.as_u64() == Some(1))
        || value.get("type").is_some_and(|value| {
            value.as_u64() == Some(1)
                || value
                    .as_str()
                    .is_some_and(|kind| matches!(kind, "album" | "single" | "ep"))
        })
        || value
            .get("album_type")
            .and_then(Value::as_str)
            .is_some_and(|kind| matches!(kind, "main" | "album" | "single" | "ep"));
    if album {
        CollectionKind::Album
    } else {
        CollectionKind::Playlist
    }
}

/// Optional release statistics from VK's own playlist metadata. Missing values
/// stay absent: follower counts and the local fetch time are not substitutes.
#[derive(Clone, Default, Debug, PartialEq, Eq)]
pub struct AlbumStats {
    pub plays: Option<u64>,
    pub created_at: Option<i64>,
    pub updated_at: Option<i64>,
}
