//! The last «Обзор» on disk, shown at startup until VK answers. It holds what
//! is seen and VK's ids of tracks, playlists and artists. Ids of its sections
//! and cursors are left out: a card that leads to one waits for the answer.
use super::*;
use crate::{
    app::screen_cache_app::{friend_track, mix_tile, saved_track, tile},
    model::{clean_album_title, valid_cover_url},
    vk::api::{ArtistMix, CatalogMix, ExploreBlock, ExploreLook, PlaylistCreator},
};
use screen_cache::{Explore, Look, SavedBlock, SavedCard, SavedItems, SavedTarget};

const LOOKS: [(ExploreLook, Look); 5] = [
    (ExploreLook::Cover, Look::Cover),
    (ExploreLook::Poster, Look::Poster),
    (ExploreLook::Banner, Look::Banner),
    (ExploreLook::Round, Look::Round),
    (ExploreLook::Chip, Look::Chip),
];

fn release(reference: &AlbumRef) -> screen_cache::Playlist {
    screen_cache::Playlist {
        owner_id: reference.owner_id,
        playlist_id: reference.id,
        title: reference.title.clone(),
        cover_url: reference.cover_url.clone(),
    }
}

fn reference(release: screen_cache::Playlist) -> AlbumRef {
    AlbumRef {
        id: release.playlist_id,
        owner_id: release.owner_id,
        title: clean_album_title(&release.title).to_owned(),
        access_key: None,
        cover_url: picture(release.cover_url),
    }
}

fn picture(url: Option<String>) -> Option<String> {
    url.and_then(|url| valid_cover_url(&url))
}

fn saved_target(target: &ExploreTarget) -> SavedTarget {
    match target {
        ExploreTarget::Album(album) => SavedTarget::Album(release(album)),
        ExploreTarget::Playlist(playlist) => SavedTarget::Playlist(release(playlist)),
        ExploreTarget::Artist(artist) => SavedTarget::Artist {
            id: artist.id.clone(),
            name: artist.name.clone(),
        },
        ExploreTarget::Owner(owner) => SavedTarget::Owner {
            id: owner.owner_id,
            name: owner.name.clone(),
        },
        ExploreTarget::Library => SavedTarget::Library,
        ExploreTarget::Recent => SavedTarget::Recent,
        ExploreTarget::Recommendations => SavedTarget::Recommendations,
        // A page is a section of VK's, a link to a track may have its key.
        ExploreTarget::Page(_) | ExploreTarget::Track(_) | ExploreTarget::Later(..) => {
            SavedTarget::Later
        }
    }
}

pub(in crate::app) fn saved_block(block: &ExploreBlock) -> SavedBlock {
    let items = match &block.items {
        ExploreItems::Tracks(tracks) => {
            SavedItems::Tracks(tracks.iter().map(saved_track).collect())
        }
        ExploreItems::Cards(look, cards) => SavedItems::Cards(
            LOOKS
                .iter()
                .find(|(own, _)| own == look)
                .map_or(Look::Cover, |(_, look)| *look),
            cards
                .iter()
                .map(|card| SavedCard {
                    title: card.title.clone(),
                    subtitle: card.subtitle.clone(),
                    image_url: card.image_url.clone(),
                    target: saved_target(&card.target),
                })
                .collect(),
        ),
        ExploreItems::Mixes(tiles) => SavedItems::Mixes(tiles.iter().map(tile).collect()),
        ExploreItems::ArtistMixes(mixes) => SavedItems::ArtistMixes(
            mixes
                .iter()
                .filter_map(|mix| match &mix.mix {
                    CatalogMix::Artist { entity_id } => Some(screen_cache::ArtistMix {
                        title: mix.title.clone(),
                        description: mix.description.clone(),
                        photo_url: mix.photo_url.clone(),
                        entity_id: entity_id.clone(),
                        background_url: mix.background_url.clone(),
                    }),
                    CatalogMix::Common { .. } => None,
                })
                .collect(),
        ),
    };
    SavedBlock {
        title: block.title.clone(),
        subtitle: block.subtitle.clone(),
        list: block.list,
        items,
    }
}

