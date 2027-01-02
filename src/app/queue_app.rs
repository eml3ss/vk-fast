//! The right-hand queue drawer and explicit, local queue actions.
use super::*;
use crate::audio::play_order::{TrackKey, Upcoming};

#[cfg(test)]
mod tests;

#[derive(Default)]
pub(super) struct PanelState {
    pub(super) open: bool,
    stamp: Option<(u64, Option<TrackKey>, bool)>,
    upcoming: Vec<Upcoming>,
    /// The identities of `upcoming`'s rows, and where the source started in
    /// it when they were made; `None` until they are.
    row_keys: Vec<u64>,
    keyed_from: Option<usize>,
    source_stamp: Option<(usize, usize, u64)>,
    source_indices: HashMap<TrackKey, usize>,
    /// The queue's share of the height when lyrics are open below it.
    pub(super) split: f32,
    /// A track carried in from a list: already queued, dragged on here.
    adopted: Option<Adopted>,
}

struct Adopted {
    /// Its entry among the added tracks.
    id: u64,
    track: Track,
    /// The queue's own drag has taken it over.
    started: bool,
}

/// What becomes of a carried-in track this frame.
enum Adoption {
    /// Escape, or let go away from the queue: it leaves the queue again.
    Remove(u64),
    /// Carried back out: it leaves the queue and is a card again.
    Revert(u64, Box<Track>, egui::Rect),
}

/// Each row's identity for dragging and sliding. A track can be listed twice,
/// say once played ahead and once in the source: a row's comes from its block
/// (the source begins at `source_start`) and its repeat in it.
fn row_keys(upcoming: &[Upcoming], source_start: usize) -> Vec<u64> {
    let mut seen: HashMap<(u8, TrackKey), u64> = HashMap::new();
    upcoming
        .iter()
        .enumerate()
        .map(|(index, entry)| {
            if let Some(id) = entry.queued_id {
                return row_drag::track_key((1, id as i64));
            }
            let block = u8::from(index >= source_start);
            let repeat = seen.entry((block, entry.key)).or_insert(0);
            *repeat += 1;
            row_drag::track_key((
                i64::from(block) + 2,
                row_drag::track_key(entry.key) as i64 ^ (*repeat as i64),
            ))
        })
        .collect()
}

enum Action {
    Play(usize),
    ToggleCurrent,
    Remove(u64),
    /// An added track dragged to another place among the added tracks.
    Move {
        from: usize,
        to: usize,
    },
    /// A source track dragged next to another source track.
    MoveSource {
        key: TrackKey,
        neighbour: row_drag::Neighbour<TrackKey>,
    },
    Clear,
    /// The page the current track plays from.
    Open(MusicPage),
    Track(Box<TrackAction>),
    /// A row of the mix that follows the queue: the mix starts there.
    PlayPrepared((i64, i64)),
    /// A row of the mix that follows the queue dragged to another place in it.
    MovePrepared {
        from: usize,
        to: usize,
    },
}

/// What a queue came from.
#[derive(Clone)]
pub(super) struct Place {
    /// The queue's origin (`queue_origin`) it belongs to.
    pub(super) origin: String,
    pub(super) name: String,
    /// The page it opens; none when the origin alone tells it.
    pub(super) page: Option<MusicPage>,
    /// Deleted since: still named, but there is no page to open.
    pub(super) gone: bool,
}

impl Place {
    pub(super) fn new(origin: String, name: String, page: Option<MusicPage>) -> Self {
        Self {
            origin,
            name,
            page,
            gone: false,
        }
    }

    pub(super) fn opens(&self) -> Option<MusicPage> {
        self.page.clone().or_else(|| {
            let (kind, about) = self.origin.split_once(':')?;
            origin_page(kind, about)
        })
    }
}

/// The page a queue's origin tells by itself, without its name.
pub(super) fn origin_page(kind: &str, about: &str) -> Option<MusicPage> {
    let release = || {
        let (owner_id, id) = about.split_once('_')?;
        Some(AlbumRef {
            id: id.parse().ok()?,
            owner_id: owner_id.parse().ok()?,
            title: String::new(),
            access_key: None,
            cover_url: None,
        })
    };
    let artist = || {
        crate::model::valid_artist_id(about).then(|| ArtistRef {
            id: about.to_owned(),
            name: String::new(),
        })
    };
    match kind {
        "search" | "search-lyrics" => Some(MusicPage::Search(about.to_owned())),
        "album" => release().map(MusicPage::Album),
        "playlist" | "friend-playlist" | "playlist-mix" => release().map(MusicPage::Playlist),
        "track-album" | "track-mix" => release()
            .map(|release| MusicPage::TrackAlbum((release.owner_id, release.id), String::new())),
        "artist" => artist().map(MusicPage::Artist),
        "artist-name" => Some(MusicPage::Artist(ArtistRef {
            id: String::new(),
            name: about.to_owned(),
        })),
        "artist-library" => artist().map(MusicPage::ArtistLibrary),
        "artist-popular" => artist().map(MusicPage::ArtistPopular),
        "artist-discography" => artist().map(MusicPage::ArtistDiscography),
        "owner" => Some(MusicPage::Owner(crate::vk::api::PlaylistCreator {
            owner_id: about.parse().ok()?,
            name: String::new(),
        })),
        // Home's genres, moods and artists.
        "catalog-mix" => Some(MusicPage::Home),
        "explore" => Some(MusicPage::Explore(None)),
        _ => None,
    }
}

