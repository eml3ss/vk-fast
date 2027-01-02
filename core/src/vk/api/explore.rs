//! VK's music catalog as its phone app shows it: its «Обзор» tab, the pages
//! that opens, and the shortcuts of its «Моя музыка». Blocks are told apart by VK's
//! own metadata; one the app cannot show is left out, never the page.
//! Advertising is left out too ([`advertising`]).
use super::home_catalog::{
    StreamMap, artist_mixes, image_near, mix_tiles, owner_identity, playlist_cover,
};
use super::*;
use crate::links::{self, Target, TrackLink};

mod curators;
pub use curators::Curator;

/// A tab grows no further than this, however much VK goes on with.
const MAX_BLOCKS: usize = 200;
const MAX_ITEMS: usize = 1000;
const MAX_TILES: usize = 24;
/// The same for the row saved on disk and for VK's answer that replaces it.
pub const EDITORIAL_ID: &str = "home-editorial";
pub const SIMILAR_ID: &str = "home-similar";
const MAX_IDLE: usize = 3;
/// Rows asked for per page of a block's own continuation.
const BLOCK_PAGE: usize = 100;
/// Pictures sharp on a 2× screen.
const CARD_IMAGE: i64 = 400;
const BANNER_IMAGE: i64 = 1200;
/// So many of the tracks listened to last are shown, in no more answers than
/// that.
const RECENT_TRACKS: usize = crate::storage::recent_cache::MAX_RECENT;
const RECENT_PARTS: usize = 4;

/// Where a page of the catalog is read from. Ids and cursors are VK's opaque
/// tokens: they live in memory only and are never logged (no Debug).
#[derive(Clone, PartialEq, Eq, Hash)]
pub enum ExploreSource {
    Section(String),
    /// The rest of a block that has no section of its own.
    Block(String),
    /// A page of VK Music VK gives only by its address.
    Url(String),
    Curator {
        id: String,
        url: String,
    },
    /// The account's own lists, which the app has already: nothing is asked.
    Library(LibraryList),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum LibraryList {
    Playlists,
    Albums,
    Artists,
}

impl ExploreSource {
    /// Tells it from the others in the interface, without VK's own id.
    pub fn tag(&self) -> u64 {
        use std::hash::{DefaultHasher, Hash, Hasher};
        let mut hasher = DefaultHasher::new();
        self.hash(&mut hasher);
        hasher.finish()
    }
}

/// A page of the catalog and what it is called.
#[derive(Clone, PartialEq, Eq)]
pub struct ExploreLink {
    pub title: String,
    pub source: ExploreSource,
}

/// The two of the catalog's tabs the app reads. The rest repeat its own pages.
#[derive(Clone, Default)]
pub struct ExploreTabs {
    pub explore: Option<ExploreSource>,
    /// «Моя музыка», whose shortcuts stand on the app's own page.
    pub library: Option<ExploreSource>,
    /// All of them, for a shortcut that leads to one.
    pub(super) all: Vec<Tab>,
}

#[cfg(any(test, feature = "testing"))]
impl ExploreTabs {
    pub fn synthetic(explore: ExploreSource) -> Self {
        Self {
            explore: Some(explore),
            ..Default::default()
        }
    }
}

#[derive(Clone)]
pub(super) struct Tab {
    title: String,
    /// `section` of its address.
    key: Option<String>,
    source: ExploreSource,
}

/// `section` of an address of VK Music.
fn section_key(url: &str) -> Option<String> {
    query_value(url, "section")
}

/// Whether an address is VK's Home itself, not one block of it.
fn leads_home(url: &str) -> bool {
    section_key(url).as_deref() == Some("general") && query_value(url, "block").is_none()
}

fn query_value(url: &str, key: &str) -> Option<String> {
    let url = reqwest::Url::parse(url).ok()?;
    url.query_pairs()
        .find(|(name, _)| name == key)
        .map(|(_, value)| value.into_owned())
}

/// What a card opens or plays.
#[derive(Clone, PartialEq, Eq)]
pub enum ExploreTarget {
    Album(AlbumRef),
    Playlist(AlbumRef),
    Artist(ArtistRef),
    Owner(PlaylistCreator),
    Track(TrackLink),
    Page(ExploreLink),
    /// The application's own pages VK links to.
    Library,
    Recent,
    /// «Настроить рекомендации».
    Recommendations,
    /// A card of the saved page, by its block and its own name: where it leads
    /// is known once VK answers.
    Later(String, String),
}

#[derive(Clone, PartialEq, Eq)]
pub struct ExploreCard {
    pub title: String,
    pub subtitle: String,
    pub image_url: Option<String>,
    pub target: ExploreTarget,
}

/// How a row of cards looks, by what VK sends in it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExploreLook {
    /// A square cover with the name under it.
    Cover,
    /// A tall picture with the name over it.
    Poster,
    /// A wide picture with the name over it.
    Banner,
    /// A round photo with the name under it.
    Round,
    /// A small picture beside the name.
    Chip,
}

#[derive(Clone)]
pub enum ExploreItems {
    Tracks(Vec<Track>),
    Cards(ExploreLook, Vec<ExploreCard>),
    Mixes(Vec<MixTile>),
    ArtistMixes(Vec<ArtistMix>),
}

