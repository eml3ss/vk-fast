//! `MusicPage::ArtistDiscography`: an artist's whole discography, opened by
//! "Open list" beside the artist page's latest releases. Every release is
//! laid out like its album page: the same header, then its tracks as
//! ordinary rows. The releases come
//! with the artist's page; their tracks load in the background as they come
//! near the view, through the same request as a release's own page.
#[cfg(test)]
mod tests;

use super::*;
use crate::ui::discography_ui::{self, Filter};
use crate::ui::spinner::Spinner;
use crate::vk::api::AlbumPage;
use crate::vk::artist_releases::Release;

type Key = (i64, i64);

/// Releases one background request loads, one after another.
const BATCH: usize = 6;
/// Space above each release.
const RELEASE_GAP: f32 = 24.0;
/// Space between a release's header and its column header, as on its page.
const HEADER_GAP: f32 = 20.0;
/// The column header above a release's tracks, with its space below.
const COLUMNS: f32 = 34.0;
/// A track row and the space after it.
const ROW: f32 = 58.0;
/// A release whose tracks are not here yet holds one row: a spinner or the
/// error with its retry.
const WAITING: f32 = 54.0;

#[derive(Default)]
pub(super) struct State {
    /// The artist page (`MusicPage::data_key`) whose releases are kept.
    artist: Option<String>,
    owner: i64,
    /// The releases' own pages: their tracks and artists. Shared, so a frame
    /// draws them without copying their tracks.
    pages: HashMap<Key, Arc<AlbumPage>>,
    failed: HashSet<Key>,
    request: Option<Request>,
    filter: Filter,
    /// Release date order: oldest first instead of newest first.
    oldest_first: bool,
    /// Each release's place in the list last frame: top and height.
    blocks: HashMap<Key, (f32, f32)>,
    /// How tall a release's header was last frame (it depends on the width).
    header: f32,
    /// The list's scroll offset last frame.
    offset: f32,
    /// How far releases above the view grew since: the view moves with them,
    /// so what is on screen stays put while tracks arrive.
    shift: f32,
}

struct Request {
    owner: i64,
    artist: String,
    canceled: Arc<AtomicBool>,
    receiver: Receiver<(Key, Result<AlbumPage, ApiError>)>,
}

cancel_on_drop!(Request);

impl State {
    /// Loading stops when the page is left; the tracks of the same artist stay
    /// for Back and Forward.
    pub(super) fn leave(&mut self, next: &MusicPage, settings: bool) {
        let staying = !settings
            && matches!(next, MusicPage::ArtistDiscography(_))
            && next.data_key() == self.artist;
        if !staying {
            self.request = None;
        }
    }

    fn tracks(&self, key: Key) -> Option<&[Track]> {
        self.pages.get(&key).map(|page| page.tracks.as_slice())
    }

    fn open(&mut self, artist: Option<String>, owner: i64) {
        if self.artist == artist && self.owner == owner {
            return;
        }
        *self = Self {
            artist,
            owner,
            filter: self.filter,
            oldest_first: self.oldest_first,
            ..Self::default()
        };
    }
}

/// The height of one release in the list: the gap above it, its header, the
/// column header and its rows (or one waiting row).
fn block_height(header: f32, rows: Option<usize>) -> f32 {
    let body = match rows {
        Some(0) | None => WAITING,
        Some(rows) => rows as f32 * ROW - 4.0,
    };
    RELEASE_GAP + header + HEADER_GAP + COLUMNS + body
}

/// A row in place of a release's tracks (loading, failed, empty): as tall as
/// a track row, its contents centred in it and inset like the headings.
fn note_row(ui: &mut egui::Ui, contents: impl FnOnce(&mut egui::Ui)) {
    ui.allocate_ui_with_layout(
        egui::vec2(ui.available_width(), WAITING),
        Layout::left_to_right(Align::Center),
        |ui| {
            ui.set_min_height(WAITING);
            ui.add_space(8.0);
            contents(ui);
        },
    );
}

enum Intent {
    Header(Release, detail_ui::Action),
    Track(TrackAction),
    Retry(Key),
}