/// "Playing from: name" above the current track. The name of a page is a
/// link (`link`); returns whether it was clicked.
fn playing_from(ui: &mut egui::Ui, caption: &str, name: &str, link: bool) -> bool {
    let font = egui::TextStyle::Small.resolve(ui.style());
    let name_font = egui::FontId::new(font.size, theme::semibold());
    let width = ui.available_width().max(0.0);
    // One text, so both parts share a baseline.
    let galley = |ui: &egui::Ui, color| {
        let mut job = egui::text::LayoutJob::default();
        let format = egui::TextFormat::simple;
        job.append(caption, 0.0, format(font.clone(), theme::muted()));
        job.append(name, 4.0, format(name_font.clone(), color));
        job.wrap = egui::text::TextWrapping::truncate_at_width(width);
        ui.painter().layout_job(job)
    };
    let text = galley(ui, ui.visuals().text_color());
    let (line, _) = ui.allocate_exact_size(egui::vec2(width, text.size().y), Sense::hover());
    if !link {
        ui.painter().galley(line.min, text, theme::muted());
        return false;
    }
    let start = text
        .rows
        .first()
        .and_then(|row| row.row.glyphs.get(caption.chars().count()))
        .map_or(0.0, |glyph| glyph.pos.x);
    let link = egui::Rect::from_min_max(
        line.min + egui::vec2(start, 0.0),
        egui::pos2(line.left() + text.size().x, line.bottom()),
    );
    let mut response = ui
        .interact(
            // Easier to hit than the letters alone.
            link.expand2(egui::vec2(2.0, 4.0)),
            ui.id().with("queue-playing-from"),
            Sense::click(),
        )
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Link, true, name));
    if text.elided {
        response = response.on_hover_text(name);
    }
    let text = if response.hovered() || response.has_focus() {
        galley(ui, theme::accent())
    } else {
        text
    };
    ui.painter().galley(line.min, text, theme::muted());
    release_pointer_focus(&response);
    response.clicked()
}

/// The heading of the tracks to come, with a small note beside it: the letters
/// of both stand on one line.
fn up_next(ui: &mut egui::Ui, title: &str, note: Option<&str>) {
    let size = egui::TextStyle::Body.resolve(ui.style()).size;
    let font = egui::FontId::new(size, theme::semibold());
    let heading = ui.label(RichText::new(title).font(font.clone())).rect;
    let Some(note) = note else { return };
    let small = egui::TextStyle::Small.resolve(ui.style());
    let galley = |text: &str, font| {
        ui.painter()
            .layout_no_wrap(text.to_owned(), font, theme::muted())
    };
    let line = galley("н", font).mesh_bounds.bottom();
    let foot = galley("н", small.clone()).mesh_bounds.bottom();
    let text = galley(note, small);
    let (rect, response) =
        ui.allocate_exact_size(egui::vec2(text.size().x, heading.height()), Sense::hover());
    let at = egui::pos2(rect.left(), heading.top() + line - foot);
    ui.painter().galley(at, text, theme::muted());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Label, true, note));
}

impl MusicApp {
    /// Remembers what the queue `origin`, about to start, is called: the name
    /// of `page`.
    pub(super) fn name_queue(&mut self, origin: &str, page: &MusicPage) {
        if let Some((name, page)) = self.named_page(page) {
            self.queue_place = Some(Place::new(origin.to_owned(), name, Some(page)));
        }
    }

    /// The same for the mix of `seed`, made from `page`: it takes the name
    /// once its tracks come.
    pub(super) fn name_mix(&mut self, seed: MixSeed, page: &MusicPage) {
        self.mix_place = self
            .named_page(page)
            .map(|(name, page)| Place::new(mix_app::mix_origin(Some(seed)), name, Some(page)));
    }

    /// Names the mix of `track`, whose ID in `seed` may be another copy's.
    pub(super) fn name_track_mix(&mut self, seed: (i64, i64), track: &Track) {
        let title = track.display_title().into_owned();
        let page = track.album.clone().map_or_else(
            || MusicPage::TrackAlbum(track.key(), title.clone()),
            MusicPage::Album,
        );
        let origin = mix_app::mix_origin(Some(MixSeed::Track(seed)));
        self.mix_place = Some(Place::new(origin, title, Some(page)));
    }

    /// The name of `page` as its loaded page has it, and the page itself
    /// under that name. None for pages that are always called the same.
    fn named_page(&self, page: &MusicPage) -> Option<(String, MusicPage)> {
        let loaded = |page: &MusicPage| {
            page.detail_key()
                .and_then(|key| self.details.get(&key))
                .map(Arc::as_ref)
        };
        let either = |own: &str, loaded: Option<&str>| {
            loaded
                .filter(|name| !name.trim().is_empty())
                .unwrap_or(own)
                .to_owned()
        };
        let release = match loaded(page) {
            Some(DetailPage::Album(data) | DetailPage::Playlist(data)) => Some(&data.album),
            _ => None,
        };
        let titled = |reference: &AlbumRef| AlbumRef {
            title: either(&reference.title, release.map(|album| album.title.as_str())),
            ..reference.clone()
        };
        let (name, page) = match page {
            MusicPage::Album(album) => {
                let album = titled(album);
                (album.title.clone(), MusicPage::Album(album))
            }
            MusicPage::Playlist(playlist) => {
                let playlist = titled(playlist);
                (playlist.title.clone(), MusicPage::Playlist(playlist))
            }
            // The release found by one of its tracks.
            MusicPage::TrackAlbum(..) => {
                let album = release?.clone();
                (album.title.clone(), MusicPage::Album(album))
            }
            MusicPage::Artist(artist)
            | MusicPage::ArtistLibrary(artist)
            | MusicPage::ArtistPopular(artist)
            | MusicPage::ArtistDiscography(artist) => {
                let name = match loaded(&MusicPage::Artist(artist.clone())) {
                    Some(DetailPage::Artist(data)) => Some(data.artist.name.as_str()),
                    _ => None,
                };
                (either(&artist.name, name), page.clone())
            }
            MusicPage::Owner(owner) => {
                let name = match loaded(page) {
                    Some(DetailPage::Owner(data)) => Some(data.creator.name.as_str()),
                    _ => None,
                };
                (either(&owner.name, name), page.clone())
            }
            _ => return None,
        };
        (!name.trim().is_empty()).then_some((name, page))
    }

