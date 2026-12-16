//! Local music in the app: the switch and the folder in the settings, the
//! scanner's updates, and «Локальные треки», a playlist of the tracks found
//! in the folder, among the sidebar's collections. The folder is scanned
//! again only when the system reports a change in it
//! (`local_music::Library`); paths never reach the log. Local tracks can be
//! saved to My music on this computer: they stand above VK's tracks there.
use super::*;
use std::path::PathBuf;

/// Where the folder's scan stands.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum Scan {
    #[default]
    Idle,
    Scanning,
    Missing,
    Done {
        unreadable: usize,
        capped: bool,
    },
}

#[derive(Default)]
pub(super) struct LocalMusic {
    pub(super) enabled: bool,
    /// The chosen folder; empty for the system's Music.
    pub(super) dir: String,
    pub(super) save_failed: bool,
    library: Option<crate::audio::local_music::Library>,
    pub(super) tracks: Arc<[Track]>,
    /// The tracks' album tags, by key.
    pub(super) albums: Arc<crate::audio::local_music::Albums>,
    pub(super) scan: Scan,
    pick: Option<mpsc::Receiver<Option<PathBuf>>>,
    /// The sidebar's collections with this row among them, and the row's
    /// subtitle they were made with (`refresh_local_sidebar`).
    pub(super) sidebar: Option<(String, Vec<crate::ui::playlist_ui::PlaylistItem>)>,
    pub(super) sidebar_dirty: bool,
    /// Local tracks saved to My music, newest first, and the same as a set.
    pub(super) likes: Vec<crate::audio::local_music::Like>,
    liked: HashSet<(i64, i64)>,
    likes_revision: u64,
    /// My music with the saved local files above VK's tracks, and what it
    /// was made from (`refresh_library_view`).
    library_view: Vec<Track>,
    library_stamp: Option<LibraryStamp>,
    /// The playlist's own cover: a file name beside the preferences, empty
    /// for the folder.
    pub(super) cover: String,
    pub(super) editor: Option<CoverEditor>,
    /// The playlist's own order, set by dragging its rows; empty for the
    /// folder's (`ordered`).
    pub(super) order: Vec<(i64, i64)>,
    /// A local file to reopen with once the folder is scanned.
    pub(super) resume: Option<crate::audio::playback_resume::Snapshot>,
}

/// The local files' edit window: only the cover can change.
#[derive(Default)]
pub(super) struct CoverEditor {
    preview: Option<egui::TextureHandle>,
    chosen: Option<Vec<u8>>,
    remove: bool,
    picker: Option<
        mpsc::Receiver<
            Result<
                Option<crate::covers::playlist_cover::ChosenCover>,
                crate::covers::playlist_cover::CoverError,
            >,
        >,
    >,
    saving: Option<mpsc::Receiver<Result<String, ()>>>,
    error: Option<String>,
    name: String,
    description: String,
}

/// What My music's view with local files was made from.
#[derive(Clone, Copy, PartialEq, Eq)]
struct LibraryStamp {
    library: (usize, usize),
    revision: u64,
    likes: u64,
    local: (usize, usize),
}

impl LocalMusic {
    pub(super) fn load_from(prefs: &preferences::Snapshot) -> Self {
        let (enabled, dir) = if cfg!(test) {
            (false, String::new())
        } else {
            prefs.local_music()
        };
        let likes = if cfg!(test) {
            Vec::new()
        } else {
            preferences::load_local_likes()
        };
        let cover = if cfg!(test) {
            String::new()
        } else {
            prefs.local_cover()
        };
        let order = if cfg!(test) {
            Vec::new()
        } else {
            preferences::load_local_order()
        };
        Self {
            enabled,
            dir,
            cover,
            order,
            liked: likes.iter().map(|like| like.key).collect(),
            likes,
            ..Self::default()
        }
    }

    /// The folder scanned: the chosen one or the system's Music.
    pub(super) fn folder(&self) -> PathBuf {
        if self.dir.is_empty() {
            crate::audio::downloads::user_dir(crate::audio::downloads::UserDir::Music)
        } else {
            PathBuf::from(&self.dir)
        }
    }
}

impl MusicApp {
    /// The playlist's own cover, when it has one.
    pub(super) fn local_cover_url(&self) -> Option<String> {
        (!self.local.cover.is_empty())
            .then(|| crate::audio::local_music::playlist_cover_url(&self.local.cover))
            .flatten()
    }

    pub(super) fn open_local_cover_editor(&mut self) {
        crate::diagnostics::event("local music", "cover editor opened");
        self.local.editor = Some(CoverEditor {
            name: self
                .language
                .text("Локальные треки", "Local tracks")
                .to_owned(),
            ..CoverEditor::default()
        });
    }

