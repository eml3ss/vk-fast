use super::*;

impl MusicApp {
    pub(super) fn cancel_mix_start(&mut self) {
        if self
            .mix_request
            .as_ref()
            .is_some_and(|request| request.start)
        {
            self.mix_request = None;
            self.mix_error = None;
        }
    }

    pub(super) fn leave_mix(&mut self) {
        self.playlist_controls.cancel_play();
        self.mix_request = None;
        self.mix_active = false;
        self.mix_seed = None;
        self.mix_track_seeds.clear();
        self.mix_has_more = false;
        self.mix_advance = false;
        self.mix_error = None;
        self.mix_retry = None;
    }

    /// A personal or catalog mix whose continuation VK kept repeating asks
    /// again later, waiting longer each time (10 s, doubling up to 2 min),
    /// instead of showing an error. Track and playlist mixes keep their own
    /// handling. Returns whether it was handled here.
    fn retry_mix_later(&mut self, ctx: &egui::Context, seed: Option<MixSeed>) -> bool {
        if matches!(seed, Some(MixSeed::Track(_) | MixSeed::Playlist(_))) {
            return false;
        }
        let attempt = self.mix_retry.map_or(0, |(_, attempt)| attempt + 1);
        let delay = Duration::from_secs((10_u64 << attempt.min(4)).min(120));
        self.mix_retry = Some((Instant::now() + delay, attempt));
        crate::diagnostics::event(
            "mix",
            &format!("repeated batch; retry_in_s={}", delay.as_secs()),
        );
        ctx.request_repaint_after(delay);
        true
    }

    /// Whether a continuation may be asked for now (no retry is waiting).
    pub(super) fn mix_retry_due(&self, ctx: &egui::Context) -> bool {
        match self.mix_retry {
            Some((at, _)) if Instant::now() < at => {
                ctx.request_repaint_after(at - Instant::now());
                false
            }
            _ => true,
        }
    }

    pub(super) fn play_mix(&mut self, ctx: &egui::Context) {
        if self.mix_active && self.mix_seed.is_none() && self.playing.is_some() {
            if matches!(self.player.snapshot().state, PlaybackState::Ended)
                && self.adjacent_track(true).is_none()
            {
                if self.mix_has_more {
                    self.mix_advance = true;
                    self.load_mix(ctx, false);
                } else {
                    self.leave_mix();
                    self.load_mix(ctx, true);
                }
            } else {
                self.toggle_playback(ctx);
            }
        } else {
            self.mix_request = None;
            self.load_mix_from(ctx, true, None);
        }
    }

    /// Open "Configure VK Mix" and load VK's current options for it.
    pub(super) fn open_mix_settings(&mut self, ctx: &egui::Context) {
        if self.demo {
            return;
        }
        let Some((owner, client)) = self
            .session
            .as_ref()
            .and_then(|session| Some((session.profile.id, session.music.clone()?)))
        else {
            return;
        };
        self.mix_settings.close();
        self.mix_settings.open = true;
        let canceled = Arc::new(AtomicBool::new(false));
        let worker_cancel = canceled.clone();
        let (sender, receiver) = mpsc::sync_channel(1);
        let repaint = self.repaint_target.with_context(ctx);
        match thread::Builder::new()
            .name("vk-mix-settings".into())
            .spawn(move || {
                let _ = sender.send(client.vk_mix_settings(owner, &worker_cancel));
                repaint.request_repaint();
            }) {
            Ok(worker) => {
                self.workers.push(worker);
                self.mix_settings.request = Some((canceled, receiver));
            }
            Err(_) => self.mix_settings.error = Some(ApiError::Network),
        }
    }

    /// Choices made here before come back with the account that made them.
    pub(super) fn restore_mix_tuning(&mut self) {
        let owner = self.session.as_ref().map(|session| session.profile.id);
        self.mix_tuning = self
            .saved_mix
            .as_ref()
            .filter(|saved| Some(saved.account_id) == owner)
            .map(|saved| crate::vk::api::MixTuning {
                mix_id: saved.mix_id.clone(),
                id: random_mix_session(),
                choices: saved.choices.clone(),
            });
    }

