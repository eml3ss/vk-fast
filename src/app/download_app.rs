//! Downloading tracks into the chosen folder, the folder setting, and the
//! choice of buttons beside a track. The file comes from the audio cache
//! when it is stored whole, otherwise from VK (filling the cache), on a
//! worker; names never reach the log.
use super::{quality_app::Wanted, *};
use crate::{
    audio::{
        audio_cache::MediaStore,
        downloads,
        media_decoder::{Cancellation, PackedFlac},
        quality::{Format, Quality},
    },
    ui::track_buttons::{Button, Set},
    vk::api::AudioLink,
};

#[cfg(test)]
mod tests;
use std::{
    io::{Read, Seek, Write},
    path::PathBuf,
};

pub(super) struct DownloadJob {
    key: (i64, i64),
    receiver: mpsc::Receiver<Result<PathBuf, ()>>,
    stop: Cancellation,
}

type Key = (i64, i64);

/// A whole list being downloaded, one track after another on one worker, so
/// it goes on while the window is hidden.
pub(super) struct DownloadList {
    /// The tracks still to come.
    left: HashSet<Key>,
    total: usize,
    saved: usize,
    stop: Cancellation,
    receiver: mpsc::Receiver<(Key, bool)>,
    /// Its progress as last shown.
    notice: String,
}

/// All a worker needs to save one track.
struct DownloadTask {
    key: Key,
    owner: i64,
    music: Option<ApiClient>,
    cache: Option<AudioCache>,
    /// The track's file in the cache, whatever its format.
    cache_key: CacheKey,
    quality: Quality,
    own_url: Option<String>,
    dir: PathBuf,
    artist: String,
    title: String,
    album: Option<String>,
    album_ref: Option<AlbumRef>,
    cover_urls: Vec<String>,
    disk: Arc<crate::covers::cover_cache::DiskCache>,
}

impl MusicApp {
    /// The folder downloads go to: the chosen one or the system's.
    pub(super) fn download_dir(&self) -> PathBuf {
        if self.download_dir.is_empty() {
            crate::audio::downloads::default_dir()
        } else {
            PathBuf::from(&self.download_dir)
        }
    }

    pub(super) fn downloading(&self, key: Key) -> bool {
        self.downloads.iter().any(|job| job.key == key)
            || self
                .download_lists
                .iter()
                .any(|list| list.left.contains(&key))
    }

    /// What the worker needs for `track`; none when it cannot be downloaded
    /// or already is.
    fn download_task(&self, track: &Track) -> Option<DownloadTask> {
        let key = track.key();
        if self.demo
            || self.downloading(key)
            || track.unavailable == Some(true)
            || crate::audio::local_music::is_local(track)
        {
            return None;
        }
        let session = self.session.as_ref()?;
        Some(DownloadTask {
            key,
            owner: session.profile.id,
            music: session.music.clone(),
            cache: self.audio_cache.clone(),
            cache_key: self.cache_key(track)?,
            quality: self.quality.saved(),
            own_url: track.url.clone().filter(|url| url.starts_with("https://")),
            dir: self.download_dir(),
            artist: track.artist.clone(),
            title: track.display_title().into_owned(),
            album: self
                .album_titles
                .named(track)
                .map(|album| album.title)
                .filter(|title| !title.trim().is_empty()),
            // The album's own cover first (asked of VK at its largest), then
            // the album's and the track's copies from the list.
            album_ref: track.album.clone().filter(|album| album.id > 0),
            cover_urls: track
                .album
                .as_ref()
                .and_then(|album| album.cover_url.clone())
                .into_iter()
                .chain(crate::covers::cover_lookup::cover(track).map(std::borrow::Cow::into_owned))
                .collect(),
            disk: self.covers.disk(),
        })
    }

    pub(super) fn download_track(&mut self, ctx: &egui::Context, track: &Track) {
        let Some(task) = self.download_task(track) else {
            return;
        };
        let key = task.key;
        let (sender, receiver) = mpsc::sync_channel(1);
        let repaint = self.repaint_target.with_context(ctx);
        let stop = Cancellation::default();
        let stopped = stop.clone();
        crate::diagnostics::event("download", "started");
        let started = thread::Builder::new()
            .name("vk-download".into())
            .spawn(move || {
                let _ = sender.send(task.save(&stopped));
                repaint.request_repaint();
            });
        match started {
            Ok(worker) => {
                self.workers.push(worker);
                self.downloads.push(DownloadJob {
                    key,
                    receiver,
                    stop,
                });
                self.track_menu_notice = Some((
                    self.downloading_notice().into(),
                    Instant::now() + Duration::from_secs(3),
                ));
            }
            Err(_) => self.download_failed(),
        }
    }