impl ExploreItems {
    pub fn len(&self) -> usize {
        match self {
            Self::Tracks(items) => items.len(),
            Self::Cards(_, items) => items.len(),
            Self::Mixes(items) => items.len(),
            Self::ArtistMixes(items) => items.len(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Adds what is not here yet, when both are of one kind.
    fn join(&mut self, more: Self) -> Result<usize, Self> {
        let before = self.len();
        match (&mut *self, more) {
            (Self::Tracks(own), Self::Tracks(more)) => {
                let mut seen: HashSet<_> = own.iter().map(Track::key).collect();
                own.extend(more.into_iter().filter(|track| seen.insert(track.key())));
                own.truncate(MAX_ITEMS);
            }
            (Self::Cards(look, own), Self::Cards(other, more)) if *look == other => {
                for card in more {
                    if own.len() < MAX_ITEMS && !own.iter().any(|item| item.target == card.target) {
                        own.push(card);
                    }
                }
            }
            (_, more) => return Err(more),
        }
        Ok(self.len() - before)
    }
}

#[derive(Clone)]
pub struct ExploreBlock {
    pub id: String,
    pub title: String,
    pub subtitle: String,
    /// "Show all": the page with everything of this block.
    pub all: Option<ExploreLink>,
    /// VK lays it out in full, down the page, rather than in one row.
    pub list: bool,
    pub items: ExploreItems,
}

#[derive(Clone)]
pub struct ExplorePage {
    pub blocks: Vec<ExploreBlock>,
    /// What the page goes on from: a page opened by its address continues as
    /// the section VK answered with.
    pub source: ExploreSource,
    pub next: Option<String>,
    /// Whose page it is, for a curator's.
    pub curator: Option<Curator>,
    /// Continuations in a row that brought nothing the app can show.
    pub(super) idle: usize,
}

impl ExplorePage {
    /// A page that does not go on.
    pub fn whole(source: ExploreSource, blocks: Vec<ExploreBlock>) -> Self {
        Self {
            blocks,
            source,
            next: None,
            curator: None,
            idle: 0,
        }
    }

    #[cfg(any(test, feature = "testing"))]
    pub fn synthetic(blocks: Vec<ExploreBlock>, next: Option<&str>) -> Self {
        Self {
            blocks,
            source: ExploreSource::Section("synthetic".into()),
            next: next.map(str::to_owned),
            curator: None,
            idle: 0,
        }
    }

    /// Adds the page's continuation. One that repeats its cursor, or a third
    /// in a row with nothing new, ends the page.
    pub fn extend(&mut self, more: Self) -> usize {
        let mut added = 0;
        for (index, mut block) in more.blocks.into_iter().enumerate() {
            // A list goes on in a block of its own without a heading.
            if index == 0
                && block.title.is_empty()
                && let Some(last) = self.blocks.last_mut().filter(|last| last.list)
            {
                match last.items.join(block.items) {
                    Ok(count) => {
                        added += count;
                        continue;
                    }
                    Err(items) => block.items = items,
                }
            }
            if self.blocks.len() < MAX_BLOCKS && !self.blocks.iter().any(|own| own.id == block.id) {
                added += block.items.len();
                self.blocks.push(block);
            }
        }
        self.idle = if added == 0 { self.idle + 1 } else { 0 };
        let stuck =
            self.idle >= MAX_IDLE || more.next == self.next || self.blocks.len() >= MAX_BLOCKS;
        self.next = more.next.filter(|_| !stuck);
        added
    }
}

fn list<'a>(value: &'a Value, key: &str) -> impl Iterator<Item = &'a Value> {
    value[key].as_array().into_iter().flatten()
}

/// `<owner>_<id>`, whether or not an access key follows.
fn pair(id: &str) -> Option<(i64, i64)> {
    let mut parts = id.splitn(3, '_');
    Some((parts.next()?.parse().ok()?, parts.next()?.parse().ok()?))
}

/// The ids of a block's items: VK writes them as text or as numbers.
fn ids(block: &Value, key: &str) -> Vec<String> {
    list(block, key)
        .filter_map(|id| {
            id.as_str()
                .map(str::to_owned)
                .or_else(|| id.as_i64().map(|id| id.to_string()))
        })
        .take(MAX_ITEMS)
        .collect()
}

/// The objects a block names, by their `id`, in the block's order.
fn named<'a>(value: &'a Value, pool: &str, ids: Vec<String>) -> Vec<&'a Value> {
    let pool: HashMap<String, &Value> = list(value, pool)
        .filter_map(|item| {
            let id = &item["id"];
            let id = id
                .as_str()
                .map(str::to_owned)
                .or_else(|| id.as_i64().map(|id| id.to_string()))?;
            Some((id, item))
        })
        .collect();
    ids.iter().filter_map(|id| pool.get(id).copied()).collect()
}

/// Marked by VK itself as advertising. What only leads out of the music (a
/// subscription, a mini app, another site) has no target ([`url_target`]) and
/// is left out for that.
fn advertising(value: &Value) -> bool {
    let marked = |value: &Value| {
        value.as_bool() == Some(true)
            || value.as_i64().is_some_and(|flag| flag != 0)
            || value.as_str().is_some_and(|text| !text.is_empty())
            || value.is_object()
    };
    let word = |value: &Value| {
        value.as_str().is_some_and(|text| {
            text.split(|letter: char| !letter.is_ascii_alphanumeric())
                .any(|word| {
                    let word = word.to_ascii_lowercase();
                    matches!(
                        word.as_str(),
                        "ad" | "ads" | "adv" | "advert" | "advertising" | "subscription"
                    )
                })
        })
    };
    ["is_ad", "is_ads", "ad", "ads", "ad_data", "advertiser"]
        .into_iter()
        .any(|key| value.get(key).is_some_and(marked))
        || [
            &value["data_type"],
            &value["type"],
            &value["meta"]["content_type"],
            &value["meta"]["anchor"],
            &value["layout"]["name"],
            &value["layout"]["style"],
        ]
        .into_iter()
        .any(word)
}

