use super::*;

impl MusicApp {
    pub(super) fn spawn_search<T: Send + 'static>(
        &mut self,
        ctx: &egui::Context,
        query: String,
        offset: usize,
        job: impl FnOnce(WebAudioClient, i64, &AtomicBool) -> Result<T, WebAudioError> + Send + 'static,
    ) -> Result<SearchRequest<T>, WebAudioError> {
        let session = self.session.as_ref().ok_or(WebAudioError::NoSession)?;
        let client = session.music.clone().ok_or(WebAudioError::NoSession)?;
        let owner = session.profile.id;
        let generation = self.search.generation;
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
            .map_err(|_| WebAudioError::Network)?;
        self.workers.push(worker);
        Ok(SearchRequest {
            owner,
            query,
            offset,
            generation,
            canceled,
            receiver,
        })
    }

    pub(super) fn restore_search(&mut self, ctx: &egui::Context, query: &str) {
        if !query.is_empty() && self.search.input != query {
            self.search.input = query.to_owned();
            self.search.edit();
        }
        if query.is_empty() {
            return;
        }
        if self.search.results_query != query || self.search.results.is_none() {
            self.search.results = self.search.cache.get(query).cloned();
            self.search.results_query = query.to_owned();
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

    pub(super) fn submit_search(&mut self, ctx: &egui::Context, query: String) {
        let query = query.trim().chars().take(512).collect::<String>();
        self.remember_search(&query);
        // The popup's search for this very query, still on its way, carries
        // on instead of starting again.
        let in_flight = self
            .search
            .results_request
            .take()
            .filter(|request| request.query == query && request.offset == 0);
        let preview = self.search.preview_receiver.take();
        self.search.input = query.clone();
        self.search.edit();
        if let Some(mut request) = in_flight {
            request.generation = self.search.generation;
            self.search.results_request = Some(request);
            self.search.preview_receiver = preview;
        }
        self.page = MusicPage::Search(query.clone());
        self.scrolling.stop();
        if self.search.results_query != query {
            self.search.results = self.search.cache.get(&query).cloned();
        }
        let fresh = self.search.results.is_some()
            && self
                .search
                .fetched
                .as_ref()
                .is_some_and(|(fetched, at)| fetched == &query && at.elapsed() < SEARCH_FRESH);
        self.search.results_query = query;
        self.search.category = SearchCategory::All;
        if !self.search.input.is_empty()
            && self.search_ready()
            && self.search.results_request.is_none()
            && !fresh
        {
            self.start_search_results(ctx, 0);
        }
        ctx.request_repaint();
    }

    pub(super) fn start_search_results(&mut self, ctx: &egui::Context, offset: usize) {
        if self.search.results_request.is_some() || !self.search_ready() {
            return;
        }
        let query = self.search.input.trim().to_owned();
        if query.is_empty() {
            return;
        }
        self.search.results_error = None;
        let worker_query = query.clone();
        // The first page's tracks and artists arrive ahead of the rest.
        let (preview_sender, preview_receiver) = mpsc::sync_channel(1);
        let repaint = self.repaint_target.with_context(ctx);
        match self.spawn_search(ctx, query, offset, move |client, owner, cancel| {
            client.search_with_preview(owner, &worker_query, offset, cancel, &|page| {
                if preview_sender.try_send(page).is_ok() {
                    repaint.request_repaint();
                }
            })
        }) {
            Ok(request) => {
                self.search.results_request = Some(request);
                self.search.preview_receiver = (offset == 0).then_some(preview_receiver);
            }
            Err(error) => {
                self.search.failed_offset = offset;
                self.search.results_error = Some(error);
            }
        }
    }

    pub(super) fn drive_search(&mut self, ctx: &egui::Context) {
        let on_search = !self.settings_open && matches!(self.page, MusicPage::Search(_));
        if !(on_search || self.search_popup_shown()) || !self.search_ready() {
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
        let submitted =
            on_search && matches!(&self.page, MusicPage::Search(submitted) if submitted == &query);
        if submitted {
            if self.search.results.is_none()
                && self.search.results_request.is_none()
                && self.search.results_error.is_none()
            {
                self.start_search_results(ctx, 0);
            }
            return;
        }
        if self.search.hints_request.is_none()
            && self.search.hints_for != query
            && self.search.hints_due.is_none()
        {
            self.search.hints_due = Some(
                Instant::now()
                    + Duration::from_millis(if self.search_on_enter { 250 } else { 400 }),
            );
        }
        if let Some(deadline) = self.search.hints_due {
            if Instant::now() < deadline {
                ctx.request_repaint_after(deadline.saturating_duration_since(Instant::now()));
                return;
            }
            self.search.hints_due = None;
            if on_search && !self.search_on_enter {
                // On the search page itself, a pause in typing searches there.
                self.page = MusicPage::Search(query.clone());
                if self.search.results_query != query {
                    self.search.results = self.search.cache.get(&query).cloned();
                }
                self.search.results_query = query;
                self.search.category = SearchCategory::All;
                self.start_search_results(ctx, 0);
                return;
            }
            // Suggestions go out first: with VK's three requests a second
            // (`vk_pace`) they share the first second with the search's
            // tracks and artists, ahead of its albums and playlists, and
            // they take the first free slot ahead of every other request
            // (`vk_pace::urgent`), a previous search's included.
            self.search.hints_for = query.clone();
            let worker_query = query.clone();
            match self.spawn_search(ctx, query.clone(), 0, move |client, owner, cancel| {
                // Watched while typing: ahead of every other request to VK,
                // the search's own included.
                crate::vk::vk_pace::urgent(|| client.search_hints(owner, &worker_query, cancel))
            }) {
                Ok(request) => self.search.hints_request = Some(request),
                Err(error) => self.search.hints_error = Some(error),
            }
            if !on_search && self.search.results_query != query {
                // The popup shows the first results under the suggestions,
                // Enter or not: the search the page would make, after the
                // same pause in typing.
                if let Some(cached) = self.search.cache.get(&query).cloned() {
                    self.search.results = Some(cached);
                    self.search.results_query = query;
                } else {
                    self.start_search_results(ctx, 0);
                }
            }
        }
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
                Err(error @ WebAudioError::WrongAccount) => {
                    self.reset();
                    self.auth_error = Some(UiError::Music(error));
                    return;
                }
                Err(WebAudioError::Canceled) => {}
                Err(error) => self.search.popular_error = Some(error),
            }
        }
        if let Some((request, result)) = search_reply(&mut self.search.hints_request)
            && self
                .session
                .as_ref()
                .is_some_and(|session| session.profile.id == request.owner)
            && request.generation == self.search.generation
            && request.query == self.search.input.trim()
        {
            match result {
                Ok(queries) => {
                    self.search.hints = queries;
                    self.search.hints_error = None;
                }
                Err(error @ WebAudioError::WrongAccount) => {
                    self.reset();
                    self.auth_error = Some(UiError::Music(error));
                    return;
                }
                Err(WebAudioError::Canceled) => {}
                Err(error) => self.search.hints_error = Some(error),
            }
        }
        if let Some(receiver) = &self.search.preview_receiver
            && let Ok(page) = receiver.try_recv()
        {
            self.search.preview_receiver = None;
            if let Some(request) = &self.search.results_request
                && request.generation == self.search.generation
                && request.query == self.search.input.trim()
            {
                self.search.preview = Some((request.query.clone(), Arc::new(page)));
            }
        }
        if let Some((request, result)) = search_reply(&mut self.search.results_request)
            && self
                .session
                .as_ref()
                .is_some_and(|session| session.profile.id == request.owner)
            && request.generation == self.search.generation
            && request.query == self.search.input.trim()
        {
            match result {
                Ok(mut next) => {
                    let page = if request.offset == 0 {
                        Arc::new(next)
                    } else {
                        self.search.cache.remove(&request.query);
                        let mut page = self.search.results.take().unwrap_or_else(|| {
                            Arc::new(crate::vk::web_audio::SearchResults {
                                album_kinds: Default::default(),
                                tracks: Vec::new(),
                                artists: Vec::new(),
                                artist_images: HashMap::new(),
                                albums: Vec::new(),
                                playlists: Vec::new(),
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
                    if self.search.cache.len() >= 8
                        && !self.search.cache.contains_key(&request.query)
                        && let Some(key) = self
                            .search
                            .cache
                            .keys()
                            .find(|key| *key != &request.query)
                            .cloned()
                    {
                        self.search.cache.remove(&key);
                    }
                    self.search
                        .cache
                        .insert(request.query.clone(), page.clone());
                    self.search.results = Some(page);
                    self.search.results_query = request.query.clone();
                    self.search.results_error = None;
                    self.search.failed_offset = 0;
                    self.search.preview_receiver = None;
                    if request.offset == 0 {
                        self.search.fetched = Some((request.query.clone(), Instant::now()));
                    }
                }
                Err(error @ WebAudioError::WrongAccount) => {
                    self.reset();
                    self.auth_error = Some(UiError::Music(error));
                }
                Err(WebAudioError::Canceled) => {}
                Err(error) => {
                    self.search.failed_offset = request.offset;
                    self.search.results_error = Some(error);
                }
            }
        }
        if let Some((request, result)) = search_reply(&mut self.search.more_request)
            && self
                .session
                .as_ref()
                .is_some_and(|session| session.profile.id == request.owner)
            && request.generation == self.search.generation
            && request.query == self.search.input.trim()
        {
            match result {
                Ok((kind, more)) => {
                    if let Some(results) = &mut self.search.results
                        && self.search.results_query == request.query
                    {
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
                Err(error @ WebAudioError::WrongAccount) => {
                    self.reset();
                    self.auth_error = Some(UiError::Music(error));
                }
                Err(WebAudioError::Canceled) => {}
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
    fn start_search_more(&mut self, ctx: &egui::Context, kind: crate::vk::web_audio::SearchKind) {
        if self.search.more_request.is_some() || !self.search_ready() {
            return;
        }
        let Some(results) = &self.search.results else {
            return;
        };
        let cursor = match results.more.cursor(kind) {
            crate::vk::web_audio::SearchCursor::Start => None,
            crate::vk::web_audio::SearchCursor::Next(cursor) => Some(cursor.clone()),
            crate::vk::web_audio::SearchCursor::Done => return,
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
        let on_search = !self.settings_open && matches!(self.page, MusicPage::Search(_));
        if input.changed {
            // A pasted VK Music link opens the track or page, not a search.
            if let Some(target) = crate::platform::link_router::parse(&self.search.input) {
                self.search.input.clear();
                self.search.edit();
                self.pending_link = Some(target);
                ctx.request_repaint();
                return;
            }
            // Typing stays on the page: the popup under the field shows
            // suggestions, and Enter opens the search page.
            if !on_search {
                self.search.popup = true;
            }
            self.search.edit();
            if self.search.input.trim().is_empty() {
                self.search.stale_hints.clear();
                self.search.results_query.clear();
                self.search.results = None;
                if matches!(self.page, MusicPage::Search(_)) {
                    self.page = MusicPage::Search(String::new());
                }
            }
            self.scrolling.stop();
            ctx.request_repaint();
        }
        if input.opened && !on_search {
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
        if popup && input.lost_focus && !self.pointer_over_search_popup(&ctx) {
            // Focus left the field for somewhere other than the popup.
            self.search.popup = false;
        }
        let popup = self.search_popup_shown();
        let query = self.search.input.trim().to_owned();
        let on_search = !self.settings_open && matches!(self.page, MusicPage::Search(_));
        let submitted = !query.is_empty()
            && matches!(&self.page, MusicPage::Search(submitted) if submitted == &query);
        if input.focused
            && (on_search || popup)
            && !submitted
            && !self.search.hints.is_empty()
            && self.search.hints_for == query
        {
            let count = self.search.hints.len().min(if popup {
                search_popup_app::HINTS
            } else {
                search_ui::MAX_HINTS
            });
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
            self.search.popup = false;
            let selected = (on_search || popup)
                .then(|| {
                    self.search
                        .selected_hint
                        .and_then(|index| self.search.hints.get(index))
                        .cloned()
                })
                .flatten();
            if !on_search {
                let value = self.search.input.clone();
                self.navigate_music(&ctx, MusicPage::Search(String::new()));
                self.search.input = value;
            }
            self.submit_search(&ctx, selected.unwrap_or(query));
        }
    }

    pub(super) fn search_content(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        let language = self.language;
        let query = self.search.input.trim().to_owned();
        let submitted = !query.is_empty()
            && matches!(&self.page, MusicPage::Search(submitted) if submitted == &query);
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
            .filter(|_| submitted && self.search.results_query == query);
        // Whether the results fill the view: a short page says it is
        // searching under its content, a full one keeps the corner spinner.
        let mut page_short = true;
        theme::fade_next_scroll_bar();
        let scroll = theme::scroll_area(
            ui,
            egui::ScrollArea::vertical()
                .id_salt(("search-content", &query))
                .auto_shrink([false, false]),
            |ui| {
                if query.is_empty() {
                    let history = self.search_history && !self.search.history.is_empty();
                    if history {
                        action = search_ui::history(ui, language, &self.search.history);
                    }
                    if self.popular_searches {
                        if history {
                            // As far below the recent searches as they are below the search field.
                            ui.add_space(10.0);
                        }
                        let error = self
                            .search
                            .popular_error
                            .as_ref()
                            .map(|error| error.localized(language));
                        let popular = search_ui::queries(
                            ui,
                            language,
                            search_ui::QueryKind::Popular,
                            &self.search.popular,
                            self.search.popular_request.is_some() || !self.search.popular_requested,
                            error.as_deref(),
                            None,
                        );
                        if action.is_none() {
                            action = popular;
                        }
                    } else if !history {
                        theme::inset_heading(ui, |ui| {
                            ui.label(
                                RichText::new(language.text(
                                    "Введите запрос, чтобы найти музыку.",
                                    "Type a search to find music.",
                                ))
                                .color(theme::muted()),
                            )
                        });
                    }
                } else if !submitted {
                    let error = self
                        .search
                        .hints_error
                        .as_ref()
                        .map(|error| error.localized(language));
                    action = search_ui::queries(
                        ui,
                        language,
                        search_ui::QueryKind::Suggestions,
                        &self.search.hints,
                        self.search.hints_request.is_some()
                            || self.search.hints_due.is_some()
                            || self.search.hints_for != query,
                        error.as_deref(),
                        self.search.selected_hint,
                    );
                } else {
                    if let Some(error) = &self.search.results_error {
                        theme::inset_heading(ui, |ui| {
                            ui.colored_label(theme::error(), error.localized(language))
                        });
                    }
                    if let Some(results) = &results {
                        ui.spacing_mut().item_spacing.y = 4.0;
                        ui.horizontal(|ui| {
                            for (category, title) in [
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
                            ] {
                                let previous = self.search.category;
                                if ui
                                    .selectable_value(&mut self.search.category, category, title)
                                    .clicked()
                                    && previous != category
                                {
                                    self.search.swipe.start(
                                        previous as usize,
                                        category as usize,
                                        ui.input(|input| input.time),
                                    );
                                    self.scrolling.stop();
                                }
                            }
                        });
                        ui.add_space(10.0);
                        (action, track_action) = self.render_search_categories(ui, results);
                    }
                    page_short = ui.min_rect().height() + 40.0 < ui.clip_rect().height();
                    if page_short
                        && (self.search.results_request.is_some()
                            || self.search.more_request.is_some())
                    {
                        theme::inset_heading(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.label(language.text("Ищем музыку…", "Searching music…"));
                                ui.spinner();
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
                                    language
                                        .text("Не удалось загрузить ещё.", "Could not load more."),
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
                }
                let error = if query.is_empty() {
                    self.popular_searches && self.search.popular_error.is_some()
                } else if submitted {
                    self.search.results_error.is_some()
                } else {
                    self.search.hints_error.is_some()
                };
                if error
                    && theme::inset_heading(ui, |ui| ui.button(language.text("Повторить", "Retry")))
                        .clicked()
                {
                    if query.is_empty() {
                        self.search.popular_error = None;
                        self.search.popular_requested = false;
                    } else if submitted {
                        self.start_search_results(&ctx, self.search.failed_offset);
                    } else {
                        self.search.hints_for.clear();
                        self.search.hints_error = None;
                    }
                }
            },
        );
        if submitted && (track_action.is_some() || action.is_some()) {
            // Opening or playing a result keeps the search, Enter or not.
            self.remember_search(&query);
        }
        match action {
            Some(search_ui::Action::Search(query)) => self.submit_search(&ctx, query),
            Some(search_ui::Action::Forget(query)) => self.forget_search(Some(&query)),
            Some(search_ui::Action::ClearHistory) => self.forget_search(None),
            Some(search_ui::Action::OpenArtist(artist)) => {
                self.navigate_music(&ctx, MusicPage::Artist(artist))
            }
            Some(search_ui::Action::OpenAlbum(album)) => {
                self.navigate_music(&ctx, MusicPage::Album(album))
            }
            Some(search_ui::Action::OpenPlaylist(playlist)) => {
                self.navigate_music(&ctx, MusicPage::Playlist(playlist))
            }
            None => {}
        }
        if let Some(action) = track_action {
            self.handle_track_action(&ctx, action);
        }
        // Artists, albums and playlists go on like VK's "Show all": the next
        // page is asked for half a screen before the end of the tab.
        if let Some(kind) = self.search.category.kind()
            && let Some(results) = results.as_ref()
            && submitted
            && self.search.results_request.is_none()
            && self.search.more_request.is_none()
            && self.search.more_failed.is_none()
            && *results.more.cursor(kind) != crate::vk::web_audio::SearchCursor::Done
            && !self.search.swipe.active()
            && matches!(&self.page, MusicPage::Search(current) if current == &query)
            && scroll.state.offset.y + scroll.inner_rect.height() * 1.5 + 116.0
                >= scroll.content_size.y
        {
            self.start_search_more(&ctx, kind);
        }
        // Like My music: a small spinner in the corner while more loads
        // under a full page.
        if submitted
            && !page_short
            && (self.search.results_request.is_some() || self.search.more_request.is_some())
        {
            ui.put(
                egui::Rect::from_center_size(
                    scroll.inner_rect.right_bottom() - egui::vec2(14.0, 14.0),
                    egui::vec2(16.0, 16.0),
                ),
                egui::Spinner::new().size(16.0),
            );
        }
        if let Some(results) = results
            && submitted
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
        results: &crate::vk::web_audio::SearchResults,
    ) -> (Option<search_ui::Action>, Option<TrackAction>) {
        let available = ui.available_rect_before_wrap();
        let width = available.width().max(1.0);
        let bounds = egui::Rect::from_min_size(
            available.min,
            egui::vec2(width, available.height().max(1.0)),
        );
        let clip = ui.clip_rect().intersect(egui::Rect::from_min_max(
            egui::pos2(bounds.left(), ui.clip_rect().top()),
            egui::pos2(bounds.right(), ui.clip_rect().bottom()),
        ));
        let animation = self.search.swipe.frame(ui.input(|input| input.time), width);
        if let Some(frame) = animation {
            let from = match frame.outgoing {
                0 => SearchCategory::All,
                1 => SearchCategory::Tracks,
                2 => SearchCategory::Artists,
                3 => SearchCategory::Albums,
                _ => SearchCategory::Playlists,
            };
            let mut outgoing = ui.new_child(
                egui::UiBuilder::new()
                    .id_salt(("search-category-outgoing", frame.outgoing))
                    .max_rect(bounds.translate(egui::vec2(frame.outgoing_x, 0.0)))
                    .layout(Layout::top_down(Align::Min)),
            );
            outgoing.set_clip_rect(clip);
            outgoing.disable();
            outgoing.set_opacity(1.0);
            let _ = self.render_search_category(&mut outgoing, results, from);
        }
        let offset = animation.map_or(0.0, |frame| frame.incoming_x);
        let index = animation.map_or(self.search.category as usize, |frame| frame.incoming);
        let mut incoming = ui.new_child(
            egui::UiBuilder::new()
                .id_salt(("search-category", index))
                .max_rect(bounds.translate(egui::vec2(offset, 0.0)))
                .layout(Layout::top_down(Align::Min)),
        );
        incoming.set_clip_rect(clip);
        if animation.is_some() {
            incoming.disable();
            incoming.set_opacity(1.0);
        }
        let action = self.render_search_category(&mut incoming, results, self.search.category);
        let height = incoming.min_rect().height().max(0.0);
        ui.advance_cursor_after_rect(egui::Rect::from_min_size(
            bounds.min,
            egui::vec2(width, height),
        ));
        if animation.is_some() {
            ui.ctx().request_repaint();
            (None, None)
        } else {
            action
        }
    }

    fn render_search_category(
        &mut self,
        ui: &mut egui::Ui,
        results: &crate::vk::web_audio::SearchResults,
        category: SearchCategory,
    ) -> (Option<search_ui::Action>, Option<TrackAction>) {
        let language = self.language;
        let mut action = None;
        let mut track_action = None;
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
                    track_action = self.search_track_rows(ui, &results.tracks);
                } else if results.artists.is_empty()
                    && results.albums.is_empty()
                    && results.playlists.is_empty()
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
                if artists.is_empty() && albums.is_empty() {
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
                if results.playlists.is_empty() {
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

    pub fn open_search(&mut self, ctx: &egui::Context, query: Option<String>) {
        let query = query.unwrap_or_else(|| self.search.results_query.clone());
        self.navigate_music(ctx, MusicPage::Search(query));
    }
}
