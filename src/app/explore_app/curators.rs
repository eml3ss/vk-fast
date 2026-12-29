//! Curators: the header of their page, following them, and the row of the
//! followed ones beside the followed artists.
use super::*;
use crate::ui::detail_ui;
use crate::vk::api::{Curator, ExploreBlock, ExploreLook};

#[derive(Default)]
pub(super) struct State {
    /// The followed ones, as VK lists them.
    pub(super) shown: Option<ExploreBlock>,
    pub(super) request: Option<Request<Option<ExploreBlock>>>,
    pub(super) asked: bool,
    pub(super) follow: Option<Follow>,
    /// The picture of the card a page was opened from: its header shows that
    /// one from the first frame, and does not change it for VK's answer.
    pictures: HashMap<ExploreSource, String>,
}

pub(super) struct Follow {
    pub(super) request: Request<()>,
    pub(super) curator: Curator,
    pub(super) follow: bool,
}

fn source_of(target: &ExploreTarget) -> Option<&ExploreSource> {
    match target {
        ExploreTarget::Page(ExploreLink {
            source: source @ ExploreSource::Curator { .. },
            ..
        }) => Some(source),
        _ => None,
    }
}

fn is_of(card: &ExploreCard, curator: &Curator) -> bool {
    matches!(source_of(&card.target), Some(ExploreSource::Curator { url, .. }) if *url == curator.url)
}

/// The block Play in the header plays.
fn first_tracks(page: &ExplorePage) -> Option<(usize, &[Track])> {
    page.blocks
        .iter()
        .enumerate()
        .find_map(|(index, block)| match &block.items {
            ExploreItems::Tracks(tracks) => Some((index, &tracks[..])),
            _ => None,
        })
}

impl MusicApp {
    pub(super) fn load_curators(&mut self, ctx: &egui::Context, refresh: bool) {
        let state = &self.explore.curators;
        if state.request.is_some() || (state.asked && !refresh) {
            return;
        }
        self.explore.curators.asked = true;
        self.explore.curators.request =
            self.explore_request(ctx, false, |client, owner, canceled| {
                client.followed_curators(owner, canceled)
            });
    }

    /// Returns an error that ends the session.
    pub(super) fn poll_curators(&mut self, ctx: &egui::Context) -> Option<ApiError> {
        let current = self.session.as_ref().map(|session| session.profile.id);
        let ends = |error: &ApiError| {
            matches!(
                error,
                ApiError::Expired | ApiError::NoSession | ApiError::WrongAccount
            )
        };
        let mut lost = None;
        let state = &mut self.explore.curators;
        if let Some(result) = state.request.as_ref().and_then(Request::answer) {
            let owner = state.request.take().map(|request| request.owner);
            if owner == current {
                let source = ExploreSource::Library(LibraryList::Artists);
                let page = self.explore.pages.entry(source).or_default();
                page.error = None;
                match result {
                    Ok(shown) => state.shown = shown,
                    Err(ApiError::Canceled) => state.asked = false,
                    Err(error) if ends(&error) => lost = Some(error),
                    Err(error) => page.error = Some(error),
                }
                ctx.request_repaint();
            }
        }
        let state = &mut self.explore.curators;
        let answer = state
            .follow
            .as_ref()
            .and_then(|follow| follow.request.answer());
        if let Some(result) = answer
            && let Some(asked) = state.follow.take()
        {
            if Some(asked.request.owner) != current {
                return lost;
            }
            match result {
                Ok(()) => self.curator_followed(&asked.curator, asked.follow),
                Err(error) => {
                    // It is as it was: nothing moves for it.
                    self.follow_beat = None;
                    if ends(&error) {
                        lost = Some(error);
                    } else if error != ApiError::Canceled {
                        self.track_menu_error = Some(error);
                    }
                }
            }
            ctx.request_repaint();
        }
        lost
    }

    /// VK has confirmed it: the curator's page and the row of them agree.
    pub(super) fn curator_followed(&mut self, curator: &Curator, follow: bool) {
        for loaded in self.explore.pages.values_mut() {
            if let Some(page) = &mut loaded.page
                && page
                    .curator
                    .as_ref()
                    .is_some_and(|own| own.id == curator.id)
                && let Some(own) = &mut Arc::make_mut(page).curator
            {
                own.followed = Some(follow);
            }
        }
        let state = &mut self.explore.curators;
        // An answer on its way may be from before.
        if state.request.take().is_some() {
            state.asked = false;
        }
        match state.shown.as_mut().map(|block| &mut block.items) {
            Some(ExploreItems::Cards(_, cards)) => {
                cards.retain(|card| !is_of(card, curator));
                if follow {
                    let source = ExploreSource::Curator {
                        id: curator.id.to_string(),
                        url: curator.url.clone(),
                    };
                    let card = ExploreCard {
                        title: curator.name.clone(),
                        subtitle: String::new(),
                        image_url: curator.image_url.clone(),
                        target: ExploreTarget::Page(ExploreLink {
                            title: curator.name.clone(),
                            source,
                        }),
                    };
                    cards.insert(0, card);
                } else if cards.is_empty() {
                    state.shown = None;
                }
            }
            // The first one: VK's row of them is read anew.
            _ => state.asked = false,
        }
    }

    pub(super) fn curator_follow_view(&self, curator: &Curator) -> Option<detail_ui::FollowView> {
        self.session.as_ref()?.music.as_ref()?;
        let saved = curator.followed?;
        let asked = self.explore.curators.follow.as_ref();
        let pending = asked.filter(|asked| asked.curator.id == curator.id);
        Some(detail_ui::FollowView {
            // What the user has asked for shows at once.
            saved: pending.map_or(saved, |asked| asked.follow),
            busy: asked.is_some(),
            pending: pending.is_some(),
            motion: self.follow_motion(&Followed::Curator(curator.id)),
        })
    }