/// The page of the application, or of VK's catalog, at `url`. Anything that
/// is not VK Music has none.
fn url_target(url: &str, title: &str, meta: &Value) -> Option<ExploreTarget> {
    if let Some(target) = links::parse(url) {
        let title = title.to_owned();
        return Some(match target {
            Target::Album(album) => ExploreTarget::Album(AlbumRef { title, ..album }),
            Target::Playlist(playlist) => ExploreTarget::Playlist(AlbumRef { title, ..playlist }),
            Target::Artist(artist) => ExploreTarget::Artist(ArtistRef {
                name: title,
                ..artist
            }),
            Target::Track(track) => ExploreTarget::Track(track),
        });
    }
    let parsed = reqwest::Url::parse(url).ok()?;
    if parsed.scheme() != "https"
        || url.len() > links::MAX_URL
        || !matches!(
            parsed.host_str(),
            Some("vk.ru" | "vk.com" | "www.vk.ru" | "www.vk.com" | "m.vk.ru" | "m.vk.com")
        )
    {
        return None;
    }
    // The app has its own Home.
    if leads_home(url) {
        return None;
    }
    let page = |source| {
        Some(ExploreTarget::Page(ExploreLink {
            title: title.to_owned(),
            source,
        }))
    };
    let owner = |id: Option<i64>| {
        Some(ExploreTarget::Owner(PlaylistCreator {
            owner_id: id.filter(|id| *id != 0)?,
            name: title.to_owned(),
        }))
    };
    let id = |text: &str| {
        text.parse::<i64>()
            .ok()
            .filter(|_| !text.starts_with(['+', ' ']))
    };
    let segments: Vec<&str> = parsed
        .path_segments()?
        .filter(|part| !part.is_empty())
        .collect();
    let first = *segments.first()?;
    match first {
        "audio" => {
            for (key, value) in parsed.query_pairs() {
                match (key.as_ref(), value.as_ref()) {
                    ("popup", "recoms_onboarding") => return Some(ExploreTarget::Recommendations),
                    ("catalog", "my_audios") => return Some(ExploreTarget::Library),
                    ("section", "recent") => return Some(ExploreTarget::Recent),
                    // Any other window over VK's own page.
                    ("popup", _) => return None,
                    _ => {}
                }
            }
            parsed.query()?;
            page(ExploreSource::Url(url.to_owned()))
        }
        // The address of a section holds its id.
        "music" if segments.len() == 3 && segments[1] == "catalog" => page(ExploreSource::Section(
            catalog_token(Some(&Value::from(segments[2])))?,
        )),
        "music" if segments.len() > 1 => {
            if segments[1] == "curator" || meta["content_type"] == "curator" {
                curator(url, segments.last()?, meta).and_then(page)
            } else {
                page(ExploreSource::Url(url.to_owned()))
            }
        }
        "curator" => curator(url, segments.last()?, meta).and_then(page),
        _ if segments.len() > 1 => None,
        _ => {
            if let Some(rest) = first.strip_prefix("audios") {
                // VK puts the account's own id into addresses of the catalog:
                // with a section they are not that person's page.
                match section_key(url).as_deref() {
                    Some("recent") => Some(ExploreTarget::Recent),
                    None | Some("all") => owner(id(rest)),
                    Some(_) => page(ExploreSource::Url(url.to_owned())),
                }
            } else if let Some(rest) = first.strip_prefix("id") {
                owner(id(rest).filter(|id| *id > 0))
            } else {
                let rest = ["club", "public"]
                    .into_iter()
                    .find_map(|kind| first.strip_prefix(kind))?;
                owner(id(rest).filter(|id| *id > 0).map(|id| -id))
            }
        }
    }
}

fn curator(url: &str, last: &str, meta: &Value) -> Option<ExploreSource> {
    Some(ExploreSource::Curator {
        id: catalog_token(meta.get("track_code")).or_else(|| Some(last.to_owned()))?,
        url: url.to_owned(),
    })
}

/// What a button or a banner does: `{"action": {"type", "url"}, "section_id"}`.
fn action_target(button: &Value, title: &str) -> Option<ExploreTarget> {
    let action = button.get("action").unwrap_or(button);
    match action["type"].as_str()? {
        "open_section" | "switch_section" => {
            let id = catalog_token(
                button
                    .get("section_id")
                    .or_else(|| action.get("section_id")),
            )?;
            Some(ExploreTarget::Page(ExploreLink {
                title: title.to_owned(),
                source: ExploreSource::Section(id),
            }))
        }
        "open_url" => url_target(
            action["url"].as_str().or_else(|| button["url"].as_str())?,
            title,
            &Value::Null,
        ),
        _ => None,
    }
}

fn buttons(block: &Value) -> impl Iterator<Item = &Value> {
    list(block, "actions").chain(list(block, "buttons"))
}

/// The page with everything of a block, from the block or its heading.
fn show_all(block: &Value, title: &str) -> Option<ExploreLink> {
    let section = catalog_token(block.pointer("/meta/show_all_info/section_id"));
    let section = section.map(|id| ExploreLink {
        title: title.to_owned(),
        source: ExploreSource::Section(id),
    });
    section.or_else(|| {
        buttons(block).find_map(|button| match action_target(button, title)? {
            ExploreTarget::Page(link) => Some(link),
            _ => None,
        })
    })
}

/// The page with everything of the block at `at`: VK says it in the block, in
/// its heading, or in a button of its own under it («Показать больше»).
pub(super) fn rest_of(blocks: &[Value], at: usize) -> Option<ExploreSource> {
    let block = blocks.get(at)?;
    let name = |block: &Value| {
        let name = block["layout"]["name"].as_str();
        name.unwrap_or_default().to_owned()
    };
    let head = at
        .checked_sub(1)
        .map(|before| &blocks[before])
        .filter(|block| name(block).starts_with("header"));
    let under = blocks
        .get(at + 1)
        .filter(|block| block["data_type"] == "action" && name(block) == "horizontal_buttons");
    let link = [head, Some(block), under]
        .into_iter()
        .flatten()
        .find_map(|block| show_all(block, ""));
    // Whatever kind of action the button calls itself, its section opens.
    let section = || {
        buttons(under?).find_map(|button| {
            catalog_token(button.get("section_id"))
                .or_else(|| catalog_token(button["action"].get("section_id")))
                .map(ExploreSource::Section)
        })
    };
    link.map(|link| link.source).or_else(section).or_else(|| {
        catalog_token(block.get("next_from"))?;
        catalog_token(block.get("id")).map(ExploreSource::Block)
    })
}