    /// What the current track plays from: its name, and the page it opens
    /// when it has one.
    pub(super) fn playing_place(&self) -> Option<(String, Option<MusicPage>)> {
        let playing = self.playing.as_ref()?;
        let t = |ru, en| self.language.text(ru, en);
        // No origin is My music, as for the queue itself.
        let origin = self.queue_origin.as_deref().unwrap_or("library");
        if self.play_order.is_queued_current(playing.key()) || origin == "resume" {
            // Added by hand: the queue itself.
            return Some((t("Очередь", "Queue").to_owned(), None));
        }
        let (kind, about) = origin.split_once(':').unwrap_or((origin, ""));
        let place = self
            .queue_place
            .as_ref()
            .filter(|place| place.origin == origin);
        // Always called the same.
        let fixed = match kind {
            "library" | "library-search" => {
                Some((t("Моя музыка", "My music"), Some(MusicPage::Library)))
            }
            "recent" => Some((t("Недавнее", "Recent"), Some(MusicPage::Recent))),
            "local" => Some((
                t("Локальные треки", "Local tracks"),
                Some(MusicPage::LocalFiles),
            )),
            "mix" => Some((t("VK Микс", "VK Mix"), Some(MusicPage::Home))),
            "link" => Some((t("Ссылка VK", "VK link"), None)),
            _ => None,
        };
        if let Some((name, page)) = fixed {
            return Some((name.to_owned(), page));
        }
        let page = place.map_or_else(|| origin_page(kind, about), Place::opens);
        // One of the library's is called as it is there now, renamed or not,
        // and opens with its access.
        let page = match page {
            Some(MusicPage::Album(album)) => Some(MusicPage::Album(self.library_copy(album))),
            Some(MusicPage::Playlist(playlist)) => {
                Some(MusicPage::Playlist(self.library_copy(playlist)))
            }
            page => page,
        };
        let name = match (&page, place) {
            // A track mix is named by the track, not by its album.
            (Some(MusicPage::Album(album) | MusicPage::Playlist(album)), _)
                if kind != "track-mix" && !album.title.trim().is_empty() =>
            {
                album.title.clone()
            }
            (_, Some(place)) => place.name.clone(),
            // Saved before names were: what the track itself tells.
            (Some(MusicPage::Album(album)), None) => playing
                .album
                .as_ref()
                .filter(|own| (own.owner_id, own.id) == (album.owner_id, album.id))
                .map(|own| own.title.clone())
                .unwrap_or_default(),
            (Some(MusicPage::Artist(artist)), None) if !artist.name.is_empty() => {
                artist.name.clone()
            }
            (
                Some(
                    MusicPage::Artist(artist)
                    | MusicPage::ArtistLibrary(artist)
                    | MusicPage::ArtistPopular(artist)
                    | MusicPage::ArtistDiscography(artist),
                ),
                None,
            ) => playing
                .artists
                .iter()
                .find(|own| own.id == artist.id)
                .map(|own| own.name.clone())
                .unwrap_or_default(),
            _ => String::new(),
        };
        let name = name.trim();
        // "Popular · Artist", as the page's own heading.
        let headed = |heading: &str| {
            if name.is_empty() {
                heading.to_owned()
            } else {
                format!("{heading} · {name}")
            }
        };
        let quoted = |what: &str, name: &str| {
            if name.is_empty() {
                what.to_owned()
            } else {
                match self.language {
                    Language::Russian => format!("{what} «{name}»"),
                    Language::English => format!("{what} “{name}”"),
                }
            }
        };
        let or = |generic: &str| if name.is_empty() { generic } else { name }.to_owned();
        let label = match kind {
            "search" => quoted(t("Поиск", "Search"), about.trim()),
            "search-lyrics" => quoted(t("Найдено в тексте", "Found in lyrics"), about.trim()),
            "album" | "track-album" => or(t("Альбом", "Album")),
            "playlist" | "friend-playlist" => or(t("Плейлист", "Playlist")),
            "explore" => or(t("Обзор", "Explore")),
            "artist" | "artist-name" | "artist-discography" => or(t("Исполнитель", "Artist")),
            "artist-popular" => headed(t("Популярное", "Popular")),
            "artist-library" => headed(t("Вам понравилось", "You liked")),
            "owner" => or(t("Страница VK", "VK page")),
            "track-mix" => quoted(t("Микс по треку", "Track mix"), name),
            "playlist-mix" => quoted(
                if matches!(page, Some(MusicPage::Album(_))) {
                    t("Микс по альбому", "Album mix")
                } else {
                    t("Микс по плейлисту", "Playlist mix")
                },
                name,
            ),
            "catalog-mix" => quoted(
                if matches!(page, Some(MusicPage::Artist(_))) {
                    t("Микс по исполнителю", "Artist mix")
                } else {
                    t("Микс", "Mix")
                },
                name,
            ),
            _ => return None,
        };
        // Nothing to open once it is gone.
        let page = page.filter(|_| place.is_none_or(|place| !place.gone));
        Some((label, page))
    }

    fn library_copy(&self, reference: AlbumRef) -> AlbumRef {
        self.playlist_items
            .iter()
            .map(|item| &item.reference)
            .find(|item| (item.owner_id, item.id) == (reference.owner_id, reference.id))
            .cloned()
            .unwrap_or(reference)
    }

    fn open_playing_place(&mut self, ctx: &egui::Context, page: MusicPage) {
        // Already there, whatever name or cover it was opened with.
        let here = page.detail_key();
        if here.is_some() && !self.settings_open && self.page.detail_key() == here {
            return;
        }
        match page {
            // The mix of a track without an album (`name_track_mix`).
            MusicPage::TrackAlbum(_, title) if !title.trim().is_empty() => {
                self.show_search(ctx, &title, false);
            }
            page => self.navigate_music(ctx, page),
        }
    }

    /// Adds `track` to the end of the queue (`at_end`, after the source's
    /// last track) or to play next, right after the current track.
    pub(super) fn add_to_queue(&mut self, ctx: &egui::Context, track: Track, at_end: bool) {
        if (self.session.is_none() && !crate::audio::local_music::is_local(&track)) || self.demo {
            return;
        }
        if self.unplayable(&track) {
            self.track_unavailable_notice(ctx);
            return;
        }
        self.synchronize_order();
        let added = if at_end {
            self.play_order.append(track.key())
        } else {
            self.play_order.enqueue(track.key())
        };
        if added {
            crate::ui::queue_flight::start(ctx, track.key(), at_end);
            self.queued_tracks.insert(track.key(), track);
            self.prune_queued_tracks();
        }
        self.playlist_notice(self.language.text(
            match (added, at_end) {
                (false, _) => "Очередь заполнена",
                (true, true) => "Трек добавлен в конец очереди",
                (true, false) => "Трек сыграет следующим",
            },
            match (added, at_end) {
                (false, _) => "Queue is full",
                (true, true) => "Added to the end of the queue",
                (true, false) => "Playing next",
            },
        ));
        ctx.request_repaint();
    }