    /// Downloads a page's whole list, in its order.
    pub(super) fn download_list(&mut self, ctx: &egui::Context, tracks: &[Track]) {
        let mut left = HashSet::new();
        let tasks: Vec<_> = tracks
            .iter()
            .filter_map(|track| self.download_task(track))
            .filter(|task| left.insert(task.key))
            .collect();
        if tasks.is_empty() {
            return;
        }
        let total = tasks.len();
        let stop = Cancellation::default();
        let worker_stop = stop.clone();
        let (sender, receiver) = mpsc::channel();
        let repaint = self.repaint_target.with_context(ctx);
        crate::diagnostics::event("download", "list started");
        let started = thread::Builder::new()
            .name("vk-download".into())
            .spawn(move || {
                for task in tasks {
                    if worker_stop.is_canceled() {
                        break;
                    }
                    let key = task.key;
                    let saved = task.save(&worker_stop).is_ok();
                    if sender.send((key, saved)).is_err() {
                        break;
                    }
                    repaint.request_repaint();
                }
                drop(sender);
                repaint.request_repaint();
            });
        let Ok(worker) = started else {
            self.download_failed();
            return;
        };
        self.workers.push(worker);
        let notice = list_notice(self.language, 0, total);
        self.track_menu_notice = Some((notice.clone(), Instant::now() + Duration::from_secs(3)));
        self.download_lists.push(DownloadList {
            left,
            total,
            saved: 0,
            stop,
            receiver,
            notice,
        });
    }

    /// Stops the downloads of a page's list; the files already saved stay.
    pub(super) fn stop_download_list(&mut self, tracks: &[Track]) {
        for list in &self.download_lists {
            if tracks.iter().any(|track| list.left.contains(&track.key())) {
                list.stop.cancel();
            }
        }
    }

    /// The application is closing: it waits for no file, and no list goes on
    /// to its next track.
    pub(super) fn stop_all_downloads(&self) {
        for job in &self.downloads {
            job.stop.cancel();
        }
        for list in &self.download_lists {
            list.stop.cancel();
        }
    }

    /// What a header's menu can do with its page's `tracks`; nothing while
    /// they are still `loading`.
    pub(super) fn more_view(
        &self,
        tracks: &[Track],
        loading: bool,
    ) -> crate::ui::detail_ui::MoreView {
        let local = crate::audio::local_music::is_local;
        let ready = !self.demo && !loading;
        crate::ui::detail_ui::MoreView {
            play_next: ready
                && tracks.iter().any(|track| {
                    (self.session.is_some() || local(track)) && !self.unplayable(track)
                }),
            download: ready
                && self.session.is_some()
                && tracks
                    .iter()
                    .any(|track| track.unavailable != Some(true) && !local(track)),
            downloading: self.download_lists.iter().any(|list| {
                !list.stop.is_canceled()
                    && tracks.iter().any(|track| list.left.contains(&track.key()))
            }),
            blocked: None,
        }
    }

    fn poll_download_lists(&mut self) {
        let language = self.language;
        let mut lists = std::mem::take(&mut self.download_lists);
        lists.retain_mut(|list| {
            let mut changed = false;
            let finished = loop {
                match list.receiver.try_recv() {
                    Ok((key, saved)) => {
                        changed = true;
                        list.left.remove(&key);
                        list.saved += usize::from(saved);
                    }
                    Err(TryRecvError::Empty) => break false,
                    Err(TryRecvError::Disconnected) => break true,
                }
            };
            let soon = Instant::now() + Duration::from_millis(1500);
            // A newer notice is left alone until it goes.
            let (own, fading) = match &self.track_menu_notice {
                Some((message, until)) => (*message == list.notice, *until < soon),
                None => (true, true),
            };
            if finished {
                crate::diagnostics::event("download", "list finished");
                let saved = format!("{} / {}", list.saved, list.total);
                let notice = if list.stop.is_canceled() {
                    language.text("Скачивание остановлено:", "Download stopped:")
                } else {
                    language.text("Скачано треков:", "Tracks downloaded:")
                };
                self.track_menu_notice = Some((
                    format!("{notice} {saved}"),
                    Instant::now() + Duration::from_secs(4),
                ));
            } else if own && (changed || fading) && !list.stop.is_canceled() {
                list.notice = list_notice(language, list.total - list.left.len(), list.total);
                self.track_menu_notice =
                    Some((list.notice.clone(), Instant::now() + Duration::from_secs(3)));
            }
            !finished
        });
        self.download_lists = lists;
    }