fn image(value: &Value, edge: i64) -> Option<String> {
    ["image", "images", "photo", "photos"]
        .into_iter()
        .find_map(|key| image_near(value.get(key), edge))
        .or_else(|| {
            ["photo_400", "photo_200", "photo_100", "photo_base"]
                .into_iter()
                .find_map(|key| value[key].as_str().and_then(valid_cover_url))
        })
}

fn title_of(value: &Value) -> Option<String> {
    let title = home_text(
        value["title"].as_str().or_else(|| value["name"].as_str())?,
        160,
    );
    (!title.is_empty()).then_some(title)
}

fn subtitle_of(value: &Value) -> String {
    ["subtitle", "description"]
        .into_iter()
        .filter_map(|key| value[key].as_str())
        .map(|text| home_text(text, 160))
        .find(|text| !text.is_empty())
        .unwrap_or_default()
}

/// Under its name: an album's artists, or who made a playlist (VK names them
/// beside the blocks).
fn playlist_card(value: &Value, playlist: &Value) -> Option<ExploreCard> {
    let mut reference = AlbumRef::from_value(playlist)?;
    reference.title = home_text(&reference.title, 256);
    if reference.title.is_empty() {
        return None;
    }
    if reference.cover_url.is_none() {
        reference.cover_url = playlist_cover(playlist);
    }
    let album = collection_kind(playlist) == CollectionKind::Album;
    let subtitle = if album {
        crate::vk::artist_releases::Release::from_value(playlist)
            .and_then(|release| release.artists)
            .map(|artists| home_text(&artists, 256))
            .unwrap_or_default()
    } else {
        super::catalog::playlist_creator_id(playlist)
            .map(|owner| owner_identity(value, owner).0)
            .unwrap_or_default()
    };
    Some(ExploreCard {
        title: reference.title.clone(),
        subtitle,
        image_url: reference.cover_url.clone(),
        target: if album {
            ExploreTarget::Album(reference)
        } else {
            ExploreTarget::Playlist(reference)
        },
    })
}

fn link_card(link: &Value) -> Option<ExploreCard> {
    if advertising(link) {
        return None;
    }
    let title = title_of(link)?;
    let image_url = image(link, CARD_IMAGE);
    let mut target = url_target(link["url"].as_str()?, &title, &link["meta"])?;
    if let ExploreTarget::Album(album) | ExploreTarget::Playlist(album) = &mut target {
        album.cover_url = image_url.clone();
    }
    Some(ExploreCard {
        title,
        subtitle: subtitle_of(link),
        image_url,
        target,
    })
}

fn banner_card(banner: &Value) -> Option<ExploreCard> {
    if advertising(banner) {
        return None;
    }
    let title = title_of(banner)?;
    let target = banner
        .get("click_action")
        .into_iter()
        .chain(list(banner, "buttons"))
        .find_map(|button| action_target(button, &title))?;
    let line = |key: &str| home_text(banner[key].as_str().unwrap_or_default(), 160);
    Some(ExploreCard {
        subtitle: [line("text"), line("subtext")]
            .into_iter()
            .find(|line| !line.is_empty())
            .unwrap_or_default(),
        image_url: Some(image(banner, BANNER_IMAGE)?),
        title,
        target,
    })
}

fn round(cards: &[ExploreCard]) -> bool {
    cards.iter().all(|card| {
        matches!(
            &card.target,
            ExploreTarget::Artist(_)
                | ExploreTarget::Owner(_)
                | ExploreTarget::Page(ExploreLink {
                    source: ExploreSource::Curator { .. },
                    ..
                })
        )
    })
}

/// Playlists of people with a similar taste, with how similar it is. The
/// `cover` VK sends with the match is a plain backdrop for Home's cards; here
/// they have the playlist's own, or else its first track's.
fn matched_playlists(
    value: &Value,
    block: &Value,
    tracks: &HashMap<(i64, i64), Track>,
) -> Vec<ExploreCard> {
    ids(block, "playlists_ids")
        .iter()
        .filter_map(|id| {
            let mut card = playlist_card(value, catalog_playlist(value, id)?)?;
            let entry = list(value, "recommended_playlists")
                .find(|entry| number(&entry["owner_id"]).zip(number(&entry["id"])) == pair(id));
            let share = entry
                .and_then(|entry| entry["percentage"].as_f64())
                .filter(|share| (0.0..=1.0).contains(share));
            if let Some(share) = share {
                let percent = format!("{}%", (share * 100.0).round());
                card.subtitle = if card.subtitle.is_empty() {
                    percent
                } else {
                    format!("{percent} · {}", card.subtitle)
                };
            }
            if card.image_url.is_none() {
                card.image_url = entry
                    .into_iter()
                    .flat_map(|entry| ids(entry, "audios"))
                    .filter_map(|id| tracks.get(&pair(&id)?)?.cover_url.clone())
                    .next();
            }
            Some(card)
        })
        .collect()
}