    fn toggle_curator_follow(&mut self, ctx: &egui::Context, curator: Curator) {
        let Some(view) = self
            .curator_follow_view(&curator)
            .filter(|view| !view.busy && !self.demo)
        else {
            return;
        };
        let (id, follow) = (curator.id, !view.saved);
        let request = self.explore_request(ctx, false, move |client, owner, canceled| {
            client.set_curator_follow(owner, id, follow, canceled)
        });
        match request {
            Some(request) => {
                self.beat_follow(Followed::Curator(id), follow);
                self.explore.curators.follow = Some(Follow {
                    request,
                    curator,
                    follow,
                });
            }
            None => self.track_menu_error = Some(ApiError::Network),
        }
    }

    /// A card is being opened: a curator's picture goes with them.
    pub(super) fn keep_curator_picture(&mut self, target: &ExploreTarget) {
        let Some(source) = source_of(target) else {
            return;
        };
        let pages = self.explore.pages.values();
        let picture = pages
            .filter_map(|loaded| loaded.page.as_ref())
            .flat_map(|page| &page.blocks)
            .filter_map(|block| match &block.items {
                ExploreItems::Cards(_, cards) => Some(cards),
                _ => None,
            })
            .flatten()
            .find(|card| source_of(&card.target) == Some(source))
            .and_then(|card| card.image_url.clone());
        if let Some(picture) = picture {
            self.explore
                .curators
                .pictures
                .insert(source.clone(), picture);
        }
    }

    /// The header of a curator's page, like an artist's, and what they say
    /// about themselves.
    pub(super) fn curator_header(
        &mut self,
        ui: &mut egui::Ui,
        link: &ExploreLink,
    ) -> Option<Intent> {
        let loaded = self.explore.pages.get(&link.source);
        let page = loaded.and_then(|loaded| loaded.page.clone());
        let loading = page.is_none() && loaded.is_none_or(|loaded| loaded.error.is_none());
        let curator = page.as_ref().and_then(|page| page.curator.as_ref());
        let tracks = page
            .as_ref()
            .and_then(|page| first_tracks(page))
            .map_or(&[][..], |(_, tracks)| tracks);
        let picture = self.explore.curators.pictures.get(&link.source).cloned();
        let picture = picture.or_else(|| curator?.image_url.clone());
        let view = detail_ui::ArtistView {
            language: self.language,
            name: curator.map_or(&link.title, |curator| &curator.name),
            image_url: picture.as_deref(),
            track_count: tracks.len(),
            loading,
            playing: self.shows_pause() && self.plays_one_of(tracks),
            follow: curator.and_then(|curator| self.curator_follow_view(curator)),
            mix: false,
            more: self.more_view(tracks, loading),
        };
        let action = detail_ui::curator_header(ui, &mut self.covers, view);
        let about = curator.map_or("", |curator| &curator.description);
        detail_ui::playlist_description(ui, about);
        ui.add_space(if about.is_empty() { 20.0 } else { 10.0 });
        action.map(|action| Intent::Curator(Box::new(action)))
    }

    fn plays_one_of(&self, tracks: &[Track]) -> bool {
        self.playing
            .as_ref()
            .is_some_and(|playing| tracks.iter().any(|track| track.key() == playing.key()))
    }

    pub(super) fn curator_action(&mut self, ctx: &egui::Context, action: detail_ui::Action) {
        let page = self
            .explore_source()
            .and_then(|source| self.explore.pages.get(&source)?.page.clone());
        let Some(page) = page else { return };
        let tracks = first_tracks(&page);
        match (action, tracks) {
            (detail_ui::Action::ToggleLibraryLike, _) => {
                if let Some(curator) = page.curator.clone() {
                    self.toggle_curator_follow(ctx, curator);
                }
            }
            (detail_ui::Action::CopyLink, _) => {
                if let Some(curator) = &page.curator {
                    ctx.copy_text(curator.url.clone());
                    self.playlist_notice(self.language.text("Ссылка скопирована", "Link copied"));
                }
            }
            (detail_ui::Action::CopyName(name), _) => self.copy_name(ctx, name),
            (detail_ui::Action::PlayNext, Some((_, tracks))) => self.play_list_next(ctx, tracks),
            (detail_ui::Action::Play, Some((_, tracks))) if self.plays_one_of(tracks) => {
                self.toggle_playback(ctx);
            }
            (
                action @ (detail_ui::Action::Play | detail_ui::Action::Shuffle),
                Some((index, tracks)),
            ) => {
                self.leave_mix();
                if action == detail_ui::Action::Shuffle {
                    let keys: Vec<_> = tracks.iter().map(Track::key).collect();
                    self.play_order.set_shuffle(true, &keys, None);
                    self.save_playback_modes();
                }
                let origin = self.name_explore_queue(&page.blocks[index]);
                self.start_queue_from(ctx, tracks.to_vec(), origin);
            }
            _ => {}
        }
    }

    /// The row of followed curators, down the page like the artists above it.
    pub(super) fn curators_block(&self, id: String) -> Option<ExploreBlock> {
        let mut block = self.explore.curators.shown.clone()?;
        if let ExploreItems::Cards(look, _) = &mut block.items {
            *look = ExploreLook::Round;
        }
        block.id = id;
        block.title = self.language.text("Кураторы", "Curators").into();
        block.subtitle.clear();
        block.list = true;
        Some(block)
    }
}
