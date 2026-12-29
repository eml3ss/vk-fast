//! VK's music catalog as its phone app shows it: the tabs of
//! `catalog.getAudio` and the blocks of each. Blocks are told apart by VK's
//! own metadata; one the app cannot show is left out, never the page.
//! Advertising is left out too ([`advertising`]).
use super::home_catalog::{StreamMap, artist_mixes, image_near, mix_tiles, playlist_cover};
use super::*;
use crate::platform::link_router::{self, Target, TrackLink};

/// A tab grows no further than this, however much VK goes on with.
const MAX_BLOCKS: usize = 200;
const MAX_ITEMS: usize = 1000;
const MAX_TABS: usize = 24;
const MAX_IDLE: usize = 3;
/// Rows asked for per page of a block's own continuation.
const BLOCK_PAGE: usize = 100;
/// Pictures sharp on a 2× screen.
const CARD_IMAGE: i64 = 400;
const BANNER_IMAGE: i64 = 1200;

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

/// The catalog's tabs, in VK's order, and the one to open first.
#[derive(Clone)]
pub struct ExploreTabs {
    pub tabs: Vec<ExploreLink>,
    pub first: usize,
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
    /// Continuations in a row that brought nothing the app can show.
    pub(super) idle: usize,
}

impl ExplorePage {
    #[cfg(test)]
    pub fn synthetic(blocks: Vec<ExploreBlock>, next: Option<&str>) -> Self {
        Self {
            blocks,
            source: ExploreSource::Section("synthetic".into()),
            next: next.map(str::to_owned),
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
    if let Some(target) = link_router::parse(url) {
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
        || url.len() > link_router::MAX_URL
        || !matches!(
            parsed.host_str(),
            Some("vk.ru" | "vk.com" | "www.vk.ru" | "www.vk.com" | "m.vk.ru" | "m.vk.com")
        )
    {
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
                owner(id(rest))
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

fn playlist_card(playlist: &Value) -> Option<ExploreCard> {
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
        String::new()
    };
    Some(ExploreCard {
        title: reference.title.clone(),
        subtitle: if subtitle.is_empty() {
            subtitle_of(playlist)
        } else {
            subtitle
        },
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

/// Playlists of people with a similar taste, with how similar it is.
fn matched_playlists(value: &Value, block: &Value) -> Vec<ExploreCard> {
    ids(block, "playlists_ids")
        .iter()
        .filter_map(|id| {
            let mut card = playlist_card(catalog_playlist(value, id)?)?;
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
            if let Some(cover) = entry
                .and_then(|entry| entry["cover"].as_str())
                .and_then(valid_cover_url)
            {
                card.image_url = Some(cover);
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
            let found = ids(block, "playlists_ids")
                .iter()
                .filter_map(|id| playlist_card(catalog_playlist(value, id)?))
                .collect();
            let tall = matches!(layout, "recomms_slider");
            cards(
                if tall {
                    ExploreLook::Poster
                } else {
                    ExploreLook::Cover
                },
                found,
            )
        }
        "music_recommended_playlists" => cards(ExploreLook::Cover, matched_playlists(value, block)),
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
    items.filter(|items| items.len() > 0)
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
fn parse_blocks<'a>(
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
    let (mut blocks, streams) = match source {
        ExploreSource::Block(_) => parse_blocks(value, std::iter::once(holder)),
        _ => parse_blocks(value, list(holder, "blocks")),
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
    let default = value
        .pointer("/catalog/default_section")
        .and_then(Value::as_str);
    let mut tabs: Vec<ExploreLink> = Vec::new();
    let (mut explore, mut named, mut opened) = (None, None, None);
    for section in sections {
        let (Some(id), Some(title)) = (catalog_token(section.get("id")), title_of(section)) else {
            continue;
        };
        if tabs.len() >= MAX_TABS || advertising(section) {
            continue;
        }
        let at = Some(tabs.len());
        if default == Some(id.as_str()) {
            opened = at;
        }
        let by_url = section["url"]
            .as_str()
            .and_then(|url| reqwest::Url::parse(url).ok())
            .is_some_and(|url| {
                url.query_pairs()
                    .any(|(key, value)| key == "section" && value == "explore")
            });
        if by_url {
            explore = at;
        }
        if matches!(title.to_lowercase().as_str(), "обзор" | "explore") {
            named = at;
        }
        tabs.push(ExploreLink {
            title,
            source: ExploreSource::Section(id),
        });
    }
    if tabs.is_empty() {
        return Err(ApiError::Format);
    }
    Ok(ExploreTabs {
        tabs,
        first: explore.or(named).or(opened).unwrap_or(0),
    })
}

/// The section a page opened by its address came as.
fn opened_section(value: &Value) -> Result<&Value, ApiError> {
    let sections = value
        .pointer("/catalog/sections")
        .and_then(Value::as_array)
        .ok_or(ApiError::Format)?;
    let default = value.pointer("/catalog/default_section");
    sections
        .iter()
        .find(|section| default.is_some() && section.get("id") == default)
        .or_else(|| sections.first())
        .ok_or(ApiError::Format)
}

impl ApiClient {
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
        let opened = opened_section(&value)?.clone();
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