fn block_items(
    value: &Value,
    block: &Value,
    tracks: &HashMap<(i64, i64), Track>,
) -> Option<ExploreItems> {
    let layout = block["layout"]["name"].as_str().unwrap_or_default();
    let cards = |look, cards: Vec<ExploreCard>| Some(ExploreItems::Cards(look, cards));
    let items = match block["data_type"].as_str()? {
        "music_audios" => {
            let mut seen = HashSet::new();
            Some(ExploreItems::Tracks(
                ids(block, "audios_ids")
                    .iter()
                    .filter_map(|id| pair(id))
                    .filter(|key| seen.insert(*key))
                    .filter_map(|key| tracks.get(&key).cloned())
                    .collect(),
            ))
        }
        "music_playlists" => {
            let tall = matches!(layout, "recomms_slider");
            let found = ids(block, "playlists_ids")
                .iter()
                .filter_map(|id| {
                    let playlist = catalog_playlist(value, id)?;
                    let mut card = playlist_card(value, playlist)?;
                    // The tall cards say what is in them, as on Home.
                    if tall {
                        card.subtitle = subtitle_of(playlist);
                    }
                    Some(card)
                })
                .collect();
            cards(
                if tall {
                    ExploreLook::Poster
                } else {
                    ExploreLook::Cover
                },
                found,
            )
        }
        "music_recommended_playlists" => {
            cards(ExploreLook::Cover, matched_playlists(value, block, tracks))
        }
        "links" => {
            let found: Vec<_> = named(value, "links", ids(block, "links_ids"))
                .into_iter()
                .filter_map(link_card)
                .collect();
            let release = |card: &ExploreCard| {
                matches!(
                    card.target,
                    ExploreTarget::Album(_) | ExploreTarget::Playlist(_)
                )
            };
            let look = if round(&found) {
                ExploreLook::Round
            } else if found.iter().all(release) {
                ExploreLook::Cover
            } else {
                ExploreLook::Chip
            };
            cards(look, found)
        }
        "artist" | "artists" => cards(
            ExploreLook::Round,
            named(value, "artists", ids(block, "artists_ids"))
                .into_iter()
                .filter_map(|artist| {
                    let id = artist["id"].as_str().filter(|id| valid_artist_id(id))?;
                    let title = title_of(artist)?;
                    Some(ExploreCard {
                        subtitle: String::new(),
                        image_url: image(artist, CARD_IMAGE),
                        target: ExploreTarget::Artist(ArtistRef {
                            id: id.to_owned(),
                            name: title.clone(),
                        }),
                        title,
                    })
                })
                .collect(),
        ),
        "music_owners" => cards(
            ExploreLook::Round,
            named(value, "music_owners", ids(block, "music_owners_ids"))
                .into_iter()
                .filter_map(link_card)
                .collect(),
        ),
        "curator" | "curators" => cards(
            ExploreLook::Round,
            named(value, "curators", ids(block, "curators_ids"))
                .into_iter()
                .filter_map(|curator| {
                    let title = title_of(curator)?;
                    let url = curator["url"]
                        .as_str()
                        .filter(|url| url.starts_with("https://") && url.len() <= 1024)?;
                    Some(ExploreCard {
                        subtitle: subtitle_of(curator),
                        image_url: image(curator, CARD_IMAGE),
                        target: ExploreTarget::Page(ExploreLink {
                            title: title.clone(),
                            source: ExploreSource::Curator {
                                id: number(&curator["id"])?.to_string(),
                                url: url.to_owned(),
                            },
                        }),
                        title,
                    })
                })
                .collect(),
        ),
        "groups" | "groups_items" => {
            let mut own = ids(block, "group_ids");
            own.extend(
                list(block, "group_items")
                    .filter_map(|group| number(&group["id"]))
                    .map(|id| id.to_string()),
            );
            cards(
                ExploreLook::Round,
                named(value, "groups", own)
                    .into_iter()
                    .filter(|group| !advertising(group))
                    .filter_map(|group| {
                        let title = title_of(group)?;
                        Some(ExploreCard {
                            subtitle: String::new(),
                            image_url: image(group, CARD_IMAGE),
                            target: ExploreTarget::Owner(PlaylistCreator {
                                owner_id: -number(&group["id"]).filter(|id| *id > 0)?,
                                name: title.clone(),
                            }),
                            title,
                        })
                    })
                    .collect(),
            )
        }
        "catalog_banners" => cards(
            ExploreLook::Banner,
            named(value, "catalog_banners", ids(block, "catalog_banner_ids"))
                .into_iter()
                .filter_map(banner_card)
                .collect(),
        ),
        "action" => {
            let mixes = mix_tiles(block);
            let artists = artist_mixes(block);
            if !mixes.is_empty() {
                Some(ExploreItems::Mixes(mixes))
            } else if !artists.is_empty() {
                Some(ExploreItems::ArtistMixes(artists))
            } else {
                cards(
                    ExploreLook::Chip,
                    buttons(block)
                        .filter(|button| !advertising(button))
                        .filter_map(|button| {
                            let title = title_of(button)?;
                            Some(ExploreCard {
                                subtitle: subtitle_of(button),
                                image_url: image(button, CARD_IMAGE),
                                target: action_target(button, &title)?,
                                title,
                            })
                        })
                        .collect(),
                )
            }
        }
        _ => None,
    };
    items.filter(|items| !items.is_empty())
}

/// VK's own name of a kind of block, for the log.
fn kind_name(value: &Value) -> String {
    value
        .as_str()
        .unwrap_or("none")
        .chars()
        .filter(|letter| letter.is_ascii_lowercase() || *letter == '_')
        .take(40)
        .collect()
}

