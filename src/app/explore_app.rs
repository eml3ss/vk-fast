//! Explore: VK's whole music catalog, tab by tab. Each page is asked for when
//! it is opened and goes on as it is scrolled; one that fails leaves the rest
//! of the page, and of the application, as they are.
use super::*;
use crate::{
    ui::{explore_ui, spinner::Spinner, tab_swipe},
    vk::api::{ExploreItems, ExploreLink, ExplorePage, ExploreSource, ExploreTabs, ExploreTarget},
};
use std::hash::{DefaultHasher, Hash, Hasher};

/// Pages kept to come back to; the rest are asked for again.
const KEPT_PAGES: usize = 24;
/// How far below the window the page is already being continued.
const AHEAD: f32 = 700.0;
/// How long the blocks take to come up in place of the spinner, in seconds.
const APPEAR: f64 = 0.22;

struct Request<T> {
    owner: i64,
    /// It continues the page rather than replaces it.
    more: bool,
    canceled: Arc<AtomicBool>,
    receiver: Receiver<Result<T, ApiError>>,
}

impl<T> Drop for Request<T> {
    fn drop(&mut self) {
        self.canceled.store(true, Ordering::Release);
    }
}

impl<T> Request<T> {
    fn answer(&self) -> Option<Result<T, ApiError>> {
        match self.receiver.try_recv() {
            Ok(result) => Some(result),
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => Some(Err(ApiError::Network)),
        }
    }
}

#[derive(Default)]
struct Loaded {
    page: Option<Arc<ExplorePage>>,
    request: Option<Request<ExplorePage>>,
    error: Option<ApiError>,
    /// The error is of the continuation: what is there stays.
    more_failed: bool,
    /// When the first blocks came, for their fade.
    arrived: Option<f64>,
}

#[derive(Default)]
pub(super) struct State {
    tabs: Option<Arc<ExploreTabs>>,
    selected: usize,
    swipe: tab_swipe::Swipe,
    request: Option<Request<ExploreTabs>>,
    error: Option<ApiError>,
    /// The tabs are being asked again, and the open one after them.
    refresh: bool,
    pages: HashMap<ExploreSource, Loaded>,
}

enum Intent {
    Cards(explore_ui::Action),
    /// A row of the block with this index.
    Track(usize, Box<TrackAction>),
    ShowAll(ExploreLink),
    More,
    Retry,
}

impl MusicApp {
    /// What the open Explore page shows, once the tabs are known.
    fn explore_source(&self) -> Option<ExploreSource> {
        match &self.page {
            MusicPage::Explore(Some(link)) => Some(link.source.clone()),
            MusicPage::Explore(None) => {
                let tabs = self.explore.tabs.as_ref()?;
                Some(tabs.tabs.get(self.explore.selected)?.source.clone())
            }
            _ => None,
        }
    }

    pub(super) fn explore_error(&self) -> &Option<ApiError> {
        self.explore_source()
            .and_then(|source| self.explore.pages.get(&source))
            .map_or(&self.explore.error, |loaded| &loaded.error)
    }

    /// Asks for what the open page lacks. Nothing that failed is asked again
    /// by itself.
    pub(super) fn drive_explore(&mut self, ctx: &egui::Context) {
        if self.settings_open
            || self.demo
            || !matches!(self.page, MusicPage::Explore(_))
            || !self.search_ready()
        {
            return;
        }
        match self.explore_source() {
            Some(source) => {
                if self.explore.pages.get(&source).is_none_or(|loaded| {
                    loaded.page.is_none() && loaded.request.is_none() && loaded.error.is_none()
                }) {
                    self.load_explore_page(ctx, source, None);
                }
            }
            None if self.explore.error.is_none() => self.load_explore_tabs(ctx),
            None => {}
        }
    }