    fn downloading_notice(&self) -> &'static str {
        self.language
            .text("Скачиваем трек…", "Downloading the track…")
    }

    fn download_failed(&mut self) {
        crate::diagnostics::event("download", "failed");
        self.track_menu_notice = Some((
            self.language
                .text("Не удалось скачать трек", "Could not download the track")
                .into(),
            Instant::now() + Duration::from_secs(4),
        ));
    }

    pub(super) fn poll_downloads(&mut self) {
        self.poll_download_lists();
        let mut finished = Vec::new();
        self.downloads.retain(|job| match job.receiver.try_recv() {
            Ok(result) => {
                finished.push(result);
                false
            }
            Err(TryRecvError::Empty) => true,
            Err(TryRecvError::Disconnected) => {
                finished.push(Err(()));
                false
            }
        });
        // «Downloading» stays while a download runs, instead of going after
        // its 3 s: it is pushed on before it would start to fade. A newer
        // notice is left alone.
        if !self.downloads.is_empty() {
            let notice = self.downloading_notice();
            if let Some((message, until)) = &mut self.track_menu_notice
                && message == notice
                && until.saturating_duration_since(Instant::now()) < Duration::from_millis(1500)
            {
                *until = Instant::now() + Duration::from_secs(3);
            }
        }
        for result in finished {
            match result {
                Ok(path) => {
                    crate::diagnostics::event("download", "saved");
                    let name = path
                        .file_name()
                        .map(|name| name.to_string_lossy().into_owned())
                        .unwrap_or_default();
                    self.track_menu_notice = Some((
                        format!("{} {name}", self.language.text("Сохранено:", "Saved:")),
                        Instant::now() + Duration::from_secs(4),
                    ));
                }
                Err(()) => self.download_failed(),
            }
        }
    }

    /// Opens the system's folder picker on a worker; the answer arrives in
    /// `poll_download_dir`.
    fn choose_download_dir(&mut self, ctx: &egui::Context) {
        if self.download_dir_pick.is_some() {
            return;
        }
        let start = self.download_dir();
        let title = self
            .language
            .text("Папка для скачанных треков", "Folder for downloaded tracks");
        let (sender, receiver) = mpsc::sync_channel(1);
        let repaint = self.repaint_target.with_context(ctx);
        if let Ok(worker) = thread::Builder::new()
            .name("vk-download-folder".into())
            .spawn(move || {
                let picked = rfd::FileDialog::new()
                    .set_title(title)
                    .set_directory(start)
                    .pick_folder();
                let _ = sender.send(picked);
                repaint.request_repaint();
            })
        {
            self.workers.push(worker);
            self.download_dir_pick = Some(receiver);
        }
    }

    pub(super) fn poll_download_dir(&mut self) {
        let Some(receiver) = &self.download_dir_pick else {
            return;
        };
        match receiver.try_recv() {
            Ok(picked) => {
                self.download_dir_pick = None;
                if let Some(path) = picked.filter(|path| path.is_absolute()) {
                    self.set_download_dir(path.to_string_lossy().into_owned());
                }
            }
            Err(TryRecvError::Disconnected) => self.download_dir_pick = None,
            Err(TryRecvError::Empty) => {}
        }
    }

    fn set_download_dir(&mut self, path: String) {
        self.download_dir = path;
        self.download_dir_save_failed =
            !cfg!(test) && preferences::save_download_dir(&self.download_dir).is_err();
    }

    pub(super) fn download_folder_settings(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let language = self.language;
        ui.label(RichText::new(language.text("Папка сохранения", "Download folder")).strong());
        ui.label(
            RichText::new(language.text(
                "Куда сохраняются скачанные треки.",
                "Where downloaded tracks are saved.",
            ))
            .small()
            .color(theme::muted()),
        );
        ui.add_space(4.0);
        let shown = self.download_dir();
        ui.add(
            egui::Label::new(RichText::new(shown.to_string_lossy()).monospace())
                .truncate()
                .selectable(false),
        )
        .on_hover_text(shown.to_string_lossy());
        ui.horizontal(|ui| {
            let busy = self.download_dir_pick.is_some();
            if ui
                .add_enabled(
                    !busy,
                    egui::Button::new(language.text("Изменить…", "Change…")),
                )
                .clicked()
            {
                self.choose_download_dir(ctx);
            }
            if ui
                .add_enabled(
                    !self.download_dir.is_empty(),
                    egui::Button::new(language.text("По умолчанию", "Default")),
                )
                .on_hover_text(language.text(
                    "Системная папка «Загрузки»",
                    "The system's Downloads folder",
                ))
                .clicked()
            {
                self.set_download_dir(String::new());
            }
        });
        if self.download_dir_save_failed {
            ui.colored_label(
                theme::error(),
                language.text("Не удалось сохранить папку.", "Could not save the folder."),
            );
        }
    }

    pub(super) fn track_buttons_settings(&mut self, ui: &mut egui::Ui) {
        let language = self.language;
        ui.label(RichText::new(language.text("Кнопки у трека", "Track buttons")).strong());
        ui.label(
            RichText::new(language.text(
                "Какие кнопки показывать справа от названия трека. Порядок меняется перетаскиванием.",
                "Which buttons to show beside a track's title. Drag to change the order.",
            ))
            .small()
            .color(theme::muted()),
        );
        ui.add_space(6.0);
        let (mut player, mut lists) = (self.track_buttons_player, self.track_buttons_lists);
        // Laid out by hand: each place is a fixed column, its heading and
        // its boxes centred on the same line.
        const PLACE: f32 = 100.0;
        const ROW: f32 = 32.0;
        let body = egui::TextStyle::Body.resolve(ui.style());
        let small = egui::TextStyle::Small.resolve(ui.style());
        let names = ui.fonts_mut(|fonts| {
            Button::ALL
                .iter()
                .map(|button| {
                    fonts
                        .layout_no_wrap(button.label(language).into(), body.clone(), Color32::WHITE)
                        .size()
                        .x
                })
                .fold(0.0, f32::max)
        });
        let names = (16.0 + 10.0 + names + 20.0).round();
        let places = [
            (
                language.text("В плеере", "In the player"),
                language.text("в плеере", "in the player"),
            ),
            (
                language.text("В списках", "In lists"),
                language.text("в списках", "in lists"),
            ),
        ];
        let (header, _) =
            ui.allocate_exact_size(egui::vec2(names + PLACE * 2.0, 18.0), egui::Sense::hover());
        for (index, (heading, _)) in places.iter().enumerate() {
            ui.painter().text(
                egui::pos2(
                    header.left() + names + PLACE * (index as f32 + 0.5),
                    header.center().y,
                ),
                egui::Align2::CENTER_CENTER,
                *heading,
                small.clone(),
                theme::muted(),
            );
        }
        let size = egui::vec2(names + PLACE * 2.0 + order_list::GRIP_ROOM, ROW);
        let order = self.track_button_order;
        let moved = order_list::show(ui, "track-buttons", &order, size, |ui, button| {
            let row = ui.max_rect();
            crate::ui::icons::paint(
                ui.painter(),
                egui::Rect::from_center_size(
                    row.left_center() + egui::vec2(8.0, 0.0),
                    egui::vec2(16.0, 16.0),
                ),
                button.icon(),
                theme::muted(),
            );
            ui.painter().text(
                row.left_center() + egui::vec2(26.0, 0.0),
                egui::Align2::LEFT_CENTER,
                button.label(language),
                body.clone(),
                ui.visuals().text_color(),
            );
            for (index, (_, place)) in places.iter().enumerate() {
                let set = if index == 0 { &mut player } else { &mut lists };
                let mut shown = set.has(button);
                let label = format!("{} {place}", button.label(language));
                let cell = egui::Rect::from_center_size(
                    egui::pos2(
                        row.left() + names + PLACE * (index as f32 + 0.5),
                        row.center().y,
                    ),
                    egui::vec2(22.0, 22.0),
                );
                let changed = ui
                    .scope_builder(egui::UiBuilder::new().max_rect(cell), |ui| {
                        theme::check(ui, &mut shown, &label).changed()
                    })
                    .inner;
                if changed {
                    *set = set.with(button, shown);
                }
            }
        });
        if let Some(moved) = moved {
            self.track_button_order = order_list::after(order, &order, moved);
            self.track_buttons_save_failed = !cfg!(test)
                && preferences::save_track_button_order(self.track_button_order).is_err();
        }
        if (player, lists) != (self.track_buttons_player, self.track_buttons_lists) {
            self.track_buttons_player = player;
            self.track_buttons_lists = lists;
            self.track_buttons_save_failed =
                !cfg!(test) && preferences::save_track_buttons(player, lists).is_err();
        }
        if self.track_buttons_save_failed {
            settings_app::setting_not_saved(ui, language);
        }
    }

    /// One of the small buttons beside a track, as the player and rows draw
    /// it, and what was chosen with it: by a click, or in the list some open.
    pub(super) fn track_button(
        &self,
        ui: &mut egui::Ui,
        track: &Track,
        button: Button,
    ) -> (egui::Response, Option<TrackAction>) {
        use track_menu::Action;
        let language = self.language;
        let available = track.unavailable != Some(true);
        let connected = !self.demo && self.vk_connected();
        let plain = |ui: &mut egui::Ui, enabled: bool, pending: bool| {
            let label = button.label(language);
            let response = icons::track_button(ui, button.icon(), label, enabled, false, pending);
            release_pointer_focus(&response);
            response
        };
        let menu = |action| TrackAction::Menu(track.clone(), action);
        let (response, action) = match button {
            Button::Like => {
                let response = self.like_button(ui, track);
                let action = response
                    .clicked()
                    .then(|| TrackAction::ToggleLike(track.clone()));
                return (response, action);
            }
            Button::Dislike => (self.dislike_button(ui, track), Action::ToggleDislike),
            Button::Mix => (plain(ui, connected, false), Action::TrackMix),
            Button::Download => (
                plain(
                    ui,
                    !self.demo && self.session.is_some() && available,
                    self.downloading(track.key()),
                ),
                Action::Download,
            ),
            Button::PlayNext | Button::AddToQueue => {
                let local = crate::audio::local_music::is_local(track);
                let enabled = !self.demo && (local || self.vk_connected()) && available;
                let action = if button == Button::PlayNext {
                    Action::PlayNext
                } else {
                    Action::AddToQueue
                };
                (plain(ui, enabled, false), action)
            }
            Button::AddToPlaylist => {
                // As in the menu: adding waits for My music and its turn.
                let enabled = !self.demo
                    && self.search_ready()
                    && self.playlist_add_request.is_none()
                    && self.like_request.is_none();
                let response = plain(ui, enabled, false);
                let action = button_list(&response, |ui| {
                    track_menu::playlist_choices(
                        ui,
                        language,
                        &self.editable_playlists,
                        self.playlist_request.is_some() || !self.playlists_requested,
                    )
                });
                return (response, action.map(menu));
            }
            Button::RemoveFromPlaylist => {
                let response = plain(ui, !self.demo && self.search_ready(), false);
                let action = response
                    .clicked()
                    .then(|| self.removable_playlist(track))
                    .flatten()
                    .map(|playlist| menu(Action::RemoveFromPlaylist(playlist)));
                return (response, action);
            }
            Button::CopyDetails => {
                let response = plain(ui, true, false);
                let action = button_list(&response, |ui| {
                    track_menu::detail_choices(ui, language, track)
                });
                return (response, action.map(menu));
            }
            Button::CopyLink => (plain(ui, true, false), Action::CopyLink),
        };
        let action = response.clicked().then(|| menu(action));
        (response, action)
    }

    /// The chosen buttons the rows of the open list have room for; a row and
    /// its header, `width` wide, agree on them. Those no row here could use
    /// take no place.
    pub(super) fn list_buttons(&self, width: f32) -> Set {
        let chosen = self.track_buttons_lists;
        let set = if self.page == MusicPage::LocalFiles {
            chosen.for_track(true)
        } else {
            let removable = chosen.has(Button::RemoveFromPlaylist)
                && !self.demo
                && self.editable_own_playlist().is_some();
            chosen.with(Button::RemoveFromPlaylist, removable)
        };
        // The row's number, cover, gaps and time, and the least of a title.
        set.fitting(self.track_button_order, width - 160.0 - 80.0)
    }
}