    /// Take these VK Mix choices from now on, and keep them.
    fn set_mix_choices(&mut self, mix_id: String, choices: Vec<crate::vk::api::MixChoice>) {
        self.mix_tuning = (!choices.is_empty()).then(|| crate::vk::api::MixTuning {
            mix_id,
            id: random_mix_session(),
            choices,
        });
        self.saved_mix =
            self.session
                .as_ref()
                .zip(self.mix_tuning.as_ref())
                .map(|(session, tuning)| preferences::SavedMix {
                    account_id: session.profile.id,
                    mix_id: tuning.mix_id.clone(),
                    choices: tuning.choices.clone(),
                });
        if !cfg!(test) && preferences::save_vk_mix(self.saved_mix.clone()).is_err() {
            crate::diagnostics::event("mix", "settings save_failed");
        }
    }

    /// The cross on the VK Mix card. A mix that plays goes on as the usual
    /// one; a paused one starts anew when asked to play.
    pub(super) fn reset_mix_choices(&mut self, ctx: &egui::Context) {
        self.set_mix_choices(String::new(), Vec::new());
        let starting = self
            .mix_request
            .as_ref()
            .is_some_and(|request| request.start && request.seed.is_none());
        let current = self.mix_active && self.mix_seed.is_none();
        if starting || current && self.shows_pause() {
            self.leave_mix();
            self.load_mix_from(ctx, true, None);
        } else if current {
            self.leave_mix();
        }
    }

    /// Bring the choices in line with what VK offers now: names in the
    /// interface's language, without options it has taken away.
    fn refresh_mix_choices(&mut self, settings: &crate::vk::api::MixSettings) {
        let Some(tuning) = &self.mix_tuning else {
            return;
        };
        if settings.categories.is_empty() {
            return;
        }
        let choices = named_choices(
            settings,
            tuning
                .choices
                .iter()
                .map(|choice| (choice.category.as_str(), choice.option.as_str())),
        );
        if choices != tuning.choices {
            self.set_mix_choices(tuning.mix_id.clone(), choices);
        }
    }