    /// The edit window, while open: change or remove the cover, then save.
    pub(super) fn local_cover_window(&mut self, ctx: &egui::Context) {
        let cover_url = self.local_cover_url();
        let Some(editor) = &mut self.local.editor else {
            return;
        };
        let busy = editor.picker.is_some() || editor.saving.is_some();
        let action = crate::ui::playlist_edit_ui::show(
            ctx,
            &mut self.covers,
            crate::ui::playlist_edit_ui::View {
                language: self.language,
                name: &mut editor.name,
                description: &mut editor.description,
                cover_url: cover_url.as_deref().filter(|_| !editor.remove),
                cover_preview: editor.preview.as_ref(),
                discoverable: None,
                can_change_cover: true,
                can_edit: true,
                loading: false,
                busy,
                picking_cover: editor.picker.is_some(),
                error: editor.error.as_deref(),
                focus_name: false,
                cover_only: true,
            },
        );
        match action {
            Some(crate::ui::playlist_edit_ui::Action::Cancel) if !busy => self.local.editor = None,
            Some(crate::ui::playlist_edit_ui::Action::ChangeCover) => self.choose_local_cover(ctx),
            Some(crate::ui::playlist_edit_ui::Action::RemoveCover) => {
                editor.chosen = None;
                editor.preview = None;
                editor.remove = true;
            }
            Some(crate::ui::playlist_edit_ui::Action::Save) => self.save_local_cover(ctx),
            _ => {}
        }
    }

    fn choose_local_cover(&mut self, ctx: &egui::Context) {
        let language = self.language;
        let Some(editor) = &mut self.local.editor else {
            return;
        };
        if editor.picker.is_some() {
            return;
        }
        let repaint = self.repaint_target.with_context(ctx);
        let (sender, receiver) = mpsc::sync_channel(1);
        if thread::Builder::new()
            .name("vk-local-cover-picker".into())
            .spawn(move || {
                let _ = sender.send(crate::covers::playlist_cover::choose(language));
                repaint.request_repaint();
            })
            .is_ok()
        {
            editor.picker = Some(receiver);
        }
    }

    /// Writes the chosen cover (or removes the cover) off the interface
    /// thread; the window closes once it is done.
    fn save_local_cover(&mut self, ctx: &egui::Context) {
        let Some(editor) = &mut self.local.editor else {
            return;
        };
        if editor.saving.is_some() {
            return;
        }
        let (chosen, remove) = (editor.chosen.clone(), editor.remove);
        if chosen.is_none() && !remove {
            self.local.editor = None;
            return;
        }
        if cfg!(test) {
            return;
        }
        let Some(dir) = crate::audio::local_music::playlist_cover_dir() else {
            editor.error = Some(
                self.language
                    .text("Не удалось сохранить обложку.", "Could not save the cover.")
                    .into(),
            );
            return;
        };
        let repaint = self.repaint_target.with_context(ctx);
        let (sender, receiver) = mpsc::sync_channel(1);
        if let Ok(worker) = thread::Builder::new()
            .name("vk-local-cover-save".into())
            .spawn(move || {
                let result = match chosen {
                    Some(jpeg) => crate::audio::local_music::save_playlist_cover(dir, &jpeg)
                        .map_err(|_| ())
                        .and_then(|name| {
                            preferences::save_local_cover(&name)
                                .map(|()| name)
                                .map_err(|_| ())
                        }),
                    None => {
                        crate::audio::local_music::remove_playlist_covers(dir, None);
                        preferences::save_local_cover("")
                            .map(|()| String::new())
                            .map_err(|_| ())
                    }
                };
                let _ = sender.send(result);
                repaint.request_repaint();
            })
        {
            self.workers.push(worker);
            editor.saving = Some(receiver);
        }
    }