/// A list's progress: how many of its tracks are done.
fn list_notice(language: Language, done: usize, total: usize) -> String {
    let text = language.text("Скачиваем треки:", "Downloading tracks:");
    format!("{text} {done} / {total}")
}

impl DownloadTask {
    /// Saves the track into the folder; `stop` gives up on the way.
    fn save(self, stop: &Cancellation) -> Result<PathBuf, ()> {
        let Self {
            key,
            owner,
            music,
            cache,
            cache_key,
            quality,
            own_url,
            dir,
            artist,
            title,
            album,
            album_ref,
            cover_urls,
            disk,
        } = self;
        let reachable = music.as_ref().is_some_and(ApiClient::verified);
        let wanted = Wanted::to_save(quality);
        let (cache_key, link) =
            quality_app::find(cache.as_ref(), cache_key, wanted, reachable, || {
                let asked = music
                    .as_ref()
                    .map(|music| music.resolve_to_save(key, quality, stop.flag(), false));
                match (asked, own_url) {
                    (Some(Ok(link)), _) => Ok(link),
                    (_, Some(url)) => Ok(AudioLink {
                        url,
                        format: Format::Mp3,
                        twin: None,
                    }),
                    _ => Err(UiError::NoStream),
                }
            })
            .map_err(|_| ())?;
        let store = |key| cache.clone().map(|cache| MediaStore::new(cache, key));
        let url = link.url;
        std::fs::create_dir_all(&dir).map_err(|_| ())?;
        let mut audio = tempfile::NamedTempFile::new_in(&dir).map_err(|_| ())?;
        let mut fetch = |url: Option<&str>, key: CacheKey| {
            let file = audio.as_file_mut();
            file.set_len(0)?;
            file.rewind()?;
            crate::audio::media_decoder::save_whole(url, store(key), stop, file)
        };
        let mut extension = match fetch(url.as_deref(), cache_key) {
            Err(_) if url.is_some() && !stop.is_canceled() => {
                // The link may be old, as for a track that does not play.
                let fresh = music
                    .as_ref()
                    .and_then(|music| music.resolve_to_save(key, quality, stop.flag(), true).ok())
                    .ok_or(())?;
                fetch(Some(&fresh.url), cache_key.in_format(fresh.format)).map_err(|_| ())?
            }
            other => other.map_err(|_| ())?,
        };
        let mut file = tempfile::NamedTempFile::new_in(&dir).map_err(|_| ())?;
        let source = audio.as_file_mut();
        // The largest real cover: never VK's note stand-in for a track
        // without one.
        let cover = || {
            let largest = music
                .as_ref()
                .zip(album_ref.as_ref())
                .and_then(|(music, album)| music.album_cover(owner, album, stop.flag()));
            largest
                .into_iter()
                .chain(cover_urls)
                .find_map(|url| {
                    crate::covers::cover_art::original(&disk, &url)
                        .ok()
                        .filter(|bytes| !downloads::vk_placeholder(bytes))
                })
                .and_then(downloads::tag_cover)
        };
        source.rewind().map_err(|_| ())?;
        // MP3 and AAC get our tag in place of VK's (which names only the
        // encoder), a FLAC becomes a file of its own with it, and another
        // M4A keeps its own atoms.
        let mut tags = downloads::Tags {
            title: &title,
            artist: &artist,
            album: album.as_deref(),
            cover: None,
        };
        let picture;
        let (start, end) = if matches!(extension, "mp3" | "aac") {
            let range = downloads::audio_range(source).map_err(|_| ())?;
            picture = cover();
            tags.cover = picture.as_deref();
            file.write_all(&downloads::id3(&tags)).map_err(|_| ())?;
            range
        } else if let Ok(copy) = source.try_clone()
            && let Ok(Some(packed)) = PackedFlac::open(copy)
        {
            extension = "flac";
            let mut out = std::io::BufWriter::new(file.as_file_mut());
            picture = cover();
            tags.cover = picture.as_deref();
            downloads::flac(packed, &tags, &mut out)
                .and_then(|()| out.flush())
                .map_err(|_| ())?;
            (0, 0)
        } else {
            (0, source.seek(std::io::SeekFrom::End(0)).map_err(|_| ())?)
        };
        source
            .seek(std::io::SeekFrom::Start(start))
            .map_err(|_| ())?;
        std::io::copy(&mut (&mut *source).take(end - start), file.as_file_mut()).map_err(|_| ())?;
        file.as_file_mut().sync_all().map_err(|_| ())?;
        let name = downloads::file_name(&artist, &title, extension);
        downloads::place(file, &dir, &name).map_err(|_| ())
    }
}

/// The list a button beside a track opens under itself on a click.
fn button_list(
    response: &egui::Response,
    choices: impl FnOnce(&mut egui::Ui) -> Option<track_menu::Action>,
) -> Option<track_menu::Action> {
    egui::Popup::menu(response)
        .show(|ui| {
            ui.style_mut().interaction.selectable_labels = false;
            choices(ui)
        })
        .and_then(|shown| shown.inner)
}

/// The width a list row keeps on the right for `buttons` and the duration.
pub(super) fn controls_width(buttons: Set) -> f32 {
    58.0 + 28.0 * buttons.count() as f32
}