    pub(super) fn poll_mix_settings(&mut self, ctx: &egui::Context) {
        self.mix_icons.poll(ctx);
        let Some((_, receiver)) = &self.mix_settings.request else {
            return;
        };
        let result = match receiver.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => Err(ApiError::Network),
        };
        self.mix_settings.request = None;
        match result {
            Ok(settings) => {
                let icon_urls = mix_icon_urls(&settings);
                self.mix_icons.prefetch(ctx, &icon_urls);
                self.refresh_mix_choices(&settings);
                // The current choices: the user's own, else what VK applies.
                self.mix_settings.selection = match &self.mix_tuning {
                    Some(tuning) => tuning
                        .choices
                        .iter()
                        .map(|choice| (choice.category.clone(), choice.option.clone()))
                        .collect(),
                    None => settings
                        .categories
                        .iter()
                        .filter_map(|category| {
                            let option = category.options.iter().find(|option| option.selected)?;
                            Some((category.id.clone(), option.id.clone()))
                        })
                        .collect(),
                };
                self.mix_settings.settings = Some(settings);
            }
            Err(error) => self.mix_settings.error = Some(error),
        }
    }

    pub(super) fn mix_settings_window(&mut self, ctx: &egui::Context) {
        if !self.mix_settings.open {
            return;
        }
        self.mix_icons.poll(ctx);
        if let Some(settings) = &self.mix_settings.settings {
            let icon_urls = mix_icon_urls(settings);
            self.mix_icons.prefetch(ctx, &icon_urls);
        }
        let error = self
            .mix_settings
            .error
            .as_ref()
            .map(|error| error.localized(self.language));
        let output = crate::ui::mix_settings_ui::show(
            ctx,
            crate::ui::mix_settings_ui::View {
                language: self.language,
                settings: self.mix_settings.settings.as_ref(),
                icons: &self.mix_icons,
                loading: self.mix_settings.request.is_some(),
                error: error.as_deref(),
            },
            &mut self.mix_settings.selection,
        );
        match output {
            crate::ui::mix_settings_ui::Output::None => {}
            crate::ui::mix_settings_ui::Output::Close => self.mix_settings.close(),
            crate::ui::mix_settings_ui::Output::Apply => {
                let selection = std::mem::take(&mut self.mix_settings.selection);
                let settings = self.mix_settings.settings.take().unwrap_or_default();
                self.mix_settings.close();
                let choices = named_choices(
                    &settings,
                    selection
                        .iter()
                        .map(|(category, option)| (category.as_str(), option.as_str())),
                );
                self.set_mix_choices(settings.mix_id, choices);
                // Like VK, applying starts VK Mix again with the new choices.
                self.leave_mix();
                self.load_mix_from(ctx, true, None);
            }
        }
    }

    /// Start an artist's mix, or toggle it when it already plays.
    pub(super) fn play_artist_mix(&mut self, ctx: &egui::Context, artist: ArtistRef) {
        if !crate::model::valid_artist_id(&artist.id) {
            return;
        }
        // VK's artist mix takes the artist's own ID as its entity.
        let mix = crate::vk::api::CatalogMix::Artist {
            entity_id: artist.id.clone(),
        };
        let name = artist.name.clone();
        self.play_catalog_mix(ctx, mix, name, MusicPage::Artist(artist));
    }

    /// Start a Home genre, mood or artist mix called `name`, or toggle the
    /// one already playing. `page` is where it comes from.
    pub(super) fn play_catalog_mix(
        &mut self,
        ctx: &egui::Context,
        mix: crate::vk::api::CatalogMix,
        name: String,
        page: MusicPage,
    ) {
        if self.demo || !self.search_ready() {
            return;
        }
        if self.mix_active
            && self.playing.is_some()
            && let (Some(MixSeed::Catalog(session)), Some((current, active))) =
                (self.mix_seed, &self.catalog_mix)
            && session == *current
            && *active == mix
        {
            self.toggle_playback(ctx);
            return;
        }
        let session = random_mix_session();
        self.mix_request = None;
        self.track_menu_error = None;
        self.catalog_mix = Some((session, mix));
        let seed = Some(MixSeed::Catalog(session));
        self.mix_place = Some(queue_app::Place::new(mix_origin(seed), name, Some(page)));
        self.load_mix_from(ctx, true, seed);
    }

    pub(super) fn load_mix(&mut self, ctx: &egui::Context, start: bool) {
        self.load_mix_from(ctx, start, self.mix_seed);
    }

    pub(super) fn play_track_mix(&mut self, ctx: &egui::Context, key: (i64, i64)) {
        if self.demo || !self.vk_connected() || key.0 == 0 || key.1 <= 0 {
            return;
        }
        self.mix_request = None;
        self.track_menu_error = None;
        self.load_mix_from(ctx, true, Some(MixSeed::Track(key)));
    }

    pub(super) fn load_mix_from(
        &mut self,
        ctx: &egui::Context,
        start: bool,
        seed: Option<MixSeed>,
    ) {
        if start {
            self.playlist_controls.cancel_play();
        }
        if self.mix_request.is_some() {
            return;
        }
        if start && matches!(seed, Some(MixSeed::Playlist(_))) {
            self.clear_playlist_mix_notice();
        }
        let Some(session) = &self.session else {
            return;
        };
        let Some(client) = session.music.clone() else {
            if matches!(seed, Some(MixSeed::Playlist(_))) {
                self.mix_load_failed(ctx, start, seed, ApiError::NoSession);
            } else {
                self.mix_error = Some(ApiError::NoSession);
            }
            return;
        };
        let owner = session.profile.id;
        self.playlist_controls.cancel_play();
        self.advance_on_load = false;
        self.mix_error = None;
        let catalog = match seed {
            Some(MixSeed::Catalog(session)) => {
                let Some((_, mix)) = self
                    .catalog_mix
                    .as_ref()
                    .filter(|(current, _)| *current == session)
                else {
                    self.mix_load_failed(ctx, start, seed, ApiError::NoStream);
                    return;
                };
                Some(mix.clone())
            }
            _ => None,
        };
        let tuning = self.mix_tuning.clone();
        let canceled = Arc::new(AtomicBool::new(false));
        let worker_cancel = canceled.clone();
        let (sender, receiver) = mpsc::sync_channel(1);
        let repaint = self.repaint_target.with_context(ctx);
        match thread::Builder::new().name("vk-mix".into()).spawn(move || {
            let result = match (seed, catalog) {
                (Some(MixSeed::Catalog(session)), Some(mix)) => {
                    client.catalog_mix(owner, &mix, session, &worker_cancel)
                }
                (Some(MixSeed::Catalog(_)), None) => Err(ApiError::NoStream),
                (Some(MixSeed::Track(key)), _) => client.track_mix(owner, key, &worker_cancel),
                (Some(MixSeed::Playlist((owner_id, id))), _) => client.playlist_mix(
                    owner,
                    &AlbumRef {
                        owner_id,
                        id,
                        title: String::new(),
                        access_key: None,
                        cover_url: None,
                    },
                    &worker_cancel,
                ),
                (None, _) => match &tuning {
                    Some(tuning) => client.vk_mix_tuned(owner, tuning, &worker_cancel),
                    None => client.vk_mix(owner, &worker_cancel),
                },
            };
            let _ = sender.send(result);
            repaint.request_repaint();
        }) {
            Ok(worker) => {
                self.workers.push(worker);
                self.mix_request = Some(MixRequest {
                    owner,
                    start,
                    seed,
                    canceled,
                    receiver,
                });
            }
            Err(_) => {
                if matches!(seed, Some(MixSeed::Playlist(_))) {
                    self.mix_load_failed(ctx, start, seed, ApiError::Network);
                } else {
                    self.mix_error = Some(ApiError::Network);
                }
            }
        }
    }

    fn mix_load_failed(
        &mut self,
        ctx: &egui::Context,
        start: bool,
        seed: Option<MixSeed>,
        error: ApiError,
    ) {
        if !start {
            // Next waited for these tracks.
            self.mix_advance = false;
        }
        if matches!(seed, Some(MixSeed::Playlist(_))) {
            self.playlist_mix_unavailable(ctx);
            if !start {
                self.mix_error = Some(error);
            }
        } else {
            if start || seed.is_some() {
                self.track_menu_error = Some(error.clone());
            }
            if !start || !self.mix_active {
                self.mix_error = Some(error);
            }
        }
    }

    pub(super) fn poll_mix(&mut self, ctx: &egui::Context) {
        let Some(request) = &self.mix_request else {
            return;
        };
        let (owner, start, seed) = (request.owner, request.start, request.seed);
        let canceled = request.canceled.load(Ordering::Acquire);
        let result = match request.receiver.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => Err(ApiError::Network),
        };
        self.mix_request = None;
        if canceled
            || self
                .session
                .as_ref()
                .is_none_or(|session| session.profile.id != owner)
        {
            return;
        }
        if !start && self.mix_seed != seed {
            return;
        }
        match result {
            Ok(page) => {
                if start {
                    if !page.tracks.is_empty() {
                        if matches!(seed, Some(MixSeed::Playlist(_))) {
                            self.clear_playlist_mix_notice();
                        }
                        self.begin_mix(ctx, seed, page.tracks, page.has_more, None);
                    } else {
                        if matches!(seed, Some(MixSeed::Playlist(_))) {
                            self.mix_load_failed(ctx, true, seed, ApiError::NoStream);
                        } else {
                            if seed.is_some() {
                                self.track_menu_error = Some(ApiError::NoStream);
                            }
                            if !self.mix_active {
                                self.mix_error = Some(ApiError::NoStream);
                            }
                        }
                    }
                } else if self.mix_active && self.mix_seed == seed {
                    self.mix_has_more = page.has_more;
                    let queue = self.play_queue.get_or_insert_with(Vec::new);
                    let mut known: HashSet<_> = queue.iter().map(Track::key).collect();
                    let before = queue.len();
                    queue.extend(
                        page.tracks
                            .into_iter()
                            .filter(|track| known.insert(track.key())),
                    );
                    let added = queue.len() - before;
                    crate::diagnostics::event(
                        "mix",
                        &format!(
                            "continuation track_mix={} new={added}",
                            matches!(seed, Some(MixSeed::Track(_)))
                        ),
                    );
                    if added == 0 && self.mix_has_more {
                        if self.reseed_track_mix(ctx) || self.retry_mix_later(ctx, seed) {
                            return;
                        }
                        self.mix_load_failed(ctx, false, seed, ApiError::Pagination);
                        return;
                    }
                    self.mix_retry = None;
                    if let Some(position) = self.playing.as_ref().and_then(|playing| {
                        queue.iter().position(|track| track.key() == playing.key())
                    }) && queue.len() > 200
                        && position > 20
                        && !self.play_order.shuffle()
                    {
                        queue.drain(..position - 20);
                    }
                    self.synchronize_order();
                    if self.mix_advance {
                        self.mix_advance = false;
                        self.advance_track(ctx, false);
                    }
                }
            }
            Err(error @ (ApiError::Expired | ApiError::NoSession | ApiError::WrongAccount)) => {
                self.disconnect_session("mix", error);
            }
            Err(ApiError::Canceled) => {}
            // VK gave the same batch again: a track mix goes on from another track.
            Err(ApiError::Pagination) if !start && self.reseed_track_mix(ctx) => {}
            Err(ApiError::Pagination) if !start && self.retry_mix_later(ctx, seed) => {}
            Err(error) => self.mix_load_failed(ctx, start, seed, error),
        }
    }

    /// Plays a mix's first tracks as the new queue, from `first` when it is
    /// one of them, or from the queue's first track.
    pub(super) fn begin_mix(
        &mut self,
        ctx: &egui::Context,
        seed: Option<MixSeed>,
        tracks: Vec<Track>,
        has_more: bool,
        first: Option<(i64, i64)>,
    ) {
        self.mix_has_more = has_more;
        self.mix_retry = None;
        self.mix_active = true;
        self.mix_seed = seed;
        self.mix_track_seeds.clear();
        if let Some(MixSeed::Track(key)) = seed {
            self.mix_track_seeds.insert(key);
        }
        self.mix_advance = false;
        let origin = mix_origin(seed);
        let named = |place: &queue_app::Place| place.origin == origin;
        if !self.mix_place.as_ref().is_some_and(named)
            && let Some(MixSeed::Track(key)) = seed
            && let Some(track) = self.known_track(key)
        {
            // The mix that follows the queue, made ready ahead.
            self.name_track_mix(key, &track);
        }
        if let Some(place) = self.mix_place.take_if(|place| place.origin == origin) {
            self.queue_place = Some(place);
        }
        match first.filter(|key| tracks.iter().any(|track| track.key() == *key)) {
            Some(key) => {
                self.unavailable_playback.clear();
                self.replace_play_queue_from(Some(tracks), origin);
                self.play_order.select_source(key);
                self.play_track(ctx, key);
            }
            None => self.start_queue_from(ctx, tracks, origin),
        }
    }

    /// A track mix whose source has nothing new left goes on from the newest
    /// track in the queue that has not been a source yet, as a radio does.
    /// A Next pressed meanwhile plays once the new tracks arrive.
    fn reseed_track_mix(&mut self, ctx: &egui::Context) -> bool {
        const MAX_SOURCES: usize = 32;
        if !matches!(self.mix_seed, Some(MixSeed::Track(_)))
            || self.mix_track_seeds.len() >= MAX_SOURCES
        {
            return false;
        }
        let Some(next) = self.play_queue.as_ref().and_then(|queue| {
            queue
                .iter()
                .rev()
                .filter(|track| track.unavailable != Some(true))
                .map(Track::key)
                .find(|key| key.0 != 0 && key.1 > 0 && !self.mix_track_seeds.contains(key))
        }) else {
            return false;
        };
        crate::diagnostics::event("mix", "continuation track_mix=true reseed");
        self.mix_track_seeds.insert(next);
        self.mix_seed = Some(MixSeed::Track(next));
        self.load_mix(ctx, false);
        true
    }
}