/// The blocks of `holder` (a section, or an answer's single `block`) that the
/// app can show, each with the heading VK puts before it.
pub(super) fn parse_blocks<'a>(
    value: &Value,
    blocks: impl Iterator<Item = &'a Value>,
) -> (Vec<ExploreBlock>, StreamMap) {
    let mut tracks = HashMap::new();
    let mut streams = StreamMap::new();
    for raw in list(value, "audios").take(MAX_QUEUED_TRACKS) {
        if let Ok(track) = parse_track(raw) {
            streams.insert(track.key(), stream_info(raw, track.key()));
            tracks.entry(track.key()).or_insert(track);
        }
    }
    let mut found: Vec<ExploreBlock> = Vec::new();
    let mut skipped = Vec::new();
    let mut heading: Option<&Value> = None;
    for block in blocks.take(MAX_BLOCKS) {
        let layout = &block["layout"];
        let name = layout["name"].as_str().unwrap_or_default();
        if block["data_type"] == "none" {
            if name.starts_with("header") {
                heading = Some(block);
            }
            continue;
        }
        let head = heading.take();
        let items = (!advertising(block) && !head.is_some_and(advertising))
            .then(|| block_items(value, block, &tracks))
            .flatten();
        let (Some(items), Some(id)) = (items, catalog_token(block.get("id"))) else {
            skipped.push(format!(
                "{}/{}",
                kind_name(&block["data_type"]),
                kind_name(&layout["name"])
            ));
            // A row of buttons stands between a heading and its list.
            if block["data_type"] == "action" {
                heading = head;
            }
            continue;
        };
        let line = |value: &Value| home_text(value.as_str().unwrap_or_default(), 160);
        let of = |pick: &dyn Fn(&Value) -> String| {
            head.map(pick)
                .filter(|text| !text.is_empty())
                .unwrap_or_else(|| pick(block))
        };
        let title = of(&|block| line(&block["layout"]["title"]));
        let subtitle = of(&|block| {
            [
                &block["layout"]["subtitle"],
                &block["layout"]["top_title"]["text"],
            ]
            .into_iter()
            .map(line)
            .find(|text| !text.is_empty())
            .unwrap_or_default()
        });
        let buttons_block = block["data_type"] == "action";
        let all = head
            .and_then(|head| show_all(head, &title))
            // The buttons of a row of buttons are its own cards.
            .or_else(|| (!buttons_block).then(|| show_all(block, &title)).flatten())
            .or_else(|| {
                catalog_token(block.get("next_from")).map(|_| ExploreLink {
                    title: title.clone(),
                    source: ExploreSource::Block(id.clone()),
                })
            });
        found.push(ExploreBlock {
            id,
            title,
            subtitle,
            all,
            list: name.contains("list") || name.contains("grid"),
            items,
        });
    }
    if !skipped.is_empty() {
        skipped.sort();
        skipped.dedup();
        skipped.truncate(16);
        crate::diagnostics::event(
            "explore",
            &format!("blocks left out: {}", skipped.join(" ")),
        );
    }
    (found, streams)
}

/// The page `source` was answered with; `more` for its continuation.
fn parse_page(
    value: &Value,
    source: &ExploreSource,
    more: bool,
) -> Result<(ExplorePage, StreamMap), ApiError> {
    let holder = if matches!(source, ExploreSource::Block(_)) {
        value.get("block")
    } else {
        value.get("section")
    }
    .ok_or(ApiError::Format)?;
    let curator = curators::of_page(value, holder);
    let (mut blocks, streams) = match source {
        ExploreSource::Block(_) => parse_blocks(value, std::iter::once(holder)),
        _ => {
            let header = |block: &&Value| curator.is_some() && curators::is_banner(block);
            parse_blocks(value, list(holder, "blocks").filter(|block| !header(block)))
        }
    };
    if let [only] = &mut blocks[..]
        && !more
    {
        // A page of one block is that block in full.
        only.list = true;
        only.all = None;
    }
    if matches!(source, ExploreSource::Block(_)) {
        // The page has the block's name already.
        for block in &mut blocks {
            block.title.clear();
            block.subtitle.clear();
        }
    }
    Ok((
        ExplorePage {
            blocks,
            source: source.clone(),
            next: catalog_token(holder.get("next_from")),
            curator,
            idle: 0,
        },
        streams,
    ))
}

fn parse_tabs(value: &Value) -> Result<ExploreTabs, ApiError> {
    let sections = value
        .pointer("/catalog/sections")
        .and_then(Value::as_array)
        .ok_or(ApiError::Format)?;
    let all: Vec<Tab> = sections
        .iter()
        .filter_map(|section| {
            Some(Tab {
                title: title_of(section)?.to_lowercase(),
                key: section["url"].as_str().and_then(section_key),
                source: ExploreSource::Section(catalog_token(section.get("id"))?),
            })
        })
        .collect();
    // By the tab's address, else by its name in the language asked for.
    let find = |key: &str, names: [&str; 2]| {
        all.iter()
            .find(|tab| tab.key.as_deref() == Some(key))
            .or_else(|| all.iter().find(|tab| names.contains(&tab.title.as_str())))
            .map(|tab| tab.source.clone())
    };
    Ok(ExploreTabs {
        explore: find("explore", ["обзор", "explore"]),
        library: find("all", ["моя музыка", "my music"]),
        all,
    })
}

/// A shortcut's name in the app's own words.
pub fn tile_title(title: String) -> String {
    if title == "Артисты и кураторы" {
        "Исполнители и кураторы".into()
    } else {
        title
    }
}

/// Where a shortcut of «Моя музыка» leads. The account's lists are the app's
/// own; what the app has no pages for (podcasts, books, radio) and an address
/// it does not know lead nowhere.
fn tile_target(card: &ExploreCard, tabs: &ExploreTabs) -> Option<ExploreTarget> {
    let page = |source| {
        Some(ExploreTarget::Page(ExploreLink {
            title: card.title.clone(),
            source,
        }))
    };
    let url = match &card.target {
        ExploreTarget::Library => return None,
        ExploreTarget::Page(ExploreLink {
            source: ExploreSource::Url(url),
            ..
        }) => url,
        target => return Some(target.clone()),
    };
    let key = section_key(url).or_else(|| query_value(url, "catalog"))?;
    match key.as_str() {
        "my_playlists" => page(ExploreSource::Library(LibraryList::Playlists)),
        "my_albums" => page(ExploreSource::Library(LibraryList::Albums)),
        "followings" => page(ExploreSource::Library(LibraryList::Artists)),
        key if key.contains("radio") => None,
        key => {
            let title = card.title.to_lowercase();
            let tab = tabs
                .all
                .iter()
                .find(|tab| tab.key.as_deref() == Some(key) || tab.title == title)?;
            page(tab.source.clone())
        }
    }
}