    /// Plays a whole list next, in its order, without the tracks that cannot
    /// play.
    pub(super) fn play_list_next(&mut self, ctx: &egui::Context, tracks: &[Track]) {
        if self.demo {
            return;
        }
        self.synchronize_order();
        let (mut added, mut full) = (0_u64, false);
        for track in tracks {
            if (self.session.is_none() && !crate::audio::local_music::is_local(track))
                || self.unplayable(track)
            {
                continue;
            }
            if !self.play_order.enqueue(track.key()) {
                full = true;
                break;
            }
            self.queued_tracks.insert(track.key(), track.clone());
            added += 1;
        }
        self.prune_queued_tracks();
        let language = self.language;
        let notice = match added {
            0 if full => language.text("Очередь заполнена", "Queue is full").into(),
            0 => {
                self.track_unavailable_notice(ctx);
                return;
            }
            1 => language
                .text("Трек сыграет следующим", "Playing next")
                .into(),
            _ => format!(
                "{} {}",
                language.text("Добавлено следующими:", "Playing next:"),
                crate::vk::release_info::counted(
                    added,
                    language,
                    ["трек", "трека", "треков"],
                    ["track", "tracks"],
                )
            ),
        };
        self.track_menu_notice = Some((notice, Instant::now() + Duration::from_secs(3)));
        ctx.request_repaint();
    }

    /// Queues a track carried in from a list, without a notice: it shows up
    /// right under the pointer. Returns its entry.
    fn enqueue_carried(&mut self, track: &Track) -> Option<u64> {
        if (self.session.is_none() && !crate::audio::local_music::is_local(track))
            || self.demo
            || self.unplayable(track)
        {
            return None;
        }
        self.synchronize_order();
        if !self.play_order.enqueue(track.key()) {
            return None;
        }
        self.queued_tracks.insert(track.key(), track.clone());
        self.prune_queued_tracks();
        self.play_order.queued().back().map(|entry| entry.id)
    }

    fn prune_queued_tracks(&mut self) {
        let keep: HashSet<_> = self.play_order.queued_keys_to_keep().collect();
        self.queued_tracks.retain(|key, _| keep.contains(key));
    }

    fn queue_track(&self, key: TrackKey, index: Option<usize>) -> Option<&Track> {
        index
            .and_then(|index| {
                self.play_queue
                    .as_deref()
                    .unwrap_or(&self.library.tracks)
                    .get(index)
            })
            .filter(|track| track.key() == key)
            .or_else(|| self.queued_tracks.get(&key))
            .or_else(|| self.playing.as_ref().filter(|track| track.key() == key))
    }

    fn play_queue_position(&mut self, ctx: &egui::Context, position: usize) {
        self.unavailable_playback.clear();
        self.cancel_delayed_advance();
        let current = self.playing.as_ref().map(Track::key).or(self.selected);
        if let Some(key) = self
            .play_order
            .jump_to(position, current, self.allow_queue_wrap())
        {
            self.play_track(ctx, key);
        }
    }

    /// What the list of upcoming tracks depends on.
    fn queue_stamp(&self) -> (u64, Option<TrackKey>, bool) {
        let current = self.playing.as_ref().map(Track::key).or(self.selected);
        (self.play_order.revision(), current, self.allow_queue_wrap())
    }

    /// Lists what comes next again if the queue or the track changed.
    fn refresh_upcoming(&mut self) {
        let source = self.play_queue.as_deref().unwrap_or(&self.library.tracks);
        let source_stamp = (
            source.as_ptr() as usize,
            source.len(),
            self.track_view_cache.revision(),
        );
        if self.queue_ui.source_stamp != Some(source_stamp) {
            self.queue_ui.source_indices = source
                .iter()
                .enumerate()
                .map(|(index, track)| (track.key(), index))
                .collect();
            self.queue_ui.source_stamp = Some(source_stamp);
        }
        let stamp = self.queue_stamp();
        let current = stamp.1;
        if self.queue_ui.stamp != Some(stamp) {
            self.queue_ui.upcoming = if current.is_none() && !self.play_order.has_added() {
                Vec::new()
            } else {
                self.play_order.upcoming(current, stamp.2)
            };
            self.queue_ui.keyed_from = None;
            self.queue_ui.stamp = Some(stamp);
        }
    }

    /// Up to `count` tracks after the current one, each once.
    pub(super) fn next_tracks(&mut self, count: usize) -> Vec<Track> {
        self.refresh_upcoming();
        let mut seen: Vec<TrackKey> = self.playing.iter().map(Track::key).collect();
        let mut tracks = Vec::with_capacity(count);
        for entry in &self.queue_ui.upcoming {
            if tracks.len() == count {
                break;
            }
            let index = self.queue_ui.source_indices.get(&entry.key).copied();
            if !seen.contains(&entry.key)
                && let Some(track) = self.queue_track(entry.key, index)
            {
                seen.push(entry.key);
                tracks.push(track.clone());
            }
        }
        tracks
    }