    /// The cover picker's and the save's replies.
    fn poll_local_cover(&mut self, ctx: &egui::Context) {
        let language = self.language;
        let Some(editor) = &mut self.local.editor else {
            return;
        };
        if let Some(receiver) = &editor.picker {
            let result = match receiver.try_recv() {
                Ok(result) => Some(result),
                Err(TryRecvError::Empty) => None,
                Err(TryRecvError::Disconnected) => Some(Ok(None)),
            };
            if let Some(result) = result {
                editor.picker = None;
                match result {
                    Ok(Some(cover)) => {
                        editor.preview = Some(ctx.load_texture(
                            "local-cover-preview",
                            cover.image,
                            egui::TextureOptions::LINEAR,
                        ));
                        editor.chosen = Some(cover.jpeg);
                        editor.remove = false;
                        editor.error = None;
                    }
                    Ok(None) => {}
                    Err(error) => editor.error = Some(error.localize(language).into()),
                }
            }
        }
        if let Some(receiver) = &editor.saving {
            let result = match receiver.try_recv() {
                Ok(result) => Some(result),
                Err(TryRecvError::Empty) => None,
                Err(TryRecvError::Disconnected) => Some(Err(())),
            };
            match result {
                Some(Ok(name)) => {
                    crate::diagnostics::event(
                        "local music",
                        if name.is_empty() {
                            "cover removed"
                        } else {
                            "cover saved"
                        },
                    );
                    self.local.cover = name;
                    self.local.editor = None;
                    self.local.sidebar_dirty = true;
                }
                Some(Err(())) => {
                    crate::diagnostics::event("local music", "cover save failed");
                    editor.saving = None;
                    editor.error = Some(
                        language
                            .text("Не удалось сохранить обложку.", "Could not save the cover.")
                            .into(),
                    );
                }
                None => {}
            }
        }
    }

    /// Whether the local file `key` is saved to My music.
    pub(super) fn local_liked(&self, key: (i64, i64)) -> bool {
        self.local.liked.contains(&key)
    }