/// The queue origin of a mix.
pub(super) fn mix_origin(seed: Option<MixSeed>) -> String {
    match seed {
        None => "mix".into(),
        Some(MixSeed::Track(key)) => format!("track-mix:{}_{}", key.0, key.1),
        Some(MixSeed::Playlist(key)) => format!("playlist-mix:{}_{}", key.0, key.1),
        Some(MixSeed::Catalog(session)) => format!("catalog-mix:{session}"),
    }
}

/// These (category, option) pairs with VK's names, without those it does
/// not offer.
fn named_choices<'a>(
    settings: &crate::vk::api::MixSettings,
    pairs: impl Iterator<Item = (&'a str, &'a str)>,
) -> Vec<crate::vk::api::MixChoice> {
    pairs
        .filter_map(|(category, option)| {
            let known = settings
                .categories
                .iter()
                .find(|known| known.id == category)?
                .options
                .iter()
                .find(|known| known.id == option)?;
            Some(crate::vk::api::MixChoice {
                category: category.into(),
                option: option.into(),
                title: known.title.clone(),
            })
        })
        .collect()
}

fn mix_icon_urls(settings: &crate::vk::api::MixSettings) -> Vec<String> {
    settings
        .categories
        .iter()
        .filter(|category| category.pictured)
        .flat_map(|category| category.options.iter())
        .filter_map(|option| option.icon_url.clone())
        .collect()
}