/// VK's shortcuts on «Моя музыка»: playlists, albums, artists and the rest.
fn library_tiles(page: ExplorePage, tabs: &ExploreTabs) -> Vec<ExploreCard> {
    page.blocks
        .into_iter()
        .find_map(|block| match block.items {
            ExploreItems::Cards(ExploreLook::Chip, cards) => Some(cards),
            _ => None,
        })
        .into_iter()
        .flatten()
        .filter_map(|mut card| {
            card.title = tile_title(card.title);
            card.target = tile_target(&card, tabs)?;
            Some(card)
        })
        .take(MAX_TILES)
        .collect()
}

/// «Собрано редакцией» of VK's Home. «Новые релизы» there is a row of the
/// same kind, but only this one has an address of its own.
pub(super) fn editorial(value: &Value, section: &Value) -> Option<ExploreBlock> {
    let blocks = section["blocks"].as_array()?;
    let row = |block: &Value| {
        block["data_type"] == "music_playlists"
            && block["layout"]["name"] == "large_slider"
            && block["url"].as_str().is_some_and(|url| !url.is_empty())
    };
    let at = blocks
        .iter()
        .position(|block| {
            row(block)
                && block["url"]
                    .as_str()
                    .is_some_and(|url| url.contains("editorial"))
        })
        .or_else(|| blocks.iter().rposition(row))?;
    let head = blocks[..at]
        .iter()
        .rposition(|block| {
            block["layout"]["name"]
                .as_str()
                .is_some_and(|name| name.starts_with("header"))
        })
        .unwrap_or(at);
    let (mut found, _) = parse_blocks(value, blocks[head..=at].iter());
    let mut block = found.pop()?;
    block.id = EDITORIAL_ID.into();
    let ExploreItems::Cards(_, cards) = &block.items else {
        return None;
    };
    // A row of albums is new releases, whatever its address.
    let playlists = cards
        .iter()
        .any(|card| matches!(card.target, ExploreTarget::Playlist(_)));
    (playlists && !block.title.is_empty()).then_some(block)
}

/// «Похоже на прослушанное» of VK's Home. VK gives the row no name of its own:
/// it is told by the track it is like, which stands under its heading.
pub(super) fn similar(value: &Value, section: &Value) -> Option<ExploreBlock> {
    let blocks = section["blocks"].as_array()?;
    let pair = blocks.windows(2).find(|pair| {
        pair[1]["data_type"] == "music_audios"
            && pair[0]["layout"]["name"]
                .as_str()
                .is_some_and(|name| name.starts_with("header"))
            && pair[0]["layout"]["subtitle"]
                .as_str()
                .is_some_and(|text| !text.trim().is_empty())
    })?;
    let mut block = parse_blocks(value, pair.iter()).0.pop()?;
    block.id = SIMILAR_ID.into();
    let tracks = matches!(block.items, ExploreItems::Tracks(_));
    (tracks && !block.title.is_empty()).then_some(block)
}

/// The tracks of the page of what was listened to last: its list, and not a
/// row of something else beside it.
fn recent_block(page: &ExplorePage) -> Option<&ExploreBlock> {
    let tracks = |block: &&ExploreBlock| matches!(block.items, ExploreItems::Tracks(_));
    let mut blocks = page.blocks.iter().filter(tracks);
    blocks
        .clone()
        .find(|block| block.list)
        .or_else(|| blocks.next())
}

/// The section a page opened by its address came as; `asked` is the `section`
/// of that address. To one VK does not know it answers with the whole catalog,
/// open on Home: that is not the page.
fn opened_section<'a>(value: &'a Value, asked: Option<&str>) -> Result<&'a Value, ApiError> {
    let sections = value
        .pointer("/catalog/sections")
        .and_then(Value::as_array)
        .ok_or(ApiError::Format)?;
    let home = |section: &Value| {
        section["url"].as_str().is_some_and(leads_home)
            || title_of(section)
                .is_some_and(|title| matches!(title.to_lowercase().as_str(), "главная" | "home"))
    };
    let key = |section: &Value| section["url"].as_str().and_then(section_key);
    if let Some(own) = sections
        .iter()
        .find(|section| asked.is_some() && key(section).as_deref() == asked && !home(section))
    {
        return Ok(own);
    }
    let default = value.pointer("/catalog/default_section");
    sections
        .iter()
        .find(|section| default.is_some() && section.get("id") == default)
        .or_else(|| sections.first())
        .filter(|section| !home(section))
        .ok_or(ApiError::Format)
}

impl ApiClient {
    /// The shortcuts of VK's «Моя музыка».
    pub fn library_tiles(
        &self,
        owner: i64,
        tabs: &ExploreTabs,
        canceled: &AtomicBool,
    ) -> Result<Vec<ExploreCard>, ApiError> {
        let Some(source) = &tabs.library else {
            return Ok(Vec::new());
        };
        self.explore_page(owner, source, None, canceled)
            .map(|page| library_tiles(page, tabs))
    }

    /// What the account listened to last, in any of VK's applications, as VK
    /// keeps it: the newest first.
    pub fn recent_tracks(&self, owner: i64, canceled: &AtomicBool) -> Result<Vec<Track>, ApiError> {
        // By the addresses VK itself links to «Недавно слушали» with: on its
        // «Моя музыка» and on its Home.
        let ask = |url: String| {
            self.recent_tracks_with(url, |source, cursor| {
                self.explore_page(owner, source, cursor, canceled)
            })
        };
        match ask(format!("https://vk.ru/audios{owner}?section=recent")) {
            Err(ApiError::Format) => ask("https://vk.ru/audio?section=recent".into()),
            answer => answer,
        }
    }