    /// What plays next, in the mini player: a click plays a row.
    pub(super) fn mini_queue(&mut self, ui: &mut egui::Ui, rect: egui::Rect) {
        const ROW: f32 = 40.0;
        self.refresh_upcoming();
        let language = self.language;
        let len = self.queue_ui.upcoming.len();
        // The mix that follows the queue, once it is ready: listed after it.
        let extra = self.prepared_mix_tracks();
        let total = len + extra.len();
        if total == 0 {
            ui.painter().text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                language.text("Дальше ничего нет", "Nothing is up next"),
                egui::FontId::proportional(14.0),
                theme::muted(),
            );
            return;
        }
        let mut clicked = None;
        ui.scope_builder(egui::UiBuilder::new().max_rect(rect), |ui| {
            ui.set_clip_rect(ui.clip_rect().intersect(rect));
            ui.spacing_mut().item_spacing.y = 0.0;
            // The pages' bar: thin, and only while the list scrolls.
            theme::fade_next_scroll_bar();
            theme::scroll_rows(
                ui,
                egui::ScrollArea::vertical()
                    .id_salt("mini-player-queue")
                    .auto_shrink([false, false]),
                ROW,
                total,
                |ui, rows| {
                    for index in rows {
                        let track = match self.queue_ui.upcoming.get(index) {
                            Some(entry) => self.queue_track(
                                entry.key,
                                self.queue_ui.source_indices.get(&entry.key).copied(),
                            ),
                            None => extra.get(index - len),
                        };
                        let (row, response) = ui.allocate_exact_size(
                            egui::vec2(ui.available_width(), ROW),
                            Sense::click(),
                        );
                        let Some(track) = track else { continue };
                        if response.hovered() {
                            ui.painter()
                                .rect_filled(row, 8.0, Color32::from_white_alpha(20));
                        }
                        let text = row.shrink2(egui::vec2(8.0, 3.0));
                        let middle = text.center().y;
                        let title = theme::track_title(
                            track,
                            ui.visuals().text_color(),
                            egui::FontId::new(13.0, theme::semibold()),
                        );
                        mini_player_app::text_line(ui, text.with_max_y(middle), title);
                        let artist = egui::text::LayoutJob::simple_singleline(
                            track.artist.clone(),
                            egui::FontId::proportional(12.0),
                            theme::muted(),
                        );
                        mini_player_app::text_line(ui, text.with_min_y(middle), artist);
                        response.widget_info(|| {
                            egui::WidgetInfo::labeled(
                                egui::WidgetType::Button,
                                ui.is_enabled(),
                                format!("{} — {}", track.artist, track.display_title()),
                            )
                        });
                        release_pointer_focus(&response);
                        if response
                            .on_hover_cursor(egui::CursorIcon::PointingHand)
                            .clicked()
                        {
                            clicked = Some((index, track.key()));
                        }
                    }
                },
            );
        });
        match clicked {
            Some((index, _)) if index < len => self.play_queue_position(ui.ctx(), index),
            Some((_, key)) => {
                self.start_prepared_mix(ui.ctx(), Some(key));
            }
            None => {}
        }
    }

    /// The queue itself, in its own panel or above the lyrics. Returns
    /// whether its close button was clicked.
    pub(super) fn queue_contents(&mut self, ui: &mut egui::Ui) -> bool {
        // A track carried from a list joins the queue as soon as it is over
        // it, and the queue's own drag carries it on to its place.
        let area = ui.max_rect().expand(6.0);
        if self.queue_ui.adopted.is_some() && !ui.input(|input| input.pointer.primary_down()) {
            self.queue_ui.adopted = None;
        }
        let target = crate::ui::track_drag::target(ui, area);
        if target != crate::ui::track_drag::Target::None
            && let Some(carried) = crate::ui::track_drag::carried(ui.ctx())
        {
            if let Some(id) = self.enqueue_carried(&carried.track) {
                crate::ui::track_drag::hand_over(ui.ctx());
                if target == crate::ui::track_drag::Target::Hovered {
                    self.queue_ui.adopted = Some(Adopted {
                        id,
                        track: carried.track,
                        started: false,
                    });
                }
            } else if target == crate::ui::track_drag::Target::Dropped {
                // Refused: say why, as the menu does.
                crate::ui::track_drag::clear(ui.ctx());
                self.add_to_queue(ui.ctx(), carried.track, false);
            } else {
                crate::ui::track_drag::paint_target(ui.ctx(), area, 10.0);
            }
        }
        let mut adoption = None;
        self.refresh_upcoming();
        let stamp = self.queue_stamp();
        let current = stamp.1;
        let mut panel = std::mem::take(&mut self.queue_ui);
        // Captions and rows of the queue are not text to select.
        ui.style_mut().interaction.selectable_labels = false;
        // The mix that follows the queue, once it is ready: listed after it.
        let extra: Vec<Track> = self.prepared_mix_tracks().to_vec();
        let mut close = false;
        let mut action = None;
        let language = self.language;
        let t = |ru, en| language.text(ru, en);
        {
            {
                ui.horizontal(|ui| {
                    ui.set_min_height(32.0);
                    ui.add(
                        egui::Label::new(
                            RichText::new(t("Очередь", "Queue"))
                                .size(20.0)
                                .family(theme::semibold()),
                        )
                        .selectable(false),
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let (rect, _) =
                            ui.allocate_exact_size(egui::Vec2::splat(28.0), Sense::hover());
                        let response = icons::panel_button(
                            ui,
                            rect,
                            Icon::Close,
                            t("Закрыть очередь", "Close queue"),
                        );
                        release_pointer_focus(&response);
                        close = response.clicked();
                    });
                });
                ui.add_space(12.0);
                if let Some(track) = self.playing.clone() {
                    if let Some((name, page)) = self.playing_place() {
                        let caption = t("Играет из:", "Playing from:");
                        if playing_from(ui, caption, &name, page.is_some()) {
                            action = page.map(Action::Open);
                        }
                    } else {
                        ui.label(
                            RichText::new(t("Сейчас играет", "Now playing"))
                                .small()
                                .color(theme::muted()),
                        );
                    }
                    ui.add_space(4.0);
                    if let Some(row_action) = self.queue_row(ui, &track, None, true) {
                        action = Some(match row_action {
                            Action::Play(_) => Action::ToggleCurrent,
                            other => other,
                        });
                    }
                    ui.add_space(12.0);
                }
                // The heading is as far from the cover above it as from the
                // one below, with or without the button beside it.
                let line = egui::vec2(ui.available_width(), 20.0);
                ui.allocate_ui_with_layout(line, Layout::left_to_right(Align::Center), |ui| {
                    ui.set_min_height(line.y);
                    ui.spacing_mut().interact_size.y = line.y;
                    ui.spacing_mut().button_padding.y = 0.0;
                    let note = (!extra.is_empty()).then(|| t("микс по треку", "track mix"));
                    up_next(ui, t("Далее", "Up next"), note);
                    if self.play_order.has_added() {
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if ui
                                .add(
                                    egui::Button::new(
                                        RichText::new(t("Очистить добавленные", "Clear added"))
                                            .small()
                                            .color(theme::muted()),
                                    )
                                    .frame(false),
                                )
                                .on_hover_text(t(
                                    "Убрать добавленные вами треки",
                                    "Clear the tracks you added",
                                ))
                                .clicked()
                            {
                                action = Some(Action::Clear);
                            }
                        });
                    }
                });
                ui.add_space(5.0);
                // A track added meanwhile flies into the list, where it
                // shows: the lyrics below may cover it all, and then it
                // flies to the queue button instead.
                let list = ui.available_rect_before_wrap().intersect(ui.clip_rect());
                if list.height() >= 40.0 {
                    crate::ui::queue_flight::note_panel(ui.ctx(), list);
                }
                if panel.upcoming.is_empty() && extra.is_empty() {
                    ui.add(
                        egui::Label::new(
                            RichText::new(t("Очередь пуста", "The queue is empty"))
                                .color(theme::muted()),
                        )
                        .wrap()
                        .selectable(false),
                    );
                    ui.add_space(6.0);
                    ui.add(
                        egui::Label::new(
                            RichText::new(t(
                                "Добавляйте треки через контекстное меню или перетаскивайте их сюда из списка.",
                                "Add tracks from their context menu, or drag them here from a list.",
                            ))
                            .small()
                            .color(theme::muted()),
                        )
                        .wrap()
                        .selectable(false),
                    );
                } else {
                    ui.spacing_mut().item_spacing.y = 2.0;
                    theme::fade_next_scroll_bar();
                    theme::scroll_rows(
                        ui,
                        egui::ScrollArea::vertical()
                            .id_salt("playback-queue-list")
                            .auto_shrink([false, false]),
                        50.0,
                        panel.upcoming.len() + extra.len(),
                        |ui, range| {
                            // "Up next": rows retracing history, then the added
                            // tracks, then the source. Added tracks and the
                            // source each reorder within their own block.
                            let len = panel.upcoming.len();
                            let queued_start = self.play_order.history_ahead(current).min(len);
                            let added = panel.upcoming[queued_start..]
                                .iter()
                                .take_while(|entry| entry.queued_id.is_some() && !entry.at_end)
                                .count();
                            let source_start = queued_start + added;
                            // The tracks added to the end stay apart from the
                            // source: they are not moved with it.
                            let source_end = (source_start
                                + panel.upcoming[source_start..]
                                    .iter()
                                    .filter(|entry| !entry.at_end)
                                    .count())
                            .min(len);
                            let source_movable = self.play_order.source_reorderable(current)
                                && source_end > source_start + 1;
                            let group = |index: usize| {
                                if index >= len {
                                    // The mix after the queue, among itself.
                                    (extra.len() > 1).then(|| len..=len + extra.len() - 1)
                                } else if (queued_start..source_start).contains(&index) && added > 1
                                {
                                    Some(queued_start..=source_start - 1)
                                } else if (source_start..source_end).contains(&index)
                                    && source_movable
                                {
                                    Some(source_start..=source_end - 1)
                                } else {
                                    None
                                }
                            };
                            let stride = 50.0 + ui.spacing().item_spacing.y;
                            // Kept with the rows they name.
                            if panel.keyed_from != Some(source_start) {
                                panel.row_keys = row_keys(&panel.upcoming, source_start);
                                panel.keyed_from = Some(source_start);
                            }
                            // The mix after the queue follows, never dragged.
                            let total = len + extra.len();
                            let row_key = |index: usize| {
                                panel.row_keys.get(index).copied().unwrap_or_else(|| {
                                    row_drag::track_key((
                                        4,
                                        row_drag::track_key(extra[index - len].key()) as i64,
                                    ))
                                })
                            };
                            let mut lane = row_drag::Lane::begin(
                                ui,
                                egui::Id::new("queue-row-drag"),
                                ui.max_rect().top() - range.start as f32 * stride,
                                stride,
                                50.0,
                                // A new source is a new list: its rows start in
                                // place even where the old list had them too.
                                row_drag::scope_key(&format!(
                                    "{}:{:x}",
                                    self.queue_origin.as_deref().unwrap_or("library"),
                                    self.play_queue
                                        .as_ref()
                                        .map_or(0, |tracks| tracks.as_ptr() as usize),
                                )),
                                |key| {
                                    let index = (0..total).find(|index| row_key(*index) == key)?;
                                    Some((index, group(index).unwrap_or(index..=index)))
                                },
                            );
                            // A carried-in track: picked up here, or done.
                            if let Some(adopted) = &mut panel.adopted {
                                if !adopted.started {
                                    if let Some(index) = panel
                                        .upcoming
                                        .iter()
                                        .position(|entry| entry.queued_id == Some(adopted.id))
                                    {
                                        let slots = group(index).unwrap_or(index..=index);
                                        lane.adopt(index, row_key(index), slots);
                                        adopted.started = true;
                                    }
                                } else if let Some(ended) = lane.ended() {
                                    if ended == row_drag::Ended::Canceled {
                                        adoption = Some(Adoption::Remove(adopted.id));
                                    }
                                    panel.adopted = None;
                                } else if lane.away() {
                                    let pointer = ui
                                        .input(|input| input.pointer.interact_pos())
                                        .unwrap_or_default();
                                    adoption = Some(Adoption::Revert(
                                        adopted.id,
                                        Box::new(adopted.track.clone()),
                                        egui::Rect::from_center_size(
                                            pointer,
                                            egui::vec2(lane.clip().width(), 50.0),
                                        ),
                                    ));
                                    lane.cancel();
                                    panel.adopted = None;
                                } else if !lane.dragging() {
                                    panel.adopted = None;
                                }
                            }
                            let lifted = lane.dragging() || lane.suppressing();
                            let rows = range.start.saturating_sub(1)..(range.end + 1).min(total);
                            for index in rows {
                                let key = row_key(index);
                                if lane.hides(key) {
                                    continue;
                                }
                                let rect = lane.rect(ui.ctx(), index, key);
                                let (track, queued_id, entry_key) = if index < len {
                                    let entry = panel.upcoming[index];
                                    let Some(track) = self
                                        .queue_track(
                                            entry.key,
                                            panel.source_indices.get(&entry.key).copied(),
                                        )
                                        .cloned()
                                    else {
                                        continue;
                                    };
                                    (track, entry.queued_id, entry.key)
                                } else {
                                    let track = extra[index - len].clone();
                                    let key = track.key();
                                    (track, None, key)
                                };
                                self.row_drag_enabled = group(index).is_some() && !lane.dragging();
                                let row_action = ui
                                    .scope_builder(
                                        egui::UiBuilder::new()
                                            .max_rect(rect)
                                            .id_salt((stamp.0, index, queued_id, entry_key)),
                                        |ui| self.queue_row(ui, &track, queued_id, false),
                                    )
                                    .inner;
                                self.row_drag_enabled = false;
                                if let Some(started) = self.row_drag_started.take()
                                    && let Some(slots) = group(index)
                                {
                                    lane.start(ui, index, key, started, slots);
                                }
                                if !lifted
                                    && !lane.dragging()
                                    && let Some(row_action) = row_action
                                {
                                    action = Some(match row_action {
                                        Action::Play(_) if index >= len => {
                                            Action::PlayPrepared(entry_key)
                                        }
                                        Action::Play(_) => Action::Play(index),
                                        other => other,
                                    });
                                }
                            }
                            if let Some(moved) = lane.moved {
                                if moved.from >= len {
                                    action = Some(Action::MovePrepared {
                                        from: moved.from - len,
                                        to: moved.to - len,
                                    });
                                } else if moved.from < source_start {
                                    action = Some(Action::Move {
                                        from: moved.from - queued_start,
                                        to: moved.to - queued_start,
                                    });
                                } else if let Some(neighbour) = (row_drag::Move {
                                    from: moved.from - source_start,
                                    to: moved.to - source_start,
                                })
                                .neighbour(|index| panel.upcoming[source_start + index].key)
                                {
                                    action = Some(Action::MoveSource {
                                        key: panel.upcoming[moved.from].key,
                                        neighbour,
                                    });
                                }
                            }
                            if let Some((from, rect)) = lane.finish(ui) {
                                let lifted = if from >= len {
                                    extra.get(from - len).cloned().map(|track| (track, None))
                                } else {
                                    let entry = panel.upcoming[from];
                                    self.queue_track(
                                        entry.key,
                                        panel.source_indices.get(&entry.key).copied(),
                                    )
                                    .cloned()
                                    .map(|track| (track, entry.queued_id))
                                };
                                if let Some((track, queued_id)) = lifted {
                                    ui.scope_builder(
                                        egui::UiBuilder::new()
                                            .max_rect(rect)
                                            .id_salt("queue-drag-ghost"),
                                        |ui| {
                                            self.queue_row(ui, &track, queued_id, false);
                                        },
                                    );
                                }
                            }
                        },
                    );
                }
            }
        }
        self.queue_ui = panel;
        let ctx = ui.ctx();
        match adoption {
            Some(Adoption::Remove(id)) => {
                self.play_order.remove_queued(id);
                self.prune_queued_tracks();
            }
            Some(Adoption::Revert(id, track, row)) => {
                self.play_order.remove_queued(id);
                self.prune_queued_tracks();
                crate::ui::track_drag::carry(
                    ctx,
                    crate::ui::track_drag::Carried {
                        track: *track,
                        list: row,
                        row,
                        reorder: false,
                    },
                );
            }
            None => {}
        }
        match action {
            Some(Action::Play(index))
                if self.queue_ui.stamp == Some(stamp) && self.play_order.revision() == stamp.0 =>
            {
                self.play_queue_position(ctx, index)
            }
            Some(Action::ToggleCurrent) => self.toggle_playback(ctx),
            Some(Action::Remove(id)) => {
                self.play_order.remove_queued(id);
                self.prune_queued_tracks();
            }
            Some(Action::Move { from, to })
                if self.queue_ui.stamp == Some(stamp) && self.play_order.revision() == stamp.0 =>
            {
                self.play_order.move_queued(from, to);
            }
            Some(Action::MoveSource { key, neighbour })
                if self.queue_ui.stamp == Some(stamp) && self.play_order.revision() == stamp.0 =>
            {
                self.move_upcoming_source(key, neighbour);
            }
            Some(Action::Clear) => {
                self.play_order.clear_queued();
                self.prune_queued_tracks();
            }
            Some(Action::Open(page)) => self.open_playing_place(ctx, page),
            Some(Action::Track(action)) => self.handle_track_action(ctx, *action),
            Some(Action::PlayPrepared(key)) => {
                self.start_prepared_mix(ctx, Some(key));
            }
            Some(Action::MovePrepared { from, to }) => self.move_prepared_mix(from, to),
            _ => {}
        }
        close
    }

    /// Reorders what plays next from the source: the shuffle's picks, or
    /// this session's copy of the source list. The library and the open
    /// playlist themselves keep their order.
    fn move_upcoming_source(&mut self, key: TrackKey, neighbour: row_drag::Neighbour<TrackKey>) {
        if self.play_order.shuffle() {
            let (other, after) = match neighbour {
                row_drag::Neighbour::After(other) => (other, true),
                row_drag::Neighbour::Before(other) => (other, false),
            };
            self.play_order.move_remaining(key, other, after);
            return;
        }
        if self.play_queue.is_none() {
            self.play_queue = Some(self.library.tracks.clone());
            self.queue_origin.get_or_insert_with(|| "library".into());
        }
        if let Some(queue) = &mut self.play_queue
            && row_drag::apply(queue, Track::key, key, neighbour)
        {
            // The drawer's row lookup follows the view revision.
            self.track_view_cache.invalidate();
            self.synchronize_order();
        }
    }

    fn queue_row(
        &mut self,
        ui: &mut egui::Ui,
        track: &Track,
        queued_id: Option<u64>,
        current: bool,
    ) -> Option<Action> {
        let (rect, response) = ui.allocate_exact_size(
            egui::vec2(ui.available_width(), 50.0),
            if self.row_drag_enabled {
                Sense::click_and_drag()
            } else {
                Sense::click()
            },
        );
        if self.row_drag_enabled && response.drag_started_by(egui::PointerButton::Primary) {
            self.row_drag_started = Some(rect);
        }
        let hovered = response.contains_pointer();
        if hovered {
            ui.painter().rect_filled(rect, 8.0, theme::selected());
        }
        let unplayable = self.unplayable(track);
        let cover = egui::Rect::from_center_size(
            rect.left_center() + egui::vec2(22.0, 0.0),
            egui::vec2(36.0, 36.0),
        );
        ui.scope_builder(egui::UiBuilder::new().max_rect(cover), |ui| {
            let url = crate::covers::cover_lookup::cover(track);
            let shown = self.covers.show(ui, url.as_deref(), 36.0);
            crate::ui::queue_flight::note_cover(ui.ctx(), track.key(), shown.rect, url.as_deref());
            // An added entry: a track just added lands right on it.
            if let Some(id) = queued_id
                && ui.clip_rect().contains_rect(shown.rect)
            {
                crate::ui::queue_flight::note_queue_row(ui.ctx(), track.key(), id, shown.rect);
            }
        });
        let play = ui.interact(cover, ui.id().with("queue-row-play"), Sense::click());
        if hovered || play.hovered() {
            ui.painter()
                .rect_filled(cover, 6.0, Color32::from_black_alpha(165));
            icons::play_pause(
                ui.painter(),
                ui.id().with("queue-row-play-pause"),
                cover.shrink(9.0),
                current && self.shows_pause(),
                Color32::WHITE,
            );
        }
        let mut action = None;
        let mut menu_target = None;
        // In one column with the playing track's; the cross of an added track
        // takes its place under the pointer.
        let duration = egui::Rect::from_min_max(
            egui::pos2(rect.right() - 40.0, rect.top()),
            egui::pos2(rect.right() - 5.0, rect.bottom()),
        );
        let remove = egui::Rect::from_center_size(duration.center(), egui::vec2(26.0, 28.0));
        let mut remove_hovered = false;
        let mut remove_shown = false;
        if let Some(id) = queued_id {
            let response = ui.interact(remove, ui.id().with("queue-row-remove"), Sense::click());
            remove_hovered = response.contains_pointer();
            remove_shown = hovered || response.hovered() || response.has_focus();
            if remove_shown {
                icons::paint(
                    ui.painter(),
                    egui::Rect::from_center_size(remove.center(), egui::Vec2::splat(13.0)),
                    Icon::Close,
                    theme::muted(),
                );
            }
            if response
                .on_hover_text(self.language.text("Убрать из очереди", "Remove from queue"))
                .clicked()
            {
                action = Some(Action::Remove(id));
            }
        }
        // Unseen, not left out: the widgets after it keep their ids.
        let time_color = if remove_shown {
            Color32::TRANSPARENT
        } else {
            theme::muted()
        };
        ui.put(
            duration,
            egui::Label::new(
                RichText::new(track.duration_label())
                    .small()
                    .color(time_color),
            )
            .truncate()
            .selectable(false),
        );
        let metadata = egui::Rect::from_min_max(
            egui::pos2(cover.right() + 8.0, rect.top() + 7.0),
            egui::pos2(duration.left() - 4.0, rect.bottom() - 7.0),
        );
        ui.scope_builder(
            egui::UiBuilder::new()
                .max_rect(metadata)
                .layout(Layout::top_down(Align::Min)),
            |ui| {
                ui.set_clip_rect(ui.clip_rect().intersect(metadata));
                ui.set_width(metadata.width().max(0.0));
                ui.spacing_mut().item_spacing.y = 1.0;
                // From the title's capitals to the artists' baseline, the
                // same space above and below inside the cover, as in the
                // track lists.
                let title_font = egui::FontId::new(13.0, theme::semibold());
                let artist_font = egui::FontId::proportional(12.0);
                let (cap, title_height, baseline) = ui.fonts_mut(|fonts| {
                    let title_height = fonts.row_height(&title_font);
                    let mut ink = |font: &egui::FontId| {
                        fonts
                            .layout_no_wrap("H".to_owned(), font.clone(), Color32::WHITE)
                            .mesh_bounds
                    };
                    (
                        ink(&title_font).top(),
                        title_height,
                        ink(&artist_font).bottom(),
                    )
                });
                let artists_baseline = title_height + ui.spacing().item_spacing.y + baseline;
                ui.add_space(((metadata.height() - cap - artists_baseline) * 0.5).max(0.0));
                ui.add(
                    egui::Label::new(theme::track_title(
                        track,
                        if unplayable {
                            theme::muted()
                        } else if current {
                            theme::accent()
                        } else {
                            ui.visuals().text_color()
                        },
                        egui::FontId::new(13.0, theme::semibold()),
                    ))
                    .truncate()
                    .selectable(false),
                );
                let badge = theme::explicit_badge(ui.ctx(), Some(track), 12.0);
                let (clicked, secondary) = theme::badged_line(ui, badge, |ui| {
                    detail_ui::artist_links_clicks(
                        ui,
                        &track.artists,
                        &track.artist,
                        egui::FontId::proportional(12.0),
                    )
                });
                if let Some(artist) = clicked {
                    action = Some(Action::Track(Box::new(TrackAction::Artist(artist))));
                }
                if let Some(artist) = secondary {
                    menu_target = Some(track_menu::Target::Artist(artist));
                }
            },
        );
        if let Some(menu) = self.track_popup(ui, &response, rect, track, menu_target) {
            action = Some(Action::Track(Box::new(menu)));
        }
        if action.is_none()
            && !remove_hovered
            && (play.clicked()
                || if self.double_click_to_play {
                    response.double_clicked()
                } else {
                    response.clicked()
                })
        {
            action = Some(Action::Play(0));
        }
        release_pointer_focus(&play);
        release_pointer_focus(&response);
        action
    }
}