    fn explore_request<T: Send + 'static>(
        &mut self,
        ctx: &egui::Context,
        more: bool,
        ask: impl FnOnce(&ApiClient, i64, &AtomicBool) -> Result<T, ApiError> + Send + 'static,
    ) -> Option<Request<T>> {
        let session = self.session.as_ref()?;
        let client = session.music.clone()?;
        let owner = session.profile.id;
        let canceled = Arc::new(AtomicBool::new(false));
        let worker_cancel = canceled.clone();
        let (sender, receiver) = mpsc::sync_channel(1);
        let ctx = self.repaint_target.with_context(ctx);
        let worker = thread::Builder::new()
            .name("vk-explore".into())
            .spawn(move || {
                let result = ask(&client, owner, &worker_cancel)
                    .map_err(|error| client.confirm_expired(owner, error));
                let _ = sender.send(result);
                ctx.request_repaint();
            })
            .ok()?;
        self.workers.retain(|worker| !worker.is_finished());
        self.workers.push(worker);
        Some(Request {
            owner,
            more,
            canceled,
            receiver,
        })
    }

    fn load_explore_tabs(&mut self, ctx: &egui::Context) {
        if self.explore.request.is_some() {
            return;
        }
        self.explore.error = None;
        self.explore.request = self.explore_request(ctx, false, |client, owner, canceled| {
            client.explore_tabs(owner, canceled)
        });
        if self.explore.request.is_none() {
            self.explore.error = Some(ApiError::Network);
        }
    }

    /// The page from its start, or where it goes on with a `cursor`.
    fn load_explore_page(
        &mut self,
        ctx: &egui::Context,
        source: ExploreSource,
        cursor: Option<String>,
    ) {
        let more = cursor.is_some();
        // A page opened by its address goes on as the section it came as.
        let asked = self
            .explore
            .pages
            .get(&source)
            .and_then(|loaded| loaded.page.as_ref())
            .filter(|_| more)
            .map_or_else(|| source.clone(), |page| page.source.clone());
        let request = self.explore_request(ctx, more, move |client, owner, canceled| {
            client.explore_page(owner, &asked, cursor.as_deref(), canceled)
        });
        if self.explore.pages.len() >= KEPT_PAGES && !self.explore.pages.contains_key(&source) {
            self.explore.pages.clear();
        }
        let loaded = self.explore.pages.entry(source).or_default();
        loaded.error = request.is_none().then_some(ApiError::Network);
        loaded.more_failed = more && request.is_none();
        loaded.request = request;
    }

    pub(super) fn poll_explore(&mut self, ctx: &egui::Context) {
        let mut lost = None;
        let current = self.session.as_ref().map(|session| session.profile.id);
        if let Some(result) = self.explore.request.as_ref().and_then(Request::answer) {
            let owner = self.explore.request.take().map(|request| request.owner);
            if owner == current {
                match result {
                    Ok(tabs) => self.take_explore_tabs(ctx, tabs),
                    Err(ApiError::Canceled) => {}
                    Err(error) => lost = self.explore_failed(error),
                }
                ctx.request_repaint();
            }
        }
        let now = ctx.input(|input| input.time);
        for loaded in self.explore.pages.values_mut() {
            let Some(result) = loaded.request.as_ref().and_then(Request::answer) else {
                continue;
            };
            let Some(request) = loaded.request.take() else {
                continue;
            };
            if Some(request.owner) != current {
                continue;
            }
            match result {
                Ok(page) => {
                    loaded.error = None;
                    loaded.more_failed = false;
                    match &mut loaded.page {
                        Some(own) if request.more => {
                            Arc::make_mut(own).extend(page);
                        }
                        own => {
                            if own.is_none() {
                                loaded.arrived = Some(now);
                            }
                            *own = Some(Arc::new(page));
                        }
                    }
                }
                Err(ApiError::Canceled) => {}
                Err(error @ (ApiError::Expired | ApiError::NoSession | ApiError::WrongAccount)) => {
                    lost = Some(error)
                }
                Err(error) => {
                    loaded.error = Some(error);
                    loaded.more_failed = request.more;
                }
            }
            ctx.request_repaint();
        }
        if let Some(error) = lost {
            self.disconnect_session("explore", error);
        }
    }

    /// The tabs did not come: the error stands on the page there is, if any.
    /// Returns one that ends the session.
    fn explore_failed(&mut self, error: ApiError) -> Option<ApiError> {
        self.explore.refresh = false;
        if matches!(
            error,
            ApiError::Expired | ApiError::NoSession | ApiError::WrongAccount
        ) {
            return Some(error);
        }
        let open = self
            .explore
            .tabs
            .as_ref()
            .and_then(|tabs| tabs.tabs.get(self.explore.selected))
            .and_then(|tab| self.explore.pages.get_mut(&tab.source));
        match open {
            Some(loaded) => {
                loaded.error = Some(error);
                loaded.more_failed = false;
            }
            None => self.explore.error = Some(error),
        }
        None
    }

    fn take_explore_tabs(&mut self, ctx: &egui::Context, tabs: ExploreTabs) {
        self.explore.error = None;
        let refresh = std::mem::take(&mut self.explore.refresh);
        let open = self
            .explore
            .tabs
            .as_ref()
            .and_then(|old| old.tabs.get(self.explore.selected))
            .cloned();
        // The open tab stays open, whatever its id is now.
        self.explore.selected = open
            .as_ref()
            .and_then(|open| tabs.tabs.iter().position(|tab| tab.title == open.title))
            .unwrap_or(tabs.first);
        let source = tabs.tabs[self.explore.selected].source.clone();
        self.explore.tabs = Some(Arc::new(tabs));
        self.explore.swipe.clear();
        if refresh {
            // What it shows stays there until its answer comes.
            let shown = open.and_then(|open| self.explore.pages.remove(&open.source));
            self.explore.pages.clear();
            if let Some(shown) = shown {
                self.explore.pages.insert(source.clone(), shown);
            }
            self.load_explore_page(ctx, source, None);
        }
    }

    /// Whether the open page is being asked for from its start.
    fn explore_loading(&self) -> bool {
        self.explore.request.is_some()
            || self
                .explore_source()
                .and_then(|source| self.explore.pages.get(&source))
                .is_some_and(|loaded| loaded.request.as_ref().is_some_and(|asked| !asked.more))
    }

    pub(super) fn reload_explore(&mut self, ctx: &egui::Context) {
        if self.demo || !self.search_ready() || self.explore_loading() {
            return;
        }
        match &self.page {
            MusicPage::Explore(Some(link)) => {
                let source = link.source.clone();
                self.load_explore_page(ctx, source, None);
            }
            _ => {
                self.explore.refresh = true;
                self.load_explore_tabs(ctx);
            }
        }
    }

    /// Asks again for what failed: the page, or only its continuation.
    pub(super) fn retry_explore(&mut self, ctx: &egui::Context) {
        let failed = self.explore_source().filter(|source| {
            self.explore
                .pages
                .get(source)
                .is_some_and(|loaded| loaded.more_failed)
        });
        match failed {
            Some(source) => self.continue_explore(ctx, source),
            None => self.reload_explore(ctx),
        }
    }

    fn continue_explore(&mut self, ctx: &egui::Context, source: ExploreSource) {
        let next = self
            .explore
            .pages
            .get(&source)
            .filter(|loaded| loaded.request.is_none())
            .and_then(|loaded| loaded.page.as_ref()?.next.clone());
        if next.is_some() {
            self.load_explore_page(ctx, source, next);
        }
    }

    pub(super) fn explore_content(&mut self, ui: &mut egui::Ui) {
        let language = self.language;
        let t = |ru, en| language.text(ru, en);
        let ctx = ui.ctx().clone();
        let child = match &self.page {
            MusicPage::Explore(link) => link.clone(),
            _ => None,
        };
        let title = child
            .as_ref()
            .map(|link| link.title.clone())
            .filter(|title| !title.is_empty())
            .unwrap_or_else(|| t("Обзор", "Explore").to_owned());
        ui.horizontal(|ui| {
            if child.is_some()
                && !self.back_history.is_empty()
                && icons::compact_button(ui, Icon::ArrowLeft, t("Назад", "Back"), true, false)
                    .clicked()
            {
                self.go_back(&ctx);
            }
            let width = (ui.available_width() - 44.0).max(80.0);
            ui.allocate_ui_with_layout(
                egui::vec2(width, 36.0),
                Layout::left_to_right(Align::Center),
                |ui| {
                    theme::inset_heading(ui, |ui| {
                        ui.add(
                            egui::Label::new(
                                RichText::new(&title).size(26.0).family(theme::semibold()),
                            )
                            .truncate()
                            .selectable(false),
                        )
                    });
                },
            );
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let enabled = self.search_ready() && !self.demo && !self.explore_loading();
                let label = t("Обновить", "Refresh");
                if icons::compact_button(ui, Icon::Refresh, label, enabled, false).clicked() {
                    self.reload_explore(&ctx);
                }
            });
        });
        ui.add_space(8.0);
        if !self.vk_connected() && !self.restoring {
            theme::inset_heading(ui, |ui| {
                ui.label(
                    RichText::new(t(
                        "Войдите в VK, чтобы увидеть обзор музыки.",
                        "Sign in to VK to explore its music.",
                    ))
                    .color(theme::muted()),
                );
                ui.add_space(8.0);
                let button = egui::Button::new(theme::on_primary_text(t("Войти", "Sign in")))
                    .fill(theme::primary());
                if ui
                    .add(button)
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .clicked()
                {
                    self.open_password_login();
                }
            });
            return;
        }
        let area = egui::ScrollArea::vertical()
            .id_salt(("explore", child.as_ref().map(|link| link.source.tag())))
            .auto_shrink([false, false]);
        theme::fade_next_scroll_bar();
        let intent = theme::scroll_area(ui, area, |ui| match &child {
            Some(link) => self.explore_blocks(ui, Some(&link.source), true),
            None => self.explore_tabs(ui),
        })
        .inner;
        // Like Home: a small spinner in the corner while what is shown is
        // being asked for again.
        let shown = self
            .explore_source()
            .and_then(|source| self.explore.pages.get(&source))
            .is_some_and(|loaded| loaded.page.is_some());
        if shown && self.explore_loading() {
            let corner = ui.clip_rect().right_bottom() - egui::vec2(14.0, 14.0);
            let place = egui::Rect::from_center_size(corner, egui::vec2(16.0, 16.0));
            Spinner::new().size(16.0).paint_at(ui, place);
        }
        if let Some(intent) = intent {
            self.explore_intent(&ctx, intent);
        }
    }

    fn explore_tabs(&mut self, ui: &mut egui::Ui) -> Option<Intent> {
        let Some(tabs) = self.explore.tabs.clone() else {
            return self.explore_blocks(ui, None, false);
        };
        if tabs.tabs.len() > 1 {
            let clicked = explore_ui::tabs(ui, &tabs.tabs, self.explore.selected);
            if let Some(index) = clicked.filter(|index| *index != self.explore.selected) {
                let now = ui.input(|input| input.time);
                self.explore.swipe.start(self.explore.selected, index, now);
                self.explore.selected = index;
                self.scrolling.stop();
                ui.ctx().request_repaint();
            }
            ui.add_space(14.0);
        }
        let selected = self.explore.selected;
        let mut swipe = std::mem::take(&mut self.explore.swipe);
        let intent = tab_swipe::show(ui, &mut swipe, "explore-tab", selected, |ui, index| {
            let source = tabs.tabs.get(index).map(|tab| &tab.source);
            self.explore_blocks(ui, source, false)
        });
        self.explore.swipe = swipe;
        intent.flatten()
    }

    /// The blocks of a page, or what stands in their place. `child`: a page
    /// opened from another one.
    fn explore_blocks(
        &mut self,
        ui: &mut egui::Ui,
        source: Option<&ExploreSource>,
        child: bool,
    ) -> Option<Intent> {
        let language = self.language;
        let loaded = source.and_then(|source| self.explore.pages.get(source));
        let (page, error, more_failed, arrived, loading) = match loaded {
            Some(loaded) => (
                loaded.page.clone(),
                loaded.error.clone(),
                loaded.more_failed,
                loaded.arrived,
                loaded.request.is_some(),
            ),
            None => (None, self.explore.error.clone(), false, None, false),
        };
        let failure = |ui: &mut egui::Ui, error: &ApiError| {
            theme::inset_heading(ui, |ui| {
                ui.add(
                    egui::Label::new(
                        RichText::new(error.localized(language)).color(theme::error()),
                    )
                    .wrap()
                    .selectable(false),
                );
                ui.add_space(6.0);
                ui.button(language.text("Повторить", "Retry"))
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .clicked()
            })
            .then_some(Intent::Retry)
        };
        let Some(page) = page else {
            if let Some(error) = error.filter(|_| !loading) {
                return failure(ui, &error);
            }
            let size = egui::vec2(ui.available_width(), 180.0);
            let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
            let place = egui::Rect::from_center_size(rect.center(), egui::Vec2::splat(28.0));
            Spinner::new().size(28.0).paint_at(ui, place);
            return None;
        };
        let mut intent = None;
        if let Some(error) = error.as_ref().filter(|_| !more_failed) {
            intent = failure(ui, error);
            ui.add_space(explore_ui::HEADING_GAP);
        }
        let now = ui.input(|input| input.time);
        let shown = arrived.map_or(1.0, |at| ((now - at) / APPEAR).clamp(0.0, 1.0));
        if shown < 1.0 {
            ui.multiply_opacity(egui::emath::easing::cubic_out(shown as f32));
            ui.ctx().request_repaint();
        }
        if page.blocks.is_empty() && page.next.is_none() {
            theme::inset_heading(ui, |ui| {
                ui.label(
                    RichText::new(language.text(
                        "Здесь пока нечего показать.",
                        "There is nothing to show here yet.",
                    ))
                    .color(theme::muted()),
                )
            });
            return intent;
        }
        let near = ui.clip_rect().expand2(egui::vec2(0.0, 300.0));
        for (index, block) in page.blocks.iter().enumerate() {
            if index > 0 {
                ui.add_space(explore_ui::BLOCK_GAP);
            }
            // A block out of sight only keeps its place.
            let id = egui::Id::new(("explore-block", &block.id));
            let width = ui.available_width();
            let top = ui.next_widget_position().y;
            let known = ui
                .data(|data| data.get_temp::<(f32, f32, usize)>(id))
                .filter(|(was, _, items)| *was == width && *items == block.items.len())
                .map(|(_, height, _)| height);
            if let Some(height) = known
                && (top + height < near.top() || top > near.bottom())
            {
                ui.allocate_exact_size(egui::vec2(width, height), Sense::hover());
                continue;
            }
            let drawn = ui.push_id(&block.id, |ui| {
                let all = explore_ui::heading(ui, language, block)
                    .then(|| block.all.clone())
                    .flatten()
                    .map(Intent::ShowAll);
                let inside = match &block.items {
                    ExploreItems::Tracks(tracks) => {
                        let single = child && block.list;
                        self.explore_rows(ui, tracks, single)
                            .map(|action| Intent::Track(index, Box::new(action)))
                    }
                    _ => self.explore_cards(ui, block).map(Intent::Cards),
                };
                all.or(inside)
            });
            let height = drawn.response.rect.height();
            ui.data_mut(|data| data.insert_temp(id, (width, height, block.items.len())));
            intent = drawn.inner.or(intent);
        }
        if let Some(error) = error.as_ref().filter(|_| more_failed) {
            ui.add_space(explore_ui::HEADING_GAP);
            intent = failure(ui, error).or(intent);
        } else if page.next.is_some() {
            let size = egui::vec2(ui.available_width(), 56.0);
            let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
            if loading {
                let place = egui::Rect::from_center_size(rect.center(), egui::Vec2::splat(20.0));
                Spinner::new().size(20.0).paint_at(ui, place);
            } else if rect.top() < ui.clip_rect().bottom() + AHEAD {
                intent = intent.or(Some(Intent::More));
            }
        }
        ui.add_space(16.0);
        intent
    }

    fn explore_cards(
        &mut self,
        ui: &mut egui::Ui,
        block: &crate::vk::api::ExploreBlock,
    ) -> Option<explore_ui::Action> {
        let mix = |session: u64, own| own == Some(MixSeed::Catalog(session));
        let current = self.catalog_mix.as_ref();
        let view = explore_ui::View {
            language: self.language,
            playback: self.cover_playback(),
            active_mix: current
                .filter(|(session, _)| self.mix_active && mix(*session, self.mix_seed))
                .map(|(_, mix)| mix),
            pending_mix: current
                .filter(|(session, _)| {
                    self.mix_request
                        .as_ref()
                        .is_some_and(|request| request.start && mix(*session, request.seed))
                })
                .map(|(_, mix)| mix),
            audible: self.shows_pause(),
        };
        explore_ui::cards(ui, &mut self.covers, &view, block)
    }

    fn explore_intent(&mut self, ctx: &egui::Context, intent: Intent) {
        match intent {
            Intent::ShowAll(link) => self.navigate_music(ctx, MusicPage::Explore(Some(link))),
            Intent::Retry => self.retry_explore(ctx),
            Intent::More => {
                if let Some(source) = self.explore_source() {
                    self.continue_explore(ctx, source);
                }
            }
            Intent::Track(block, action) => match *action {
                TrackAction::Play(key) => self.play_explore_track(ctx, block, key),
                action => self.handle_track_action(ctx, action),
            },
            Intent::Cards(explore_ui::Action::PlayMix(mix, name)) => {
                self.play_catalog_mix(ctx, mix, name, self.page.clone());
            }
            Intent::Cards(explore_ui::Action::Play(target)) => {
                if let (ExploreTarget::Album(album) | ExploreTarget::Playlist(album), Some(page)) =
                    (&target, self.explore_target_page(&target))
                {
                    self.play_cover(ctx, album.clone(), page);
                }
            }
            Intent::Cards(explore_ui::Action::Open(target)) => match target {
                ExploreTarget::Track(track) => self.play_linked_track(ctx, track),
                ExploreTarget::Recommendations => self.open_recommendation_settings(ctx),
                target => {
                    if let Some(page) = self.explore_target_page(&target) {
                        self.navigate_music(ctx, page);
                    }
                }
            },
        }
    }

    fn explore_target_page(&self, target: &ExploreTarget) -> Option<MusicPage> {
        Some(match target.clone() {
            ExploreTarget::Album(album) => MusicPage::Album(album),
            ExploreTarget::Playlist(playlist) => self.sidebar_collection_page(playlist),
            ExploreTarget::Artist(artist) => MusicPage::Artist(artist),
            ExploreTarget::Owner(owner) => MusicPage::Owner(owner),
            ExploreTarget::Page(link) => MusicPage::Explore(Some(link)),
            ExploreTarget::Library => MusicPage::Library,
            ExploreTarget::Recent => MusicPage::Recent,
            ExploreTarget::Track(_) | ExploreTarget::Recommendations => return None,
        })
    }

    /// Plays the block's tracks from this one, or pauses and resumes it.
    fn play_explore_track(&mut self, ctx: &egui::Context, block: usize, key: (i64, i64)) {
        if self.playing.as_ref().is_some_and(|own| own.key() == key) {
            self.toggle_playback(ctx);
            return;
        }
        let Some(page) = self
            .explore_source()
            .and_then(|source| self.explore.pages.get(&source))
            .and_then(|loaded| loaded.page.clone())
        else {
            return;
        };
        let Some(block) = page.blocks.get(block) else {
            return;
        };
        let ExploreItems::Tracks(tracks) = &block.items else {
            return;
        };
        self.unavailable_playback.clear();
        self.leave_mix();
        // VK's id of the block is not kept: the queue is saved with its origin.
        let mut hasher = DefaultHasher::new();
        block.id.hash(&mut hasher);
        let origin = format!("explore:{:x}", hasher.finish());
        let name = match &self.page {
            MusicPage::Explore(Some(link)) if block.title.is_empty() => link.title.clone(),
            _ => block.title.clone(),
        };
        self.queue_place = Some(queue_app::Place::new(
            origin.clone(),
            name,
            Some(self.page.clone()),
        ));
        self.replace_play_queue_from(Some(tracks.clone()), origin);
        self.play_order.select_source(key);
        self.play_track(ctx, key);
    }
}

#[cfg(test)]
mod tests;