    fn recent_tracks_with(
        &self,
        url: String,
        ask: impl Fn(&ExploreSource, Option<&str>) -> Result<ExplorePage, ApiError>,
    ) -> Result<Vec<Track>, ApiError> {
        let mut page = ask(&ExploreSource::Url(url), None)?;
        // A short row with "Show all" is not all of it.
        let whole = recent_block(&page)
            .filter(|block| !block.list)
            .and_then(|block| block.all.as_ref())
            .map(|all| all.source.clone());
        if let Some(whole) = whole {
            page = ask(&whole, None)?;
        }
        for _ in 1..RECENT_PARTS {
            let enough = recent_block(&page).is_none_or(|block| block.items.len() >= RECENT_TRACKS);
            let Some(cursor) = page.next.clone().filter(|_| !enough) else {
                break;
            };
            // What came already is worth showing without the rest.
            match ask(&page.source, Some(&cursor)) {
                Ok(more) => page.extend(more),
                Err(error @ ApiError::Canceled) => return Err(error),
                Err(_) => break,
            };
        }
        let Some(block) = recent_block(&page) else {
            // Nothing was listened to yet, or VK shows it in a way the
            // application does not know: that must not pass for an empty list.
            return if page.blocks.is_empty() {
                Ok(Vec::new())
            } else {
                Err(ApiError::Format)
            };
        };
        let ExploreItems::Tracks(tracks) = &block.items else {
            return Err(ApiError::Format);
        };
        let mut seen = std::collections::HashSet::new();
        Ok(tracks
            .iter()
            .filter(|track| seen.insert(track.key()))
            .take(RECENT_TRACKS)
            .cloned()
            .collect())
    }

    /// The tabs of VK's music catalog, without their blocks.
    pub fn explore_tabs(&self, owner: i64, canceled: &AtomicBool) -> Result<ExploreTabs, ApiError> {
        let generation = self.home_owner(owner, canceled)?;
        parse_tabs(&self.detail_request(
            owner,
            generation,
            "catalog.getAudio",
            vec![("need_blocks", "0".into())],
            canceled,
        )?)
    }

    /// One page of the catalog: a tab, "Show all" or what a card opens. With
    /// a `cursor`, where that page goes on.
    pub fn explore_page(
        &self,
        owner: i64,
        source: &ExploreSource,
        cursor: Option<&str>,
        canceled: &AtomicBool,
    ) -> Result<ExplorePage, ApiError> {
        self.explore_page_with(
            owner,
            source,
            cursor,
            canceled,
            |generation, method, params| {
                self.detail_request(owner, generation, method, params, canceled)
            },
        )
    }

    pub(super) fn explore_page_with(
        &self,
        owner: i64,
        source: &ExploreSource,
        cursor: Option<&str>,
        canceled: &AtomicBool,
        request: impl Fn(u64, &'static str, Vec<(&'static str, String)>) -> Result<Value, ApiError>,
    ) -> Result<ExplorePage, ApiError> {
        let generation = self.home_owner(owner, canceled)?;
        let section = |id: &str| {
            let mut params = vec![
                ("section_id", id.to_owned()),
                ("need_blocks", "1".into()),
                ("extended", "1".into()),
            ];
            params.extend(cursor.map(|cursor| ("start_from", cursor.to_owned())));
            request(generation, "catalog.getSection", params)
        };
        let addressed = match source {
            ExploreSource::Section(id) => {
                return self.explore_answer(
                    owner,
                    generation,
                    section(id)?,
                    source,
                    cursor,
                    canceled,
                );
            }
            ExploreSource::Block(id) => {
                let mut params = vec![
                    ("block_id", id.clone()),
                    ("extended", "1".into()),
                    ("count", BLOCK_PAGE.to_string()),
                ];
                params.extend(cursor.map(|cursor| ("start_from", cursor.to_owned())));
                let value = request(generation, "catalog.getBlockItems", params)?;
                return self.explore_answer(owner, generation, value, source, cursor, canceled);
            }
            ExploreSource::Library(_) => return Err(ApiError::Format),
            ExploreSource::Url(url) => request(
                generation,
                "catalog.getAudio",
                vec![
                    ("url", url.clone()),
                    ("need_blocks", "1".into()),
                    ("extended", "1".into()),
                ],
            ),
            ExploreSource::Curator { id, url } => request(
                generation,
                "catalog.getAudioCurator",
                vec![
                    ("curator_id", id.clone()),
                    ("url", url.clone()),
                    ("need_blocks", "1".into()),
                    ("extended", "1".into()),
                ],
            ),
        };
        let mut value = addressed?;
        let asked = match source {
            ExploreSource::Url(url) => section_key(url),
            _ => None,
        };
        let opened = opened_section(&value, asked.as_deref())?.clone();
        let id = catalog_token(opened.get("id")).ok_or(ApiError::Format)?;
        if opened["blocks"].is_array() {
            value["section"] = opened;
        } else {
            value = section(&id)?;
        }
        let source = ExploreSource::Section(id);
        self.explore_answer(owner, generation, value, &source, cursor, canceled)
    }

    fn explore_answer(
        &self,
        owner: i64,
        generation: u64,
        value: Value,
        source: &ExploreSource,
        cursor: Option<&str>,
        canceled: &AtomicBool,
    ) -> Result<ExplorePage, ApiError> {
        let (page, streams) = parse_page(&value, source, cursor.is_some())?;
        self.commit_home_streams(owner, generation, streams, canceled)?;
        Ok(page)
    }
}

#[cfg(test)]
mod tests;
