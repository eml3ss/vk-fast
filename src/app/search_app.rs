use super::*;
use crate::ui::spinner::{self, Spinner};

/// Tracks found by their lyrics that "All" shows, as many as VK does.
const LYRICS_SHOWN: usize = 3;

impl MusicApp {
    pub(super) fn spawn_search<T: Send + 'static>(
        &mut self,
        ctx: &egui::Context,
        query: String,
        offset: usize,
        job: impl FnOnce(ApiClient, i64, &AtomicBool) -> Result<T, ApiError> + Send + 'static,
    ) -> Result<SearchRequest<T>, ApiError> {
        let session = self.session.as_ref().ok_or(ApiError::NoSession)?;
        let client = session.music.clone().ok_or(ApiError::NoSession)?;
        let owner = session.profile.id;
        let canceled = Arc::new(AtomicBool::new(false));
        let worker_cancel = canceled.clone();
        let (sender, receiver) = mpsc::sync_channel(1);
        let ctx = self.repaint_target.with_context(ctx);
        self.workers.retain(|worker| !worker.is_finished());
        let worker = thread::Builder::new()
            .name("vk-search".into())
            .spawn(move || {
                let result = job(client, owner, &worker_cancel);
                let _ = sender.send(result);
                ctx.request_repaint();
            })
            .map_err(|_| ApiError::Network)?;
        self.workers.push(worker);
        Ok(SearchRequest {
            owner,
            query,
            offset,
            canceled,
            receiver,
        })
    }

    /// The results page of `query` was opened, perhaps by going back to it.
    pub(super) fn restore_search(&mut self, ctx: &egui::Context, query: &str) {
        if self.search.input != query {
            self.search.input = query.to_owned();
            self.search.edit();
        }
        if self.search.results_query != query {
            let results = self.search.cache.get(query).cloned();
            self.search.put(query.to_owned(), results, None);
        } else if self.search.results.is_none() {
            self.search.results = self.search.cache.get(query).cloned();
        }
        if self.search.results.is_none()
            && self.search.results_request.is_none()
            && self.search.results_error.is_none()
            && self.search_ready()
        {
            self.start_search_results(ctx, 0);
        }
    }

    /// Remembers a search the user made, while history is on.
    pub(super) fn remember_search(&mut self, query: &str) {
        let Some(owner) = self.session.as_ref().map(|session| session.profile.id) else {
            return;
        };
        if !self.search_history || self.demo || self.search.history_owner != Some(owner) {
            return;
        }
        crate::storage::search_history::remember(&mut self.search.history, query);
        self.search_history_writer.save(owner, &self.search.history);
    }

    pub(super) fn forget_search(&mut self, query: Option<&str>) {
        let Some(owner) = self.search.history_owner else {
            return;
        };
        match query {
            Some(query) => crate::storage::search_history::forget(&mut self.search.history, query),
            None => self.search.history.clear(),
        }
        self.search_history_writer.save(owner, &self.search.history);
    }

    /// Reads the account's history in the background the first time search
    /// is used; searches made meanwhile stay the newest.
    fn load_search_history(&mut self, ctx: &egui::Context) {
        if let Some((owner, receiver)) = &self.search.history_load {
            match receiver.try_recv() {
                Ok(mut loaded) => {
                    if self.search.history_owner == Some(*owner) && self.search_history {
                        for query in self.search.history.iter().rev() {
                            crate::storage::search_history::remember(&mut loaded, query);
                        }
                        self.search.history = loaded;
                    }
                    self.search.history_load = None;
                }
                Err(TryRecvError::Disconnected) => self.search.history_load = None,
                Err(TryRecvError::Empty) => {}
            }
        }
        let Some(owner) = self.session.as_ref().map(|session| session.profile.id) else {
            return;
        };
        if !self.search_history || self.demo || self.search.history_owner == Some(owner) {
            return;
        }
        self.search.history_owner = Some(owner);
        self.search.history.clear();
        if cfg!(test) {
            return;
        }
        let (sender, receiver) = mpsc::sync_channel(1);
        let ctx = self.repaint_target.with_context(ctx);
        if let Ok(worker) = thread::Builder::new()
            .name("vk-search-history-load".into())
            .spawn(move || {
                let _ =
                    sender.send(crate::storage::search_history::load(owner).unwrap_or_default());
                ctx.request_repaint();
            })
        {
            self.workers.push(worker);
            self.search.history_load = Some((owner, receiver));
        }
    }

    pub(super) fn set_search_lists(&mut self, history: bool, popular: bool) {
        if !history && self.search_history {
            // Off means not kept: what was saved goes too.
            self.forget_search(None);
        }
        if history && !self.search_history {
            self.search.history_owner = None;
        }
        if popular && !self.popular_searches {
            self.search.popular_error = None;
            self.search.popular_requested = false;
        }
        self.search_history = history;
        self.popular_searches = popular;
        self.search_lists_save_failed =
            !cfg!(test) && preferences::save_search_lists(history, popular).is_err();
    }

    /// Opens the results of `query` in place of the page, one step on from it.
    pub(super) fn submit_search(&mut self, ctx: &egui::Context, query: &str) {
        self.show_search(ctx, query, false);
    }

    /// `instead`: the page there is gone, so Back must not lead to it.
    pub(super) fn show_search(&mut self, ctx: &egui::Context, query: &str, instead: bool) {
        let query = query.trim().chars().take(512).collect::<String>();
        if query.is_empty() {
            return;
        }
        self.remember_search(&query);
        self.search.popup = false;
        // The popup's search for this very query carries on, answered or
        // still on its way, instead of starting again.
        let typed = std::mem::take(&mut self.search.typed);
        let (found, request) = if typed.query == query {
            (typed.results, typed.request)
        } else {
            (None, None)
        };
        let known = (self.search.results_query == query)
            .then(|| self.search.results.take())
            .flatten();
        let results = known
            .or_else(|| self.search.cache.get(&query).cloned())
            .or(found);
        self.search.put(query.clone(), results, request);
        self.search.input = query.clone();
        self.search.edit();
        self.scrolling.stop();
        let page = MusicPage::Search(query.clone());
        if instead {
            let tab = self.tab_to_search_in();
            self.page = page;
            self.remember_tab(Some(tab));
        } else {
            self.navigate_music(ctx, page);
        }
        let fresh = self.search.results.is_some()
            && self
                .search
                .fetched
                .as_ref()
                .is_some_and(|(fetched, at)| fetched == &query && at.elapsed() < SEARCH_FRESH);
        if !fresh {
            self.start_search_results(ctx, 0);
        }
        ctx.request_repaint();
    }

    /// The first tracks and artists go to `preview` ahead of the rest.
    fn ask_search(
        &mut self,
        ctx: &egui::Context,
        query: String,
        offset: usize,
        preview: Option<mpsc::SyncSender<crate::vk::api::SearchResults>>,
    ) -> Result<SearchRequest<crate::vk::api::SearchResults>, ApiError> {
        let worker_query = query.clone();
        let repaint = self.repaint_target.with_context(ctx);
        self.spawn_search(ctx, query, offset, move |client, owner, cancel| {
            client.search_with_preview(owner, &worker_query, offset, cancel, &|page| {
                if let Some(preview) = &preview
                    && preview.try_send(page).is_ok()
                {
                    repaint.request_repaint();
                }
            })
        })
    }

    /// The open results page's tracks from `offset` on.
    pub(super) fn start_search_results(&mut self, ctx: &egui::Context, offset: usize) {
        let query = self.search.results_query.clone();
        if self.search.results_request.is_some() || !self.search_ready() || query.is_empty() {
            return;
        }
        self.search.results_error = None;
        match self.ask_search(ctx, query, offset, None) {
            Ok(request) => self.search.results_request = Some(request),
            Err(error) => {
                self.search.failed_offset = offset;
                self.search.results_error = Some(error);
            }
        }
    }

    /// The popup's results for the text in the field.
    fn start_typed_results(&mut self, ctx: &egui::Context, query: String) {
        let results = self.search.cache.get(&query).cloned();
        self.search.typed = TypedSearch {
            query: query.clone(),
            results,
            ..Default::default()
        };
        if self.search.typed.results.is_some() {
            return;
        }
        let (sender, receiver) = mpsc::sync_channel(1);
        match self.ask_search(ctx, query, 0, Some(sender)) {
            Ok(request) => {
                self.search.typed.request = Some(request);
                self.search.typed.preview_receiver = Some(receiver);
            }
            Err(error) => self.search.typed.error = Some(error),
        }
    }

    pub(super) fn drive_search(&mut self, ctx: &egui::Context) {
        if !self.search_ready() {
            return;
        }
        if !self.settings_open
            && matches!(self.page, MusicPage::Search(_))
            && self.search.results.is_none()
            && self.search.results_error.is_none()
        {
            self.start_search_results(ctx, 0);
        }
        if !self.search_popup_shown() {
            return;
        }
        let query = self.search.input.trim().to_owned();
        if query.is_empty() {
            if self.popular_searches && !self.search.popular_requested {
                self.search.popular_requested = true;
                match self.spawn_search(ctx, String::new(), 0, |client, owner, cancel| {
                    client.search_popular(owner, cancel)
                }) {
                    Ok(request) => self.search.popular_request = Some(request),
                    Err(error) => self.search.popular_error = Some(error),
                }
            }
            return;
        }
        if self.search.hints_request.is_none()
            && self.search.hints_for != query
            && self.search.hints_due.is_none()
        {
            self.search.hints_due = Some(Instant::now() + TYPING_PAUSE);
        }
        if let Some(deadline) = self.search.hints_due {
            if Instant::now() < deadline {
                ctx.request_repaint_after(deadline.saturating_duration_since(Instant::now()));
                return;
            }
            self.search.hints_due = None;
            // Suggestions go out first: with VK's three requests a second
            // (`pace`) they share the first second with the search's
            // tracks and artists, ahead of its albums and playlists, and
            // they take the first free slot ahead of every other request
            // (`pace::urgent`), a previous search's included.
            self.search.hints_for = query.clone();
            let worker_query = query.clone();
            match self.spawn_search(ctx, query.clone(), 0, move |client, owner, cancel| {
                // Watched while typing: ahead of every other request to VK,
                // the search's own included.
                crate::vk::pace::urgent(|| client.search_hints(owner, &worker_query, cancel))
            }) {
                Ok(request) => self.search.hints_request = Some(request),
                Err(error) => self.search.hints_error = Some(error),
            }
            // Under the suggestions, what Enter would show, after the same
            // pause in typing.
            let typed = &self.search.typed;
            if typed.query != query || (typed.results.is_none() && typed.request.is_none()) {
                self.start_typed_results(ctx, query);
            }
        }
    }

    fn search_owner(&self, owner: i64) -> bool {
        self.session
            .as_ref()
            .is_some_and(|session| session.profile.id == owner)
    }

    /// Keeps the last few searches' results.
    fn keep_search(&mut self, query: &str, page: Arc<crate::vk::api::SearchResults>) {
        let cache = &mut self.search.cache;
        if cache.len() >= 8
            && !cache.contains_key(query)
            && let Some(key) = cache.keys().next().cloned()
        {
            cache.remove(&key);
        }
        cache.insert(query.to_owned(), page);
    }

    pub(super) fn poll_search(&mut self, ctx: &egui::Context) {
        self.load_search_history(ctx);
        if let Some((request, result)) = search_reply(&mut self.search.popular_request)
            && self
                .session
                .as_ref()
                .is_some_and(|session| session.profile.id == request.owner)
        {
            match result {
                Ok(queries) => {
                    self.search.popular = queries;
                    self.search.popular_error = None;
                }
                Err(error @ ApiError::WrongAccount) => {
                    self.reset();
                    self.auth_error = Some(UiError::Music(error));
                    return;
                }
                Err(ApiError::Canceled) => {}
                Err(error) => self.search.popular_error = Some(error),
            }
        }
        if let Some((request, result)) = search_reply(&mut self.search.hints_request)
            && self
                .session
                .as_ref()
                .is_some_and(|session| session.profile.id == request.owner)
            && request.query == self.search.input.trim()
        {
            match result {
                Ok(queries) => {
                    self.search.hints = queries;
                    self.search.hints_error = None;
                }
                Err(error @ ApiError::WrongAccount) => {
                    self.reset();
                    self.auth_error = Some(UiError::Music(error));
                    return;
                }
                Err(ApiError::Canceled) => {}
                Err(error) => self.search.hints_error = Some(error),
            }
        }
        if let Some(receiver) = &self.search.typed.preview_receiver
            && let Ok(page) = receiver.try_recv()
        {
            self.search.typed.preview_receiver = None;
            self.search.typed.preview = Some(Arc::new(page));
        }
        if let Some((request, result)) = search_reply(&mut self.search.typed.request)
            && self.search_owner(request.owner)
        {
            self.search.typed.preview_receiver = None;
            match result {
                Ok(page) => {
                    let page = Arc::new(page);
                    self.keep_search(&request.query, page.clone());
                    self.search.typed.results = Some(page);
                    self.search.fetched = Some((request.query.clone(), Instant::now()));
                }
                Err(error @ ApiError::WrongAccount) => {
                    self.reset();
                    self.auth_error = Some(UiError::Music(error));
                    return;
                }
                Err(ApiError::Canceled) => {}
                Err(error) => self.search.typed.error = Some(error),
            }
        }
        if let Some((request, result)) = search_reply(&mut self.search.results_request)
            && self.search_owner(request.owner)
            && request.query == self.search.results_query
        {
            match result {
                Ok(mut next) => {
                    let page = if request.offset == 0 {
                        Arc::new(next)
                    } else {
                        self.search.cache.remove(&request.query);
                        let mut page = self.search.results.take().unwrap_or_else(|| {
                            Arc::new(crate::vk::api::SearchResults {
                                album_kinds: Default::default(),
                                tracks: Vec::new(),
                                artists: Vec::new(),
                                artist_images: HashMap::new(),
                                albums: Vec::new(),
                                playlists: Vec::new(),
                                lyrics: Vec::new(),
                                has_more: false,
                                next_offset: 0,
                                more: Default::default(),
                            })
                        });
                        let current = Arc::make_mut(&mut page);
                        let before = current.tracks.len();
                        let mut seen: HashSet<_> = current.tracks.iter().map(Track::key).collect();
                        current.tracks.extend(
                            next.tracks
                                .drain(..)
                                .filter(|track| seen.insert(track.key())),
                        );
                        current.has_more = next.has_more
                            && next.next_offset > request.offset
                            && current.tracks.len() > before;
                        current.next_offset = next.next_offset;
                        page
                    };
                    self.keep_search(&request.query, page.clone());
                    self.search.results = Some(page);
                    self.search.results_error = None;
                    self.search.failed_offset = 0;
                    if request.offset == 0 {
                        self.search.fetched = Some((request.query.clone(), Instant::now()));
                    }
                }
                Err(error @ ApiError::WrongAccount) => {
                    self.reset();
                    self.auth_error = Some(UiError::Music(error));
                }
                Err(ApiError::Canceled) => {}
                Err(error) => {
                    self.search.failed_offset = request.offset;
                    self.search.results_error = Some(error);
                }
            }
        }
        if let Some((request, result)) = search_reply(&mut self.search.more_request)
            && self.search_owner(request.owner)
            && request.query == self.search.results_query
        {
            match result {
                Ok((kind, more)) => {
                    if let Some(results) = &mut self.search.results {
                        let added = Arc::make_mut(results).extend_with(kind, more);
                        crate::diagnostics::event(
                            "search",
                            &format!("show_all kind={kind:?} added={added}"),
                        );
                        self.search
                            .cache
                            .insert(request.query.clone(), results.clone());
                    }
                }
                Err(error @ ApiError::WrongAccount) => {
                    self.reset();
                    self.auth_error = Some(UiError::Music(error));
                }
                Err(ApiError::Canceled) => {}
                Err(error) => {
                    crate::diagnostics::event("search", &format!("show_all failed {error:?}"));
                    self.search.more_failed = self.search.more_kind;
                }
            }
        }
    }

    /// A release's kind VK already told this window: in the search results
    /// or on an artist page that is open or was opened. Never asks VK.
    pub(super) fn known_release_kind(&self, album: &AlbumRef) -> crate::vk::artist_releases::Kind {
        let key = (album.owner_id, album.id);
        if let Some(kind) = self
            .search
            .results
            .as_ref()
            .and_then(|results| results.album_kinds.get(&key))
        {
            return *kind;
        }
        // The album's own page, when it was opened.
        if let Some(kind) = self.details.values().find_map(|page| match page.as_ref() {
            DetailPage::Album(album) | DetailPage::Playlist(album)
                if (album.album.owner_id, album.album.id) == key
                    && album.kind != crate::vk::artist_releases::Kind::Unknown =>
            {
                Some(album.kind)
            }
            _ => None,
        }) {
            return kind;
        }
        self.details
            .values()
            .filter_map(|page| match page.as_ref() {
                DetailPage::Artist(artist) => Some(artist),
                _ => None,
            })
            .flat_map(|artist| {
                artist
                    .latest_releases
                    .iter()
                    .chain(&artist.discography)
                    .chain(&artist.featuring)
            })
            .find(|release| {
                (release.album.owner_id, release.album.id) == key
                    && release.kind != crate::vk::artist_releases::Kind::Unknown
            })
            .map_or(crate::vk::artist_releases::Kind::Unknown, |release| {
                release.kind
            })
    }

    /// The next page of the open artist, album or playlist tab.
    fn start_search_more(&mut self, ctx: &egui::Context, kind: crate::vk::api::SearchKind) {
        if self.search.more_request.is_some() || !self.search_ready() {
            return;
        }
        let Some(results) = &self.search.results else {
            return;
        };
        let cursor = match results.more.cursor(kind) {
            crate::vk::api::SearchCursor::Start => None,
            crate::vk::api::SearchCursor::Next(cursor) => Some(cursor.clone()),
            crate::vk::api::SearchCursor::Done => return,
        };
        let sections = results.more.sections.clone();
        let query = self.search.results_query.clone();
        let worker_query = query.clone();
        self.search.more_failed = None;
        match self.spawn_search(ctx, query, 0, move |client, owner, cancel| {
            client
                .search_more(
                    owner,
                    &worker_query,
                    kind,
                    sections,
                    cursor.as_deref(),
                    cancel,
                )
                .map(|page| (kind, page))
        }) {
            Ok(request) => {
                self.search.more_request = Some(request);
                self.search.more_kind = Some(kind);
            }
            Err(_) => self.search.more_failed = Some(kind),
        }
    }

    pub(super) fn handle_global_search(
        &mut self,
        ui: &mut egui::Ui,
        input: search_ui::SearchInput,
    ) {
        let ctx = ui.ctx().clone();
        if input.changed {
            // A pasted VK Music link opens the track or page, not a search.
            if let Some(target) = crate::platform::link_router::parse(&self.search.input) {
                self.search.input.clear();
                self.search.edit();
                self.pending_link = Some(target);
                ctx.request_repaint();
                return;
            }
            // The page stays as it is while someone types, a search's too:
            // the popup under the field shows suggestions and the first
            // results, and Enter opens them all in place of the page.
            self.search.popup = true;
            self.search.edit();
            if self.search.input.trim().is_empty() {
                self.search.stale_hints.clear();
            }
            ctx.request_repaint();
        }
        if input.opened {
            self.search.popup = true;
        }
        self.search.popup_anchor = input.rect;
        let popup = self.search_popup_shown();
        if popup
            && !egui::Popup::is_any_open(&ctx)
            && ui.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
        {
            self.search.popup = false;
        }
        let open = self.search_popup_shown();
        if popup && input.lost_focus && !self.pointer_over_search_popup(&ctx) {
            // Focus left the field for somewhere other than the popup.
            self.search.popup = false;
        }
        let popup = self.search_popup_shown();
        let query = self.search.input.trim().to_owned();
        if input.focused && popup && !self.search.hints.is_empty() && self.search.hints_for == query
        {
            let count = self.search.hints.len().min(search_popup_app::HINTS);
            if ui.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown))
            {
                self.search.selected_hint = Some(
                    self.search
                        .selected_hint
                        .map_or(0, |selected| (selected + 1) % count),
                );
            }
            if ui.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp)) {
                self.search.selected_hint = Some(
                    self.search
                        .selected_hint
                        .map_or(count - 1, |selected| (selected + count - 1) % count),
                );
            }
        }
        if input.submitted {
            // Enter takes the focus and with it closes the popup: what was
            // chosen there still counts.
            let selected = open
                .then(|| {
                    self.search
                        .selected_hint
                        .and_then(|index| self.search.hints.get(index))
                        .cloned()
                })
                .flatten();
            self.submit_search(&ctx, &selected.unwrap_or(query));
        }
    }

    pub(super) fn search_content(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        let language = self.language;
        // The page's own search, whatever the field has by now.
        let MusicPage::Search(query) = self.page.clone() else {
            return;
        };
        if self.session.is_none() {
            ui.label(language.text(
                "Войдите в VK для поиска музыки.",
                "Sign in with VK to search music.",
            ));
            // The same buttons as the account menu, as wide as there, not
            // the whole page.
            ui.allocate_ui_with_layout(
                egui::vec2(ui.available_width().min(260.0), 0.0),
                Layout::top_down(Align::Min),
                |ui| self.login_controls(ui),
            );
            return;
        }
        let mut action = None;
        let mut track_action = None;
        let results = self
            .search
            .results
            .clone()
            .filter(|_| self.search.results_query == query);
        // The search is made again, or goes on where the results end.
        let again = self.search.results_request.as_ref();
        let again = again.is_some_and(|request| request.offset == 0) && results.is_some();
        let more =
            !again && (self.search.results_request.is_some() || self.search.more_request.is_some());
        theme::fade_next_scroll_bar();
        let scroll = theme::scroll_area(
            ui,
            egui::ScrollArea::vertical()
                .id_salt(("search-content", &query))
                .auto_shrink([false, false]),
            |ui| {
                if let Some(error) = &self.search.results_error {
                    let failed = theme::inset_heading(ui, |ui| {
                        ui.colored_label(theme::error(), error.localized(language));
                        ui.button(language.text("Повторить", "Retry"))
                    });
                    if failed.clicked() {
                        self.start_search_results(&ctx, self.search.failed_offset);
                    }
                }
                let opacity = ui.opacity();
                crate::ui::appear::contents(ui, "search-results", results.is_some());
                if let Some(results) = &results {
                    ui.spacing_mut().item_spacing.y = 4.0;
                    let previous = self.search.category;
                    let tabs = [
                        (SearchCategory::All, language.text("Всё", "All")),
                        (SearchCategory::Tracks, language.text("Треки", "Tracks")),
                        (
                            SearchCategory::Artists,
                            language.text("Исполнители", "Artists"),
                        ),
                        (SearchCategory::Albums, language.text("Альбомы", "Albums")),
                        (
                            SearchCategory::Playlists,
                            language.text("Плейлисты", "Playlists"),
                        ),
                        (
                            SearchCategory::Lyrics,
                            language.text("В тексте", "In lyrics"),
                        ),
                    ];
                    let open = &mut self.search.category;
                    let late = spinner::late(ui, "search", again);
                    let row = ui.horizontal(|ui| {
                        let another = crate::ui::tabs::items(ui, "search", open, &tabs);
                        // After the last tab: this page has no title.
                        let after = ui.min_rect().right_center() + egui::vec2(12.0, 0.0);
                        let font = crate::ui::tabs::font();
                        spinner::beside_title(ui, after, font, late);
                        another
                    });
                    if row.inner {
                        self.search.swipe.start(
                            previous as usize,
                            self.search.category as usize,
                            ui.input(|input| input.time),
                        );
                        self.scrolling.stop();
                    }
                    ui.add_space(10.0);
                    (action, track_action) = self.render_search_categories(ui, results);
                    if action == Some(search_ui::Action::AllLyrics) {
                        let now = ui.input(|input| input.time);
                        let from = self.search.category as usize;
                        self.search.category = SearchCategory::Lyrics;
                        self.search
                            .swipe
                            .start(from, SearchCategory::Lyrics as usize, now);
                        self.scrolling.stop();
                        ctx.request_repaint();
                    }
                }
                ui.set_opacity(opacity);
                // A short page says that it searches, a full one shows it at its
                // end.
                let page_short = ui.min_rect().height() + 40.0 < ui.clip_rect().height();
                // What is under the open tab comes up with it.
                ui.multiply_opacity(self.search.swipe.share());
                if more && !page_short {
                    let size = egui::vec2(ui.available_width(), spinner::END_HEIGHT);
                    let (room, _) = ui.allocate_exact_size(size, Sense::hover());
                    spinner::at_end(ui, room);
                } else if more {
                    theme::inset_heading(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.label(language.text("Ищем музыку…", "Searching music…"));
                            ui.add(Spinner::new());
                        })
                    });
                }
                // A tab's next page that failed waits for the user.
                if self.search.more_failed.is_some()
                    && self.search.more_failed == self.search.category.kind()
                    && theme::inset_heading(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.colored_label(
                                theme::error(),
                                language.text("Не удалось загрузить ещё.", "Could not load more."),
                            );
                            ui.button(language.text("Повторить", "Retry"))
                        })
                        .inner
                    })
                    .clicked()
                    && let Some(kind) = self.search.category.kind()
                {
                    self.start_search_more(&ctx, kind);
                }
            },
        );
        if track_action.is_some() || action.is_some() {
            // Opening or playing a result keeps the search, Enter or not.
            self.remember_search(&query);
        }
        match action {
            Some(search_ui::Action::OpenArtist(artist)) => {
                self.navigate_music(&ctx, MusicPage::Artist(artist))
            }
            Some(search_ui::Action::OpenAlbum(album)) => {
                self.navigate_music(&ctx, MusicPage::Album(album))
            }
            Some(search_ui::Action::OpenPlaylist(playlist)) => {
                self.navigate_music(&ctx, MusicPage::Playlist(playlist))
            }
            Some(search_ui::Action::PlayFound(key)) => {
                if let Some(results) = &results {
                    self.play_lyrics_match(&ctx, &query, &results.lyrics, key);
                }
            }
            _ => {}
        }
        if let Some(action) = track_action {
            self.handle_track_action(&ctx, action);
        }
        // The tabs go on like VK's "Show all", before their end is reached.
        if let Some(kind) = self.search.category.kind()
            && let Some(results) = results.as_ref()
            && self.search.results_request.is_none()
            && self.search.more_request.is_none()
            && self.search.more_failed != Some(kind)
            && *results.more.cursor(kind) != crate::vk::api::SearchCursor::Done
            && !self.search.swipe.active()
            && matches!(&self.page, MusicPage::Search(current) if current == &query)
            && search_page_due(
                kind,
                scroll.state.offset.y,
                scroll.inner_rect.height(),
                scroll.content_size.y,
            )
        {
            self.start_search_more(&ctx, kind);
        }
        if let Some(results) = results
            && matches!(
                self.search.category,
                SearchCategory::All | SearchCategory::Tracks
            )
            && self.search.results_request.is_none()
            && self.search.results_error.is_none()
            && results.has_more
            && matches!(&self.page, MusicPage::Search(current) if current == &query)
            && scroll.state.offset.y + scroll.inner_rect.height() + 116.0 >= scroll.content_size.y
        {
            self.start_search_results(&ctx, results.next_offset);
        }
    }

    fn render_search_categories(
        &mut self,
        ui: &mut egui::Ui,
        results: &crate::vk::api::SearchResults,
    ) -> (Option<search_ui::Action>, Option<TrackAction>) {
        let mut swipe = std::mem::take(&mut self.search.swipe);
        let shown = tab_swipe::show(
            ui,
            &mut swipe,
            "search-category",
            self.search.category as usize,
            |ui, index| {
                let category = match index {
                    0 => SearchCategory::All,
                    1 => SearchCategory::Tracks,
                    2 => SearchCategory::Artists,
                    3 => SearchCategory::Albums,
                    4 => SearchCategory::Playlists,
                    _ => SearchCategory::Lyrics,
                };
                self.render_search_category(ui, results, category)
            },
        );
        self.search.swipe = swipe;
        shown
    }

    fn render_search_category(
        &mut self,
        ui: &mut egui::Ui,
        results: &crate::vk::api::SearchResults,
        category: SearchCategory,
    ) -> (Option<search_ui::Action>, Option<TrackAction>) {
        let language = self.language;
        let mut action = None;
        let mut track_action = None;
        // Asked for on opening the tab, which says so itself.
        let asking = self.search.more_request.is_some();
        match category {
            SearchCategory::All => {
                action = search_ui::results_metadata(
                    ui,
                    &mut self.covers,
                    language,
                    &results.artists,
                    &results.albums,
                    &results.artist_images,
                    &results.album_kinds,
                );
                action = search_ui::playlist_results(
                    ui,
                    &mut self.covers,
                    language,
                    &results.playlists,
                    true,
                    Some(6),
                )
                .or(action);
                if !results.lyrics.is_empty() {
                    let more = results.lyrics.len() > LYRICS_SHOWN
                        || results.more.lyrics != crate::vk::api::SearchCursor::Done;
                    if detail_ui::heading_with_link(
                        ui,
                        "search-lyrics-heading",
                        language.text("Найдено в тексте", "Found in lyrics"),
                        more.then(|| language.text("Показать все", "Show all")),
                    ) {
                        action = Some(search_ui::Action::AllLyrics);
                    }
                    ui.add_space(4.0);
                    let first = &results.lyrics[..results.lyrics.len().min(LYRICS_SHOWN)];
                    let (played, other) = self.lyrics_match_rows(ui, first);
                    action = played.or(action);
                    track_action = other;
                    ui.add_space(14.0);
                }
                if !results.tracks.is_empty() {
                    if !results.artists.is_empty()
                        || !results.albums.is_empty()
                        || !results.playlists.is_empty()
                    {
                        ui.add_space(4.0);
                    }
                    theme::inset_heading(ui, |ui| {
                        ui.add(
                            egui::Label::new(
                                RichText::new(language.text("Треки", "Tracks"))
                                    .size(20.0)
                                    .family(theme::semibold()),
                            )
                            .selectable(false),
                        )
                    });
                    ui.add_space(4.0);
                    track_action = self.search_track_rows(ui, &results.tracks).or(track_action);
                } else if results.artists.is_empty()
                    && results.albums.is_empty()
                    && results.playlists.is_empty()
                    && results.lyrics.is_empty()
                {
                    theme::inset_heading(ui, |ui| {
                        ui.label(language.text("Ничего не найдено.", "No results found."))
                    });
                }
            }
            SearchCategory::Tracks => {
                if results.tracks.is_empty() {
                    theme::inset_heading(ui, |ui| {
                        ui.label(language.text("Ничего не найдено.", "No results found."))
                    });
                } else {
                    track_action = self.search_track_rows(ui, &results.tracks);
                }
            }
            SearchCategory::Artists | SearchCategory::Albums => {
                let artists = if category == SearchCategory::Artists {
                    results.artists.as_slice()
                } else {
                    &[]
                };
                let albums = if category == SearchCategory::Albums {
                    results.albums.as_slice()
                } else {
                    &[]
                };
                action = search_ui::results_metadata_sections(
                    ui,
                    &mut self.covers,
                    language,
                    artists,
                    albums,
                    false,
                    &results.artist_images,
                    &results.album_kinds,
                );
                if artists.is_empty() && albums.is_empty() && !asking {
                    theme::inset_heading(ui, |ui| {
                        ui.label(language.text("Ничего не найдено.", "No results found."))
                    });
                }
            }
            SearchCategory::Playlists => {
                action = search_ui::playlist_results(
                    ui,
                    &mut self.covers,
                    language,
                    &results.playlists,
                    false,
                    None,
                );
                if results.playlists.is_empty() && !asking {
                    theme::inset_heading(ui, |ui| {
                        ui.label(language.text("Ничего не найдено.", "No results found."))
                    });
                }
            }
            SearchCategory::Lyrics => {
                (action, track_action) = self.lyrics_match_rows(ui, &results.lyrics);
                if results.lyrics.is_empty() && !asking {
                    theme::inset_heading(ui, |ui| {
                        ui.label(language.text("Ничего не найдено.", "No results found."))
                    });
                }
            }
        }
        (action, track_action)
    }

    fn search_track_rows(&mut self, ui: &mut egui::Ui, tracks: &[Track]) -> Option<TrackAction> {
        let active = self.shows_pause();
        self.clipped_track_rows(
            ui,
            tracks,
            1,
            active,
            "search-track-rows",
            track_sort::Extra::default(),
            false,
        )
    }

    /// Tracks found by their lyrics, each with the words found in it.
    fn lyrics_match_rows(
        &mut self,
        ui: &mut egui::Ui,
        found: &[crate::vk::api::LyricsMatch],
    ) -> (Option<search_ui::Action>, Option<TrackAction>) {
        let mut action = None;
        let active = self.shows_pause();
        let columns = crate::ui::flow::columns(ui, "search-lyrics-rows", |_| 1);
        let cell = |_, room: f32| egui::vec2(room, 54.0);
        let gap = egui::vec2(0.0, 4.0);
        crate::ui::flow::grid(ui, columns, found.len(), cell, gap, |ui, row| {
            let extra = track_sort::Extra::default();
            let found = &found[row];
            let quote = Some(found.text.as_str());
            if let Some(intent) = self.quoting_row(ui, &found.track, row, active, extra, quote) {
                action = Some(intent);
            }
        });
        match action {
            Some(TrackAction::Play(key)) => (Some(search_ui::Action::PlayFound(key)), None),
            action => (None, action),
        }
    }

    /// Plays what was found by the lyrics from this track on, or pauses and
    /// resumes it.
    pub(super) fn play_lyrics_match(
        &mut self,
        ctx: &egui::Context,
        query: &str,
        found: &[crate::vk::api::LyricsMatch],
        key: (i64, i64),
    ) {
        if self.demo || self.playing.as_ref().is_some_and(|own| own.key() == key) {
            // The same as in any other list.
            self.handle_track_action(ctx, TrackAction::Play(key));
            return;
        }
        self.unavailable_playback.clear();
        self.leave_mix();
        let tracks = found.iter().map(|found| found.track.clone()).collect();
        self.replace_play_queue_from(Some(tracks), format!("search-lyrics:{query}"));
        self.play_order.select_source(key);
        self.play_track(ctx, key);
    }

    /// `--search` with a query.
    pub fn open_search(&mut self, ctx: &egui::Context, query: Option<String>) {
        let query = query.unwrap_or_default().trim().to_owned();
        if !query.is_empty() {
            self.navigate_music(ctx, MusicPage::Search(query));
        }
    }
}