pub(in crate::app) fn shown_block((index, block): (usize, SavedBlock)) -> ExploreBlock {
    let title = block.title;
    let target = |card: &str, target: SavedTarget| match target {
        SavedTarget::Album(album) => ExploreTarget::Album(reference(album)),
        SavedTarget::Playlist(playlist) => ExploreTarget::Playlist(reference(playlist)),
        SavedTarget::Artist { id, name } => ExploreTarget::Artist(ArtistRef { id, name }),
        SavedTarget::Owner { id, name } => {
            ExploreTarget::Owner(PlaylistCreator { owner_id: id, name })
        }
        SavedTarget::Library => ExploreTarget::Library,
        SavedTarget::Recent => ExploreTarget::Recent,
        SavedTarget::Recommendations => ExploreTarget::Recommendations,
        SavedTarget::Later => ExploreTarget::Later(title.clone(), card.to_owned()),
    };
    let items = match block.items {
        SavedItems::Tracks(tracks) => {
            ExploreItems::Tracks(tracks.into_iter().map(friend_track).collect())
        }
        SavedItems::Cards(look, cards) => ExploreItems::Cards(
            LOOKS
                .iter()
                .find(|(_, own)| *own == look)
                .map_or(ExploreLook::Cover, |(look, _)| *look),
            cards
                .into_iter()
                .map(|card| ExploreCard {
                    target: target(&card.title, card.target),
                    title: card.title,
                    subtitle: card.subtitle,
                    image_url: picture(card.image_url),
                })
                .collect(),
        ),
        SavedItems::Mixes(tiles) => ExploreItems::Mixes(tiles.into_iter().map(mix_tile).collect()),
        SavedItems::ArtistMixes(mixes) => ExploreItems::ArtistMixes(
            mixes
                .into_iter()
                .map(|mix| ArtistMix {
                    title: mix.title,
                    description: mix.description,
                    photo_url: picture(mix.photo_url),
                    background_url: picture(mix.background_url),
                    mix: CatalogMix::Artist {
                        entity_id: mix.entity_id,
                    },
                })
                .collect(),
        ),
    };
    ExploreBlock {
        id: format!("saved:{index}"),
        title,
        subtitle: block.subtitle,
        all: None,
        list: block.list,
        items,
    }
}

impl MusicApp {
    /// The open page: as VK told it, or «Обзор» as it was the last time.
    pub(super) fn explore_page(&self, source: Option<&ExploreSource>) -> Option<Arc<ExplorePage>> {
        source
            .and_then(|source| self.explore.pages.get(source)?.page.clone())
            .or_else(|| {
                let tab = self.page == MusicPage::Explore(None);
                self.explore.saved.clone().filter(|_| tab)
            })
    }

    pub(in crate::app) fn restore_explore(&mut self, saved: Explore) {
        // Names of the blocks are in the language they were asked in.
        if saved.russian != (self.language == Language::Russian) || saved.blocks.is_empty() {
            return;
        }
        let blocks = saved.blocks.into_iter().enumerate().map(shown_block);
        let source = ExploreSource::Section(String::new());
        self.explore.saved = Some(Arc::new(ExplorePage::whole(source, blocks.collect())));
    }

    pub(super) fn saved_explore(&self, page: &ExplorePage) -> Explore {
        Explore {
            russian: self.language == Language::Russian,
            blocks: page.blocks.iter().map(saved_block).collect(),
        }
    }

    /// «Обзор» came from its start: it is what the next launch shows.
    pub(super) fn explore_tab_came(&mut self, ctx: &egui::Context, page: &ExplorePage) {
        self.explore.saved = None;
        if let Some((block, card)) = self.explore.wanted.take()
            && self.page == MusicPage::Explore(None)
        {
            let blocks = page.blocks.iter().filter(|own| own.title == block);
            let target = blocks
                .filter_map(|block| match &block.items {
                    ExploreItems::Cards(_, cards) => Some(cards),
                    _ => None,
                })
                .flatten()
                .find(|own| own.title == card)
                .map(|card| card.target.clone());
            if let Some(target) = target {
                self.explore_intent(ctx, Intent::Cards(explore_ui::Action::Open(target)));
            }
        }
        let Some(owner) = self.session.as_ref().map(|session| session.profile.id) else {
            return;
        };
        if cfg!(test) || self.demo || page.blocks.is_empty() {
            return;
        }
        let saved = self.saved_explore(page);
        if let Ok(worker) = thread::Builder::new()
            .name("vk-screen-cache-save".into())
            .spawn(move || {
                let _ = screen_cache::save_explore(owner, &saved);
            })
        {
            self.workers.push(worker);
        }
    }

    /// Opens a saved card as soon as VK says where it leads.
    pub(super) fn open_explore_later(&mut self, ctx: &egui::Context, block: String, card: String) {
        self.explore.wanted = Some((block, card));
        let source = self.explore_source();
        let asked = source.and_then(|source| self.explore.pages.get(&source)?.request.as_ref());
        if asked.is_none() {
            self.reload_explore(ctx);
        }
    }
}