impl MusicApp {
    pub(super) fn discography_content(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        let language = self.language;
        let page = self.page.clone();
        let MusicPage::ArtistDiscography(artist) = &page else {
            return;
        };
        let key = page.data_key();
        let owner = self
            .session
            .as_ref()
            .map_or(0, |session| session.profile.id);
        self.discography.open(key.clone(), owner);
        let data = key.as_ref().and_then(|key| self.details.get(key)).cloned();
        let artist_page = match data.as_deref() {
            Some(DetailPage::Artist(page)) => Some(page),
            _ => None,
        };
        let name = artist_page.map_or(artist.name.as_str(), |page| page.artist.name.as_str());
        let heading = format!("{} · {name}", language.text("Дискография", "Discography"));
        // The heading of the artist's other lists ("Popular · …").
        ui.horizontal(|ui| {
            if !self.back_history.is_empty()
                && icons::compact_button(
                    ui,
                    Icon::ArrowLeft,
                    language.text("Назад", "Back"),
                    true,
                    false,
                )
                .clicked()
            {
                self.go_back(&ctx);
            }
            ui.allocate_ui_with_layout(
                egui::vec2(ui.available_width(), 36.0),
                Layout::left_to_right(Align::Center),
                |ui| {
                    theme::inset_heading(ui, |ui| {
                        ui.add(
                            egui::Label::new(
                                RichText::new(&heading).size(26.0).family(theme::semibold()),
                            )
                            .truncate()
                            .selectable(false),
                        )
                    })
                    .on_hover_text(&heading);
                },
            );
        });
        if self.page != page || self.settings_open {
            return;
        }
        ui.add_space(12.0);
        let mut filter = self.discography.filter;
        let mut oldest_first = self.discography.oldest_first;
        if discography_ui::tabs(ui, language, &mut filter, &mut oldest_first) {
            self.discography.filter = filter;
            self.discography.oldest_first = oldest_first;
            // The list starts over from its top with other releases.
            self.discography.blocks.clear();
            self.discography.shift = 0.0;
            ctx.request_discard("discography tab changed");
        }
        ui.add_space(8.0);
        if let Some(error) = &self.detail_error {
            theme::inset_heading(ui, |ui| {
                ui.colored_label(theme::error(), error.localized(language))
            });
        }
        let known = artist_page.as_ref();
        let ready =
            known.is_some_and(|page| !page.releases_pending || !page.discography.is_empty());
        let shown = crate::ui::appear::share(ui, ("discography", key.as_deref()), ready);
        let Some(artist_page) = artist_page else {
            if self.detail_error.is_none() {
                theme::inset_heading(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(language.text("Загружаем…", "Loading…"));
                        ui.add(Spinner::new());
                    })
                });
            }
            return;
        };
        let releases = discography_ui::arrange(&artist_page.discography, filter, oldest_first);
        if releases.is_empty() {
            theme::inset_heading(ui, |ui| {
                if artist_page.releases_pending {
                    ui.horizontal(|ui| {
                        ui.label(language.text("Загружаем…", "Loading…"));
                        ui.add(Spinner::new());
                    });
                } else {
                    ui.label(
                        RichText::new(match filter {
                            Filter::All => language.text("Релизов пока нет", "No releases yet"),
                            Filter::Albums => language.text("Альбомов пока нет", "No albums yet"),
                            Filter::Singles => {
                                language.text("Синглов и EP пока нет", "No singles or EPs yet")
                            }
                        })
                        .color(theme::muted()),
                    );
                }
            });
            return;
        }
        ui.multiply_opacity(shown);
        let active = self.shows_pause();
        let playback = self.cover_playback();
        let connected = !self.demo && self.search_ready();
        let mut area = egui::ScrollArea::vertical()
            .id_salt(("artist-discography", key.as_deref()))
            .auto_shrink([false, false]);
        if self.discography.shift != 0.0 {
            area = area.vertical_scroll_offset(
                (self.discography.offset + self.discography.shift).max(0.0),
            );
            self.discography.shift = 0.0;
        }
        let mut intent = None;
        let mut wanted = Vec::new();
        let mut blocks = HashMap::with_capacity(releases.len());
        theme::fade_next_scroll_bar();
        let output = theme::scroll_area(ui, area, |ui| {
            let top = ui.cursor().top();
            let width = ui.available_width();
            let header_height = detail_ui::collection_header_height(ui.ctx(), width, true);
            // The list's own spacing, for the header's lines: the release
            // block steps exactly, without any.
            let spacing = ui.spacing().item_spacing.y;
            self.discography.header = header_height;
            let near = ui
                .clip_rect()
                .expand2(egui::vec2(0.0, ui.clip_rect().height() * 1.5));
            for &release in &releases {
                let album = &release.album;
                let release_key = (album.owner_id, album.id);
                // Every release needs its height; only a visible one its page.
                let rows = self.discography.tracks(release_key).map(<[Track]>::len);
                let height = block_height(header_height, rows);
                let (rect, _) = ui.allocate_exact_size(egui::vec2(width, height), Sense::hover());
                blocks.insert(release_key, (rect.top() - top, height));
                let failed = self.discography.failed.contains(&release_key);
                if rows.is_none() && !failed && near.intersects(rect) {
                    wanted.push(album.clone());
                }
                if !ui.is_rect_visible(rect) {
                    continue;
                }
                let loaded = self.discography.pages.get(&release_key).cloned();
                let tracks = loaded.as_deref().map(|page| page.tracks.as_slice());
                let mut block = ui.new_child(
                    egui::UiBuilder::new()
                        .id_salt(("discography-release", release_key))
                        .max_rect(rect)
                        .layout(Layout::top_down(Align::Min)),
                );
                block.set_clip_rect(ui.clip_rect().intersect(rect));
                // Exact steps, so the release fills the height kept for it.
                block.spacing_mut().item_spacing.y = 0.0;
                block.add_space(RELEASE_GAP);
                // The album page's header, its kicker naming the kind.
                let fallback = [artist_page.artist.clone()];
                let artists = loaded
                    .as_deref()
                    .map(|page| page.artists.as_slice())
                    .filter(|artists| !artists.is_empty())
                    .unwrap_or(&fallback);
                let subtitle = release
                    .year
                    .map_or_else(String::new, |year| year.to_string());
                let kicker = discography_ui::kicker(release.kind, language);
                let follow = self.playlist_follow_view(album);
                let more = self.more_view(tracks.unwrap_or_default(), false);
                let covers = &mut self.covers;
                let header = block.scope(|ui| {
                    ui.spacing_mut().item_spacing.y = spacing;
                    detail_ui::release_header(
                        ui,
                        covers,
                        detail_ui::AlbumView {
                            cover_key: None,
                            language,
                            title: if album.title.is_empty() {
                                release.kind.label(language)
                            } else {
                                &album.title
                            },
                            artists,
                            creator: None,
                            image_url: album.cover_url.as_deref(),
                            subtitle: &subtitle,
                            track_count: rows.unwrap_or(0),
                            loading: tracks.is_none() && !failed,
                            playing: playback.state(release_key)
                                == crate::ui::cover_play::PlayState::Playing,
                            can_edit_playlist: false,
                            follow,
                            mix: connected && album.owner_id != 0 && album.id > 0,
                            more,
                        },
                        &kicker,
                    )
                });
                if let Some(action) = header.inner {
                    intent = Some(Intent::Header(release.clone(), action));
                }
                block.add_space(HEADER_GAP);
                let index_width = track_index_width(&block, rows.unwrap_or(1));
                let buttons = self.list_buttons(block.available_width());
                let controls = download_app::controls_width(buttons);
                track_sort::plain_header(&mut block, language, index_width, controls);
                block.spacing_mut().item_spacing.y = 4.0;
                crate::ui::appear::contents(&mut block, release_key, tracks.is_some());
                match tracks {
                    Some([]) => {
                        note_row(&mut block, |ui| {
                            ui.label(
                                RichText::new(language.text(
                                    "В этом релизе пока нет треков.",
                                    "This release has no songs yet.",
                                ))
                                .color(theme::muted()),
                            );
                        });
                    }
                    Some(tracks) => {
                        self.row_number_count = tracks.len();
                        for (index, track) in tracks.iter().enumerate() {
                            let row = egui::Rect::from_min_size(
                                block.cursor().min,
                                egui::vec2(block.available_width(), 54.0),
                            );
                            if !block.is_rect_visible(row) {
                                block.allocate_exact_size(row.size(), Sense::hover());
                                continue;
                            }
                            let row_id = block.make_persistent_id(("discography-row", index));
                            let action = block
                                .scope_builder(egui::UiBuilder::new().id(row_id), |ui| {
                                    self.track_row(
                                        ui,
                                        track,
                                        index,
                                        active,
                                        track_sort::Extra::default(),
                                    )
                                })
                                .inner;
                            if let Some(action) = action {
                                intent = Some(Intent::Track(action));
                            }
                        }
                        self.row_number_count = 0;
                    }
                    None if self.discography.failed.contains(&release_key) => {
                        note_row(&mut block, |ui| {
                            ui.label(
                                RichText::new(language.text(
                                    "Не удалось загрузить треки.",
                                    "Could not load the songs.",
                                ))
                                .color(theme::muted()),
                            );
                            if ui
                                .add(
                                    egui::Button::new(language.text("Повторить", "Retry"))
                                        .frame(false),
                                )
                                .clicked()
                            {
                                intent = Some(Intent::Retry(release_key));
                            }
                        });
                    }
                    None => {
                        note_row(&mut block, |ui| {
                            ui.label(language.text("Загружаем…", "Loading…"));
                            ui.add(Spinner::new());
                        });
                    }
                }
            }
            // The page ends with the space that separates its releases.
            ui.add_space(RELEASE_GAP);
        });
        self.discography.offset = output.state.offset.y;
        self.discography.blocks = blocks;
        match intent {
            Some(Intent::Header(release, action)) => {
                // The release's own artists name it in the sidebar.
                let byline = release
                    .artists
                    .clone()
                    .unwrap_or_else(|| artist_page.artist.name.clone());
                self.release_header_action(&ctx, release.album, action, byline)
            }
            Some(Intent::Track(TrackAction::Play(key))) => self.play_release_track(&ctx, key),
            Some(Intent::Track(action)) => self.handle_track_action(&ctx, action),
            Some(Intent::Retry(key)) => {
                self.discography.failed.remove(&key);
                ctx.request_repaint();
            }
            None => {}
        }
        if self.page == page {
            self.load_release_tracks(&ctx, wanted);
        }
    }

    fn release_header_action(
        &mut self,
        ctx: &egui::Context,
        album: AlbumRef,
        action: detail_ui::Action,
        byline: String,
    ) {
        let key = (album.owner_id, album.id);
        match action {
            detail_ui::Action::Play => self.play_release(ctx, album),
            detail_ui::Action::Shuffle => {
                let Some(tracks) = self
                    .discography
                    .tracks(key)
                    .filter(|tracks| !tracks.is_empty())
                    .map(<[Track]>::to_vec)
                else {
                    return;
                };
                self.cancel_delayed_advance();
                self.leave_mix();
                let keys: Vec<_> = tracks.iter().map(Track::key).collect();
                self.play_order.set_shuffle(true, &keys, None);
                self.save_playback_modes();
                let origin = self.name_release_queue(&album);
                self.start_queue_from(ctx, tracks, origin);
            }
            detail_ui::Action::ToggleLibraryLike => {
                self.toggle_collection_follow(
                    ctx,
                    album,
                    crate::vk::api::CollectionKind::Album,
                    byline,
                );
            }
            detail_ui::Action::CollectionMix => {
                if self.search_ready() && !self.demo && album.owner_id != 0 && album.id > 0 {
                    self.mix_request = None;
                    self.track_menu_error = None;
                    let seed = MixSeed::Playlist(key);
                    self.name_mix(seed, &MusicPage::Album(album));
                    self.load_mix_from(ctx, true, Some(seed));
                }
            }
            detail_ui::Action::PlayNext
            | detail_ui::Action::Download
            | detail_ui::Action::StopDownload => {
                let Some(tracks) = self.discography.tracks(key).map(<[Track]>::to_vec) else {
                    return;
                };
                match action {
                    detail_ui::Action::PlayNext => self.play_list_next(ctx, &tracks),
                    detail_ui::Action::Download => self.download_list(ctx, &tracks),
                    _ => self.stop_download_list(&tracks),
                }
            }
            detail_ui::Action::CopyName(name) => self.copy_name(ctx, name),
            detail_ui::Action::CopyLink => {
                if let Some(link) = playlist_actions::collection_link(&album, true) {
                    ctx.copy_text(link);
                    self.link_copied_notice();
                }
            }
            detail_ui::Action::OpenArtist(artist) => {
                self.navigate_music(ctx, MusicPage::Artist(artist));
            }
            _ => {}
        }
    }

    /// A release's Play: pause or resume it when it is the current queue,
    /// otherwise start it as its own queue, as its page would.
    fn play_release(&mut self, ctx: &egui::Context, album: AlbumRef) {
        let key = (album.owner_id, album.id);
        let loaded = self
            .discography
            .tracks(key)
            .filter(|tracks| !tracks.is_empty())
            .map(<[Track]>::to_vec);
        match loaded {
            Some(tracks) if self.cover_playback().active != Some(key) => {
                self.cancel_delayed_advance();
                self.leave_mix();
                let origin = self.name_release_queue(&album);
                self.start_queue_from(ctx, tracks, origin);
            }
            // Toggles the current release, or loads and starts it.
            _ => self.play_cover(ctx, album.clone(), MusicPage::Album(album)),
        }
    }

    /// A track row's click: the track plays with its release as the queue.
    fn play_release_track(&mut self, ctx: &egui::Context, key: Key) {
        let Some((album, tracks)) = self.release_of(key) else {
            return;
        };
        if self.demo {
            self.selected = Some(key);
        } else if self
            .playing
            .as_ref()
            .is_some_and(|track| track.key() == key)
        {
            self.toggle_playback(ctx);
        } else {
            self.unavailable_playback.clear();
            self.leave_mix();
            let origin = self.name_release_queue(&album);
            self.replace_play_queue_from(Some(tracks), origin);
            self.play_order.select_source(key);
            self.play_track(ctx, key);
        }
    }

    /// The origin of the queue `album` is about to start, naming it.
    fn name_release_queue(&mut self, album: &AlbumRef) -> String {
        let origin = release_origin(album);
        self.name_queue(&origin, &MusicPage::Album(album.clone()));
        origin
    }

    fn release_of(&self, key: Key) -> Option<(AlbumRef, Vec<Track>)> {
        let artist = self.page.data_key()?;
        let DetailPage::Artist(page) = self.details.get(&artist)?.as_ref() else {
            return None;
        };
        page.discography.iter().find_map(|release| {
            let album = &release.album;
            let tracks = self.discography.tracks((album.owner_id, album.id))?;
            tracks
                .iter()
                .any(|track| track.key() == key)
                .then(|| (album.clone(), tracks.to_vec()))
        })
    }

    /// Start loading the tracks of the releases near the view, in their order.
    /// A release already open in this session is taken from its page.
    fn load_release_tracks(&mut self, ctx: &egui::Context, wanted: Vec<AlbumRef>) {
        let mut missing = Vec::new();
        for album in wanted {
            let key = (album.owner_id, album.id);
            let known = MusicPage::Album(album.clone())
                .detail_key()
                .and_then(|detail| self.details.get(&detail))
                .and_then(|page| match page.as_ref() {
                    DetailPage::Album(page) if !page.unfinished => Some(Arc::new(page.clone())),
                    _ => None,
                });
            match known {
                Some(known) => {
                    self.discography.pages.insert(key, known);
                    ctx.request_repaint();
                }
                None => missing.push(album),
            }
        }
        if missing.is_empty() || self.discography.request.is_some() || self.demo {
            return;
        }
        let Some(artist) = self.discography.artist.clone() else {
            return;
        };
        let Some(session) = &self.session else { return };
        let Some(client) = session.music.clone() else {
            return;
        };
        let owner = session.profile.id;
        missing.truncate(BATCH);
        let canceled = Arc::new(AtomicBool::new(false));
        let worker_cancel = canceled.clone();
        let (sender, receiver) = mpsc::sync_channel(BATCH);
        let repaint = self.repaint_target.with_context(ctx);
        self.workers.retain(|worker| !worker.is_finished());
        match thread::Builder::new()
            .name("vk-discography".into())
            .spawn(move || {
                for album in missing {
                    if worker_cancel.load(Ordering::Acquire) {
                        break;
                    }
                    let result = client.album_page(owner, &album, &worker_cancel);
                    if sender.send(((album.owner_id, album.id), result)).is_err() {
                        break;
                    }
                    repaint.request_repaint();
                }
                repaint.request_repaint();
            }) {
            Ok(worker) => {
                self.workers.push(worker);
                self.discography.request = Some(Request {
                    owner,
                    artist,
                    canceled,
                    receiver,
                });
            }
            Err(_) => self.detail_error = Some(ApiError::Network),
        }
    }

    pub(super) fn poll_discography(&mut self, ctx: &egui::Context) {
        loop {
            let Some(request) = &self.discography.request else {
                return;
            };
            let (key, result) = match request.receiver.try_recv() {
                Ok(reply) => reply,
                Err(TryRecvError::Empty) => return,
                Err(TryRecvError::Disconnected) => {
                    // The batch is done: the next frame asks for what the
                    // view still needs.
                    self.discography.request = None;
                    ctx.request_repaint();
                    return;
                }
            };
            let current = !request.canceled.load(Ordering::Acquire)
                && self.discography.artist.as_deref() == Some(request.artist.as_str())
                && self.discography.owner == request.owner
                && self
                    .session
                    .as_ref()
                    .is_some_and(|session| session.profile.id == request.owner);
            if !current {
                self.discography.request = None;
                return;
            }
            match result {
                Ok(page) => self.release_page_arrived(key, page),
                Err(error @ ApiError::WrongAccount) => {
                    self.reset();
                    self.auth_error = Some(UiError::Music(error));
                    return;
                }
                Err(ApiError::Canceled) => {}
                Err(_) => {
                    self.discography.failed.insert(key);
                }
            }
            ctx.request_repaint();
        }
    }

    fn release_page_arrived(&mut self, key: Key, page: AlbumPage) {
        let state = &mut self.discography;
        // A release wholly above the view grows: the view follows it, so the
        // rows on screen do not jump.
        if let Some(&(top, height)) = state.blocks.get(&key)
            && top + height <= state.offset
        {
            state.shift += block_height(state.header, Some(page.tracks.len())) - height;
        }
        state.failed.remove(&key);
        state.pages.insert(key, Arc::new(page));
    }
}