    /// Saves a local file to My music or takes it out; kept on this
    /// computer only, written off the interface thread.
    pub(super) fn toggle_local_like(&mut self, ctx: &egui::Context, track: &Track) {
        let key = track.key();
        if !crate::audio::local_music::is_local_key(key) || self.demo {
            return;
        }
        let liked = !self.local.liked.remove(&key);
        if liked {
            // Where My music begins now: newer likes, of VK's tracks or of
            // files, come above it, as in VK.
            let above = self
                .library
                .tracks
                .iter()
                .map(Track::key)
                .find(|key| !crate::audio::local_music::is_local_key(*key));
            let at = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |elapsed| elapsed.as_secs() as i64);
            self.local.liked.insert(key);
            self.local.likes.insert(
                0,
                crate::audio::local_music::Like {
                    key,
                    at,
                    above,
                    after: None,
                },
            );
            if self.local.likes.len() > 20_000
                && let Some(oldest) = self.local.likes.pop()
            {
                self.local.liked.remove(&oldest.key);
            }
        } else {
            self.local.likes.retain(|like| like.key != key);
        }
        self.local.likes_revision = self.local.likes_revision.wrapping_add(1);
        crate::diagnostics::event(
            "local music",
            &format!(
                "{} (count {})",
                if liked { "liked" } else { "unliked" },
                self.local.likes.len()
            ),
        );
        self.track_menu_notice = Some((
            if liked {
                self.language
                    .text("Трек добавлен в мою музыку", "Added to My music")
            } else {
                self.language
                    .text("Трек удалён из моей музыки", "Removed from My music")
            }
            .into(),
            Instant::now() + Duration::from_secs(3),
        ));
        self.save_local_likes();
        self.track_view_cache.invalidate();
        self.sort_cache = None;
        self.refresh_library_view();
        ctx.request_repaint();
    }

    /// The saved local files stand in My music as in `order` (its keys,
    /// VK's tracks and files): each above the next of VK's tracks below it
    /// (or below the last above it at the end), and files at one place in
    /// this order. Kept on this computer.
    pub(super) fn place_local_likes(&mut self, order: &[(i64, i64)]) {
        let local = |key: &(i64, i64)| crate::audio::local_music::is_local_key(*key);
        let mut places = HashMap::new();
        let mut shown = Vec::new();
        for (index, key) in order.iter().enumerate() {
            if !local(key) || !self.local.liked.contains(key) {
                continue;
            }
            let above = order[index + 1..]
                .iter()
                .find(|other| !local(other))
                .copied();
            let after = order[..index]
                .iter()
                .rev()
                .find(|other| !local(other))
                .copied();
            places.insert(*key, (above, if above.is_none() { after } else { None }));
            shown.push(*key);
        }
        if shown.is_empty() {
            return;
        }
        // Files at one place keep the order they were dropped in: the
        // shown ones first, as shown, then the rest as they were.
        let mut likes = std::mem::take(&mut self.local.likes);
        let mut ordered = Vec::with_capacity(likes.len());
        for key in &shown {
            if let Some(index) = likes.iter().position(|like| like.key == *key) {
                let mut like = likes.remove(index);
                (like.above, like.after) = places[key];
                ordered.push(like);
            }
        }
        ordered.extend(likes);
        self.local.likes = ordered;
        self.local.likes_revision = self.local.likes_revision.wrapping_add(1);
        crate::diagnostics::event("local music", "liked files moved");
        self.save_local_likes();
        self.refresh_library_view();
    }

    /// Shows the scanned folder in the system's file manager, off the UI
    /// thread. The path never reaches the log.
    fn open_local_folder(&mut self) {
        if cfg!(test) {
            return;
        }
        let folder = self.local.folder();
        if let Ok(worker) = thread::Builder::new()
            .name("vk-local-folder-open".into())
            .spawn(move || {
                let opened = folder.is_dir() && open::that(&folder).is_ok();
                crate::diagnostics::event(
                    "local music",
                    if opened {
                        "folder opened"
                    } else {
                        "folder not opened"
                    },
                );
            })
        {
            self.workers.push(worker);
        }
    }

    /// Reopens with the local file playing at the last exit, once the scan
    /// has it: paused at its place, in the queue it played from. Something
    /// played meanwhile, local music off or the file gone drops it.
    pub(super) fn resume_local_file(&mut self) {
        let Some(saved) = &self.local.resume else {
            return;
        };
        if !self.local.enabled || self.playing.is_some() {
            self.local.resume = None;
            return;
        }
        let key = saved.track.key();
        let Some(track) = self
            .local
            .tracks
            .iter()
            .find(|track| track.key() == key)
            .cloned()
        else {
            if matches!(self.local.scan, Scan::Done { .. }) {
                self.local.resume = None;
            }
            return;
        };
        let mut saved = self.local.resume.take().unwrap();
        saved.track = track;
        let queue = saved.queue.get_or_insert_with(Default::default);
        // The sources of local files are kept on this computer, not in the
        // saved queue: the folder, or My music with the saved files.
        if queue.origin == "local" {
            queue.tracks = self.local.tracks.to_vec();
        } else if queue.origin == "library"
            && let Some(view) = self.local_library_view()
            && view.iter().any(|track| track.key() == key)
        {
            queue.tracks = view.to_vec();
        }
        crate::diagnostics::event("local music", "playback resumed");
        self.resume_saved(saved);
    }

    /// The local files' page in its own order, with nothing filtered or
    /// sorted: its rows may be dragged.
    pub(super) fn local_reorderable(&self) -> bool {
        self.page == MusicPage::LocalFiles
            && self.local.enabled
            && self.filter.trim().is_empty()
            && !self.current_sort().active()
    }

    /// A row of the local files dropped at a new place: kept on this
    /// computer only, nothing is asked of VK.
    pub(super) fn reorder_local_files(&mut self, ctx: &egui::Context, moved: row_drag::Move) {
        if !self.local_reorderable() {
            return;
        }
        let mut tracks = self.local.tracks.to_vec();
        let Some(key) = tracks.get(moved.from).map(Track::key) else {
            return;
        };
        let last = tracks.len() - 1;
        let Some(neighbour) = moved.neighbour(|row| tracks[row.min(last)].key()) else {
            return;
        };
        if !row_drag::apply(&mut tracks, Track::key, key, neighbour) {
            return;
        }
        self.local.order = tracks.iter().map(Track::key).collect();
        self.local.tracks = tracks.into();
        self.track_view_cache.invalidate();
        self.sort_cache = None;
        if self.queue_origin.as_deref() == Some("local") {
            self.replace_play_queue_from(Some(self.local.tracks.to_vec()), "local".into());
        }
        crate::diagnostics::event("local music", "file moved");
        self.save_local_order();
        ctx.request_repaint();
    }

    fn save_local_order(&mut self) {
        if cfg!(test) {
            return;
        }
        let order = self.local.order.clone();
        if let Ok(worker) = thread::Builder::new()
            .name("vk-local-order-save".into())
            .spawn(move || {
                if preferences::save_local_order(&order).is_err() {
                    crate::diagnostics::event("local music", "order save failed");
                }
            })
        {
            self.workers.push(worker);
        }
    }

    fn save_local_likes(&mut self) {
        if cfg!(test) {
            return;
        }
        let likes = self.local.likes.clone();
        if let Ok(worker) = thread::Builder::new()
            .name("vk-local-likes-save".into())
            .spawn(move || {
                if preferences::save_local_likes(&likes).is_err() {
                    crate::diagnostics::event("local music", "likes save failed");
                }
            })
        {
            self.workers.push(worker);
        }
    }

    fn library_stamp(&self) -> LibraryStamp {
        LibraryStamp {
            library: (
                self.library.tracks.as_ptr() as usize,
                self.library.tracks.len(),
            ),
            revision: self.track_view_cache.revision(),
            likes: self.local.likes_revision,
            local: (
                self.local.tracks.as_ptr() as usize,
                usize::from(self.local.enabled) + 2 * self.local.tracks.len(),
            ),
        }
    }

    /// My music with the saved local files among VK's tracks, each where
    /// My music began when it was liked (above the track first then, or,
    /// when that track is gone, by the date VK gives its tracks); made
    /// again only when the library, the likes or the folder change.
    pub(super) fn refresh_library_view(&mut self) {
        let stamp = self.library_stamp();
        if self.local.library_stamp == Some(stamp) {
            return;
        }
        self.local.library_stamp = Some(stamp);
        self.local.library_view.clear();
        if !self.local.enabled || self.local.likes.is_empty() {
            return;
        }
        let found: HashMap<_, _> = self
            .local
            .tracks
            .iter()
            .filter(|track| self.local.liked.contains(&track.key()))
            .map(|track| (track.key(), track))
            .collect();
        if found.is_empty() {
            return;
        }
        let library = &self.library.tracks;
        let positions: HashMap<_, _> = library
            .iter()
            .enumerate()
            .map(|(index, track)| (track.key(), index))
            .collect();
        let dated = library.iter().any(|track| track.added.is_some());
        // Before which of VK's tracks each goes (its length: after all).
        let mut placed: Vec<(usize, Track)> = Vec::with_capacity(found.len());
        for like in &self.local.likes {
            let Some(track) = found.get(&like.key) else {
                continue;
            };
            let slot = match (
                like.above.and_then(|above| positions.get(&above)),
                like.after.and_then(|after| positions.get(&after)),
            ) {
                (Some(index), _) => *index,
                (None, Some(index)) => index + 1,
                (None, None) => match () {
                    () if dated && like.at > 0 => library
                        .iter()
                        .position(|track| track.added.is_some_and(|added| added < like.at))
                        .unwrap_or(library.len()),
                    // Liked before anything was in My music: its top.
                    () if like.above.is_none() && like.after.is_none() => 0,
                    // Its track is not loaded yet, or gone: after what is.
                    () => library.len(),
                },
            };
            // The date it was saved to My music, as VK's tracks show theirs.
            let mut track = (*track).clone();
            if like.at > 0 {
                track.added = Some(like.at);
            }
            placed.push((slot, track));
        }
        // Newest first among those at one place, as the likes are kept.
        placed.sort_by_key(|(slot, _)| *slot);
        let mut view = Vec::with_capacity(library.len() + placed.len());
        let mut next = placed.iter().peekable();
        for (index, track) in library.iter().enumerate() {
            while let Some((_, local)) = next.next_if(|(slot, _)| *slot <= index) {
                view.push(local.clone());
            }
            view.push(track.clone());
        }
        view.extend(next.map(|(_, local)| local.clone()));
        self.local.library_view = view;
    }

    /// My music with local files in it, while it is up to date with them.
    pub(super) fn local_library_view(&self) -> Option<&[Track]> {
        (!self.local.library_view.is_empty()
            && self.local.library_stamp == Some(self.library_stamp()))
        .then_some(self.local.library_view.as_slice())
    }

    /// How many saved local files My music shows among VK's tracks.
    pub(super) fn local_liked_shown(&self) -> usize {
        self.local_library_view().map_or(0, |view| {
            view.len().saturating_sub(self.library.tracks.len())
        })
    }

    /// Starts the scan once local music is on, and takes in what the scan
    /// and the folder picker found. Called every background tick: with
    /// nothing new it only looks into two channels.
    pub(super) fn poll_local_music(&mut self, ctx: &egui::Context) {
        self.poll_local_cover(ctx);
        if let Some(receiver) = &self.local.pick {
            match receiver.try_recv() {
                Ok(picked) => {
                    self.local.pick = None;
                    if let Some(path) = picked.filter(|path| path.is_absolute()) {
                        crate::diagnostics::event("local music", "folder chosen");
                        self.set_local_music(true, path.to_string_lossy().into_owned());
                    }
                }
                Err(TryRecvError::Disconnected) => self.local.pick = None,
                Err(TryRecvError::Empty) => {}
            }
        }
        if !self.local.enabled || self.demo || cfg!(test) {
            return;
        }
        if self.local.library.is_none() {
            let repaint = self.repaint_target.with_context(ctx);
            self.local.library =
                crate::audio::local_music::Library::start(self.local.folder(), move || {
                    repaint.request_repaint()
                });
        }
        let Some(library) = &self.local.library else {
            return;
        };
        for update in library.poll() {
            match update {
                crate::audio::local_music::Update::Scanning => self.local.scan = Scan::Scanning,
                crate::audio::local_music::Update::Missing => {
                    self.local.scan = Scan::Missing;
                    self.local.resume = None;
                    self.local.tracks = Arc::default();
                    self.track_view_cache.invalidate();
                }
                crate::audio::local_music::Update::Done {
                    tracks,
                    albums,
                    unreadable,
                    capped,
                } => {
                    self.local.scan = Scan::Done { unreadable, capped };
                    self.local.tracks = ordered(tracks, &self.local.order);
                    self.local.albums = albums;
                    self.track_view_cache.invalidate();
                    self.sort_cache = None;
                    self.resume_local_file();
                }
            }
        }
    }

    /// Turns local music on or off, or moves it to `dir`: saved at once,
    /// and the folder scanned anew.
    pub(super) fn set_local_music(&mut self, enabled: bool, dir: String) {
        let moved = dir != self.local.dir;
        self.local.sidebar_dirty = true;
        self.local.enabled = enabled;
        self.local.dir = dir;
        self.local.save_failed = !cfg!(test)
            && preferences::save_local_music(self.local.enabled, &self.local.dir).is_err();
        crate::diagnostics::event(
            "local music",
            if enabled {
                if moved { "on, folder changed" } else { "on" }
            } else {
                "off"
            },
        );
        if !enabled || moved {
            self.restart_local_scan();
        }
        if !enabled {
            self.local.tracks = Arc::default();
            self.local.scan = Scan::Idle;
            self.track_view_cache.invalidate();
        }
    }

    /// Plays the local files from the sidebar row, in order or shuffled.
    pub(super) fn play_local_files(&mut self, ctx: &egui::Context, shuffle: bool) {
        let tracks = self.local.tracks.to_vec();
        if tracks.is_empty() {
            self.navigate_music(ctx, MusicPage::LocalFiles);
            return;
        }
        self.leave_mix();
        if shuffle {
            let keys: Vec<_> = tracks.iter().map(Track::key).collect();
            self.play_order.set_shuffle(true, &keys, None);
            self.save_playback_modes();
        }
        self.start_queue_from(ctx, tracks, "local".into());
    }

    /// Drops the running scan and its watch; the next tick starts anew.
    pub(super) fn restart_local_scan(&mut self) {
        self.local.library = None;
        self.local.scan = Scan::Idle;
    }

    pub(super) fn choose_local_dir(&mut self, ctx: &egui::Context) {
        if self.local.pick.is_some() {
            return;
        }
        let start = self.local.folder();
        let title = self.language.text("Папка с музыкой", "Folder with music");
        let (sender, receiver) = mpsc::sync_channel(1);
        let repaint = self.repaint_target.with_context(ctx);
        if let Ok(worker) = thread::Builder::new()
            .name("vk-local-folder".into())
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
            self.local.pick = Some(receiver);
        }
    }

    /// A local track's album tag.
    pub(super) fn local_album(&self, track: &Track) -> Option<&str> {
        crate::audio::local_music::is_local(track)
            .then(|| self.local.albums.get(&track.key()))
            .flatten()
            .map(String::as_str)
    }

    /// The sidebar row's subtitle: what the folder holds.
    pub(super) fn local_row_subtitle(&self) -> String {
        let language = self.language;
        match self.local.scan {
            Scan::Idle | Scan::Scanning if self.local.tracks.is_empty() => language
                .text("Ищем треки…", "Looking for tracks…")
                .to_owned(),
            Scan::Missing => language
                .text("Папка не найдена", "Folder not found")
                .to_owned(),
            // Like a playlist of the account's own: its VK page's name.
            _ => self
                .session
                .as_ref()
                .map(|session| session.profile.display_name())
                .filter(|name| !name.is_empty())
                .unwrap_or_else(|| {
                    crate::vk::release_info::counted(
                        self.local.tracks.len() as u64,
                        language,
                        ["трек", "трека", "треков"],
                        ["track", "tracks"],
                    )
                }),
        }
    }

    pub(super) fn local_music_settings(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let language = self.language;
        let mut enabled = self.local.enabled;
        if theme::switch(
            ui,
            &mut enabled,
            language.text("Локальная музыка", "Local music"),
        )
        .changed()
        {
            let dir = self.local.dir.clone();
            self.set_local_music(enabled, dir);
        }
        ui.label(
            RichText::new(language.text(
                "Треки из папки на этом компьютере — плейлист «Локальные треки» в библиотеке. Папка проверяется снова, только когда в ней что-то меняется.",
                "Tracks from a folder on this computer, as the Local tracks playlist in your library. The folder is looked at again only when something in it changes.",
            ))
            .small()
            .color(theme::muted()),
        );
        ui.add_space(4.0);
        ui.add_enabled_ui(self.local.enabled, |ui| {
            let shown = self.local.folder();
            ui.add(
                egui::Label::new(RichText::new(shown.to_string_lossy()).monospace())
                    .truncate()
                    .selectable(false),
            )
            .on_hover_text(shown.to_string_lossy());
            ui.horizontal(|ui| {
                if ui
                    .add_enabled(
                        self.local.pick.is_none(),
                        egui::Button::new(language.text("Изменить…", "Change…")),
                    )
                    .clicked()
                {
                    self.choose_local_dir(ctx);
                }
                if ui
                    .add_enabled(
                        !self.local.dir.is_empty(),
                        egui::Button::new(language.text("По умолчанию", "Default")),
                    )
                    .on_hover_text(
                        language.text("Системная папка «Музыка»", "The system's Music folder"),
                    )
                    .clicked()
                {
                    self.set_local_music(true, String::new());
                }
            });
        });
        if self.local.save_failed {
            ui.colored_label(
                theme::error(),
                language.text(
                    "Не удалось сохранить настройку.",
                    "Could not save the preference.",
                ),
            );
        }
    }

    /// «Локальные треки»: a playlist's header and its track list.
    pub(super) fn local_files_content(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        let language = self.language;
        let page = self.page.clone();
        // The same top row as a playlist's page.
        ui.horizontal(|ui| {
            if icons::compact_button(
                ui,
                Icon::ArrowLeft,
                language.text("Назад", "Back"),
                !self.back_history.is_empty(),
                false,
            )
            .clicked()
            {
                self.go_back(&ctx);
            }
            ui.label(
                RichText::new(language.text("Вернуться назад", "Go back"))
                    .small()
                    .color(theme::muted()),
            );
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if icons::compact_button(
                    ui,
                    Icon::Refresh,
                    language.text("Обновить", "Refresh"),
                    self.local.enabled && self.local.scan != Scan::Scanning,
                    false,
                )
                .clicked()
                {
                    crate::diagnostics::event("local music", "rescan requested");
                    self.restart_local_scan();
                }
            });
        });
        if self.page != page {
            return;
        }
        ui.add_space(12.0);
        let tracks = self.local.tracks.clone();
        let active = self.shows_pause();
        let current = self
            .playing
            .as_ref()
            .is_some_and(|playing| tracks.iter().any(|track| track.key() == playing.key()));
        let playing = active && current;
        let folder = self.local.folder().to_string_lossy().into_owned();
        let cover_url = self.local_cover_url();
        let mut action = None;
        let mut track_action = None;
        theme::fade_next_scroll_bar();
        theme::scroll_area(
            ui,
            egui::ScrollArea::vertical()
                .id_salt("local-files")
                .auto_shrink([false, false]),
            |ui| {
                action = detail_ui::local_header(
                    ui,
                    &mut self.covers,
                    detail_ui::AlbumView {
                        cover_key: None,
                        language,
                        title: language.text("Локальные треки", "Local tracks"),
                        artists: &[],
                        creator: None,
                        image_url: cover_url.as_deref(),
                        subtitle: &folder,
                        track_count: tracks.len(),
                        loading: self.local.scan == Scan::Scanning && tracks.is_empty(),
                        playing,
                        // Only its cover: the pencil opens that.
                        can_edit_playlist: true,
                        follow: None,
                        mix: false,
                    },
                );
                ui.add_space(20.0);
                detail_ui::tracks_heading(ui, language, Some(tracks.len()));
                ui.add_space(8.0);
                if tracks.is_empty() {
                    self.local_files_empty(ui);
                    return;
                }
                if let Scan::Done { unreadable, capped } = self.local.scan
                    && (unreadable > 0 || capped)
                {
                    let mut notes = Vec::new();
                    if unreadable > 0 {
                        notes.push(crate::vk::release_info::counted(
                            unreadable as u64,
                            language,
                            [
                                "файл не читается",
                                "файла не читаются",
                                "файлов не читаются",
                            ],
                            ["file could not be read", "files could not be read"],
                        ));
                    }
                    if capped {
                        notes.push(
                            language
                                .text(
                                    "показаны первые 20 000 треков",
                                    "showing the first 20,000 tracks",
                                )
                                .to_owned(),
                        );
                    }
                    theme::inset_heading(ui, |ui| {
                        ui.label(
                            RichText::new(notes.join(" · "))
                                .small()
                                .color(theme::muted()),
                        )
                    });
                    ui.add_space(4.0);
                }
                ui.spacing_mut().item_spacing.y = 4.0;
                let show_date = track_sort::Extra {
                    album: true,
                    date: tracks.iter().any(|track| track.added.is_some()),
                };
                let sort = self.current_sort();
                let index_width = track_index_width(ui, tracks.len());
                if let Some(column) = track_sort::header(
                    ui,
                    language,
                    sort,
                    show_date,
                    index_width,
                    false,
                    download_app::controls_width(self.list_buttons()),
                ) {
                    self.set_sort(column);
                    ui.ctx().request_repaint();
                }
                let shuffle = track_sort::shuffle_row(ui, language, index_width);
                let sort = self.current_sort();
                let sorted = sort.active().then(|| {
                    track_sort::order(&tracks, 0..tracks.len(), sort)
                        .into_iter()
                        .map(|index| tracks[index].clone())
                        .collect::<Vec<_>>()
                });
                track_action = self.clipped_track_rows(
                    ui,
                    sorted.as_deref().unwrap_or(&tracks),
                    1,
                    active,
                    "local-track-rows",
                    show_date,
                    sorted.is_none() && self.local_reorderable(),
                );
                if shuffle {
                    track_action = Some(TrackAction::Shuffle);
                }
            },
        );
        if let Some(action) = track_action {
            self.handle_track_action(&ctx, action);
            return;
        }
        match action {
            Some(detail_ui::Action::OpenLocalFolder) => self.open_local_folder(),
            Some(detail_ui::Action::EditPlaylist) => self.open_local_cover_editor(),
            Some(detail_ui::Action::Play) if current => self.toggle_playback(&ctx),
            Some(detail_ui::Action::Play | detail_ui::Action::Shuffle) if !tracks.is_empty() => {
                self.leave_mix();
                if matches!(action, Some(detail_ui::Action::Shuffle)) {
                    let keys: Vec<_> = tracks.iter().map(Track::key).collect();
                    self.play_order.set_shuffle(true, &keys, None);
                    self.save_playback_modes();
                }
                self.start_queue(&ctx, tracks.to_vec());
            }
            _ => {}
        }
    }

    /// The buttons beside the tracks of the open list: on the local files'
    /// page only the heart, the one that needs no VK.
    pub(super) fn list_buttons(&self) -> crate::ui::track_buttons::Set {
        if self.page == MusicPage::LocalFiles {
            local_buttons(self.track_buttons_lists)
        } else {
            self.track_buttons_lists
        }
    }

    fn local_files_empty(&mut self, ui: &mut egui::Ui) {
        let language = self.language;
        let ctx = ui.ctx().clone();
        theme::inset_heading(ui, |ui| {
            ui.vertical(|ui| {
                match self.local.scan {
                    _ if !self.local.enabled => {
                        ui.label(
                            language.text("Локальная музыка выключена.", "Local music is off."),
                        );
                    }
                    Scan::Idle | Scan::Scanning => {
                        ui.horizontal(|ui| {
                            ui.label(language.text("Ищем треки…", "Looking for tracks…"));
                            ui.spinner();
                        });
                    }
                    Scan::Missing => {
                        ui.label(language.text(
                            "Папка не найдена. Выберите другую.",
                            "The folder is not there. Choose another one.",
                        ));
                    }
                    Scan::Done { .. } => {
                        ui.label(language.text(
                            "В папке нет треков MP3, FLAC, M4A, AAC, OGG или WAV.",
                            "The folder has no MP3, FLAC, M4A, AAC, OGG or WAV tracks.",
                        ));
                    }
                }
                ui.add_space(8.0);
                if ui
                    .add_enabled(
                        self.local.pick.is_none(),
                        egui::Button::new(language.text("Выбрать папку…", "Choose folder…")),
                    )
                    .clicked()
                {
                    self.choose_local_dir(&ctx);
                }
            })
            .response
        });
    }
}

/// Of `buttons`, those a local file has: only the heart.
/// The scanned files in the playlist's own order: those it names in that
/// order, files new since then after them in the folder's order.
pub(super) fn ordered(tracks: Arc<[Track]>, order: &[(i64, i64)]) -> Arc<[Track]> {
    if order.is_empty() {
        return tracks;
    }
    let place: HashMap<_, _> = order
        .iter()
        .enumerate()
        .map(|(index, key)| (*key, index))
        .collect();
    let mut sorted = tracks.to_vec();
    sorted.sort_by_key(|track| place.get(&track.key()).copied().unwrap_or(usize::MAX));
    sorted.into()
}

pub(super) fn local_buttons(
    buttons: crate::ui::track_buttons::Set,
) -> crate::ui::track_buttons::Set {
    use crate::ui::track_buttons::{Button, Set};
    Set::from_bits(0).with(Button::Like, buttons.has(Button::Like))
}

#[cfg(test)]
mod tests;