#[cfg(feature = "screenshot")]
impl MusicApp {
    /// Screenshot builds only (`--discography`): a made-up artist's
    /// discography from the demo tracks, opened from the artist's page.
    pub(super) fn discography_demo(&mut self, ctx: &egui::Context) {
        let artist = ArtistRef {
            id: "demo-artist".into(),
            name: "Demo".into(),
        };
        let mut tracks = crate::model::demo_tracks().into_iter();
        let mut releases = Vec::new();
        for (id, (title, kind, year, count)) in [
            (
                "Тихий берег",
                crate::vk::artist_releases::Kind::Single,
                2026,
                1,
            ),
            (
                "После полуночи",
                crate::vk::artist_releases::Kind::Ep,
                2025,
                3,
            ),
            (
                "Радиоволны",
                crate::vk::artist_releases::Kind::Album,
                2023,
                8,
            ),
        ]
        .into_iter()
        .enumerate()
        {
            let album = AlbumRef {
                id: id as i64 + 1,
                owner_id: -1,
                title: title.into(),
                access_key: None,
                cover_url: None,
            };
            let rows: Vec<Track> = tracks.by_ref().take(count).collect();
            self.details.insert(
                MusicPage::Album(album.clone())
                    .detail_key()
                    .unwrap_or_default(),
                Arc::new(DetailPage::Album(crate::vk::api::AlbumPage {
                    unfinished: false,
                    kind: Default::default(),
                    album: album.clone(),
                    artists: vec![artist.clone()],
                    year: Some(year),
                    description: None,
                    creator: None,
                    total_tracks: Some(rows.len()),
                    tracks: rows,
                    stats: Default::default(),
                })),
            );
            releases.push(Release {
                album,
                kind,
                year: Some(year),
                artists: None,
            });
        }
        self.details.insert(
            MusicPage::Artist(artist.clone())
                .detail_key()
                .unwrap_or_default(),
            Arc::new(DetailPage::Artist(crate::vk::api::ArtistPage {
                artist: artist.clone(),
                image_url: None,
                tracks: Vec::new(),
                popular_source: Default::default(),
                latest_releases: releases.clone(),
                discography: releases,
                releases_error: None,
                releases_pending: false,
                related: Vec::new(),
                featuring: Vec::new(),
            })),
        );
        self.navigate_music(ctx, MusicPage::Artist(artist.clone()));
        self.navigate_music(ctx, MusicPage::ArtistDiscography(artist));
    }
}

/// The queue a release's tracks play as: the same as its own page's, so its
/// cover shows it playing everywhere.
fn release_origin(album: &AlbumRef) -> String {
    MusicPage::Album(album.clone())
        .detail_key()
        .unwrap_or_default()
}
