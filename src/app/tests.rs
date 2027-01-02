use super::*;

#[test]
fn in_the_tray_playing_wakes_for_the_track_end_or_seldom() {
    let secs = |duration: std::time::Duration| duration.as_secs_f64();
    assert_eq!(secs(unseen_wake(10.2, 180.0)), UNSEEN_WAKE);
    assert_eq!(secs(unseen_wake(10.2, 0.0)), UNSEEN_WAKE);
    assert!((secs(unseen_wake(179.5, 180.0)) - 0.52).abs() < 1e-9);
    assert_eq!(secs(unseen_wake(181.0, 180.0)), 0.05);
}

#[test]
fn playing_wakes_only_for_visible_changes_and_the_track_end() {
    let secs = |wait: std::time::Duration| wait.as_secs_f64();
    // A 3-minute track on a wide bar: the next second, at most twice a
    // second for the bar, never the old ten times a second.
    let wait = secs(playing_wake(10.2, 180.0, 750.0));
    assert!((0.5..=0.81).contains(&wait), "{wait}");
    assert!(secs(playing_wake(10.0, 180.0, 750.0)) >= 0.5);
    // A long track on a narrow bar still updates the elapsed seconds.
    assert!(secs(playing_wake(10.0, 3600.0, 100.0)) <= 1.01);
    // The end is caught right after it comes.
    let wait = secs(playing_wake(179.9, 180.0, 750.0));
    assert!((0.05..=0.13).contains(&wait), "{wait}");
    assert!((secs(playing_wake(181.0, 180.0, 750.0)) - 0.05).abs() < 1e-9);
    // An unknown length is checked often.
    assert!(secs(playing_wake(5.5, 0.0, 750.0)) <= 0.25);
}
use crate::vk::api::MixPage;

struct SeekIntentHarness {
    context: egui::Context,
    preview: Option<f64>,
    position: f64,
    displayed: f64,
    commits: Vec<f64>,
    tick: u32,
    focused: bool,
    enabled: bool,
}

impl SeekIntentHarness {
    fn new() -> Self {
        Self {
            context: egui::Context::default(),
            preview: None,
            position: 10.0,
            displayed: 10.0,
            commits: Vec::new(),
            tick: 0,
            focused: true,
            enabled: true,
        }
    }

    fn frame(&mut self, events: Vec<egui::Event>) -> egui::Response {
        self.tick += 1;
        self.displayed = self.preview.unwrap_or(self.position);
        let context = self.context.clone();
        let mut response = None;
        let mut output = context.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(320.0, 100.0),
                )),
                time: Some(f64::from(self.tick) * 0.1),
                focused: self.focused,
                events,
                ..Default::default()
            },
            |ui| {
                let result = ui
                    .add_enabled_ui(self.enabled, |ui| {
                        seek_bar::show(
                            ui,
                            &mut self.displayed,
                            seek_bar::Progress {
                                duration: 100.0,
                                width: 240.0,
                                label: "Synthetic seek",
                                loading: false,
                                dimmed: false,
                            },
                        )
                    })
                    .inner;
                if let Some(target) = seek_commit(&mut self.preview, self.displayed, 100.0, &result)
                {
                    self.position = target;
                    self.commits.push(target);
                }
                response = Some(result);
            },
        );
        output.textures_delta.clear();
        response.unwrap()
    }

    fn warm(&mut self) -> egui::Response {
        self.frame(Vec::new());
        self.frame(Vec::new())
    }
}

fn seek_pointer(position: egui::Pos2, pressed: bool) -> Vec<egui::Event> {
    vec![
        egui::Event::PointerMoved(position),
        egui::Event::PointerButton {
            pos: position,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        },
    ]
}

#[test]
fn seeking_previews_press_hold_and_drag_but_commits_only_once_on_release() {
    let mut gesture = SeekIntentHarness::new();
    let rect = gesture.warm().rect;
    let point = |fraction| {
        egui::pos2(
            rect.left() + 8.0 + (rect.width() - 16.0) * fraction,
            rect.center().y,
        )
    };
    let pressed = gesture.frame(seek_pointer(point(0.25), true));
    assert!(pressed.is_pointer_button_down_on());
    assert!(
        !pressed.dragged(),
        "Press must cover the pre-drag decision frame"
    );
    assert!((gesture.displayed - 25.0).abs() < 1e-5);
    assert!(gesture.preview.is_some());
    assert!(gesture.commits.is_empty());
    gesture.frame(Vec::new());
    assert!(gesture.commits.is_empty());
    for fraction in [0.4, 0.6, 0.8] {
        let moved = gesture.frame(vec![egui::Event::PointerMoved(point(fraction))]);
        assert!(moved.dragged());
        assert!((gesture.displayed - f64::from(fraction) * 100.0).abs() < 1e-5);
        assert!(gesture.commits.is_empty());
    }
    let released = gesture.frame(seek_pointer(point(0.8), false));
    assert!(released.drag_stopped());
    assert!(
        !released.changed(),
        "An unchanged release must still commit its preview"
    );
    assert_eq!(gesture.commits.len(), 1);
    assert!((gesture.commits[0] - 80.0).abs() < 1e-5);
    assert!(gesture.preview.is_none());
    gesture.frame(Vec::new());
    assert_eq!(gesture.commits.len(), 1);
}

#[test]
fn seek_click_and_outside_release_commit_the_final_pointer_once() {
    for outside in [false, true] {
        for had_drag_frame in [false, true] {
            let mut gesture = SeekIntentHarness::new();
            let rect = gesture.warm().rect;
            let start = egui::pos2(rect.center().x, rect.center().y);
            gesture.frame(seek_pointer(start, true));
            assert!(gesture.commits.is_empty());
            if had_drag_frame {
                gesture.frame(vec![egui::Event::PointerMoved(
                    start + egui::vec2(40.0, 0.0),
                )]);
                assert!(gesture.commits.is_empty());
            }
            let end = if outside {
                egui::pos2(rect.right() + 30.0, rect.center().y)
            } else {
                start
            };
            gesture.frame(seek_pointer(end, false));
            assert_eq!(gesture.commits.len(), 1);
            let expected = if outside { 100.0 } else { 50.0 };
            assert!((gesture.commits[0] - expected).abs() < 1e-5);
            assert!(gesture.preview.is_none());
            gesture.frame(Vec::new());
            assert_eq!(gesture.commits.len(), 1);
        }
    }
}

#[test]
fn keyboard_seek_commits_immediately_and_lost_focus_or_disable_cancels_preview() {
    let mut gesture = SeekIntentHarness::new();
    let response = gesture.warm();
    gesture
        .context
        .memory_mut(|memory| memory.request_focus(response.id));
    gesture.frame(vec![egui::Event::Key {
        key: egui::Key::ArrowRight,
        physical_key: Some(egui::Key::ArrowRight),
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    }]);
    assert_eq!(gesture.commits, [15.0]);
    assert!(gesture.preview.is_none());

    for disable in [false, true] {
        let mut gesture = SeekIntentHarness::new();
        let response = gesture.warm();
        gesture.frame(seek_pointer(response.rect.center(), true));
        gesture.frame(vec![egui::Event::PointerMoved(
            response.rect.center() + egui::vec2(30.0, 0.0),
        )]);
        assert!(gesture.preview.is_some());
        assert!(gesture.commits.is_empty());
        gesture.focused = disable;
        gesture.enabled = !disable;
        gesture.frame(vec![egui::Event::PointerGone]);
        assert!(gesture.preview.is_none());
        assert!(gesture.commits.is_empty());
        gesture.focused = true;
        gesture.enabled = true;
        let release = gesture.frame(seek_pointer(response.rect.center(), false));
        assert!(
            gesture.commits.is_empty(),
            "Canceled gesture committed on release (disable={disable}, clicked={}, drag_stopped={}, changed={}): {:?}",
            release.clicked(),
            release.drag_stopped(),
            release.changed(),
            gesture.commits,
        );
    }
}

#[test]
fn seek_track_reserves_compact_time_slots_once_for_each_track() {
    for size in [egui::vec2(800.0, 540.0), egui::vec2(1040.0, 720.0)] {
        let context = egui::Context::default();
        let mut app = account_ui_app(&context, Language::English);
        let mut frame = 0;
        for duration in [0, 180, 600, 3661] {
            let mut first_track = None;
            app.playing = Some(Track {
                explicit: false,
                added: None,
                unavailable: None,
                id: 77,
                owner_id: 42,
                artist: "Synthetic artist".into(),
                title: "Synthetic track".into(),
                duration,
                url: None,
                cover_url: None,
                subtitle: None,
                artists: Vec::new(),
                album: None,
                library_liked: None,
                release_key: None,
                library_source_key: None,
            });
            for position in [0.0_f64, 599.0, 600.0] {
                // The player is stopped and has no device/source. This
                // paints a preview label without issuing Player::seek.
                let (output, track) = (0..4)
                    .find_map(|_| {
                        app.seek_position = Some(position);
                        let output =
                            account_ui_frame(&context, &mut app, size, &mut frame, Vec::new());
                        let track = account_ui_shapes(&output).into_iter().find_map(|shape| {
                            crate::ui::seek_bar::painted_capsule(shape)
                                .map(|(rect, _)| rect)
                                .filter(|rect| {
                                    (rect.height() - 7.0).abs() <= 0.5
                                        && rect.width() > size.x * 0.5
                                })
                        });
                        // The initial invisible panel-sizing pass paints no
                        // controls. Compare from the first visible frame.
                        track.map(|track| (output, track))
                    })
                    .expect("Missing seek track");
                if let Some(first) = first_track {
                    assert_eq!(
                        track, first,
                        "Seek bar moved with duration={duration}, position={position} at {size:?}"
                    );
                } else {
                    first_track = Some(track);
                }
                let elapsed = time_label(position.min(f64::from(duration)));
                let total = time_label(f64::from(duration));
                let labels: Vec<_> = account_ui_shapes(&output)
                    .into_iter()
                    .filter_map(|shape| match shape {
                        egui::Shape::Text(text)
                            if text.galley.text() == elapsed || text.galley.text() == total =>
                        {
                            Some(text.visual_bounding_rect())
                        }
                        _ => None,
                    })
                    .collect();
                let elapsed_rect = labels
                    .iter()
                    .find(|label| label.right() < track.left())
                    .unwrap();
                let total_rect = labels
                    .iter()
                    .find(|label| label.left() > track.right())
                    .unwrap();
                assert!(
                    track.left() - elapsed_rect.right() < 14.0,
                    "Excess elapsed-time gap"
                );
                assert!(
                    total_rect.left() - track.right() < 14.0,
                    "Excess duration gap"
                );
                assert!(
                    app.time_slots.unwrap().width < 48.0,
                    "Oversized time reservation"
                );
                assert!(app.seek_position.is_none());
            }
        }
    }
}

// These UI fixtures never load saved preferences, caches or account data.
pub(super) fn account_ui_app(ctx: &egui::Context, language: Language) -> MusicApp {
    theme::install(ctx);
    MusicApp {
        session: None,
        pending: None,
        restoring: false,
        workers: Vec::new(),
        library: Library::default(),
        track_view_cache: track_view_cache::TrackViewCache::default(),
        page: MusicPage::default(),
        scrolling: Scrolling::default(),
        back_history: Vec::new(),
        forward_history: Vec::new(),
        last_history_frame: None,
        search_tabs: Default::default(),
        page_age: Default::default(),
        recent: Vec::new(),
        recents: recent_app::State::default(),
        library_search: library_search::State::default(),
        recent_save_pending: None,
        recent_save_current: None,
        recent_save_queue: HashMap::new(),
        recent_latest: HashMap::new(),
        play_queue: None,
        play_order: PlaybackOrder::default(),
        playback_modes_writer: crate::audio::playback_modes::Writer::default(),
        queued_tracks: HashMap::new(),
        queue_ui: queue_app::PanelState::default(),
        right_motion: right_panel_app::State::default(),
        left_motion: left_panel_app::State::default(),
        lyrics: lyrics_app::State::default(),
        queue_origin: None,
        queue_unfinished: false,
        queue_place: None,
        mix_place: None,
        home_sources: Vec::new(),
        home_refused: None,
        home_catalog: Default::default(),
        catalog_request: None,
        catalog_mix: None,
        mix_tuning: None,
        saved_mix: None,
        mix_settings: MixSettingsDialog::default(),
        mix_icons: crate::covers::mix_icons::MixIconCache::new(),
        recommendations: recommendations_app::State::default(),
        explore: Default::default(),
        home_request: None,
        home_requested: false,
        home_error: None,
        details: HashMap::new(),
        playlist_items: Vec::new(),
        editable_playlists: Vec::new(),
        playlist_add_request: None,
        playlist_create_form: None,
        playlist_create_request: None,
        playlist_controls: playlist_actions::State::default(),
        library_browser: library_app::State::fixture(),
        audio_upload: audio_upload_app::State::default(),
        track_menu_error: None,
        track_menu_notice: None,
        library_undo: None,
        error_closing: None,
        error_shown: None,
        playlist_removal: playlist_removal::State::default(),
        row_drag_enabled: false,
        row_drag_started: None,
        row_drag_lane: false,
        reorder_request: None,
        album_titles: album_titles::State::default(),
        playlist_request: None,
        playlists_requested: false,
        playlist_error: None,
        detail_request: None,
        detail_behind: None,
        list_tail: list_tail::State::default(),
        detail_quiet: false,
        detail_error: None,
        metadata_request: None,
        metadata_attempted: HashSet::new(),
        metadata_retry: Default::default(),
        fullscreen_metadata: None,
        like_request: None,
        dislike_request: None,
        dislike_beat: None,
        dislike_skip: None,
        disliked: HashSet::new(),
        like_aliases: HashMap::new(),
        removed_from_library: HashSet::new(),
        like_error: None,
        library_refresh_due: false,
        library_check: Default::default(),
        search: SearchState::default(),
        mix_request: None,
        mix_active: false,
        mix_seed: None,
        mix_track_seeds: HashSet::new(),
        prepared_mix: None,
        artist_library: None,
        artist_popular: HashMap::new(),
        artist_popular_request: None,
        artist_popular_error: None,
        discography: discography_app::State::default(),
        frame_log: Default::default(),
        mix_has_more: false,
        mix_advance: false,
        mix_error: None,
        mix_retry: None,
        library_save_pending: None,
        library_save_current: None,
        library_save_queue: HashMap::new(),
        filter: String::new(),
        selected: None,
        auth_error: None,
        audio_error: None,
        vk_hold_seen: false,
        demo: false,
        language,
        player: Player::new(),
        blocked_artists: crate::storage::blocked_artists::Blocked::default(),
        skipping_blocked: false,
        unavailable_playback: unavailable_playback::State::default(),
        playback_retry: playback_retry::State::default(),
        system_media: system_media_app::State::default(),
        tray: tray_app::State::default(),
        minimize_to_tray: false,
        tray_save_failed: false,
        logging_enabled: false,
        logging_save_failed: false,
        logging_runtime_failed: false,
        discord_rpc: discord_rpc_app::State::default(),
        discord_rpc_enabled: false,
        remote: remote_app::State::default(),
        discord_rpc_save_failed: false,
        link_handler: None,
        link_handler_pending: None,
        link_handler_error: None,
        pending_link: None,
        link_track: None,
        #[cfg(any(windows, target_os = "macos", test))]
        updater: update_app::State::default(),
        playing: None,
        playback_pending: None,
        pause_after_resolve: false,
        playing_offline: false,
        playing_format: None,
        quality: Default::default(),
        quality_save_failed: false,
        quality_switch: None,
        quality_stand_in: false,
        loading_since: None,
        playback_cancel: None,
        playback_error: None,
        logged_playback_failure: None,
        seek_position: None,
        time_slots: None,
        resume_position: None,
        finished_handled: false,
        advance_on_load: false,
        covers: CoverCache::new(),
        avatars: AvatarCache::new(),
        avatar_refresh_ready: false,
        avatar_refresh_url: None,
        volume_save_at: None,
        volume_save_failed: false,
        equalizer: crate::audio::equalizer::Settings::default(),
        equalizer_ui: crate::ui::equalizer_ui::State::default(),
        equalizer_save_at: None,
        equalizer_save_failed: false,
        compact_seek_bar: false,
        seek_layout_save_failed: false,
        // Existing layout fixtures exercise the system-decorated variant.
        // Custom chrome and live switching are covered separately below.
        system_titlebar: true,
        titlebar_save_failed: false,
        double_click_to_play: false,
        click_behavior_save_failed: false,
        search_history: true,
        popular_searches: true,
        search_lists_save_failed: false,
        search_history_writer: Default::default(),
        track_buttons_player: crate::ui::track_buttons::Set::PLAYER,
        track_buttons_lists: crate::ui::track_buttons::Set::LISTS,
        track_button_order: crate::ui::track_buttons::Button::ALL,
        local: local_music_app::LocalMusic::default(),
        track_buttons_save_failed: false,
        download_dir: String::new(),
        download_dir_save_failed: false,
        download_dir_pick: None,
        downloads: Vec::new(),
        download_lists: Vec::new(),
        add_tracks: None,
        start_page: preferences::StartPage::default(),
        start_page_save_failed: false,
        mix_style: preferences::MixStyle::default(),
        mix_style_save_failed: false,
        middle_autoscroll: false,
        middle_autoscroll_save_failed: false,
        explicit_badge: true,
        explicit_badge_save_failed: false,
        show_bitrate: false,
        sound_output: Default::default(),
        show_bitrate_save_failed: false,
        deezer_covers: true,
        deezer_covers_save_failed: false,
        cover_lookup: crate::covers::cover_lookup::Lookup::new(RepaintTarget::default(), false),
        preloaded_cover: None,
        animated_backdrop: true,
        cover_opens_fullscreen: false,
        cover_opens_fullscreen_save_failed: false,
        fullscreen_in_window: false,
        fullscreen_in_window_save_failed: false,
        animations_save_failed: false,
        like_asked: None,
        heart_break: None,
        follow_beat: None,
        hide_player_in_fullscreen: false,
        hide_player_in_fullscreen_save_failed: false,
        theme: theme::Theme::default(),
        accent: theme::Accent::default().color(),
        accent_save_at: None,
        theme_save_failed: false,
        theme_editor: None,
        theme_file_failed: Arc::default(),
        theme_delete: None,
        theme_exit: None,
        theme_missing: None,
        theme_reload: None,
        theme_watcher: None,
        theme_reveal: Default::default(),
        theme_reveal_enabled: false,
        cover_flight: Default::default(),
        cover_flight_enabled: false,
        theme_files_changed: Arc::default(),
        theme_files_due: None,
        appearance_frame: None,
        theme_reloads: 0,
        cache_jobs: 0,
        saved_theme: None,
        deleted_theme: None,
        ui_scale: preferences::DEFAULT_UI_SCALE,
        ui_scale_applied: preferences::DEFAULT_UI_SCALE,
        ui_scale_save_at: None,
        ui_scale_save_failed: false,
        ui_scale_set_frame: None,
        auto_ui_scale: false,
        auto_ui_scale_save_failed: false,
        animated_backdrop_save_failed: false,
        volume_keys_enabled: false,
        volume_keys_save_failed: false,
        volume_keys: crate::platform::volume_keys::VolumeKeys::default(),
        seek_pixels: 0.0,
        autoscroll: Default::default(),
        page_rect: egui::Rect::NOTHING,
        page_key: None,
        mix_after_queue: false,
        mix_after_queue_save_failed: false,
        crossfade: false,
        crossfade_seconds: preferences::DEFAULT_CROSSFADE_SECONDS,
        loudness_normalization: false,
        loudness_normalization_save_failed: false,
        crossfade_save_failed: false,
        crossfade_until: None,
        crossfade_skipped: None,
        crossfade_preload: None,
        screen_cache: None,
        screen_cache_owner: None,
        playlist_dates: HashMap::new(),
        track_sorts: HashMap::new(),
        sort_cache: None,
        page_order: None,
        list_search: Default::default(),
        row_moves: Default::default(),
        row_passing: false,
        library_tail: Vec::new(),
        library_tail_start: None,
        library_tail_request: None,
        library_continues: false,
        row_number_offset: 0,
        row_number_count: 0,
        time_left: false,
        share_listening: false,
        share_listening_save_failed: false,
        listening: Default::default(),
        broadcast: false,
        broadcast_save_failed: false,
        broadcast_sent: None,
        broadcast_pending: None,
        window_reopen: false,
        mini: mini_player_app::State::new(false, true),
        panel_widths: DEFAULT_PANEL_WIDTHS,
        left_sidebar_collapsed: false,
        left_sidebar_drag: None,
        ui_context: ctx.clone(),
        repaint_target: RepaintTarget::new(ctx),
        instance_activation: None,
        audio_cache: None,
        cache_limit_mb: preferences::DEFAULT_CACHE_MB,
        cache_max_age_days: preferences::DEFAULT_CACHE_AGE_DAYS,
        cache_swept_at: None,
        cache_stats: None,
        cache_pending: None,
        storage: StorageInfo::default(),
        storage_pending: None,
        cache_save_at: None,
        cache_error: false,
        cache_save_failed: false,
        settings_open: false,
        settings_section: SettingsSection::default(),
        settings_query: String::new(),
        settings_scroll: Default::default(),
        language_save_failed: false,
        qr_control: None,
        qr_events: None,
        qr_pending: None,
        qr_texture: None,
        qr_url: None,
        qr_expires: None,
        qr_stage: qr_auth::Stage::Creating,
        qr_error: None,
        qr_open: false,
        qr_code_input: String::new(),
        password_login: PasswordLoginState::default(),
        #[cfg(feature = "screenshot")]
        screenshot_path: None,
        #[cfg(feature = "screenshot")]
        screenshot_requested: false,
        #[cfg(feature = "screenshot")]
        screenshot_ready_at: None,
    }
}

pub(super) fn account_ui_shapes(output: &egui::FullOutput) -> Vec<&egui::Shape> {
    fn flatten<'a>(shape: &'a egui::Shape, output: &mut Vec<&'a egui::Shape>) {
        match shape {
            egui::Shape::Vec(shapes) => {
                for shape in shapes {
                    flatten(shape, output);
                }
            }
            _ => output.push(shape),
        }
    }
    let mut shapes = Vec::new();
    for shape in &output.shapes {
        flatten(&shape.shape, &mut shapes);
    }
    shapes
}

pub(super) fn account_ui_text_rect(output: &egui::FullOutput, label: &str) -> Option<egui::Rect> {
    account_ui_shapes(output)
        .into_iter()
        .find_map(|shape| match shape {
            egui::Shape::Text(text) if text.galley.text() == label => {
                Some(text.visual_bounding_rect())
            }
            _ => None,
        })
}

/// The top of the capitals and the baseline of `wanted` on the page; ending
/// with a space, it is only the text's beginning.
fn letters_of(output: &egui::FullOutput, wanted: &str) -> (f32, f32) {
    account_ui_shapes(output)
        .into_iter()
        .find_map(|shape| match shape {
            egui::Shape::Text(text)
                if text.pos.x > 252.0
                    && (text.galley.text() == wanted
                        || (wanted.ends_with(' ') && text.galley.text().starts_with(wanted))) =>
            {
                let row = &text.galley.rows[0];
                let glyph = &row.row.glyphs[0];
                let baseline = text.pos.y + row.pos.y + glyph.pos.y;
                Some((baseline + glyph.uv_rect.offset.y, baseline))
            }
            _ => None,
        })
        .unwrap_or_else(|| panic!("Missing {wanted}"))
}

/// The gaps down the page by the letters: from the header (or, with one, its
/// description) to "Tracks", to the plays and to the list's column names.
fn gaps_around_tracks(output: &egui::FullOutput, description: Option<&str>) -> Vec<f32> {
    // The header ends 23 points below its buttons.
    let mut end = account_ui_button_rect(output, "Listen").bottom() + 23.0;
    description
        .into_iter()
        .chain(["Tracks", "861 · updated ", "TITLE"])
        .map(|line| {
            let (top, baseline) = letters_of(output, line);
            let gap = top - end;
            end = baseline;
            gap
        })
        .collect()
}

fn account_ui_button_rect(output: &egui::FullOutput, label: &str) -> egui::Rect {
    let text = account_ui_text_rect(output, label)
        .unwrap_or_else(|| panic!("Missing button text: {label}"));
    account_ui_shapes(output)
        .into_iter()
        .filter_map(|shape| match shape {
            egui::Shape::Rect(rect)
                if (34.0..=40.0).contains(&rect.rect.height())
                    && rect.rect.expand(1.0).contains_rect(text) =>
            {
                Some(rect.rect)
            }
            _ => None,
        })
        .min_by(|a, b| a.area().total_cmp(&b.area()))
        .unwrap_or_else(|| panic!("Missing button background: {label} at {text:?}"))
}

pub(super) fn account_ui_frame(
    ctx: &egui::Context,
    app: &mut MusicApp,
    size: egui::Vec2,
    frame: &mut u32,
    events: Vec<egui::Event>,
) -> egui::FullOutput {
    *frame += 1;
    let mut output = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
            time: Some(f64::from(*frame) * 0.1),
            events,
            ..Default::default()
        },
        |ui| app.render(ui),
    );
    output.textures_delta.clear();
    let volume_save = app.volume_save_at.take();
    let cache_save = app.cache_save_at.take();
    assert!(volume_save.is_none(), "UI armed an unintended volume write");
    assert!(
        cache_save.is_none(),
        "UI armed an unintended cache preference write"
    );
    let started: Vec<_> = app
        .workers
        .iter()
        .filter_map(|worker| worker.thread().name())
        .collect();
    assert!(
        started.is_empty(),
        "UI started a worker without a login click: {started:?}"
    );
    assert!(app.qr_pending.is_none());
    assert!(app.qr_control.is_none());
    output
}

pub(super) fn account_ui_click(
    ctx: &egui::Context,
    app: &mut MusicApp,
    size: egui::Vec2,
    frame: &mut u32,
    position: egui::Pos2,
) -> egui::FullOutput {
    let events = |pressed| {
        vec![
            egui::Event::PointerMoved(position),
            egui::Event::PointerButton {
                pos: position,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            },
        ]
    };
    account_ui_frame(ctx, app, size, frame, events(true));
    account_ui_frame(ctx, app, size, frame, events(false))
}

#[test]
fn compact_library_rows_keep_uniform_fill_and_virtualized_stride_without_load_controls() {
    fn covers(output: &egui::FullOutput) -> Vec<egui::Rect> {
        account_ui_shapes(output)
            .into_iter()
            .filter_map(|shape| match shape {
                egui::Shape::Rect(rect)
                    if rect.fill == theme::selected()
                        && (rect.rect.width() - 40.0).abs() <= 0.5
                        && (rect.rect.height() - 40.0).abs() <= 0.5
                        && rect.rect.left() > 200.0 =>
                {
                    Some(rect.rect)
                }
                _ => None,
            })
            .collect()
    }
    fn same_cover_column(output: &egui::FullOutput, left: f32) {
        let images = covers(output);
        assert!(!images.is_empty(), "No 40 px row artwork rendered");
        for image in images {
            assert!(
                (image.left() - left).abs() <= 0.5,
                "Digits or the playing icon shifted artwork: {image:?}, expected x={left}"
            );
        }
    }
    fn scroll_rows(
        ctx: &egui::Context,
        app: &mut MusicApp,
        size: egui::Vec2,
        frame: &mut u32,
        position: egui::Pos2,
        delta: f32,
    ) -> egui::FullOutput {
        let _ = account_ui_frame(
            ctx,
            app,
            size,
            frame,
            vec![
                egui::Event::PointerMoved(position),
                egui::Event::MouseWheel {
                    unit: egui::MouseWheelUnit::Line,
                    delta: egui::vec2(0.0, delta / 120.0),
                    phase: egui::TouchPhase::Move,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
        );
        for _ in 0..6 {
            let _ = account_ui_frame(ctx, app, size, frame, Vec::new());
        }
        // Only scrolling is simulated. Clearing hover makes the uniform
        // row/background assertions independent of pointer feedback.
        account_ui_frame(ctx, app, size, frame, vec![egui::Event::PointerGone])
    }
    for size in [egui::vec2(800.0, 540.0), egui::vec2(1040.0, 720.0)] {
        for language in [Language::Russian, Language::English] {
            for connected in [false, true] {
                let ctx = egui::Context::default();
                let mut app = account_ui_app(&ctx, language);
                let (sender, receiver) = mpsc::sync_channel(1);
                if connected {
                    app.session = Some(Session {
                        profile: Profile {
                            id: 42,
                            first_name: "Test".into(),
                            last_name: "User".into(),
                            avatar_url: None,
                        },
                        cache_warning: false,
                        music: None,
                    });
                    // A short connected page is deliberately underfilled.
                    // Its existing request must never be replaced by paging.
                    app.pending = Some(receiver);
                } else {
                    app.demo = true;
                    drop(receiver);
                }
                let count = if connected { 4 } else { 100 };
                app.library.tracks = (1..=count)
                    .map(|id| Track {
                        explicit: false,
                        added: None,
                        unavailable: None,
                        id,
                        owner_id: 42,
                        title: format!(
                            "ROW {id:03} — {}",
                            "Длинное название / Long title ".repeat(4)
                        ),
                        artist: format!(
                            "ARTIST {id:03} — {}",
                            "Длинный исполнитель / Long artist ".repeat(4)
                        ),
                        duration: 180,
                        url: None,
                        cover_url: None,
                        subtitle: None,
                        artists: Vec::new(),
                        album: None,
                        library_liked: None,
                        release_key: None,
                        library_source_key: None,
                    })
                    .collect();
                app.library.total = Some(0); // The old counter showed N of 0.
                app.library.offset = count as usize;
                app.library.exhausted = !connected;
                app.selected = Some((42, 1));
                let mut frame = 0;
                let mut output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
                for _ in 0..3 {
                    output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
                }
                let shapes = account_ui_shapes(&output);
                let mut rows: Vec<_> = shapes
                    .iter()
                    .filter_map(|shape| match shape {
                        egui::Shape::Rect(rect)
                            if (rect.rect.height() - 54.0).abs() <= 0.5
                                && rect.rect.width() > 200.0
                                && rect.rect.left() > 200.0 =>
                        {
                            Some((rect.rect, rect.fill))
                        }
                        _ => None,
                    })
                    .collect();
                rows.sort_by(|left, right| left.0.top().total_cmp(&right.0.top()));
                assert!(rows.len() >= 3, "Too few rows rendered at {size:?}");
                for (rect, fill) in &rows {
                    assert_eq!(
                        *fill,
                        theme::background(),
                        "Unexpected zebra/selection fill at {rect:?}"
                    );
                }
                let artwork = covers(&output);
                let cover_left = artwork.first().expect("Missing row artwork").left();
                same_cover_column(&output, cover_left);
                for (row, _) in rows.iter().take(2) {
                    let label = |prefix: &str| {
                        shapes
                            .iter()
                            .find_map(|shape| match shape {
                                egui::Shape::Text(text)
                                    if text.galley.text().starts_with(prefix)
                                        && row.contains(text.visual_bounding_rect().center()) =>
                                {
                                    Some(text.visual_bounding_rect())
                                }
                                _ => None,
                            })
                            .unwrap_or_else(|| panic!("Missing {prefix} inside row {row:?}"))
                    };
                    let title = label("ROW ");
                    let artist = label("ARTIST ");
                    assert!(
                        row.expand(0.5).contains_rect(title),
                        "Clipped title: {title:?} in {row:?}"
                    );
                    assert!(
                        row.expand(0.5).contains_rect(artist),
                        "Clipped artist: {artist:?} in {row:?}"
                    );
                    assert!(
                        title.bottom() + 0.5 <= artist.top(),
                        "Title/artist overlap in {row:?}"
                    );
                    assert!(
                        artwork.iter().any(|image| row.contains_rect(*image)),
                        "40 px artwork does not fit its own row {row:?}"
                    );
                }
                for pair in rows.windows(2) {
                    assert!(
                        (pair[1].0.top() - pair[0].0.top() - 58.0).abs() <= 0.5,
                        "Row cursor/virtualization drift at {size:?}: {:?} then {:?}",
                        pair[0].0,
                        pair[1].0
                    );
                    assert!(pair[1].0.top() >= pair[0].0.bottom() + 3.5);
                }
                // The search is a button beside the title: the rows start
                // right under the header of their columns.
                let columns = shapes
                    .iter()
                    .find_map(|shape| match shape {
                        egui::Shape::Text(text)
                            if matches!(text.galley.text(), "НАЗВАНИЕ" | "TITLE") =>
                        {
                            Some(text.visual_bounding_rect())
                        }
                        _ => None,
                    })
                    .expect("the header of the columns");
                let gap = rows[0].0.top() - columns.bottom();
                assert!((0.0..24.0).contains(&gap), "{gap} over the rows");
                for shape in &shapes {
                    if let egui::Shape::Text(text) = shape {
                        let label = text.galley.text();
                        assert!(!label.starts_with("Загружено ") && !label.starts_with("Loaded "));
                        assert!(!label.starts_with("Показано:") && !label.starts_with("Shown:"));
                        assert_ne!(label, "Загрузить ещё");
                        assert_ne!(label, "Load more");
                    }
                }
                drop(shapes);
                if !connected {
                    let pointer = egui::pos2(rows[0].0.left() + 80.0, rows[1].0.center().y);
                    output = scroll_rows(&ctx, &mut app, size, &mut frame, pointer, -6.0 * 58.0);
                    same_cover_column(&output, cover_left);
                    assert!(
                        account_ui_shapes(&output).iter().any(|shape| match shape {
                            egui::Shape::Text(text) => text.galley.text().starts_with("ROW 007"),
                            _ => false,
                        }),
                        "Scroll fixture did not expose row 7"
                    );
                    app.playing = Some(app.library.tracks[6].clone());
                    app.selected = app.playing.as_ref().map(Track::key);
                    for _ in 0..3 {
                        output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
                    }
                    same_cover_column(&output, cover_left);
                    output = scroll_rows(&ctx, &mut app, size, &mut frame, pointer, -3.0 * 58.0);
                    same_cover_column(&output, cover_left);
                    assert!(
                        account_ui_shapes(&output).iter().any(|shape| match shape {
                            egui::Shape::Text(text) => text.galley.text().starts_with("ROW 010"),
                            _ => false,
                        }),
                        "Scroll fixture did not expose a two-digit index"
                    );
                }
                if connected {
                    assert!(
                        sender
                            .send(Ok(Reply::Audio(page(0, &[]), false, None)))
                            .is_ok(),
                        "Rendering replaced the existing pagination receiver"
                    );
                }
            }
        }
    }
}

#[test]
fn home_navigation_sits_above_music_and_keeps_the_current_queue() {
    for language in [Language::Russian, Language::English] {
        let ctx = egui::Context::default();
        let mut app = account_ui_app(&ctx, language);
        app.demo = true;
        app.library.tracks = page(3, &[1, 2, 3]).items;
        app.library.exhausted = true;
        app.recent = page(1, &[9]).items;
        app.play_queue = Some(page(2, &[9, 10]).items);
        app.playing = app.recent.first().cloned();
        let size = egui::vec2(1040.0, 720.0);
        let mut frame = 0;
        let mut output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
        for _ in 0..3 {
            output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
        }
        let home = account_ui_text_rect(&output, language.text("Главная", "Home")).unwrap();
        let music = account_ui_text_rect(&output, language.text("Моя музыка", "My music")).unwrap();
        assert!(home.bottom() < music.top());
        account_ui_click(&ctx, &mut app, size, &mut frame, home.center());
        assert!(app.page == MusicPage::Home);
        assert_eq!(app.playing.as_ref().map(Track::key), Some((1, 9)));
        assert_eq!(app.adjacent_track(true), Some((1, 10)));
        for _ in 0..3 {
            output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
        }
        let recent = account_ui_text_rect(&output, language.text("Недавнее", "Recent")).unwrap();
        account_ui_click(&ctx, &mut app, size, &mut frame, recent.center());
        assert!(app.page == MusicPage::Recent);
        assert_eq!(
            app.view_tracks()
                .iter()
                .map(|track| track.id)
                .collect::<Vec<_>>(),
            [9]
        );
        assert_eq!(app.adjacent_track(true), Some((1, 10)));
        for _ in 0..2 {
            output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
        }
        let music = account_ui_text_rect(&output, language.text("Моя музыка", "My music")).unwrap();
        account_ui_click(&ctx, &mut app, size, &mut frame, music.center());
        assert!(app.page == MusicPage::Library);
        assert_eq!(app.library.tracks.len(), 3);
        assert_eq!(app.adjacent_track(true), Some((1, 10)));
    }
}

#[test]
fn a_late_catalog_keeps_loaded_tracks_and_a_collection_named_like_a_mood() {
    let ctx = egui::Context::default();
    let mut app = account_ui_app(&ctx, Language::English);
    app.session = Some(Session {
        profile: Profile {
            id: 42,
            first_name: "Test".into(),
            last_name: "User".into(),
            avatar_url: None,
        },
        music: None,
        cache_warning: false,
    });
    let source = |id: &str, title: &str| crate::vk::api::HomeCollection {
        id: id.into(),
        owner_id: 42,
        playlist_id: 5,
        title: title.into(),
        subtitle: String::new(),
        cover_url: None,
        access_key: None,
    };
    app.home_sources = vec![source("year", "Новый год"), source("for-you", "Для вас")];

    let mut catalog = crate::vk::api::HomeCatalog::default();
    catalog.moods.push(crate::vk::api::MixTile {
        id: "new_year_vibe".into(),
        title: "Новый год".into(),
        image_url: None,
        mix: crate::vk::api::CatalogMix::Common {
            options: vec![("vibes".into(), "new_year".into())],
        },
    });
    let (sender, receiver) = mpsc::sync_channel(1);
    app.catalog_request = Some(CatalogRequest {
        owner: 42,
        canceled: Arc::new(AtomicBool::new(false)),
        receiver,
    });
    sender.send(Ok(catalog)).unwrap();
    app.poll_home_catalog();
    assert!(app.catalog_request.is_none());
    assert_eq!(
        app.home_sources
            .iter()
            .map(|collection| collection.id.as_str())
            .collect::<Vec<_>>(),
        ["year", "for-you"]
    );
    assert_eq!(app.home_catalog.moods.len(), 1);
}

#[test]
fn another_load_of_home_leaves_the_genres_and_moods_to_the_first() {
    let ctx = egui::Context::default();
    let mut app = account_ui_app(&ctx, Language::English);
    app.session = Some(Session {
        profile: Profile {
            id: 42,
            first_name: "Test".into(),
            last_name: "User".into(),
            avatar_url: None,
        },
        // Never verified, so its workers wait and send nothing.
        music: Some(ApiClient::synthetic()),
        cache_warning: false,
    });
    app.load_home(&ctx);
    assert_eq!(app.workers.len(), 1, "both parts come with one reply");
    let catalog = app.catalog_request.as_ref().unwrap().canceled.clone();
    // Another load of Home leaves the blocks to the one that is bringing them.
    app.home_request = None;
    app.load_home(&ctx);
    assert!(Arc::ptr_eq(
        &app.catalog_request.as_ref().unwrap().canceled,
        &catalog
    ));
    let home = app.home_request.as_ref().unwrap().canceled.clone();
    app.reset();
    assert!(home.load(Ordering::Acquire) && catalog.load(Ordering::Acquire));
}

#[test]
fn home_covers_play_my_music_and_recent_in_place_as_their_pages_do() {
    let ctx = egui::Context::default();
    let mut app = account_ui_app(&ctx, Language::English);
    app.page = MusicPage::Home;
    app.library.tracks = page(2, &[7, 8]).items;
    app.recent = page(2, &[9, 10]).items;
    for (list, origin, first) in [
        (MusicPage::Recent, "recent", 9),
        (MusicPage::Library, "library", 7),
    ] {
        app.play_home_page(&ctx, list.clone());
        assert!(app.page == MusicPage::Home, "play must not open the page");
        assert_eq!(app.queue_origin.as_deref(), Some(origin));
        assert_eq!(app.first_playback_key().map(|key| key.1), Some(first));

        // The same covers again pause and resume what plays.
        let playing = page(1, &[first + 1]).items.remove(0);
        let (player, _commands) = Player::test_paused(playing.duration, 5.0);
        app.player = player;
        app.playing = Some(playing.clone());
        app.play_home_page(&ctx, list);
        assert!(app.page == MusicPage::Home);
        assert_eq!(app.playing.as_ref().map(Track::key), Some(playing.key()));
        assert_ne!(app.player.snapshot().state, PlaybackState::Paused);
        app.playing = None;
    }

    // Nothing loaded: the page opens and loads it.
    app.recent.clear();
    app.play_home_page(&ctx, MusicPage::Recent);
    assert!(app.page == MusicPage::Recent);
}

#[test]
fn the_album_played_lately_takes_its_real_name_once_it_is_known() {
    let album = |title: &str| AlbumRef {
        id: 5,
        owner_id: -7,
        title: title.into(),
        access_key: None,
        cover_url: None,
    };
    let mut titles = album_titles::State::default();
    let mut recent = album("unnamed");
    titles.name_release(&mut recent);
    assert_eq!(recent.title, "unnamed", "not known yet");
    titles.restore(vec![(-7, 5, "Synthetic single".into())]);
    titles.name_release(&mut recent);
    assert_eq!(recent.title, "Synthetic single");
    let mut named = album("Own name");
    titles.name_release(&mut named);
    assert_eq!(named.title, "Own name");
}

#[test]
fn manual_playback_toggle_cancels_a_delayed_collection_start() {
    let ctx = egui::Context::default();
    let mut app = account_ui_app(&ctx, Language::English);
    app.demo = true;
    app.playlist_controls.test_loading();
    app.advance_on_load = true;
    app.toggle_playback(&ctx);
    assert!(!app.playlist_controls.loading_play());
    assert!(!app.advance_on_load);
    assert!(app.playing.is_none() && app.playback_pending.is_none());
}

#[test]
fn page_titles_start_alike_with_no_back_arrow_before_them() {
    let ctx = egui::Context::default();
    let mut app = account_ui_app(&ctx, Language::Russian);
    app.demo = true;
    app.library.tracks = page(2, &[1, 2]).items;
    app.library.exhausted = true;
    app.recent = page(1, &[9]).items;
    let size = egui::vec2(1040.0, 720.0);
    let mut frame = 0;
    for (route, title) in [
        (MusicPage::Home, "Главная"),
        (MusicPage::Library, "Моя музыка"),
        (MusicPage::Recent, "Недавнее"),
    ] {
        app.navigate_music(&ctx, route);
        let mut output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
        for _ in 0..3 {
            output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
        }
        let heading = account_ui_shapes(&output)
            .into_iter()
            .find_map(|shape| match shape {
                egui::Shape::Text(text) if text.galley.text() == title && text.pos.x > 252.0 => {
                    Some(text.visual_bounding_rect())
                }
                _ => None,
            })
            .unwrap();
        assert!(heading.left() < 300.0, "{title}: {heading:?}");
    }
}

#[test]
fn mouse_side_buttons_restore_page_history_and_search_without_changing_volume() {
    let ctx = egui::Context::default();
    let mut app = account_ui_app(&ctx, Language::English);
    app.demo = true;
    app.library.tracks = page(2, &[1, 2]).items;
    app.library.exhausted = true;
    app.recent = page(1, &[9]).items;
    app.filter = "library query".into();
    app.open_home(&ctx);
    app.navigate_music(&ctx, MusicPage::Recent);
    app.filter = "recent query".into();
    let size = egui::vec2(1040.0, 720.0);
    let mut frame = 0;
    let mut output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
    for _ in 0..3 {
        output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
    }
    let volume = player_volume_rail(&output, size).center();
    let initial_volume = app.player.snapshot().volume;
    let mut click_side = |app: &mut MusicApp, button| {
        for pressed in [true, false] {
            account_ui_frame(
                &ctx,
                app,
                size,
                &mut frame,
                vec![
                    egui::Event::PointerMoved(volume),
                    egui::Event::PointerButton {
                        pos: volume,
                        button,
                        pressed,
                        modifiers: egui::Modifiers::NONE,
                    },
                ],
            );
        }
    };
    click_side(&mut app, egui::PointerButton::Extra1);
    assert!(app.page == MusicPage::Home);
    click_side(&mut app, egui::PointerButton::Extra1);
    assert!(app.page == MusicPage::Library);
    assert_eq!(app.filter, "library query");
    click_side(&mut app, egui::PointerButton::Extra2);
    assert!(app.page == MusicPage::Home);
    click_side(&mut app, egui::PointerButton::Extra2);
    assert!(app.page == MusicPage::Recent);
    assert_eq!(app.filter, "recent query");
    assert_eq!(app.player.snapshot().volume, initial_volume);
    click_side(&mut app, egui::PointerButton::Extra1);
    app.navigate_music(&ctx, MusicPage::Library);
    assert!(app.forward_history.is_empty());
}

#[test]
fn pausing_mix_cancels_delayed_advance_but_keeps_the_next_batch() {
    let ctx = egui::Context::default();
    let mut app = account_ui_app(&ctx, Language::English);
    app.demo = true;
    app.session = Some(Session {
        profile: Profile {
            id: 42,
            first_name: "Test".into(),
            last_name: "User".into(),
            avatar_url: None,
        },
        music: None,
        cache_warning: false,
    });
    app.mix_active = true;
    app.mix_has_more = true;
    app.mix_advance = true;
    app.play_queue = Some(page(2, &[1, 2]).items);
    app.playing = app.play_queue.as_ref().unwrap().first().cloned();
    let (sender, receiver) = mpsc::sync_channel(1);
    app.mix_request = Some(MixRequest {
        owner: 42,
        start: false,
        seed: None,
        canceled: Arc::new(AtomicBool::new(false)),
        receiver,
    });
    app.toggle_playback(&ctx);
    assert!(!app.mix_advance);
    assert!(
        sender
            .send(Ok(crate::vk::api::MixPage {
                tracks: page(1, &[3]).items,
                has_more: true
            }))
            .is_ok()
    );
    app.poll_mix(&ctx);
    assert_eq!(app.play_queue.as_ref().unwrap().len(), 3);
    assert_eq!(app.playing.as_ref().unwrap().id, 1);
    assert!(app.playback_pending.is_none());
}

#[test]
fn reset_cancels_home_requests_and_discards_late_account_data() {
    let ctx = egui::Context::default();
    let mut app = account_ui_app(&ctx, Language::English);
    let canceled = Arc::new(AtomicBool::new(false));
    let (sender, receiver) = mpsc::sync_channel(1);
    app.home_request = Some(HomeRequest {
        owner: 42,
        canceled: canceled.clone(),
        receiver,
    });
    app.playlist_controls.test_loading();
    app.recent = page(1, &[7]).items;
    app.play_queue = Some(page(1, &[7]).items);
    app.page = MusicPage::Recent;
    app.reset();
    assert!(canceled.load(Ordering::Acquire));
    assert!(sender.send(Ok(Vec::new())).is_err());
    assert!(app.recent.is_empty());
    assert!(app.play_queue.is_none());
    assert!(!app.playlist_controls.loading_play());
    assert!(app.page == MusicPage::Home);
}

fn player_volume_rail(output: &egui::FullOutput, size: egui::Vec2) -> egui::Rect {
    account_ui_shapes(output)
        .into_iter()
        .find_map(|shape| {
            crate::ui::seek_bar::painted_capsule(shape)
                .filter(|(rect, fill)| {
                    *fill == Color32::from_rgb(43, 49, 59)
                        && (rect.height() - 7.0).abs() < 0.5
                        && rect.width() > 40.0
                        && rect.width() < 150.0
                        && rect.left() > size.x * 0.7
                        && rect.top() > size.y - 110.0
                })
                .map(|(rect, _)| rect)
        })
        .expect("Player volume rail")
}

fn seek_track_in_player(output: &egui::FullOutput, screen_height: f32) -> egui::Rect {
    account_ui_shapes(output)
        .into_iter()
        .find_map(|shape| {
            crate::ui::seek_bar::painted_capsule(shape)
                .map(|(rect, _)| rect)
                .filter(|rect| {
                    (rect.height() - 7.0).abs() < 0.5
                        && rect.width() > 32.0
                        && rect.bottom() > screen_height - 40.0
                })
        })
        .expect("Playback position track")
}

fn shortcut_test_frame(
    ctx: &egui::Context,
    app: &mut MusicApp,
    frame: &mut u32,
    events: Vec<egui::Event>,
) {
    *frame += 1;
    let mut output = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1040.0, 720.0),
            )),
            time: Some(f64::from(*frame) * 0.1),
            events,
            ..Default::default()
        },
        |ui| app.render(ui),
    );
    output.textures_delta.clear();
    app.volume_save_at.take();
}

#[test]
fn player_shortcuts_seek_and_adjust_volume_once_and_leave_search_editing_alone() {
    let ctx = egui::Context::default();
    let mut app = search_test_app(&ctx);
    app.demo = false;
    app.library.exhausted = true;
    let mut track = page(1, &[1]).items.remove(0);
    track.duration = 90;
    app.playing = Some(track);
    let (player, _commands) = Player::test_paused(90, 20.0);
    app.player = player;
    let key = |key, modifiers, repeat| egui::Event::Key {
        key,
        physical_key: Some(key),
        pressed: true,
        repeat,
        modifiers,
    };
    let mut frame = 0;
    shortcut_test_frame(&ctx, &mut app, &mut frame, Vec::new());
    let original = app.player.snapshot().volume;
    shortcut_test_frame(
        &ctx,
        &mut app,
        &mut frame,
        vec![
            key(egui::Key::ArrowRight, egui::Modifiers::NONE, false),
            key(egui::Key::ArrowUp, egui::Modifiers::NONE, false),
        ],
    );
    assert_eq!(app.player.snapshot().position, 25.0);
    assert!((app.player.snapshot().volume - original - 0.05).abs() < 1e-6);
    shortcut_test_frame(
        &ctx,
        &mut app,
        &mut frame,
        vec![
            key(egui::Key::ArrowLeft, egui::Modifiers::NONE, true),
            key(egui::Key::ArrowDown, egui::Modifiers::NONE, false),
        ],
    );
    assert_eq!(app.player.snapshot().position, 20.0);
    assert!((app.player.snapshot().volume - original).abs() < 1e-6);
    // Clicking the global field keeps arrows for caret/suggestion navigation.
    shortcut_test_frame(
        &ctx,
        &mut app,
        &mut frame,
        vec![
            egui::Event::PointerMoved(egui::pos2(430.0, 25.0)),
            egui::Event::PointerButton {
                pos: egui::pos2(430.0, 25.0),
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            },
        ],
    );
    shortcut_test_frame(
        &ctx,
        &mut app,
        &mut frame,
        vec![egui::Event::PointerButton {
            pos: egui::pos2(430.0, 25.0),
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: egui::Modifiers::NONE,
        }],
    );
    assert!(ctx.text_edit_focused());
    shortcut_test_frame(
        &ctx,
        &mut app,
        &mut frame,
        vec![
            key(egui::Key::ArrowRight, egui::Modifiers::NONE, false),
            key(egui::Key::ArrowUp, egui::Modifiers::NONE, false),
        ],
    );
    assert_eq!(app.player.snapshot().position, 20.0);
    assert!((app.player.snapshot().volume - original).abs() < 1e-6);
    ctx.memory_mut(|memory| {
        if let Some(id) = memory.focused() {
            memory.surrender_focus(id);
        }
    });
    shortcut_test_frame(
        &ctx,
        &mut app,
        &mut frame,
        [egui::Key::ArrowLeft, egui::Key::ArrowRight]
            .into_iter()
            .map(|key| egui::Event::Key {
                key,
                physical_key: Some(key),
                pressed: false,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            })
            .collect(),
    );
    app.library.tracks = page(3, &[1, 2, 3]).items;
    app.playing = Some(app.library.tracks[1].clone());
    app.prepare_view_queue();
    app.synchronize_order();
    let (player, _more_commands) = Player::test_paused(90, 20.0);
    app.player = player;
    shortcut_test_frame(
        &ctx,
        &mut app,
        &mut frame,
        vec![key(egui::Key::ArrowLeft, egui::Modifiers::CTRL, false)],
    );
    // As the player's button: the start of the track first, then the one
    // before it.
    assert_eq!(app.playing.as_ref().unwrap().id, 2);
    assert_eq!(app.player.snapshot().position, 0.0);
    // Let go first: a held key does not skip on.
    let released = egui::Event::Key {
        key: egui::Key::ArrowLeft,
        physical_key: Some(egui::Key::ArrowLeft),
        pressed: false,
        repeat: false,
        modifiers: egui::Modifiers::CTRL,
    };
    shortcut_test_frame(&ctx, &mut app, &mut frame, vec![released]);
    shortcut_test_frame(
        &ctx,
        &mut app,
        &mut frame,
        vec![key(egui::Key::ArrowLeft, egui::Modifiers::CTRL, false)],
    );
    assert_eq!(app.playing.as_ref().unwrap().id, 1);
    shortcut_test_frame(
        &ctx,
        &mut app,
        &mut frame,
        vec![key(egui::Key::ArrowRight, egui::Modifiers::CTRL, false)],
    );
    assert_eq!(app.playing.as_ref().unwrap().id, 2);
}

#[test]
fn the_shuffle_row_scrolls_away_with_the_tracks() {
    let ctx = egui::Context::default();
    let mut app = search_test_app(&ctx);
    app.recent = page(40, &(1..=40).collect::<Vec<_>>()).items;
    app.page = MusicPage::Recent;
    let size = egui::vec2(1040.0, 720.0);
    let mut frame = 0;
    let label = |output: &egui::FullOutput| {
        account_ui_shapes(output)
            .into_iter()
            .find_map(|shape| match shape {
                egui::Shape::Text(text) if text.galley.text() == "Shuffle" => {
                    Some(text.visual_bounding_rect())
                }
                _ => None,
            })
    };
    let mut output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
    for _ in 0..2 {
        output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
    }
    let shown = label(&output).expect("Shuffle over the tracks");
    let _ = account_ui_frame(
        &ctx,
        &mut app,
        size,
        &mut frame,
        vec![
            egui::Event::PointerMoved(egui::pos2(600.0, 400.0)),
            egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: egui::vec2(0.0, -400.0),
                phase: egui::TouchPhase::Move,
                modifiers: egui::Modifiers::NONE,
            },
        ],
    );
    for _ in 0..8 {
        output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
    }
    assert!(
        label(&output).is_none_or(|moved| moved.top() < shown.top() - 100.0),
        "Shuffle stays pinned over the list: {:?} then {:?}",
        shown,
        label(&output)
    );
}

#[test]
fn a_press_on_the_shuffle_row_moves_its_icon_once() {
    let ctx = egui::Context::default();
    let mut app = search_test_app(&ctx);
    app.recent = page(40, &(1..=40).collect::<Vec<_>>()).items;
    app.page = MusicPage::Recent;
    let size = egui::vec2(1040.0, 720.0);
    let mut frame = 0;
    let mut output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
    for _ in 0..2 {
        output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
    }
    let label = account_ui_text_rect(&output, "Shuffle").expect("Shuffle over the tracks");
    // The tops of the two arrowheads beside the label.
    let heads = |output: &egui::FullOutput| -> Vec<f32> {
        account_ui_shapes(output)
            .into_iter()
            .filter_map(|shape| match shape {
                egui::Shape::Path(path) => Some(egui::Rect::from_points(&path.points)),
                _ => None,
            })
            .filter(|rect| {
                rect.right() < label.left()
                    && rect.left() > label.left() - 50.0
                    && (rect.center().y - label.center().y).abs() < 12.0
            })
            .map(|rect| rect.top())
            .collect()
    };
    let rest = heads(&output);
    assert_eq!(rest.len(), 2);
    account_ui_click(&ctx, &mut app, size, &mut frame, label.center());
    let mut moved = 0;
    for _ in 0..12 {
        output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
        moved += u32::from(heads(&output) != rest);
    }
    assert!((1..6).contains(&moved), "{moved}");
    assert_eq!(heads(&output), rest);
}

#[test]
fn the_shuffle_row_over_my_music_plays_it_shuffled_and_is_thinner_than_a_track() {
    let ctx = egui::Context::default();
    let mut app = search_test_app(&ctx);
    app.demo = false;
    app.recent = page(4, &[1, 2, 3, 4]).items;
    app.page = MusicPage::Recent;
    let size = egui::vec2(1040.0, 720.0);
    let mut frame = 0;
    let mut output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
    for _ in 0..2 {
        output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
    }
    let label = account_ui_shapes(&output)
        .into_iter()
        .find_map(|shape| match shape {
            egui::Shape::Text(text) if text.galley.text() == "Shuffle" => {
                Some(text.visual_bounding_rect())
            }
            _ => None,
        })
        .expect("a Shuffle row over the tracks");
    let first_title = account_ui_shapes(&output)
        .into_iter()
        .find_map(|shape| match shape {
            egui::Shape::Text(text) if text.galley.text() == app.recent[0].title.as_str() => {
                Some(text.visual_bounding_rect())
            }
            _ => None,
        })
        .unwrap();
    assert!(
        label.bottom() < first_title.top(),
        "it stands over the tracks"
    );
    assert!(
        (label.left() - first_title.left()).abs() < 1.0,
        "its label lines up with the titles"
    );
    const { assert!(track_sort::SHUFFLE_ROW_HEIGHT < 54.0) };
    // Starting a track starts its link request, which the account
    // frames refuse: click in plain frames.
    press_in_plain_frames(&ctx, &mut app, size, &mut frame, label.center());
    assert!(app.play_order.shuffle());
    let playing = app.playing.as_ref().expect("a track starts").key();
    assert!(app.recent.iter().any(|track| track.key() == playing));
}

/// A click for what starts a track, whose link the account frames refuse to
/// ask for.
fn press_in_plain_frames(
    ctx: &egui::Context,
    app: &mut MusicApp,
    size: egui::Vec2,
    frame: &mut u32,
    at: egui::Pos2,
) {
    let button = |pressed| egui::Event::PointerButton {
        pos: at,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::default(),
    };
    for events in [
        vec![egui::Event::PointerMoved(at)],
        vec![button(true)],
        vec![button(false)],
    ] {
        *frame += 1;
        let _ = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
                time: Some(f64::from(*frame) * 0.1),
                events,
                ..Default::default()
            },
            |ui| app.render(ui),
        );
    }
}

/// The middles of the accent "Shuffle", the plus and the magnifier beside the
/// title of My music, from the left.
fn title_buttons(output: &egui::FullOutput, title: egui::Rect) -> (Option<f32>, Vec<f32>) {
    let level = |rect: egui::Rect| (rect.center().y - title.center().y).abs() < 14.0;
    let mut shuffle: Option<egui::Rect> = None;
    let mut others = Vec::new();
    for shape in account_ui_shapes(output) {
        let rect = shape.visual_bounding_rect();
        if !level(rect) || rect.left() < title.right() || rect.width() > 24.0 {
            continue;
        }
        match shape {
            egui::Shape::Path(path) if path.fill == theme::accent() => {
                shuffle = Some(shuffle.map_or(rect, |all| all.union(rect)));
            }
            egui::Shape::Circle(_) | egui::Shape::LineSegment { .. } => {
                others.push(rect.center().x);
            }
            _ => {}
        }
    }
    (shuffle.map(|rect| rect.center().x), others)
}

#[test]
fn the_search_of_my_music_pushes_the_buttons_beside_it() {
    for width in [1040.0, 640.0] {
        let ctx = egui::Context::default();
        let mut app = search_test_app(&ctx);
        app.demo = false;
        app.library.tracks = page(4, &[1, 2, 3, 4]).items;
        app.library.total = Some(4);
        app.library.exhausted = true;
        let size = egui::vec2(width, 720.0);
        let mut frame = 0;
        let mut output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
        for _ in 0..3 {
            output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
        }
        let title = account_ui_text_rect(&output, "My music");
        // The sidebar names the page too; the title is the bigger one.
        let title = account_ui_shapes(&output)
            .into_iter()
            .filter_map(|shape| match shape {
                egui::Shape::Text(text) if text.galley.text() == "My music" => {
                    Some(text.visual_bounding_rect())
                }
                _ => None,
            })
            .max_by(|a, b| a.height().total_cmp(&b.height()))
            .or(title)
            .expect("the title");
        assert!(account_ui_text_rect(&output, "Search tracks").is_none());
        let (shuffle, _) = title_buttons(&output, title);
        let rest = shuffle.expect("Shuffle beside the title");
        // Shuffle, the plus and the magnifier at the very end stand 40 points
        // apart.
        let magnifier = egui::pos2(size.x - 8.0 - 18.0, title.center().y);
        let middle = magnifier.x - 80.0;
        // Under the pointer each has the square of the magnifier over a
        // playlist's tracks, with no frame; the plus is off without a session.
        for x in [middle, magnifier.x] {
            let at = egui::pos2(x, title.center().y);
            let hover = vec![egui::Event::PointerMoved(at)];
            account_ui_frame(&ctx, &mut app, size, &mut frame, hover);
            let output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
            let squares: Vec<_> = account_ui_shapes(&output)
                .into_iter()
                .filter_map(|shape| match shape {
                    egui::Shape::Rect(square)
                        if (square.rect.size() - egui::Vec2::splat(32.0)).length() < 0.01
                            && square.fill == theme::surface()
                            && square.stroke.is_empty()
                            && square.corner_radius.nw == 8 =>
                    {
                        Some(square.rect.center().x)
                    }
                    _ => None,
                })
                .collect();
            assert!(
                matches!(squares[..], [square] if (square - x).abs() < 1.0),
                "{x}: {squares:?}"
            );
        }
        account_ui_click(&ctx, &mut app, size, &mut frame, magnifier);
        let mut way = vec![rest];
        for _ in 0..8 {
            output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
            way.extend(title_buttons(&output, title).0);
        }
        assert!(app.list_search.is_open() && ctx.text_edit_focused());
        assert!(way.windows(2).all(|pair| pair[1] <= pair[0]), "{way:?}");
        let open = way[way.len() - 1];
        assert!(open < rest - 90.0, "{width}: {way:?}");
        let hint = account_ui_text_rect(&output, "Search tracks").expect("the field");
        assert!(open + 40.0 + 19.0 < hint.left(), "nothing over the field");
        assert!(open - 19.0 > title.left() + 40.0);
        account_ui_frame(
            &ctx,
            &mut app,
            size,
            &mut frame,
            vec![egui::Event::Key {
                key: egui::Key::Escape,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            }],
        );
        for _ in 0..8 {
            output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
        }
        assert!(!app.list_search.is_open());
        assert_eq!(title_buttons(&output, title).0, Some(rest));
        // The button plays the whole list shuffled.
        let at = egui::pos2(middle, title.center().y);
        press_in_plain_frames(&ctx, &mut app, size, &mut frame, at);
        assert!(app.play_order.shuffle() && app.playing.is_some());
    }
}

#[test]
fn shuffle_and_loop_buttons_change_modes_without_interrupting_the_current_track() {
    let ctx = egui::Context::default();
    let mut app = search_test_app(&ctx);
    app.demo = false;
    app.library.tracks = page(4, &[1, 2, 3, 4]).items;
    app.library.exhausted = true;
    app.playing = Some(app.library.tracks[0].clone());
    app.prepare_view_queue();
    app.synchronize_order();
    let size = egui::vec2(1040.0, 720.0);
    let mut frame = 0;
    let mut output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
    for _ in 0..3 {
        output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
    }
    let play = account_ui_shapes(&output)
        .into_iter()
        .find_map(|shape| match shape {
            egui::Shape::Circle(circle)
                if circle.fill == theme::primary()
                    && circle.radius == 19.0
                    && circle.center.y > size.y - 100.0 =>
            {
                Some(circle.center)
            }
            _ => None,
        })
        .unwrap();
    account_ui_click(
        &ctx,
        &mut app,
        size,
        &mut frame,
        play - egui::vec2(96.0, 0.0),
    );
    assert!(app.play_order.shuffle());
    assert_eq!(app.playing.as_ref().unwrap().id, 1);
    let next = app.adjacent_track(true).unwrap();
    assert_ne!(next, (1, 1));
    assert_eq!(app.adjacent_track(true), Some(next));
    for mode in [RepeatMode::All, RepeatMode::One, RepeatMode::Off] {
        account_ui_click(
            &ctx,
            &mut app,
            size,
            &mut frame,
            play + egui::vec2(96.0, 0.0),
        );
        assert_eq!(app.play_order.repeat(), mode);
    }
    assert_eq!(
        app.library
            .tracks
            .iter()
            .map(|track| track.id)
            .collect::<Vec<_>>(),
        [1, 2, 3, 4]
    );
    assert!(app.playback_pending.is_none());
    // Selecting within the same source must preserve the shuffled back-history.
    app.play_order.record_played(next);
    app.playing = app
        .library
        .tracks
        .iter()
        .find(|track| track.key() == next)
        .cloned();
    app.prepare_view_queue();
    assert_eq!(app.adjacent_track(false), Some((1, 1)));
    let old_keys = app.playback_keys();
    app.start_queue(&ctx, Vec::new());
    assert_eq!(app.playback_keys(), old_keys);
}

#[test]
fn recent_restore_keeps_newest_history_even_after_a_finished_write_or_account_reset() {
    let ctx = egui::Context::default();
    let mut app = search_test_app(&ctx);
    app.recent = page(2, &[8, 7]).items;
    app.save_recent(&ctx);
    let deadline = Instant::now() + Duration::from_secs(2);
    while app.recent_save_pending.is_some() {
        app.poll_recent_save(&ctx);
        assert!(Instant::now() < deadline);
        thread::yield_now();
    }
    assert!(app.recent_save_current.is_none());
    assert_eq!(
        app.restored_recent(42, page(1, &[1]).items)
            .iter()
            .map(|track| track.id)
            .collect::<Vec<_>>(),
        [8, 7]
    );
    app.reset();
    assert!(app.recent.is_empty());
    assert_eq!(
        app.restored_recent(42, Vec::new())
            .iter()
            .map(|track| track.id)
            .collect::<Vec<_>>(),
        [8, 7]
    );
    assert!(app.restored_recent(43, Vec::new()).is_empty());
}

#[test]
fn compact_player_enlarges_metadata_and_centers_side_controls_on_the_full_panel() {
    for size in [
        egui::vec2(800.0, 540.0),
        egui::vec2(1040.0, 720.0),
        egui::vec2(1600.0, 900.0),
    ] {
        let ctx = egui::Context::default();
        let mut app = search_test_app(&ctx);
        app.demo = false;
        let mut track = page(1, &[1]).items.remove(0);
        track.title = "Large title".into();
        track.artist = "First, Second".into();
        track.artists = vec![
            ArtistRef {
                id: "first".into(),
                name: "First".into(),
            },
            ArtistRef {
                id: "second".into(),
                name: "Second".into(),
            },
        ];
        app.playing = Some(track);
        let mut frame = 0;
        let mut last = None;
        for compact in [false, true] {
            app.compact_seek_bar = compact;
            let mut output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
            for _ in 0..3 {
                output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
            }
            let shapes = account_ui_shapes(&output);
            let panel = shapes
                .iter()
                .find_map(|shape| match shape {
                    egui::Shape::Rect(rect)
                        if rect.fill == theme::surface()
                            && (rect.rect.width() - size.x).abs() < 0.5
                            && (rect.rect.bottom() - size.y).abs() < 0.5 =>
                    {
                        Some(rect.rect)
                    }
                    _ => None,
                })
                .unwrap();
            let art_size = if compact { 64.0 } else { 40.0 };
            let art = shapes
                .iter()
                .find_map(|shape| match shape {
                    egui::Shape::Rect(rect)
                        if (rect.rect.width() - art_size).abs() < 0.5
                            && (rect.rect.height() - art_size).abs() < 0.5
                            && rect.rect.left() < 30.0
                            && panel.contains_rect(rect.rect) =>
                    {
                        Some(rect.rect)
                    }
                    _ => None,
                })
                .expect("Player artwork");
            let volume = player_volume_rail(&output, size).center();
            assert!((volume.y - art.center().y).abs() < 0.5);
            for (caption, expected_font) in [("Large title", 14.0), ("Second", 12.0)] {
                let font = shapes
                    .iter()
                    .find_map(|shape| match shape {
                        egui::Shape::Text(text)
                            if text.galley.text() == caption
                                && panel.contains_rect(text.visual_bounding_rect()) =>
                        {
                            Some(text.galley.job.sections[0].format.font_id.size)
                        }
                        _ => None,
                    })
                    .unwrap();
                assert_eq!(font, expected_font);
            }
            let title = account_ui_text_rect(&output, "Large title").unwrap();
            let artist = account_ui_text_rect(&output, "Second").unwrap();
            let text_block = title.union(artist);
            assert!((text_block.center().y - art.center().y).abs() < 3.0);
            if compact {
                assert!((art.center().y - panel.center().y).abs() < 0.5);
                assert!(text_block.bottom() < seek_track_in_player(&output, size.y).top());
            }
            last = Some(output);
        }
        let output = last.unwrap();
        let second = account_ui_text_rect(&output, "Second").unwrap().center();
        account_ui_click(&ctx, &mut app, size, &mut frame, second);
        assert!(matches!(&app.page,MusicPage::Artist(artist) if artist.id=="second"));
        assert!(app.playing.is_some());
    }
}

#[test]
fn compact_player_keeps_long_metadata_outside_the_timeline_while_resizing() {
    for duration in [263, u32::MAX] {
        let ctx = egui::Context::default();
        let mut app = search_test_app(&ctx);
        app.demo = false;
        app.compact_seek_bar = true;
        let mut track = page(1, &[1]).items.remove(0);
        track.duration = duration;
        track.title = "LONG_TITLE Very long title / Очень длинное название ".repeat(8);
        track.subtitle = Some("Slowed".into());
        track.artist = "LONG_ARTIST Очень длинный исполнитель ".repeat(8);
        track.artists = vec![ArtistRef {
            id: "long".into(),
            name: track.artist.clone(),
        }];
        app.playing = Some(track);
        let mut frame = 0;
        let mut widths = Vec::new();
        for size in [
            egui::vec2(640.0, 540.0),
            egui::vec2(800.0, 540.0),
            egui::vec2(1040.0, 720.0),
            egui::vec2(1600.0, 900.0),
            egui::vec2(800.0, 540.0),
        ] {
            let mut output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
            for _ in 0..3 {
                output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
            }
            let body = egui::Rect::from_min_size(
                egui::pos2(16.0, size.y - 88.0),
                egui::vec2(size.x - 32.0, 80.0),
            );
            let seek = player_seek_rect(body, true, app.time_slots.unwrap().width);
            let track = seek_track_in_player(&output, size.y);
            widths.push(track.width());
            assert!((seek.center().x - size.x * 0.5).abs() < 0.5);
            let elapsed = account_ui_text_rect(&output, "0:00").unwrap();
            let total = account_ui_text_rect(&output, &time_label(f64::from(duration))).unwrap();
            assert!(elapsed.left() >= seek.left() - 1.0 && total.right() <= seek.right() + 1.0);
            for prefix in ["LONG_TITLE", "LONG_ARTIST"] {
                let visible = output
                    .shapes
                    .iter()
                    .find_map(|shape| match &shape.shape {
                        egui::Shape::Text(text)
                            if text.galley.text().starts_with(prefix)
                                && text.pos.y > body.top() =>
                        {
                            Some(text.visual_bounding_rect().intersect(shape.clip_rect))
                        }
                        _ => None,
                    })
                    .unwrap();
                assert!(
                    visible.right() <= seek.left() - PLAYER_COLUMN_GAP + 1.0,
                    "Metadata overlaps time at {size:?}: {visible:?} vs {seek:?}"
                );
                assert!(!visible.intersects(elapsed) && !visible.intersects(total));
            }
            let volume_left = (body.right() - 160.0).max(seek.right() + PLAYER_COLUMN_GAP);
            assert!(total.right() < volume_left);
        }
        assert!(widths[0] < widths[1] && widths[1] < widths[2]);
        assert_eq!(
            widths[1], widths[4],
            "Returning to a window size must restore the same layout"
        );
    }
}

#[test]
fn the_page_status_is_set_once_per_track_not_on_every_start() {
    let ctx = egui::Context::default();
    let mut app = search_test_app(&ctx);
    let now = Instant::now();
    assert!(app.broadcast_due(Some((1, 7)), now));
    // A retry, a reload after an error, a replay: not again soon after.
    assert!(!app.broadcast_due(Some((1, 7)), now + Duration::from_secs(5)));
    assert!(!app.broadcast_due(Some((1, 7)), now + Duration::from_secs(600)));
    // Another track, or clearing the status, goes at once.
    assert!(app.broadcast_due(Some((1, 8)), now + Duration::from_secs(601)));
    assert!(app.broadcast_due(None, now + Duration::from_secs(602)));
    assert!(app.broadcast_due(Some((1, 8)), now + Duration::from_secs(603)));
    // The same track long after is set again.
    assert!(app.broadcast_due(
        Some((1, 8)),
        now + BROADCAST_REPEAT + Duration::from_secs(700)
    ));
    // Rapid track skips collapse into a single debounced update.
    app.broadcast = true;
    app.schedule_broadcast(&ctx, Some((1, 10)));
    app.schedule_broadcast(&ctx, Some((1, 11)));
    app.schedule_broadcast(&ctx, Some((1, 12)));
    assert_eq!(
        app.broadcast_pending.map(|(key, _)| key),
        Some(Some((1, 12)))
    );
    // Before the debounce expires, it stays queued; once due, it fires once.
    app.poll_broadcast(&ctx);
    assert!(app.broadcast_pending.is_some());
    app.broadcast_pending = Some((Some((1, 12)), Instant::now() - Duration::from_millis(1)));
    app.poll_broadcast(&ctx);
    assert!(app.broadcast_pending.is_none());
    assert_eq!(app.broadcast_sent.map(|(key, _)| key), Some(Some((1, 12))));
}

#[test]
fn the_seek_bar_glows_only_while_waiting_on_vk_and_not_at_once() {
    // Buffering from VK waits on the network; from the cache it doesn't.
    assert!(waits_on_network(
        true,
        false,
        &PlaybackState::Loading,
        false
    ));
    assert!(!waits_on_network(
        true,
        false,
        &PlaybackState::Loading,
        true
    ));
    assert!(waits_on_network(true, true, &PlaybackState::Stopped, true));
    assert!(!waits_on_network(
        true,
        false,
        &PlaybackState::Playing,
        false
    ));
    assert!(!waits_on_network(
        false,
        true,
        &PlaybackState::Loading,
        false
    ));

    let ctx = egui::Context::default();
    let mut app = search_test_app(&ctx);
    app.demo = false;
    let mut track = page(1, &[1]).items.remove(0);
    track.duration = 263;
    app.playing = Some(track);
    // A link being found, with no answer yet.
    let (_sender, receiver) = mpsc::sync_channel(1);
    app.playback_pending = Some(receiver);
    let size = egui::vec2(1040.0, 720.0);
    // The glow: a capsule over the bar whose colour changes along it.
    let glows = |output: &egui::FullOutput| {
        let seek = seek_track_in_player(output, size.y);
        account_ui_shapes(output).into_iter().any(|shape| {
            let egui::Shape::Mesh(mesh) = &shape else {
                return false;
            };
            let mut fills = mesh
                .vertices
                .iter()
                .enumerate()
                .filter(|(index, _)| matches!(index % 4, 1 | 2))
                .map(|(_, vertex)| vertex.color);
            let first = fills.next();
            crate::ui::seek_bar::painted_capsule(shape).is_some_and(|(rect, _)| {
                (rect.center() - seek.center()).length() < 0.5
                    && fills.any(|fill| Some(fill) != first)
            })
        })
    };
    let mut frame = 0;
    // 0.1 s in: a quick start (a cached track) would be playing by now.
    let output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
    let output2 = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
    assert!(!glows(&output) && !glows(&output2));
    let mut output = output2;
    for _ in 0..4 {
        output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
    }
    assert!(glows(&output), "still waiting: the glow shows");
}

#[test]
fn compact_seek_bar_is_centered_and_changes_only_the_timeline_width() {
    for size in [
        egui::vec2(800.0, 540.0),
        egui::vec2(1040.0, 720.0),
        egui::vec2(1600.0, 900.0),
    ] {
        let ctx = egui::Context::default();
        let mut app = search_test_app(&ctx);
        app.demo = false;
        let mut track = page(1, &[1]).items.remove(0);
        track.duration = 263;
        app.playing = Some(track);
        let mut frame = 0;
        let mut wide = None;
        let mut transport_center = None;
        for compact in [false, true] {
            app.compact_seek_bar = compact;
            let mut output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
            for _ in 0..3 {
                output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
            }
            let seek = seek_track_in_player(&output, size.y);
            assert!((seek.center().x - size.x * 0.5).abs() < 1.0);
            let play = account_ui_shapes(&output)
                .into_iter()
                .find_map(|shape| match shape {
                    egui::Shape::Circle(circle)
                        if circle.fill == theme::primary()
                            && (circle.radius - 19.0).abs() < 0.25
                            && circle.center.y > size.y - 100.0 =>
                    {
                        Some(egui::Rect::from_center_size(
                            circle.center,
                            egui::Vec2::splat(38.0),
                        ))
                    }
                    _ => None,
                })
                .unwrap();
            // As far from the player's top as from the bar under it.
            let top = size.y - 80.0 - 2.0 * f32::from(PLAYER_PADDING_Y);
            let (above, below) = (play.top() - top, seek.top() - play.bottom());
            assert!((above - below).abs() <= 1.0, "{above} over, {below} under");
            if let Some(center) = transport_center {
                assert_eq!(play.center(), center);
            } else {
                transport_center = Some(play.center());
            }
            if compact {
                assert!(seek.width() <= 520.0 && seek.width() < wide.unwrap() * 0.7);
            } else {
                wide = Some(seek.width());
            }
            assert!(account_ui_text_rect(&output, "4:23").is_some());
        }
    }
}

#[test]
fn signs_stay_on_pause_while_the_next_track_is_on_its_way() {
    let ctx = egui::Context::default();
    let mut app = account_ui_app(&ctx, Language::English);
    assert!(!app.shows_pause());
    // Switching tracks: stopped while the next link is found.
    let (_sender, receiver) = std::sync::mpsc::channel();
    app.playback_pending = Some(receiver);
    assert!(app.shows_pause());
    app.playback_pending = None;
    // An advance waiting for the next tracks to load.
    app.advance_on_load = true;
    assert!(app.shows_pause());
    app.advance_on_load = false;
    app.mix_advance = true;
    assert!(app.shows_pause());
    app.mix_advance = false;
    assert!(!app.shows_pause());
}

#[test]
fn the_settings_pill_moves_up_to_a_section_above_as_well_as_down() {
    let ctx = egui::Context::default();
    let mut app = account_ui_app(&ctx, Language::English);
    app.settings_open = true;
    app.settings_section = SettingsSection::Cache;
    let size = egui::vec2(1040.0, 720.0);
    let mut frame = 0;
    let in_sidebar = |output: &egui::FullOutput, label: &str| {
        account_ui_shapes(output)
            .into_iter()
            .find_map(|shape| match shape {
                egui::Shape::Text(text) if text.galley.text() == label && text.pos.x < 260.0 => {
                    Some(text.visual_bounding_rect())
                }
                _ => None,
            })
            .unwrap()
    };
    let pill = |output: &egui::FullOutput| {
        account_ui_shapes(output)
            .into_iter()
            .find_map(|shape| match shape {
                egui::Shape::Rect(rect)
                    if rect.fill == theme::active()
                        && (rect.rect.height() - 36.0).abs() < 0.5
                        && rect.rect.left() < 260.0 =>
                {
                    Some(rect.rect)
                }
                _ => None,
            })
            .unwrap()
    };
    let output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
    let cache = pill(&output);
    let general = in_sidebar(&output, "General");
    assert!(cache.contains(in_sidebar(&output, "Cache").center()));
    account_ui_click(&ctx, &mut app, size, &mut frame, general.center());
    assert!(app.settings_section == SettingsSection::General);
    // The frame the new section is drawn in keeps the pill where it was.
    let output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
    assert_eq!(pill(&output), cache);
    // Then it is on its way up, neither still nor already there.
    let output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
    let moving = pill(&output);
    assert!(
        moving.top() < cache.top() - 1.0,
        "{moving:?} from {cache:?}"
    );
    assert!(
        !moving.contains(general.center()),
        "{moving:?} jumped to {general:?}"
    );
    for _ in 0..4 {
        account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
    }
    let output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
    assert!(pill(&output).contains(general.center()));
}

#[test]
fn the_settings_scrollbar_keeps_the_same_gap_above_and_below() {
    let ctx = egui::Context::default();
    let mut app = account_ui_app(&ctx, Language::English);
    app.settings_open = true;
    app.settings_section = SettingsSection::Interface;
    let size = egui::vec2(1040.0, 720.0);
    let mut frame = 0;
    let mut output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
    for _ in 0..4 {
        output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
    }
    let rects: Vec<egui::Rect> = account_ui_shapes(&output)
        .into_iter()
        .filter_map(|shape| match shape {
            egui::Shape::Rect(rect) => Some(rect.rect),
            _ => None,
        })
        .collect();
    // The page under the header, the search field, and the scrollbar's
    // track at the right of the list.
    let page = rects
        .iter()
        .find(|rect| rect.width() > 600.0 && rect.height() > 400.0)
        .unwrap();
    let field = rects
        .iter()
        .find(|rect| {
            (rect.height() - 38.0).abs() < 0.5 && rect.width() > 300.0 && rect.top() > page.top()
        })
        .unwrap();
    let bar = rects
        .iter()
        .filter(|rect| rect.width() <= 10.0 && rect.height() > 100.0 && rect.left() > field.left())
        .max_by(|a, b| a.height().total_cmp(&b.height()))
        .expect("a scrollbar: the section is longer than the window");
    let above = bar.top() - field.bottom();
    let below = page.bottom() - bar.bottom();
    assert!((above - below).abs() < 0.5, "{above} above, {below} below");
    assert!((above - SETTINGS_EDGE).abs() < 0.5, "{above}");
}

#[test]
fn about_settings_contains_brand_and_package_version_in_both_languages() {
    for language in [Language::Russian, Language::English] {
        let ctx = egui::Context::default();
        let mut app = account_ui_app(&ctx, language);
        app.settings_open = true;
        app.settings_section = SettingsSection::General;
        let size = egui::vec2(1040.0, 720.0);
        let mut frame = 0;
        let mut output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
        for _ in 0..3 {
            output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
        }
        let version = format!(
            "{} {}",
            language.text("Версия", "Version"),
            env!("CARGO_PKG_VERSION")
        );
        assert!(account_ui_text_rect(&output, &version).is_none());
        let tab = account_ui_text_rect(&output, language.text("О приложении", "About"))
            .unwrap()
            .center();
        account_ui_click(&ctx, &mut app, size, &mut frame, tab);
        assert!(app.settings_section == SettingsSection::About);
        for _ in 0..3 {
            output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
        }
        let version_rect = account_ui_text_rect(&output, &version).unwrap();
        assert!(
            version_rect.left() > 240.0,
            "Version belongs in the settings content"
        );
        assert!(account_ui_text_rect(&output, "GPL-3.0-only").is_some());
        let icon = |output: &egui::FullOutput| {
            account_ui_shapes(output)
                .into_iter()
                .find_map(|shape| match shape {
                    egui::Shape::Rect(rect)
                        if rect.brush.is_some()
                            && (rect.rect.width() - 56.0).abs() < 0.5
                            && (rect.rect.height() - 56.0).abs() < 0.5
                            && rect.rect.left() > 240.0 =>
                    {
                        Some(rect.rect)
                    }
                    _ => None,
                })
        };
        // A worker makes it.
        let started = std::time::Instant::now();
        while icon(&output).is_none() && started.elapsed().as_secs() < 20 {
            std::thread::sleep(std::time::Duration::from_millis(5));
            output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
        }
        let icon = icon(&output).expect("About should display the embedded application icon");
        let place = |wanted: &str| {
            account_ui_shapes(&output)
                .into_iter()
                .find_map(|shape| match shape {
                    egui::Shape::Text(text) if text.galley.text() == wanted => Some(text),
                    _ => None,
                })
                .unwrap_or_else(|| panic!("{wanted:?} is missing"))
        };
        // The name and the line under it stand at the logo's middle.
        let name = place("VK Fast");
        let about = place(language.text("Музыкальный плеер для VK", "Music player for VK"));
        assert!(name.pos.x > icon.right() && (name.pos.x - about.pos.x).abs() < 1.0);
        let top = name.pos.y + name.galley.mesh_bounds.top();
        let row = &about.galley.rows[0];
        let bottom = about.pos.y + row.pos.y + row.glyphs[0].pos.y;
        assert!(top > icon.top() && bottom < icon.bottom());
        assert!((icon.center().y - (top + bottom) * 0.5).abs() < 1.0);
    }
}

#[test]
fn interface_settings_switch_applies_both_layouts_without_touching_user_preferences() {
    for language in [Language::Russian, Language::English] {
        let ctx = egui::Context::default();
        let mut app = account_ui_app(&ctx, language);
        app.settings_open = true;
        app.settings_section = SettingsSection::General;
        let size = egui::vec2(1040.0, 720.0);
        let mut frame = 0;
        let mut output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
        for _ in 0..3 {
            output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
        }
        let label = language.text(
            "Полоса воспроизведения на всю ширину",
            "Full-width playback bar",
        );
        app.settings_section = SettingsSection::Playback;
        for _ in 0..2 {
            output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
        }
        assert!(
            account_ui_text_rect(
                &output,
                language.text(
                    "Включать микс, когда очередь закончится",
                    "Start a mix when the queue ends"
                )
            )
            .is_some()
        );
        assert!(account_ui_text_rect(&output, language.text("Громкость", "Volume")).is_none());
        let interface = account_ui_text_rect(&output, language.text("Интерфейс", "Interface"))
            .unwrap()
            .center();
        account_ui_click(&ctx, &mut app, size, &mut frame, interface);
        assert!(app.settings_section == SettingsSection::Interface);
        // The page glides to the section.
        for _ in 0..12 {
            output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
        }
        let wide = seek_track_in_player(&output, size.y);
        let switch = account_ui_text_rect(&output, label).unwrap().center();
        account_ui_click(&ctx, &mut app, size, &mut frame, switch);
        assert!(app.compact_seek_bar);
        output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
        assert!(seek_track_in_player(&output, size.y).width() < wide.width() * 0.7);
        account_ui_frame(
            &ctx,
            &mut app,
            size,
            &mut frame,
            vec![egui::Event::Key {
                key: egui::Key::Space,
                physical_key: Some(egui::Key::Space),
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            }],
        );
        assert!(
            app.compact_seek_bar,
            "Space pauses instead of clicking the focused switch"
        );
        account_ui_frame(
            &ctx,
            &mut app,
            size,
            &mut frame,
            vec![egui::Event::Key {
                key: egui::Key::Enter,
                physical_key: Some(egui::Key::Enter),
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            }],
        );
        assert!(
            !app.compact_seek_bar,
            "Enter still activates the focused switch"
        );
        assert!(!app.seek_layout_save_failed);
    }
}

#[test]
fn player_transport_stays_centered_with_solid_glyphs_and_separate_metadata_and_volume() {
    for size in [egui::vec2(800.0, 540.0), egui::vec2(1040.0, 720.0)] {
        for language in [Language::Russian, Language::English] {
            let ctx = egui::Context::default();
            let mut app = account_ui_app(&ctx, language);
            app.session = Some(Session {
                profile: Profile {
                    id: 42,
                    first_name: "Test".into(),
                    last_name: "User".into(),
                    avatar_url: None,
                },
                cache_warning: false,
                music: None,
            });
            let track = Track {
                explicit: false,
                added: None,
                unavailable: None,
                id: 2,
                owner_id: 42,
                title: "TITLE Очень длинное название / A deliberately long track title ".repeat(4),
                artist: "ARTIST Очень длинный исполнитель / A deliberately long artist name "
                    .repeat(4),
                duration: 240,
                url: None,
                cover_url: None,
                subtitle: None,
                artists: Vec::new(),
                album: None,
                library_liked: None,
                release_key: None,
                library_source_key: None,
            };
            app.library.tracks = [1, 2, 3]
                .into_iter()
                .map(|id| Track {
                    unavailable: None,
                    id,
                    ..track.clone()
                })
                .collect();
            app.library.total = Some(3);
            app.library.offset = 3;
            app.library.exhausted = true;
            app.selected = Some(track.key());
            app.playing = Some(track);
            let mut frame = 0;
            let mut output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
            for _ in 0..3 {
                output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
            }
            let shapes = account_ui_shapes(&output);
            let panel = shapes
                .iter()
                .find_map(|shape| match shape {
                    egui::Shape::Rect(rect)
                        if rect.fill == theme::surface()
                            && (rect.rect.width() - size.x).abs() <= 1.0
                            && (rect.rect.bottom() - size.y).abs() <= 1.0 =>
                    {
                        Some(rect.rect)
                    }
                    _ => None,
                })
                .expect("Missing full-width player panel");
            assert!(
                panel.height() <= 100.0,
                "Player scopes inflated the footer: {panel:?}"
            );
            let play = shapes
                .iter()
                .find_map(|shape| match shape {
                    egui::Shape::Circle(circle)
                        if circle.fill == theme::primary()
                            && (circle.radius - 19.0).abs() <= 0.25
                            && panel.contains_rect(shape.visual_bounding_rect()) =>
                    {
                        Some(egui::Rect::from_center_size(
                            circle.center,
                            egui::Vec2::splat(circle.radius * 2.0),
                        ))
                    }
                    _ => None,
                })
                .expect("Missing 38 px primary play/pause button");
            assert!(
                (play.center().x - panel.center().x).abs() <= 1.0,
                "Transport moved off-center at {size:?}: {play:?} in {panel:?}"
            );
            let seek_track = shapes
                .iter()
                .find_map(|shape| {
                    crate::ui::seek_bar::painted_capsule(shape)
                        .map(|(rect, _)| rect)
                        .filter(|rect| {
                            (rect.height() - 7.0).abs() <= 0.5
                                && rect.width() > size.x * 0.5
                                && panel.contains_rect(*rect)
                        })
                })
                .expect("Missing playback position track");
            let expected_y = (panel.top() + seek_track.top()) * 0.5;
            assert!(
                (play.center().y - expected_y).abs() <= 0.5,
                "Transport is not halfway between panel and seek bar: {play:?}, {seek_track:?}, {panel:?}"
            );
            let mut triangles: Vec<_> = shapes
                .iter()
                .filter_map(|shape| match shape {
                    egui::Shape::Path(path)
                        if path.closed
                            && path.points.len() >= 6
                            && path.fill != Color32::TRANSPARENT
                            && path.stroke.width == 0.0 =>
                    {
                        let bounds = egui::Rect::from_points(&path.points);
                        ((bounds.center().y - play.center().y).abs() <= 1.0
                            && (bounds.center().x - play.center().x).abs() < 80.0)
                            .then_some(bounds)
                    }
                    _ => None,
                })
                .collect();
            triangles.sort_by(|left, right| left.center().x.total_cmp(&right.center().x));
            assert_eq!(
                triangles.len(),
                3,
                "Previous/play/next must have filled rounded glyphs"
            );
            assert!(play.contains_rect(triangles[1]));
            assert!(triangles[0].right() < play.left());
            assert!(triangles[2].left() > play.right());
            for triangle in [triangles[0], triangles[2]] {
                assert!(
                    shapes.iter().any(|shape| match shape {
                        egui::Shape::Rect(rect) =>
                            rect.fill != Color32::TRANSPARENT
                                && (1.0..=3.0).contains(&rect.rect.width())
                                && (8.0..=15.0).contains(&rect.rect.height())
                                && (rect.rect.center().y - play.center().y).abs() <= 1.0
                                && rect.rect.center().distance(triangle.center()) < 16.0,
                        _ => false,
                    }),
                    "Previous/next is missing its solid vertical bar"
                );
            }
            let idle_backgrounds = shapes
                .iter()
                .filter(|shape| match shape {
                    egui::Shape::Rect(rect) => {
                        (rect.rect.width() - 38.0).abs() <= 0.5
                            && (rect.rect.height() - 38.0).abs() <= 0.5
                            && (rect.rect.center().y - play.center().y).abs() <= 1.0
                            && (rect.rect.center().x - play.center().x).abs() < 80.0
                    }
                    _ => false,
                })
                .count();
            assert_eq!(
                idle_backgrounds, 0,
                "Idle previous/next acquired circular backgrounds"
            );
            for prefix in ["TITLE ", "ARTIST "] {
                let text = shapes
                    .iter()
                    .find_map(|shape| match shape {
                        egui::Shape::Text(text)
                            if text.galley.text().starts_with(prefix)
                                && panel.contains(text.pos) =>
                        {
                            Some(text.visual_bounding_rect())
                        }
                        _ => None,
                    })
                    .expect("Missing player metadata");
                assert!(
                    text.right() < triangles[0].left() - 5.0,
                    "Long metadata overlaps transport: {text:?} and {:?}",
                    triangles[0]
                );
                assert!(panel.contains_rect(text));
            }
            let volume = player_volume_rail(&output, size);
            assert!(volume.left() >= panel.right() - 160.0);
            assert!(volume.right() <= panel.right() - 8.0);
            assert!(volume.left() > triangles[2].right() + 16.0);
            assert!(panel.contains_rect(volume));
        }
    }
}

#[test]
fn profile_refresh_replaces_numeric_fallback_and_keeps_known_metadata_on_partial_responses() {
    let ctx = egui::Context::default();
    let mut app = account_ui_app(&ctx, Language::English);
    let placeholder = Profile {
        id: 42,
        first_name: "VK".into(),
        last_name: "42".into(),
        avatar_url: Some("https://images.example.test/cached.jpg".into()),
    };
    app.session = Some(Session {
        profile: placeholder.clone(),
        music: None,
        cache_warning: false,
    });
    let fresh = Profile {
        id: 42,
        first_name: "Анна".into(),
        last_name: "Test".into(),
        avatar_url: None,
    };
    for profile in [
        fresh.clone(),
        Profile {
            avatar_url: None,
            ..placeholder.clone()
        },
        Profile { id: 99, ..fresh },
    ] {
        let foreign = profile.id != 42;
        let (sender, receiver) = mpsc::sync_channel(1);
        app.pending = Some(receiver);
        sender
            .send(Ok(Reply::Audio(
                page(0, &[]),
                true,
                Some(RefreshedProfile {
                    profile,
                    cache_warning: false,
                }),
            )))
            .ok()
            .unwrap();
        app.poll(&ctx);
        let session = app.session.as_ref().unwrap();
        assert_eq!(session.profile.display_name(), "Анна Test");
        assert_eq!(session.profile.avatar_url, placeholder.avatar_url);
        if foreign {
            assert!(matches!(
                app.audio_error,
                Some(UiError::Music(ApiError::WrongAccount))
            ));
        }
    }
}

#[test]
fn avatar_refresh_uses_only_the_first_viewer_check_of_the_run() {
    for first in [
        None,
        Some("https://images.example.test/first.jpg".to_owned()),
    ] {
        let ctx = egui::Context::default();
        let mut app = account_ui_app(&ctx, Language::English);
        for avatar in [
            first.clone(),
            Some("https://images.example.test/changed.jpg".to_owned()),
        ] {
            let (sender, receiver) = mpsc::sync_channel(1);
            app.pending = Some(receiver);
            assert!(
                sender
                    .send(Ok(Reply::Audio(
                        page(0, &[]),
                        true,
                        Some(RefreshedProfile {
                            profile: Profile {
                                id: 42,
                                first_name: "Test".into(),
                                last_name: "User".into(),
                                avatar_url: avatar,
                            },
                            cache_warning: false,
                        })
                    )))
                    .is_ok()
            );
            app.poll(&ctx);
            assert!(app.avatar_refresh_ready);
            assert_eq!(app.avatar_refresh_url, first);
        }
    }
}

/// The one sign of loading every page has, if it is on screen.
pub(super) fn loading_ring(output: &egui::FullOutput) -> Option<egui::Pos2> {
    account_ui_shapes(output)
        .into_iter()
        .find_map(crate::ui::spinner::painted_sign)
}

/// The header's settings button, found by the hole of its gear: at rest it has
/// no circle.
fn settings_button(shapes: &[&egui::Shape]) -> Option<egui::Rect> {
    shapes.iter().find_map(|shape| match shape {
        egui::Shape::Circle(circle)
            if (circle.radius - 2.5).abs() < 0.01
                && circle.stroke.width > 0.0
                && circle.center.y < 90.0 =>
        {
            Some(egui::Rect::from_center_size(
                circle.center,
                egui::Vec2::splat(38.0),
            ))
        }
        _ => None,
    })
}

#[test]
fn account_popup_opens_at_avatar_and_closes_without_starting_auth() {
    let id = egui::Id::new("account-popup");
    for size in [egui::vec2(800.0, 540.0), egui::vec2(1040.0, 720.0)] {
        for language in [Language::Russian, Language::English] {
            let ctx = egui::Context::default();
            let mut app = account_ui_app(&ctx, language);
            let mut frame = 0;
            let mut output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
            for _ in 0..3 {
                output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
            }
            assert!(!egui::Popup::is_id_open(&ctx, id));
            let shapes = account_ui_shapes(&output);
            let avatar = shapes
                .iter()
                .find_map(|shape| match shape {
                    egui::Shape::Circle(circle)
                        if circle.radius >= 18.0 && circle.center.y < 90.0 =>
                    {
                        Some(egui::Rect::from_center_size(
                            circle.center,
                            egui::vec2(38.0, 38.0),
                        ))
                    }
                    _ => None,
                })
                .expect("Missing account avatar in header");
            let settings = settings_button(&shapes).expect("Missing settings button in header");
            assert!(avatar.left() > settings.right());
            assert!((avatar.center().y - settings.center().y).abs() <= 1.0);

            account_ui_click(&ctx, &mut app, size, &mut frame, avatar.center());
            assert!(egui::Popup::is_id_open(&ctx, id));
            for _ in 0..3 {
                output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
            }
            let popup = ctx.memory(|memory| memory.area_rect(id)).unwrap();
            let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, size);
            assert!(
                screen.contains_rect(popup),
                "Popup clipped at {size:?}: {popup:?}"
            );
            assert!((popup.right() - avatar.right()).abs() <= 2.0);
            assert!(popup.top() >= avatar.bottom());
            assert!(
                account_ui_text_rect(&output, language.text("Подключение к VK", "Connect to VK"))
                    .is_some()
            );

            account_ui_click(&ctx, &mut app, size, &mut frame, egui::pos2(4.0, 100.0));
            assert!(!egui::Popup::is_id_open(&ctx, id));
            account_ui_click(&ctx, &mut app, size, &mut frame, avatar.center());
            assert!(egui::Popup::is_id_open(&ctx, id));
            account_ui_frame(
                &ctx,
                &mut app,
                size,
                &mut frame,
                vec![egui::Event::Key {
                    key: egui::Key::Escape,
                    physical_key: Some(egui::Key::Escape),
                    pressed: true,
                    repeat: false,
                    modifiers: egui::Modifiers::NONE,
                }],
            );
            assert!(!egui::Popup::is_id_open(&ctx, id));
        }
    }
}

#[test]
fn signed_out_library_centers_login_actions_and_hides_legacy_connection_ui() {
    for size in [egui::vec2(800.0, 540.0), egui::vec2(1040.0, 720.0)] {
        for language in [Language::Russian, Language::English] {
            let ctx = egui::Context::default();
            let mut app = account_ui_app(&ctx, language);
            let mut frame = 0;
            let mut output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
            for _ in 0..3 {
                output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
            }
            let hero =
                account_ui_text_rect(&output, language.text("Музыка рядом", "Your music, closer"))
                    .unwrap();
            let qr = account_ui_button_rect(
                &output,
                language.text("Войти по QR-коду", "Sign in with QR code"),
            );
            assert!(qr.top() > hero.bottom());
            assert!((qr.center().x - hero.center().x).abs() <= 2.0);
            let player = account_ui_shapes(&output)
                .into_iter()
                .find_map(|shape| match shape {
                    egui::Shape::Rect(rect)
                        if (rect.rect.bottom() - size.y).abs() <= 1.0
                            && (rect.rect.width() - size.x).abs() <= 1.0
                            && rect.fill == theme::surface() =>
                    {
                        Some(rect.rect)
                    }
                    _ => None,
                })
                .expect("Missing player panel");
            assert!(
                qr.bottom() <= player.top(),
                "Login actions overlap player at {size:?}: QR {qr:?}, player {player:?}"
            );
            let texts: Vec<_> = account_ui_shapes(&output)
                .into_iter()
                .filter_map(|shape| match shape {
                    egui::Shape::Text(text) => Some(text.galley.text()),
                    _ => None,
                })
                .collect();
            for removed in [
                "Войти через VK",
                "Sign in with VK",
                "Вход по токену",
                "Token sign-in",
                "Посмотреть демо",
                "Explore demo",
                "О подключении",
                "About connecting",
                "Подключение к VK",
                "Connect to VK",
            ] {
                assert!(
                    !texts.contains(&removed),
                    "Legacy connection UI is visible: {removed}"
                );
            }

            let (_sender, receiver) = mpsc::sync_channel(1);
            app.pending = Some(receiver);
            app.restoring = true;
            output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
            assert!(
                account_ui_text_rect(
                    &output,
                    language.text(
                        "Восстанавливаем сохранённый вход…",
                        "Restoring your saved sign-in…"
                    ),
                )
                .is_some()
            );

            app.restoring = false;
            app.session = Some(Session {
                profile: Profile {
                    id: 42,
                    first_name: "Synthetic".into(),
                    last_name: "Listener".into(),
                    avatar_url: None,
                },
                cache_warning: false,
                music: None,
            });
            for _ in 0..8 {
                output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
            }
            assert!(loading_ring(&output).is_some());
            for label in [
                language.text("Войти через VK", "Sign in with VK"),
                language.text("Войти по QR-коду", "Sign in with QR code"),
                language.text("Отменить", "Cancel"),
            ] {
                assert!(account_ui_text_rect(&output, label).is_none());
            }
        }
    }
}

struct CacheScheduleDirectory(std::path::PathBuf);

impl CacheScheduleDirectory {
    fn new() -> Self {
        let mut bytes = [0_u8; 12];
        getrandom::fill(&mut bytes).unwrap();
        let suffix: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
        let path = std::env::temp_dir().join(format!("vk-fast-cache-schedule-{suffix}"));
        std::fs::create_dir(&path).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        Self(path)
    }
}

impl Drop for CacheScheduleDirectory {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn cache_schedule_app() -> (CacheScheduleDirectory, egui::Context, MusicApp, AudioCache) {
    let directory = CacheScheduleDirectory::new();
    let cache = AudioCache::test_at(directory.0.join("audio"), 4096).unwrap();
    let ctx = egui::Context::default();
    let mut app = MusicApp::new(&ctx, false, Language::Russian);
    app.audio_cache = Some(cache.clone());
    app.cache_limit_mb = preferences::DEFAULT_CACHE_MB;
    (directory, ctx, app, cache)
}

fn cache_schedule_key(track_id: i64) -> CacheKey {
    CacheKey {
        account_id: 42,
        owner_id: 42,
        track_id,
        duration: 60,
        format: crate::audio::quality::Format::Mp3,
    }
}

fn finish_cache_schedule_job(app: &mut MusicApp, ctx: &egui::Context) {
    let deadline = Instant::now() + Duration::from_secs(3);
    while app.cache_pending.is_some() {
        app.poll_cache(ctx);
        assert!(Instant::now() < deadline, "Cache job did not complete");
        if app.cache_pending.is_some() {
            thread::sleep(Duration::from_millis(2));
        }
    }
    assert!(app.cache_save_at.is_none());
    assert!(app.volume_save_at.is_none());
}

#[test]
fn cache_settings_snapshot_is_requested_once_per_open_and_refreshed_on_reopen() {
    let (_directory, ctx, mut app, cache) = cache_schedule_app();
    cache
        .write_range(&cache_schedule_key(1), 0, &[0; 64])
        .unwrap();
    let initial = cache.stats();
    assert!(initial.used_bytes > 0);
    app.open_settings(&ctx);
    assert!(app.settings_open);
    assert!(app.cache_pending.is_some());
    assert_eq!(app.cache_jobs, 1);
    app.open_settings(&ctx);
    assert_eq!(app.cache_jobs, 1);
    finish_cache_schedule_job(&mut app, &ctx);
    assert_eq!(
        app.cache_stats.as_ref().unwrap().used_bytes,
        initial.used_bytes
    );

    cache
        .write_range(&cache_schedule_key(2), 0, &[0; 64])
        .unwrap();
    let updated = cache.stats();
    assert!(updated.used_bytes > initial.used_bytes);
    for (frame, section) in [
        SettingsSection::Cache,
        SettingsSection::General,
        SettingsSection::Playback,
    ]
    .into_iter()
    .enumerate()
    {
        app.settings_section = section;
        let mut output = ctx.run_ui(
            egui::RawInput {
                time: Some(frame as f64 + 10.0),
                ..Default::default()
            },
            |ui| app.settings_content(ui),
        );
        output.textures_delta.clear();
        // Empty input must never arm a real preference write, even if a
        // future UI regression causes this test to fail during teardown.
        let cache_save = app.cache_save_at.take();
        let volume_save = app.volume_save_at.take();
        assert!(cache_save.is_none());
        assert!(volume_save.is_none());
        app.open_settings(&ctx);
        app.poll_cache(&ctx);
        assert!(app.cache_pending.is_none());
    }
    // The old implementation polled cache size every second while the
    // settings window was open. Cross that interval without changing state.
    thread::sleep(Duration::from_millis(1100));
    for _ in 0..3 {
        app.poll_cache(&ctx);
    }
    assert!(app.cache_pending.is_none());
    assert_eq!(app.cache_jobs, 1);
    assert_eq!(
        app.cache_stats.as_ref().unwrap().used_bytes,
        initial.used_bytes
    );

    app.settings_open = false;
    app.open_settings(&ctx);
    assert!(app.cache_pending.is_some());
    assert_eq!(app.cache_jobs, 2);
    finish_cache_schedule_job(&mut app, &ctx);
    let snapshot = app.cache_stats.as_ref().unwrap();
    assert_eq!(snapshot.used_bytes, updated.used_bytes);
    assert_eq!(snapshot.limit_bytes, updated.limit_bytes);
    drop(app);
}

#[test]
fn cache_settings_open_reuses_pending_apply_or_clear_result() {
    for (action, expected_limit, clears) in [
        (CacheAction::Apply(2048), 2048, false),
        (CacheAction::Clear, 4096, true),
    ] {
        let (_directory, ctx, mut app, cache) = cache_schedule_app();
        cache
            .write_range(&cache_schedule_key(1), 0, &[0; 64])
            .unwrap();
        app.cache_error = true;
        app.start_cache_job(&ctx, action);
        assert_eq!(app.cache_jobs, 1);
        app.open_settings(&ctx);
        assert!(app.settings_open);
        assert_eq!(app.cache_jobs, 1, "the pending job's result is reused");
        finish_cache_schedule_job(&mut app, &ctx);
        assert!(!app.cache_error);
        let snapshot = app.cache_stats.as_ref().unwrap();
        assert_eq!(snapshot.limit_bytes, expected_limit);
        if clears {
            assert_eq!(snapshot.used_bytes, 0);
        } else {
            assert!(snapshot.used_bytes > 0);
        }
        app.poll_cache(&ctx);
        app.open_settings(&ctx);
        assert!(app.cache_pending.is_none());
        assert_eq!(app.cache_jobs, 1);
        drop(app);
    }
}

#[test]
fn cache_settings_failed_or_disconnected_job_waits_for_explicit_reopen() {
    for disconnected in [false, true] {
        let (_directory, ctx, mut app, _cache) = cache_schedule_app();
        let (sender, receiver) = mpsc::sync_channel(1);
        app.cache_pending = Some(receiver);
        app.open_settings(&ctx);
        assert_eq!(app.cache_jobs, 0);
        if !disconnected {
            sender.send(Err(())).unwrap();
        }
        drop(sender);
        app.poll_cache(&ctx);
        assert!(app.cache_error);
        assert!(app.cache_pending.is_none());
        for section in [SettingsSection::Cache, SettingsSection::General] {
            app.settings_section = section;
            app.open_settings(&ctx);
            app.poll_cache(&ctx);
            assert!(app.cache_pending.is_none());
        }
        assert_eq!(app.cache_jobs, 0);
        app.settings_open = false;
        app.open_settings(&ctx);
        assert!(app.cache_pending.is_some());
        finish_cache_schedule_job(&mut app, &ctx);
        assert!(!app.cache_error);
        assert_eq!(app.cache_stats.as_ref().unwrap().used_bytes, 0);
        drop(app);
    }
}

pub(crate) fn resume_test_app(ctx: &egui::Context) -> MusicApp {
    let mut app = account_ui_app(ctx, Language::English);
    app.session = Some(Session {
        profile: Profile {
            id: 42,
            first_name: "Test".into(),
            last_name: "User".into(),
            avatar_url: None,
        },
        music: None,
        cache_warning: false,
    });
    app.library.exhausted = true;
    app
}

fn resume_test_saved(position: f64) -> playback_resume::Snapshot {
    let mut track = page(1, &[7]).items.remove(0);
    track.title = "Saved current track".into();
    track.artist = "Saved artist".into();
    track.duration = 200;
    track.url = Some("https://audio.example.test/stale?access_token=synthetic".into());
    track.album = Some(AlbumRef {
        id: 8,
        owner_id: -7,
        title: "Saved album".into(),
        access_key: Some("synthetic-stale-album-key".into()),
        cover_url: None,
    });
    track.library_liked = Some(false);
    track.release_key = Some((-7, 8));
    playback_resume::Snapshot {
        track,
        position,
        queue: None,
    }
}

#[test]
fn playback_resume_is_applied_only_after_accepting_the_saved_account_reply() {
    let ctx = egui::Context::default();
    let mut app = account_ui_app(&ctx, Language::English);
    let session = resume_test_app(&ctx).session.take().unwrap();
    let (sender, receiver) = mpsc::sync_channel(1);
    app.pending = Some(receiver);
    assert!(app.playing.is_none());
    assert!(
        sender
            .send(Ok(Reply::Connected(
                Box::new(session),
                Some(UiError::Music(ApiError::Network)),
                false,
                Vec::new(),
                Vec::new(),
                Some(Box::new(resume_test_saved(42.75))),
                None,
            )))
            .is_ok()
    );
    app.poll(&ctx);
    assert_eq!(app.session.as_ref().unwrap().profile.id, 42);
    assert_eq!(app.playback_snapshot().state, PlaybackState::Paused);
    assert_eq!(app.playback_snapshot().position, 42.75);
    assert!(matches!(
        app.audio_error,
        Some(UiError::Music(ApiError::Network))
    ));
    assert!(app.workers.is_empty() && app.playback_pending.is_none());
}

#[test]
fn the_queue_an_artist_page_started_comes_back_after_a_restart() {
    let ctx = egui::Context::default();
    let mut app = resume_test_app(&ctx);
    let mut source = page(3, &[6, 7, 8]).items;
    for track in &mut source {
        track.title = format!("Artist song {}", track.id);
    }
    let mut added = page(1, &[90]).items.remove(0);
    added.owner_id = -5;
    app.play_queue = Some(source.clone());
    app.queue_origin = Some("artist:canonical".into());
    app.playing = Some(source[1].clone());
    app.selected = Some(source[1].key());
    app.synchronize_order();
    app.play_order.enqueue(added.key());
    app.queued_tracks.insert(added.key(), added.clone());
    let (owner, saved) = app.playback_resume_snapshot().unwrap();
    let queue = saved.queue.as_ref().unwrap();
    assert_eq!(queue.origin, "artist:canonical");
    assert_eq!(queue.tracks.len(), 3);
    assert_eq!(queue.added[0].key(), added.key());
    // A fresh start of the app with that snapshot.
    let mut restarted = resume_test_app(&ctx);
    restarted.restore_playback_resume(owner, Some(saved));
    assert_eq!(restarted.queue_origin.as_deref(), Some("artist:canonical"));
    let keys: Vec<_> = restarted
        .play_queue
        .as_ref()
        .unwrap()
        .iter()
        .map(Track::key)
        .collect();
    assert_eq!(keys, source.iter().map(Track::key).collect::<Vec<_>>());
    assert_eq!(restarted.playing.as_ref().unwrap().key(), source[1].key());
    let upcoming: Vec<_> = restarted
        .play_order
        .upcoming(Some(source[1].key()), false)
        .into_iter()
        .map(|entry| entry.key)
        .collect();
    assert_eq!(upcoming, [added.key(), source[2].key()]);
    assert_eq!(restarted.player.snapshot().state, PlaybackState::Stopped);
    assert!(restarted.workers.is_empty());
}

#[test]
fn playback_resume_restores_a_visible_paused_track_without_audio_or_resolution() {
    let ctx = egui::Context::default();
    let mut app = resume_test_app(&ctx);
    app.restore_playback_resume(43, Some(resume_test_saved(42.75)));
    assert!(
        app.playing.is_none(),
        "A different account must not restore its track"
    );
    app.restore_playback_resume(42, Some(resume_test_saved(42.75)));
    assert_eq!(app.player.snapshot().state, PlaybackState::Stopped);
    let shown = app.playback_snapshot();
    assert_eq!(shown.state, PlaybackState::Paused);
    assert_eq!(shown.position, 42.75);
    assert_eq!(app.playing.as_ref().unwrap().key(), (1, 7));
    assert!(app.playing.as_ref().unwrap().url.is_none());
    assert!(
        app.playing
            .as_ref()
            .unwrap()
            .album
            .as_ref()
            .unwrap()
            .access_key
            .is_none()
    );
    assert_eq!(app.playing.as_ref().unwrap().library_liked, Some(false));
    assert!(app.playback_pending.is_none() && app.metadata_request.is_none());
    assert!(app.workers.is_empty());
    assert_eq!(app.player.decoder_starts(), 0);
    let mut frame = 0;
    let size = egui::vec2(1040.0, 720.0);
    let mut output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
    for _ in 0..3 {
        output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
    }
    assert!(account_ui_text_rect(&output, "Saved current track").is_some());
    assert!(account_ui_text_rect(&output, "0:42").is_some());
    assert!(account_ui_text_rect(&output, "3:20").is_some());
    assert!(app.playback_pending.is_none() && app.workers.is_empty());
    let (owner, saved) = app.playback_resume_snapshot().unwrap();
    assert_eq!(owner, 42);
    assert_eq!(saved.position, 42.75);
    assert_eq!(saved.track.release_key, Some((-7, 8)));
    app.reset();
    assert!(
        app.playback_resume_snapshot().is_none(),
        "Logging out must not overwrite a saved file with empty state"
    );
}

#[test]
fn playback_resume_play_keeps_the_offset_through_transient_resolution_failure_and_success() {
    let ctx = egui::Context::default();
    let mut app = resume_test_app(&ctx);
    app.restore_playback_resume(42, Some(resume_test_saved(76.25)));
    // Play finds the saved track without opening audio. A transient network
    // failure keeps its resume offset; a permanent missing stream is skipped.
    app.toggle_playback(&ctx);
    assert!(
        app.playback_pending.is_some(),
        "The restored track can be found outside the library"
    );
    assert_eq!(app.resume_position, Some(76.25));
    assert_eq!(app.playback_resume_snapshot().unwrap().1.position, 76.25);
    for worker in app.workers.drain(..) {
        worker.join().unwrap();
    }
    let (sender, receiver) = mpsc::sync_channel(1);
    sender
        .send(Err(UiError::Music(ApiError::Network)))
        .ok()
        .unwrap();
    app.playback_pending = Some(receiver);
    app.poll_playback(&ctx);
    assert!(matches!(
        app.playback_error,
        Some(UiError::Music(ApiError::Network))
    ));
    assert_eq!(app.resume_position, Some(76.25));
    assert_eq!(app.playback_snapshot().state, PlaybackState::Paused);

    let (player, _commands) = Player::test_paused(200, 0.0);
    app.player = player;
    app.player.stop();
    let (sender, receiver) = mpsc::sync_channel(1);
    app.playback_pending = Some(receiver);
    assert!(
        sender
            .send(Ok(ResolvedTrack {
                stand_in: false,
                track: app.playing.clone().unwrap(),
                link: None.into(),
                cache_key: CacheKey {
                    account_id: 42,
                    owner_id: 1,
                    track_id: 7,
                    duration: 200,
                    format: crate::audio::quality::Format::Mp3,
                },
            }))
            .is_ok()
    );
    app.poll_playback(&ctx);
    assert!(app.resume_position.is_none());
    assert_eq!(app.player.snapshot().state, PlaybackState::Loading);
    assert_eq!(app.player.snapshot().position, 76.25);
    assert_eq!(app.playback_resume_snapshot().unwrap().1.position, 76.25);
    assert_eq!(
        app.player.decoder_starts(),
        0,
        "The synthetic player never opens audio"
    );
}

#[test]
fn the_player_is_not_greyed_while_a_link_is_asked_for() {
    let ctx = egui::Context::default();
    let mut app = account_ui_app(&ctx, Language::English);
    let track = page(1, &[55]).items.remove(0);
    let (player, _commands) = Player::test_paused(track.duration, 0.0);
    app.player = player;
    app.playing = Some(track);
    let size = egui::vec2(1100.0, 700.0);
    let mut tick = 0;
    // The player's round button and everything as wide as its bar.
    let mut look = |app: &mut MusicApp| {
        let mut output = egui::FullOutput::default();
        for _ in 0..8 {
            output = account_ui_frame(&ctx, app, size, &mut tick, Vec::new());
        }
        let shapes = account_ui_shapes(&output);
        let circle = shapes.iter().find_map(|shape| match shape {
            egui::Shape::Circle(circle) if circle.radius == 19.0 => Some(circle.fill),
            _ => None,
        });
        let bar = shapes.iter().find_map(|shape| match shape {
            egui::Shape::Mesh(mesh)
                if mesh.calc_bounds().width() > 200.0 && mesh.calc_bounds().height() < 10.0 =>
            {
                mesh.vertices.iter().map(|vertex| vertex.color.a()).max()
            }
            _ => None,
        });
        (circle.expect("Play"), bar.expect("the bar"))
    };
    let still = look(&mut app);
    let (_wait, receiver) = mpsc::sync_channel(1);
    app.playback_pending = Some(receiver);
    assert_eq!(look(&mut app), still);
}

#[test]
fn toggle_playback_works_while_track_is_resolving_and_loading() {
    let ctx = egui::Context::default();
    let mut app = resume_test_app(&ctx);
    let track = page(1, &[55]).items.remove(0);
    let (player, _commands) = Player::test_paused(track.duration, 0.0);
    app.player = player;
    app.player.stop();
    app.playing = Some(track.clone());
    let (sender, receiver) = mpsc::sync_channel(1);
    app.playback_pending = Some(receiver);

    // Resolving: shows Pause initially; toggling flips pause_after_resolve cleanly.
    assert!(app.shows_pause());
    app.toggle_playback(&ctx);
    assert!(app.pause_after_resolve);
    assert!(!app.shows_pause());
    app.toggle_playback(&ctx);
    assert!(!app.pause_after_resolve);
    assert!(app.shows_pause());
    app.toggle_playback(&ctx);
    assert!(app.pause_after_resolve);

    // Once resolved, the track starts paused and one toggle resumes it immediately.
    sender
        .send(Ok(ResolvedTrack {
            stand_in: false,
            track: track.clone(),
            link: Some("https://audio.example.test/55.mp3".into()).into(),
            cache_key: CacheKey {
                account_id: 42,
                owner_id: track.owner_id,
                track_id: track.id,
                duration: track.duration,
                format: crate::audio::quality::Format::Mp3,
            },
        }))
        .ok()
        .unwrap();
    app.poll_playback(&ctx);
    assert!(!app.pause_after_resolve);
    assert_eq!(app.player.snapshot().state, PlaybackState::Paused);
    assert!(!app.shows_pause());

    app.toggle_playback(&ctx);
    assert_eq!(app.player.snapshot().state, PlaybackState::Loading);
    assert!(app.shows_pause());
    app.toggle_playback(&ctx);
    assert_eq!(app.player.snapshot().state, PlaybackState::Paused);
    assert!(!app.shows_pause());
}

#[test]
fn playback_resume_seek_saves_only_the_released_position_and_supports_keys() {
    let ctx = egui::Context::default();
    let mut app = resume_test_app(&ctx);
    app.restore_playback_resume(42, Some(resume_test_saved(40.0)));
    let size = egui::vec2(1040.0, 720.0);
    let mut frame = 0;
    let mut output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
    for _ in 0..3 {
        output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
    }
    let rail = seek_track_in_player(&output, size.y);
    let point = egui::pos2(egui::lerp(rail.x_range(), 0.75), rail.center().y);
    account_ui_frame(&ctx, &mut app, size, &mut frame, seek_pointer(point, true));
    assert!(app.seek_position.is_some());
    assert_eq!(app.playback_resume_snapshot().unwrap().1.position, 40.0);
    assert_eq!(app.resume_position, Some(40.0));
    account_ui_frame(&ctx, &mut app, size, &mut frame, seek_pointer(point, false));
    let released = app.resume_position.unwrap();
    assert!((released - 150.0).abs() < 1.0);
    assert_eq!(app.playback_resume_snapshot().unwrap().1.position, released);
    assert!(app.seek_position.is_none());
    app.seek_by(5.0);
    assert!((app.resume_position.unwrap() - released - 5.0).abs() < 1e-6);
    app.previous_track(&ctx);
    assert_eq!(app.resume_position, Some(0.0));
    assert_eq!(app.player.snapshot().state, PlaybackState::Stopped);
    assert_eq!(app.player.decoder_starts(), 0);
    assert!(app.workers.is_empty());
}

/// A time of the player: where it is and where each of its glyphs starts.
fn player_time(output: &egui::FullOutput, label: &str, below: f32) -> Option<Vec<(char, f32)>> {
    account_ui_shapes(output)
        .into_iter()
        .find_map(|shape| match shape {
            egui::Shape::Text(text) if text.galley.text() == label && text.pos.y > below => {
                let row = &text.galley.rows[0];
                let glyph = |glyph: &egui::epaint::text::Glyph| {
                    (glyph.chr, text.pos.x + row.pos.x + glyph.pos.x)
                };
                Some(row.glyphs.iter().map(glyph).collect())
            }
            _ => None,
        })
}

#[test]
fn the_players_time_stands_still_and_counts_down_on_a_click() {
    let ctx = egui::Context::default();
    let mut app = resume_test_app(&ctx);
    let mut saved = resume_test_saved(0.0);
    saved.track.duration = 635;
    app.restore_playback_resume(42, Some(saved));
    let size = egui::vec2(1040.0, 720.0);
    let below = size.y - 100.0;
    let mut frame = 0;
    for _ in 0..3 {
        account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
    }
    let mut at = |app: &mut MusicApp, seconds: f64| {
        app.resume_position = Some(seconds);
        account_ui_frame(&ctx, app, size, &mut frame, Vec::new())
    };
    let colon = |output: &egui::FullOutput, label: &str| {
        let glyphs = player_time(output, label, below).expect(label);
        glyphs.iter().find(|glyph| glyph.0 == ':').unwrap().1
    };
    // Ones are narrower than the other digits, and ten minutes have one more.
    let output = at(&mut app, 50.0);
    let place = colon(&output, "0:50");
    let bar = seek_track_in_player(&output, size.y);
    for (seconds, label) in [
        (51.0, "0:51"),
        (71.0, "1:11"),
        (599.0, "9:59"),
        (600.0, "10:00"),
    ] {
        let now = colon(&at(&mut app, seconds), label);
        assert!((now - place).abs() < 0.01, "{label}: {now}, not {place}");
    }
    let output = at(&mut app, 50.0);
    let length = player_time(&output, "10:35", below).expect("the length")[2].1;
    let point = egui::pos2(length, bar.center().y);
    let mut frame = 100;
    let clicked = account_ui_click(&ctx, &mut app, size, &mut frame, point);
    assert_eq!(
        clicked.platform_output.cursor_icon,
        egui::CursorIcon::Default
    );
    let mut at = |app: &mut MusicApp, seconds: f64| {
        app.resume_position = Some(seconds);
        account_ui_frame(&ctx, app, size, &mut frame, Vec::new())
    };
    let output = at(&mut app, 24.0);
    let place = colon(&output, "−10:11");
    assert_eq!(seek_track_in_player(&output, size.y), bar, "the bar stays");
    for (seconds, label) in [(35.0, "−10:00"), (36.0, "−9:59"), (635.0, "−0:00")] {
        let now = colon(&at(&mut app, seconds), label);
        assert!((now - place).abs() < 0.01, "{label}: {now}, not {place}");
    }
    account_ui_click(&ctx, &mut app, size, &mut frame, point);
    let output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
    assert!(player_time(&output, "10:35", below).is_some());
}

#[test]
fn playback_resume_preserves_unknown_duration_and_clamps_known_duration() {
    let ctx = egui::Context::default();
    let mut app = resume_test_app(&ctx);
    let mut saved = resume_test_saved(71.25);
    saved.track.duration = 0;
    app.restore_playback_resume(42, Some(saved));
    assert_eq!(app.resume_position, Some(71.25));
    assert_eq!(app.playback_resume_snapshot().unwrap().1.position, 71.25);
    let mut frame = 0;
    let size = egui::vec2(1040.0, 720.0);
    let mut output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
    for _ in 0..3 {
        app.seek_position = Some(599.0); // Disabled previews cannot replace committed time.
        output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
    }
    assert!(account_ui_text_rect(&output, "1:11").is_some());
    assert!(account_ui_text_rect(&output, "0:00").is_some());
    assert!(account_ui_text_rect(&output, "0:01").is_none());
    assert_eq!(app.resume_position, Some(71.25));
    assert!(app.seek_position.is_none());
    assert!(app.time_slots.unwrap().width < 48.0);
    app.restore_playback_resume(42, Some(resume_test_saved(251.25)));
    assert_eq!(app.resume_position, Some(200.0));
    assert_eq!(app.playback_resume_snapshot().unwrap().1.position, 200.0);
}

#[test]
fn playback_resume_snapshot_captures_live_committed_time_while_loading() {
    let ctx = egui::Context::default();
    let mut app = resume_test_app(&ctx);
    let saved = resume_test_saved(40.0);
    app.playing = Some(saved.track);
    let (player, _commands) = Player::test_paused(200, 51.25);
    app.player = player;
    app.seek_position = Some(123.0);
    assert_eq!(app.playback_resume_snapshot().unwrap().1.position, 51.25);
    app.player.play_cached(
        CacheKey {
            account_id: 42,
            owner_id: 1,
            track_id: 7,
            duration: 200,
            format: crate::audio::quality::Format::Mp3,
        },
        None,
        65.5,
    );
    assert_eq!(app.player.snapshot().state, PlaybackState::Loading);
    assert_eq!(app.playback_resume_snapshot().unwrap().1.position, 65.5);
}

pub(super) fn page(count: usize, ids: &[i64]) -> AudioPage {
    AudioPage {
        count: Some(count),
        exhausted: None,
        items: ids
            .iter()
            .map(|id| Track {
                explicit: false,
                added: None,
                unavailable: None,
                id: *id,
                owner_id: 1,
                artist: "A".into(),
                title: "T".into(),
                duration: 1,
                url: None,
                cover_url: None,
                subtitle: None,
                artists: Vec::new(),
                album: None,
                library_liked: None,
                release_key: None,
                library_source_key: None,
            })
            .collect(),
    }
}

pub(super) fn search_test_app(ctx: &egui::Context) -> MusicApp {
    let mut app = account_ui_app(ctx, Language::English);
    app.demo = true;
    app.session = Some(Session {
        profile: Profile {
            id: 42,
            first_name: "Test".into(),
            last_name: "User".into(),
            avatar_url: None,
        },
        music: None,
        cache_warning: false,
    });
    app
}

#[test]
fn the_fullscreen_cover_preloads_only_with_focus_or_open_fullscreen() {
    let ctx = egui::Context::default();
    let mut app = search_test_app(&ctx);
    app.demo = false;
    let mut track = page(1, &[7]).items.remove(0);
    track.cover_url = Some("https://sun9-1.vkuserphoto.ru/impg/a/b.jpg".into());
    app.playing = Some(track);
    let focus = |focused: bool| {
        ctx.run_ui(
            egui::RawInput {
                focused,
                ..Default::default()
            },
            |_| {},
        )
        .textures_delta
        .clear();
    };
    focus(false);
    app.preload_fullscreen_cover(&ctx);
    assert_eq!(app.preloaded_cover, None, "nothing in the background");
    focus(true);
    app.preload_fullscreen_cover(&ctx);
    assert_eq!(
        app.preloaded_cover.as_deref(),
        Some("https://sun9-1.vkuserphoto.ru/impg/a/b.jpg"),
        "fetched once focus returns"
    );
    // Open fullscreen lyrics load their cover without focus too.
    app.playing.as_mut().unwrap().cover_url =
        Some("https://sun9-1.vkuserphoto.ru/impg/a/c.jpg".into());
    focus(false);
    app.lyrics.fullscreen = true;
    app.preload_fullscreen_cover(&ctx);
    assert_eq!(
        app.preloaded_cover.as_deref(),
        Some("https://sun9-1.vkuserphoto.ru/impg/a/c.jpg")
    );
}

#[test]
fn track_buttons_work_before_my_music_has_loaded() {
    let ctx = egui::Context::default();
    let mut app = search_test_app(&ctx);
    app.demo = false;
    // Unverified, so nothing reaches VK: requests wait for verification.
    app.session.as_mut().unwrap().music = Some(ApiClient::synthetic());
    assert!(!app.search_ready(), "My music's first page has not come");
    assert!(app.vk_connected());
    let track = page(1, &[7]).items.remove(0);
    let mut enabled = Vec::new();
    ctx.run_ui(egui::RawInput::default(), |ui| {
        for button in crate::ui::track_buttons::Button::ALL {
            if app.track_button(ui, &track, button).0.enabled() {
                enabled.push(button);
            }
        }
    })
    .textures_delta
    .clear();
    use crate::ui::track_buttons::Button;
    let waiting = [Button::AddToPlaylist, Button::RemoveFromPlaylist];
    let expected: Vec<_> = Button::ALL
        .into_iter()
        .filter(|button| !waiting.contains(button))
        .collect();
    assert_eq!(enabled, expected, "only playlists wait for My music");
    app.toggle_like(&ctx, track);
    let request = app
        .like_request
        .take()
        .expect("the heart sends its request");
    request.canceled.store(true, Ordering::Release);
}

#[test]
fn links_from_later_launches_wait_for_music_and_open_the_newest_release() {
    let ctx = egui::Context::default();
    let mut app = search_test_app(&ctx);
    app.demo = false;
    let activation = crate::platform::single_instance::Activation::default();
    app.attach_instance(activation.clone());
    activation.open_link("https://vk.ru/audio1_2");
    activation.open_link("https://example.com/not-music");
    activation.open_link("https://vk.ru/music/album/-2000_5_ab");
    app.poll_links(&ctx);
    // No music session yet: the newest music link waits for it.
    let album = AlbumRef {
        id: 5,
        owner_id: -2000,
        title: String::new(),
        access_key: Some("ab".into()),
        cover_url: None,
    };
    assert_eq!(
        app.pending_link,
        Some(crate::platform::link_router::Target::Album(album.clone()))
    );
    assert!(activation.take_links().is_empty());
    assert!(app.page != MusicPage::Album(album.clone()));
    assert!(app.workers.is_empty());
    assert!(
        link_page(crate::platform::link_router::Target::Album(album.clone()))
            == MusicPage::Album(album)
    );
    assert!(
        link_page(crate::platform::link_router::Target::Track(
            crate::platform::link_router::TrackLink {
                key: (1, 2),
                access_key: Some("0a1b".into()),
            }
        )) == MusicPage::TrackAlbum((1, 2), String::new())
    );
    let artist = ArtistRef {
        id: "synthetic".into(),
        name: "synthetic".into(),
    };
    assert!(
        link_page(crate::platform::link_router::Target::Artist(artist.clone()))
            == MusicPage::Artist(artist)
    );
}

#[test]
fn a_linked_track_plays_as_its_own_queue_instead_of_opening_its_release() {
    let ctx = egui::Context::default();
    let mut app = search_test_app(&ctx);
    app.demo = false;
    app.library.tracks = page(2, &[1, 2]).items;
    let mut linked = page(1, &[7]).items.remove(0);
    linked.owner_id = -2001;
    linked.title = "Linked track".into();
    let page_before = app.page.clone();
    let (sender, receiver) = mpsc::sync_channel(1);
    app.link_track = Some(LinkTrackRequest {
        canceled: Arc::new(AtomicBool::new(false)),
        receiver,
    });
    app.poll_link_track(&ctx);
    assert!(app.link_track.is_some(), "waits for the lookup");
    sender.send(Ok(linked.clone())).unwrap();
    app.poll_link_track(&ctx);
    assert!(app.link_track.is_none());
    assert_eq!(app.playing.as_ref().map(Track::key), Some(linked.key()));
    assert_eq!(
        app.play_queue
            .as_deref()
            .map(|queue| queue.iter().map(Track::key).collect::<Vec<_>>()),
        Some(vec![linked.key()])
    );
    assert_eq!(app.queue_origin.as_deref(), Some("link:-2001_7"));
    assert!(app.page == page_before, "the page stays where it was");

    let (sender, receiver) = mpsc::sync_channel(1);
    app.link_track = Some(LinkTrackRequest {
        canceled: Arc::new(AtomicBool::new(false)),
        receiver,
    });
    sender.send(Err(ApiError::NoStream)).unwrap();
    app.poll_link_track(&ctx);
    assert_eq!(app.track_menu_error, Some(ApiError::NoStream));
    assert_eq!(app.playing.as_ref().map(Track::key), Some(linked.key()));
}

#[test]
fn exit_leaves_pending_reads_behind_but_waits_for_saves() {
    let ctx = egui::Context::default();
    let mut app = search_test_app(&ctx);
    let saved = Arc::new(AtomicBool::new(false));
    let done = saved.clone();
    // The library check reads the whole of My music at a background pace.
    for name in ["vk-search", "vk-library-check"] {
        app.workers.push(
            thread::Builder::new()
                .name(name.into())
                .spawn(|| thread::sleep(Duration::from_secs(5)))
                .unwrap(),
        );
    }
    app.workers.push(
        thread::Builder::new()
            .name("vk-recent-cache".into())
            .spawn(move || {
                thread::sleep(Duration::from_millis(100));
                done.store(true, Ordering::Release);
            })
            .unwrap(),
    );
    let started = Instant::now();
    drop(app);
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "{:?}",
        started.elapsed()
    );
    assert!(saved.load(Ordering::Acquire), "a save is not cut off");
    assert!(read_only_worker(Some("vk-home")));
    assert!(!read_only_worker(Some("vk-playlist-add")));
    assert!(!read_only_worker(None));
}

#[test]
fn link_handler_switch_describes_the_browser_and_waits_for_windows_confirmation() {
    let ctx = egui::Context::default();
    let mut app = search_test_app(&ctx);
    app.language = Language::Russian;
    app.settings_open = true;
    app.settings_section = SettingsSection::General;
    app.link_handler = Some(crate::platform::link_router::Status {
        enabled: true,
        active: false,
        browser: Some("Helium".into()),
    });
    let mut frame = 0;
    let mut output = account_ui_frame(
        &ctx,
        &mut app,
        egui::vec2(1040.0, 720.0),
        &mut frame,
        Vec::new(),
    );
    for _ in 0..2 {
        output = account_ui_frame(
            &ctx,
            &mut app,
            egui::vec2(1040.0, 720.0),
            &mut frame,
            Vec::new(),
        );
    }
    assert!(account_ui_text_rect(&output, "Открывать ссылки VK Музыки в VK Fast").is_some());
    let texts: Vec<String> = account_ui_shapes(&output)
        .into_iter()
        .filter_map(|shape| match shape {
            egui::Shape::Text(text) => Some(text.galley.text().to_owned()),
            _ => None,
        })
        .collect();
    assert!(
        texts
            .iter()
            .any(|text| text.ends_with("остальные ссылки — в Helium.")),
        "{texts:?}"
    );
    assert!(
        texts
            .iter()
            .any(|text| text.starts_with("Осталось выбрать VK Fast"))
    );
    app.link_handler.as_mut().unwrap().active = true;
    for _ in 0..2 {
        output = account_ui_frame(
            &ctx,
            &mut app,
            egui::vec2(1040.0, 720.0),
            &mut frame,
            Vec::new(),
        );
    }
    assert!(account_ui_text_rect(&output, "Открыть параметры Windows").is_none());
    assert!(SettingsQuery::new("ссылки браузер").matches(Setting::LinkHandler));
    assert!(SettingsQuery::new("open links").matches(Setting::LinkHandler));
}

#[test]
fn expired_music_key_keeps_profile_and_cached_tracks_across_library_home_and_playlists() {
    let ctx = egui::Context::default();
    let mut app = search_test_app(&ctx);
    app.library.tracks = page(2, &[1, 2]).items;
    app.recent = page(1, &[3]).items;
    let (sender, receiver) = mpsc::sync_channel(1);
    app.pending = Some(receiver);
    sender
        .send(Err(UiError::Music(ApiError::TokenExpired)))
        .unwrap();
    app.poll(&ctx);
    assert!(matches!(
        app.audio_error,
        Some(UiError::Music(ApiError::TokenExpired))
    ));

    let (sender, receiver) = mpsc::sync_channel(1);
    app.home_request = Some(HomeRequest {
        owner: 42,
        canceled: Arc::new(AtomicBool::new(false)),
        receiver,
    });
    sender.send(Err(ApiError::TokenExpired)).unwrap();
    app.poll_home(&ctx);
    assert_eq!(app.home_error, Some(ApiError::TokenExpired));

    let (sender, receiver) = mpsc::sync_channel(1);
    app.playlist_request = Some(PlaylistRequest {
        owner: 42,
        canceled: Arc::new(AtomicBool::new(false)),
        receiver,
    });
    sender.send(Err(ApiError::TokenExpired)).unwrap();
    app.poll_playlists(&ctx);
    assert_eq!(app.playlist_error, Some(ApiError::TokenExpired));
    assert_eq!(app.session.as_ref().unwrap().profile.id, 42);
    assert_eq!(app.library.tracks.len(), 2);
    assert_eq!(app.recent.len(), 1);
    assert!(app.auth_error.is_none());
}

fn like_test_page(count: usize, ids: &[i64]) -> AudioPage {
    let mut result = page(count, ids);
    for track in &mut result.items {
        track.owner_id = 42;
    }
    result
}

fn like_reply(owner: i64, source: Track, result: Result<LibraryChange, ApiError>) -> LikeRequest {
    let (sender, receiver) = mpsc::sync_channel(1);
    sender.send(result).ok().unwrap();
    LikeRequest {
        owner,
        source,
        adding: true,
        hidden: None,
        restore_index: None,
        canceled: Arc::new(AtomicBool::new(false)),
        receiver,
    }
}

#[test]
fn library_hearts_wait_for_vk_and_map_the_new_owned_copy_without_changing_playback() {
    let ctx = egui::Context::default();
    let mut app = search_test_app(&ctx);
    app.library = Library::from_cached(like_test_page(2, &[1, 2]).items);
    app.library.offset = 100;
    let mut source = like_test_page(1, &[9]).items.remove(0);
    source.owner_id = -10;
    source.library_liked = Some(false);
    app.play_queue = Some(vec![source.clone()]);
    app.queue_origin = Some("search:query".into());
    app.playing = Some(source.clone());
    app.recent = vec![source.clone()];
    assert!(!app.track_is_liked(&source));
    let (sender, receiver) = mpsc::sync_channel(1);
    app.like_request = Some(LikeRequest {
        owner: 42,
        source: source.clone(),
        adding: true,
        hidden: None,
        restore_index: None,
        canceled: Arc::new(AtomicBool::new(false)),
        receiver,
    });
    app.poll_like(&ctx);
    assert_eq!(app.library.tracks.len(), 2);
    assert!(!app.track_is_liked(&source));
    sender
        .send(Ok(LibraryChange::Added((42, 999))))
        .ok()
        .unwrap();
    app.poll_like(&ctx);
    assert!(app.like_request.is_none());
    assert_eq!(app.library.tracks[0].key(), (42, 999));
    assert_eq!(app.library.tracks[0].release_key, Some(source.key()));
    assert!(app.library.tracks[0].url.is_none());
    assert_eq!(app.library.offset, 100);
    assert!(app.track_is_liked(&source));
    assert_eq!(app.playing.as_ref().unwrap().key(), source.key());
    assert_eq!(app.play_queue.as_ref().unwrap()[0].key(), source.key());
    assert_eq!(app.recent[0].library_liked, Some(true));
    assert_eq!(app.owned_library_key(&source), Some((42, 999)));
    app.apply_library_change(&ctx, &source, LibraryChange::Added((42, 999)));
    assert_eq!(
        app.library
            .tracks
            .iter()
            .filter(|track| track.key() == (42, 999))
            .count(),
        1
    );
}

#[test]
fn removing_playing_library_track_keeps_queue_and_rejects_stale_refresh_rows() {
    let ctx = egui::Context::default();
    let mut app = search_test_app(&ctx);
    app.library.refresh(like_test_page(100, &[1, 2, 3]));
    let mut original = app.library.tracks[0].clone();
    original.library_liked = Some(true);
    original.release_key = Some((-5, 71));
    app.library.tracks[0] = original.clone();
    app.playing = Some(original.clone());
    app.selected = Some(original.key());
    app.recent = vec![original.clone()];
    app.queue_origin = Some("library".into());
    app.synchronize_order();
    app.apply_library_change(&ctx, &original, LibraryChange::Removed(vec![(42, 1)]));
    assert_eq!(
        app.library
            .tracks
            .iter()
            .map(Track::key)
            .collect::<Vec<_>>(),
        vec![(42, 2), (42, 3)]
    );
    assert_eq!(app.playing.as_ref().unwrap().key(), (42, 1));
    assert_eq!(app.playing.as_ref().unwrap().library_liked, Some(false));
    assert_eq!(app.recent[0].library_liked, Some(false));
    assert_eq!(app.adjacent_track(true), Some((42, 2)));
    assert!(app.library_queue_active());
    assert!(!app.allow_queue_wrap());
    let (sender, receiver) = mpsc::sync_channel(1);
    sender
        .send(Ok(Reply::Audio(
            like_test_page(100, &[1, 2, 3, 4]),
            true,
            None,
        )))
        .ok()
        .unwrap();
    app.pending = Some(receiver);
    app.poll(&ctx);
    assert_eq!(
        app.library.offset, 4,
        "Pagination must count even a hidden stale row"
    );
    assert_eq!(app.library.fresh_prefix, 3);
    assert!(
        !app.library
            .tracks
            .iter()
            .any(|track| track.key() == (42, 1))
    );
    assert!(
        app.play_queue
            .as_ref()
            .unwrap()
            .iter()
            .any(|track| track.key() == (42, 4))
    );
    assert!(!app.track_is_liked(&original));
    app.apply_library_change(&ctx, &original, LibraryChange::Added(original.key()));
    assert!(app.track_is_liked(&original));
    assert_eq!(app.library.tracks[0].key(), original.key());
}

#[test]
fn error_notices_hide_by_themselves_and_short_notices_fit_their_text() {
    let ctx = egui::Context::default();
    let mut app = search_test_app(&ctx);
    let size = egui::vec2(1100.0, 760.0);
    let mut frame = 0;
    app.track_menu_error = Some(ApiError::Network);
    let mut output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
    for _ in 0..2 {
        output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
    }
    let until = app.error_closing.expect("errors hide by themselves");
    assert!(until > Instant::now() + Duration::from_secs(5));
    let color = |label: &str| {
        account_ui_shapes(&output)
            .into_iter()
            .find_map(|shape| match shape {
                egui::Shape::Text(text) if text.galley.text() == label => {
                    Some(text.galley.job.sections[0].format.color)
                }
                _ => None,
            })
    };
    let title = color("Could not complete the action").unwrap();
    let body = color(&ApiError::Network.localized(Language::English)).unwrap();
    assert_eq!((title, body), (Color32::WHITE, theme::muted()));
    // The same error keeps its time; it ends with a fade.
    account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
    assert_eq!(app.error_closing, Some(until));
    app.error_closing = Some(Instant::now());
    account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
    assert!(app.track_menu_error.is_none() && app.error_closing.is_none());
    // A short notice is its text plus the frame's margins.
    app.playlist_notice("Link copied");
    let mut output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
    for _ in 0..2 {
        output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
    }
    let text = account_ui_text_rect(&output, "Link copied").unwrap();
    let area = ctx
        .memory(|memory| memory.area_rect(egui::Id::new("track-menu-notice")))
        .unwrap();
    assert!(
        area.height() <= text.height() + 2.0 * 12.0 + 6.0,
        "{area:?} for {text:?}"
    );
}

/// Presses the heart of `track`; the worker it starts asks nobody, and the
/// answer is what the test sends.
fn press_like(
    app: &mut MusicApp,
    ctx: &egui::Context,
    track: &Track,
) -> mpsc::SyncSender<Result<LibraryChange, ApiError>> {
    app.demo = false;
    app.session.as_mut().unwrap().music = Some(ApiClient::synthetic());
    app.toggle_like(ctx, track.clone());
    let (sender, receiver) = mpsc::sync_channel(1);
    let request = app.like_request.as_mut().expect("the heart was pressed");
    request.canceled.store(true, Ordering::Release);
    request.canceled = Arc::new(AtomicBool::new(false));
    request.receiver = receiver;
    sender
}

#[test]
fn a_removed_track_leaves_the_list_at_once_and_returns_when_vk_refuses() {
    let ctx = egui::Context::default();
    let mut app = search_test_app(&ctx);
    app.library.refresh(like_test_page(3, &[1, 2, 3]));
    let ids = |app: &MusicApp| {
        app.library
            .tracks
            .iter()
            .map(|track| track.id)
            .collect::<Vec<_>>()
    };
    let track = app.library.tracks[1].clone();
    app.playing = Some(track.clone());
    let answer = press_like(&mut app, &ctx, &track);
    assert_eq!(ids(&app), [1, 3], "before VK has answered");
    assert!(!app.track_is_liked(&track));
    assert!(app.heart_break.is_some(), "its hearts elsewhere break");
    // What plays goes on from its place.
    assert_eq!(app.play_queue.as_ref().unwrap().len(), 3);
    // A second press waits for the first.
    let other = app.library.tracks[0].clone();
    app.toggle_like(&ctx, other.clone());
    assert_eq!(ids(&app), [1, 3]);
    // A list VK sent before the removal does not bring it back.
    app.library.refresh(like_test_page(3, &[1, 2, 3]));
    app.reconcile_library_removals();
    assert_eq!(ids(&app), [1, 3]);
    app.poll_like(&ctx);
    assert!(app.like_request.is_some());

    // Refused: it is back in its place, once, with a whole heart.
    answer.send(Err(ApiError::Network)).ok().unwrap();
    app.poll_like(&ctx);
    assert_eq!(ids(&app), [1, 2, 3]);
    assert_eq!(app.library.fresh_prefix, 3);
    assert!(app.track_is_liked(&track) && app.heart_break.is_none());
    assert!(app.like_error.is_some() && app.library_undo.is_none());
    assert!(app.removed_from_library.is_empty());

    // Confirmed: it stays away, and Undo knows its place.
    let answer = press_like(&mut app, &ctx, &track);
    answer
        .send(Ok(LibraryChange::Removed(vec![(42, 2)])))
        .ok()
        .unwrap();
    app.poll_like(&ctx);
    assert_eq!(ids(&app), [1, 3]);
    assert_eq!(app.library_undo.as_ref().unwrap().index, Some(1));
    assert!(app.heart_break.is_some(), "VK's answer does not cut it");
}

/// The mark shows at once; the track that plays is skipped only after VK has
/// confirmed it and the thumb has struck.
#[test]
fn a_dislike_shows_at_once_and_skips_the_track_after_the_blow() {
    let ctx = egui::Context::default();
    let mut app = search_test_app(&ctx);
    app.demo = false;
    app.session.as_mut().unwrap().music = Some(ApiClient::synthetic());
    let track = page(1, &[7]).items.remove(0);
    let other = page(1, &[8]).items.remove(0);
    app.playing = Some(track.clone());
    let press = |app: &mut MusicApp| {
        app.toggle_dislike(&ctx, &track);
        let (sender, receiver) = mpsc::sync_channel(1);
        app.dislike_request.as_mut().unwrap().receiver = receiver;
        sender
    };
    let enabled = |app: &MusicApp, track: &Track| {
        let mut enabled = false;
        ctx.run_ui(egui::RawInput::default(), |ui| {
            enabled = app.dislike_button(ui, track).enabled();
        })
        .textures_delta
        .clear();
        enabled
    };
    let answer = press(&mut app);
    assert!(app.track_is_disliked(&track) && !app.track_is_disliked(&other));
    assert!(app.thumb_swing(&track).unwrap().down && app.thumb_swing(&other).is_none());
    assert!(enabled(&app, &track) && !enabled(&app, &other));
    answer.send(Err(ApiError::TooOften)).unwrap();
    app.poll_dislike(&ctx);
    assert!(!app.track_is_disliked(&track) && app.thumb_swing(&track).is_none());
    assert_eq!(app.track_menu_error, Some(ApiError::TooOften));

    let answer = press(&mut app);
    answer.send(Ok(())).unwrap();
    app.poll_dislike(&ctx);
    assert!(app.track_is_disliked(&track) && app.dislike_skip.is_some());
    app.poll_dislike(&ctx);
    assert!(app.dislike_skip.is_some(), "the thumb still moves");
    app.dislike_skip.as_mut().unwrap().1 -= Duration::from_secs(1);
    app.poll_dislike(&ctx);
    assert!(app.dislike_skip.is_none());

    // Taken off before that, the track plays on.
    app.playing = Some(track.clone());
    app.dislike_skip = Some((track.key(), Instant::now()));
    let answer = press(&mut app);
    assert!(app.dislike_skip.is_none() && !app.track_is_disliked(&track));
    assert!(!app.thumb_swing(&track).unwrap().down);
    answer.send(Ok(())).unwrap();
    app.poll_dislike(&ctx);
    assert!(!app.track_is_disliked(&track) && app.dislike_skip.is_none());
}

/// VK restores a removed track only for a while, and says it did even later:
/// past Undo the heart adds the track anew.
#[test]
fn a_heart_pressed_again_restores_only_while_undo_is_offered() {
    let ctx = egui::Context::default();
    let mut app = search_test_app(&ctx);
    app.library.refresh(like_test_page(3, &[1, 2, 3]));
    let track = app.library.tracks[1].clone();
    let removed = |app: &mut MusicApp| {
        let answer = press_like(app, &ctx, &track);
        answer
            .send(Ok(LibraryChange::Removed(vec![(42, 2)])))
            .ok()
            .unwrap();
        app.poll_like(&ctx);
        assert!(!app.track_is_liked(&track) && app.library_undo.is_some());
    };
    removed(&mut app);
    let answer = press_like(&mut app, &ctx, &track);
    let request = app.like_request.as_ref().unwrap();
    assert_eq!(request.restore_index, Some(1), "the same as Undo");
    assert!(request.adding && app.library_undo.is_none());
    answer.send(Ok(LibraryChange::Added((42, 2)))).ok().unwrap();
    app.poll_like(&ctx);
    assert_eq!(app.library.tracks[1].id, 2, "back in its place");

    removed(&mut app);
    app.library_undo.as_mut().unwrap().until = Instant::now();
    let answer = press_like(&mut app, &ctx, &track);
    assert_eq!(app.like_request.as_ref().unwrap().restore_index, None);
    // A new copy, on top; the old one's heart is its own.
    answer.send(Ok(LibraryChange::Added((42, 9)))).ok().unwrap();
    app.poll_like(&ctx);
    let ids: Vec<_> = app.library.tracks.iter().map(|track| track.id).collect();
    assert_eq!(ids, [9, 1, 3]);
    assert!(app.track_is_liked(&track));
}

#[test]
fn a_like_shows_at_once_and_without_a_spinner() {
    let ctx = egui::Context::default();
    let mut app = search_test_app(&ctx);
    let mut track = page(1, &[7]).items.remove(0);
    track.owner_id = -10;
    track.library_liked = Some(false);
    let mut other = track.clone();
    other.id = 8;
    // Whether the heart is filled, and can be pressed.
    let heart = |app: &MusicApp, track: &Track| {
        let mut enabled = false;
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            enabled = app.like_button(ui, track).enabled();
        });
        output.textures_delta.clear();
        assert!(
            !output
                .shapes
                .iter()
                .any(|shape| crate::ui::spinner::painted_ring(&shape.shape).is_some()),
            "a spinner"
        );
        let filled = output
            .shapes
            .iter()
            .any(|shape| matches!(shape.shape, egui::Shape::Mesh(_)));
        (filled, enabled)
    };
    let answer = press_like(&mut app, &ctx, &track);
    assert_eq!(heart(&app, &track), (true, true), "as if VK had answered");
    assert_eq!(heart(&app, &other), (false, false), "others wait");
    assert!(!app.track_is_liked(&track), "not saved until VK confirms");
    answer.send(Err(ApiError::Network)).ok().unwrap();
    app.poll_like(&ctx);
    assert_eq!(heart(&app, &track), (false, true), "VK refused");
    assert_eq!(heart(&app, &other), (false, true));
}

#[test]
fn removal_notice_offers_undo_that_restores_the_row_in_place() {
    let ctx = egui::Context::default();
    let mut app = search_test_app(&ctx);
    app.library.refresh(like_test_page(3, &[1, 2, 3]));
    let track = app.library.tracks[1].clone();
    app.like_request = Some(like_reply(
        42,
        track.clone(),
        Ok(LibraryChange::Removed(vec![track.key()])),
    ));
    app.poll_like(&ctx);
    assert_eq!(app.library.tracks.len(), 2);
    let (_, until) = app.track_menu_notice.clone().unwrap();
    let undo = app.library_undo.as_ref().unwrap();
    assert_eq!(undo.until, until, "the undo belongs to this notice");
    assert_eq!((undo.row.key(), undo.index), (track.key(), Some(1)));
    // A newer notice hides the button; its own expiry drops the undo.
    app.playlist_notice("Link copied");
    assert_ne!(app.track_menu_notice.as_ref().unwrap().1, until);
    let undo = app.library_undo.take().unwrap();
    let mut request = like_reply(42, undo.row, Ok(LibraryChange::Added(track.key())));
    request.restore_index = undo.index;
    app.like_request = Some(request);
    app.poll_like(&ctx);
    let keys: Vec<_> = app.library.tracks.iter().map(Track::key).collect();
    assert_eq!(keys, [(42, 1), (42, 2), (42, 3)]);
    assert!(app.track_is_liked(&track));
    assert!(app.library_undo.is_none(), "restoring offers no new undo");
    app.reset();
    assert!(app.library_undo.is_none() && app.error_closing.is_none());
}

#[test]
fn my_music_dates_are_when_the_copy_was_added_not_the_sources() {
    let ctx = egui::Context::default();
    let mut app = search_test_app(&ctx);
    // A track from someone's playlist: its date is when it joined that
    // playlist, or its release.
    let mut source = like_test_page(1, &[9]).items.remove(0);
    source.owner_id = -10;
    source.added = Some(1_500_000_000);
    let before = chrono::Utc::now().timestamp();
    app.apply_library_change(&ctx, &source, LibraryChange::Added((42, 77)));
    let saved = app
        .library
        .tracks
        .iter()
        .find(|track| track.key() == (42, 77))
        .unwrap();
    assert!(saved.added.is_some_and(|added| added >= before));
    // VK's own date for the copy replaces a wrong one in My music, but a
    // playlist row keeps the date it joined that playlist.
    let mut wrong = like_test_page(1, &[5]).items.remove(0);
    wrong.added = Some(1_400_000_000);
    app.library.tracks.push(wrong.clone());
    let album = AlbumRef {
        owner_id: 42,
        id: 3,
        title: "Mine".into(),
        access_key: None,
        cover_url: None,
    };
    let mut in_playlist = wrong.clone();
    in_playlist.added = Some(1_450_000_000);
    app.details.insert(
        MusicPage::Playlist(album.clone()).detail_key().unwrap(),
        Arc::new(DetailPage::Playlist(crate::vk::api::AlbumPage {
            unfinished: false,
            next_track: None,
            kind: Default::default(),
            album,
            artists: Vec::new(),
            year: None,
            description: None,
            creator: None,
            tracks: vec![in_playlist],
            total_tracks: Some(1),
            stats: crate::vk::api::AlbumStats::default(),
        })),
    );
    let mut fresh = wrong.clone();
    fresh.added = Some(1_700_000_000);
    let (sender, receiver) = mpsc::sync_channel(1);
    sender.send(Ok(vec![fresh])).ok().unwrap();
    app.metadata_request = Some(MetadataRequest {
        owner: 42,
        canceled: Arc::new(AtomicBool::new(false)),
        receiver,
    });
    app.poll_metadata(&ctx);
    let library = app
        .library
        .tracks
        .iter()
        .find(|track| track.key() == wrong.key())
        .unwrap();
    assert_eq!(library.added, Some(1_700_000_000));
    let DetailPage::Playlist(page) = app.details.values().next().unwrap().as_ref() else {
        panic!()
    };
    assert_eq!(page.tracks[0].added, Some(1_450_000_000));
}

#[test]
fn library_like_errors_and_previous_account_replies_leave_membership_unchanged() {
    let ctx = egui::Context::default();
    let mut app = search_test_app(&ctx);
    app.library.refresh(like_test_page(1, &[1]));
    let track = app.library.tracks[0].clone();
    app.like_request = Some(like_reply(42, track.clone(), Err(ApiError::Network)));
    app.poll_like(&ctx);
    assert_eq!(app.like_error, Some(ApiError::Network));
    assert!(app.track_is_liked(&track));
    app.like_request = Some(like_reply(
        99,
        track.clone(),
        Ok(LibraryChange::Removed(vec![track.key()])),
    ));
    app.poll_like(&ctx);
    assert_eq!(app.library.tracks.len(), 1);
    assert!(app.removed_from_library.is_empty());
    let request = like_reply(42, track, Ok(LibraryChange::Added((42, 8))));
    let canceled = request.canceled.clone();
    app.like_request = Some(request);
    app.reset();
    assert!(canceled.load(Ordering::Acquire));
    assert!(app.like_request.is_none());
    assert!(app.like_aliases.is_empty());
}

#[test]
fn fresh_membership_replaces_cached_flags_but_cannot_undo_a_newer_local_change() {
    let ctx = egui::Context::default();
    let mut app = search_test_app(&ctx);
    let mut source = like_test_page(1, &[9]).items.remove(0);
    source.owner_id = -8;
    source.library_liked = Some(false);
    app.recent = vec![source.clone()];
    let mut fresh = source.clone();
    fresh.library_liked = Some(true);
    for locally_removed in [false, true] {
        if locally_removed {
            app.removed_from_library.insert(source.key());
        }
        let (sender, receiver) = mpsc::sync_channel(1);
        sender.send(Ok(vec![fresh.clone()])).ok().unwrap();
        app.metadata_request = Some(MetadataRequest {
            owner: 42,
            canceled: Arc::new(AtomicBool::new(false)),
            receiver,
        });
        app.poll_metadata(&ctx);
        assert_eq!(app.recent[0].library_liked, Some(!locally_removed));
    }
    app.removed_from_library.clear();
    app.recent[0].library_liked = Some(false);
    app.apply_library_change(&ctx, &source, LibraryChange::AlreadyAdded);
    assert!(
        app.library.tracks.is_empty(),
        "Unknown owned identities must never be invented"
    );
    assert_eq!(app.recent[0].library_liked, Some(true));
    assert!(app.library_refresh_due);
}

#[test]
fn hearts_recover_confirmed_source_identity_and_preserve_explicit_unliked_history() {
    let ctx = egui::Context::default();
    let mut app = search_test_app(&ctx);
    let mut owned = like_test_page(1, &[1]).items.remove(0);
    owned.release_key = Some((-6, 99));
    owned.library_source_key = Some((-6, 99));
    app.library.tracks = vec![owned.clone()];
    let mut source = owned.clone();
    source.owner_id = -6;
    source.id = 99;
    source.release_key = None;
    source.library_source_key = None;
    assert_eq!(app.owned_library_key(&source), Some(owned.key()));
    assert!(app.track_is_liked(&source));
    let mut unrelated = source.clone();
    unrelated.id = 100;
    assert!(
        !app.track_is_liked(&unrelated),
        "Matching text must never imply membership"
    );
    app.apply_library_change(&ctx, &source, LibraryChange::Removed(vec![owned.key()]));
    owned.library_liked = Some(false);
    app.removed_from_library.clear(); // Simulate a restart with persisted recent metadata.
    assert!(!app.track_is_liked(&owned));
}

#[test]
fn row_hearts_are_left_of_duration_and_do_not_trigger_the_row_play_action() {
    let ctx = egui::Context::default();
    let mut app = search_test_app(&ctx);
    app.demo = false;
    app.library.refresh(like_test_page(1, &[1]));
    let track = app.library.tracks[0].clone();
    let mut action = None;
    let mut tick = 0;
    let mut frame = |app: &mut MusicApp, events: Vec<egui::Event>| {
        tick += 1;
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(640.0, 100.0),
                )),
                time: Some(f64::from(tick) * 0.1),
                focused: true,
                events,
                ..Default::default()
            },
            |ui| {
                action = app.track_row(ui, &track, 0, false, track_sort::Extra::default());
            },
        );
        let duration = account_ui_text_rect(&output, &track.duration_label());
        // The heart has a fixed 22px hitbox, six pixels before the duration.
        let position = duration
            .map(|time| egui::pos2(time.left() - 17.0, time.center().y))
            .unwrap();
        output.textures_delta.clear();
        position
    };
    frame(&mut app, Vec::new());
    let position = frame(&mut app, Vec::new());
    frame(&mut app, seek_pointer(position, true));
    frame(&mut app, seek_pointer(position, false));
    // Disabled until a verified music session exists, and never falls
    // through to starting the row when clicked in that state.
    assert!(action.is_none());
    assert!(app.playing.is_none());
    app.session.as_mut().unwrap().music = Some(ApiClient::synthetic());
    // A new closure avoids holding the previous frame's action borrow.
    let mut enabled_action = None;
    for (tick, events) in [
        Vec::new(),
        seek_pointer(position, true),
        seek_pointer(position, false),
    ]
    .into_iter()
    .enumerate()
    {
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(640.0, 100.0),
                )),
                time: Some(1.0 + tick as f64 * 0.1),
                focused: true,
                events,
                ..Default::default()
            },
            |ui| {
                enabled_action = app.track_row(ui, &track, 0, false, track_sort::Extra::default());
            },
        );
        output.textures_delta.clear();
    }
    assert!(
        matches!(enabled_action,Some(TrackAction::ToggleLike(ref selected)) if selected.key()==track.key())
    );
    assert!(app.like_request.is_none() && app.playing.is_none());
}

#[test]
fn track_menus_open_on_child_controls_in_rows_and_player_and_copy_the_clicked_link() {
    for footer in [false, true] {
        for target in 0..4 {
            let ctx = egui::Context::default();
            let mut app = search_test_app(&ctx);
            let mut track = page(1, &[71]).items.remove(0);
            track.title = "Context song".into();
            track.artist = "Context artist".into();
            track.artists = vec![ArtistRef {
                id: "context-artist".into(),
                name: track.artist.clone(),
            }];
            track.release_key = Some((-7, 99));
            track.url = Some("https://example.invalid/private-stream".into());
            app.library.tracks.push(track.clone());
            app.library.exhausted = true;
            app.playing = Some(track.clone());
            app.play_queue = Some(vec![track.clone()]);
            let size = egui::vec2(1040.0, 720.0);
            let mut frame = 0;
            let mut output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
            for _ in 0..3 {
                output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
            }
            let label_rect = |label: &str| {
                let mut rects: Vec<_> = account_ui_shapes(&output)
                    .into_iter()
                    .filter_map(|shape| match shape {
                        egui::Shape::Text(text) if text.galley.text() == label => {
                            Some(text.visual_bounding_rect())
                        }
                        _ => None,
                    })
                    .collect();
                rects.sort_by(|a, b| a.top().total_cmp(&b.top()));
                *if footer { rects.last() } else { rects.first() }.unwrap()
            };
            let title = label_rect(&track.title);
            let position = match target {
                0 => title.center(),
                1 => label_rect(&track.artist).center(),
                2 => title.left_center() - egui::vec2(25.0, 0.0),
                _ if footer => title.right_center() + egui::vec2(17.0, 0.0),
                _ => {
                    let duration = label_rect(&track.duration_label());
                    duration.left_center() - egui::vec2(17.0, 0.0)
                }
            };
            for pressed in [true, false] {
                account_ui_frame(
                    &ctx,
                    &mut app,
                    size,
                    &mut frame,
                    vec![
                        egui::Event::PointerMoved(position),
                        egui::Event::PointerButton {
                            pos: position,
                            button: egui::PointerButton::Secondary,
                            pressed,
                            modifiers: egui::Modifiers::NONE,
                        },
                    ],
                );
            }
            output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
            // In the player only the title and artists open the menu,
            // not the cover or the heart next to them.
            if footer && target >= 2 {
                assert!(account_ui_text_rect(&output, "Copy link").is_none());
                continue;
            }
            // On an artist's name the menu is the artist's own.
            let artist = target == 1;
            let labels: &[&str] = if artist {
                &["Go to artist", "Go to artist mix", "Follow", "Copy link"]
            } else {
                &["Add to queue", "Go to artist", "Go to album", "Copy link"]
            };
            for label in labels {
                assert!(
                    account_ui_text_rect(&output, label).is_some(),
                    "Missing {label}, footer={footer}, target={target}"
                );
            }
            assert_eq!(
                account_ui_text_rect(&output, "Add to queue").is_none(),
                artist
            );
            let link = if artist {
                "https://vk.ru/artist/context-artist"
            } else {
                "https://vk.ru/audio-7_99"
            };
            let copy = account_ui_text_rect(&output, "Copy link").unwrap().center();
            let copied = account_ui_click(&ctx, &mut app, size, &mut frame, copy);
            assert!(
                copied
                    .platform_output
                    .commands
                    .iter()
                    .any(|command| matches!(command,
                        egui::OutputCommand::CopyText(text) if text == link
                    ))
            );
            assert!(app.page == MusicPage::Library);
            assert!(app.selected.is_none());
            assert_eq!(app.playing.as_ref().unwrap().key(), track.key());
            assert_eq!(app.play_queue.as_ref().unwrap()[0].key(), track.key());
            assert!(app.like_request.is_none() && app.playlist_add_request.is_none());
        }
    }
}

#[test]
fn copy_track_link_appends_known_access_key_for_matching_key_only() {
    let ctx = egui::Context::default();
    let mut app = search_test_app(&ctx);
    let music = ApiClient::synthetic();
    music.set_test_access_key((42, 777), "a1b2c3d4e5f6070809");
    app.session.as_mut().unwrap().music = Some(music);

    let copy_url = |ctx: &egui::Context, app: &mut MusicApp, track: &Track| {
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            app.handle_track_menu_action(ui.ctx(), track, track_menu::Action::CopyLink);
        });
        output.textures_delta.clear();
        output
            .platform_output
            .commands
            .into_iter()
            .find_map(|cmd| match cmd {
                egui::OutputCommand::CopyText(text) => Some(text),
                _ => None,
            })
            .expect("copied URL")
    };

    let mut uploaded = like_test_page(1, &[777]).items.remove(0);
    uploaded.release_key = None;
    let url = copy_url(&ctx, &mut app, &uploaded);
    assert_eq!(url, "https://vk.ru/audio42_777_a1b2c3d4e5f6070809");
    assert!(crate::platform::link_router::parse(&url).is_some());

    // When a track links via a different catalog release_key, do not attach
    // the library copy's personal access_key to the release_key.
    let mut catalog = uploaded.clone();
    catalog.release_key = Some((-2000, 999));
    let catalog_url = copy_url(&ctx, &mut app, &catalog);
    assert_eq!(catalog_url, "https://vk.ru/audio-2000_999");
}

#[test]
fn a_right_click_on_a_rows_album_opens_the_albums_menu_and_copies_its_link() {
    let ctx = egui::Context::default();
    let mut app = search_test_app(&ctx);
    let mut track = page(1, &[71]).items.remove(0);
    track.title = "Context song".into();
    track.album = Some(AlbumRef {
        id: 5,
        owner_id: -7,
        title: "Context album".into(),
        access_key: Some("key".into()),
        cover_url: None,
    });
    app.library.tracks.push(track.clone());
    app.library.exhausted = true;
    let size = egui::vec2(1400.0, 720.0);
    let mut frame = 0;
    let mut output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
    for _ in 0..3 {
        output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
    }
    let album = account_ui_text_rect(&output, "Context album")
        .unwrap()
        .center();
    for pressed in [true, false] {
        account_ui_frame(
            &ctx,
            &mut app,
            size,
            &mut frame,
            vec![
                egui::Event::PointerMoved(album),
                egui::Event::PointerButton {
                    pos: album,
                    button: egui::PointerButton::Secondary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
        );
    }
    output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
    assert!(account_ui_text_rect(&output, "Go to album").is_some());
    assert!(account_ui_text_rect(&output, "Go to album mix").is_some());
    assert!(account_ui_text_rect(&output, "Add to queue").is_none());
    let copy = account_ui_text_rect(&output, "Copy link").unwrap().center();
    let copied = account_ui_click(&ctx, &mut app, size, &mut frame, copy);
    assert!(
        copied
            .platform_output
            .commands
            .iter()
            .any(|command| matches!(command,
                egui::OutputCommand::CopyText(text) if text == "https://vk.ru/music/album/-7_5_key"
            ))
    );

    // A right click on the row itself is the track's menu again.
    let title = account_ui_text_rect(&copied, "Context song")
        .unwrap()
        .center();
    for pressed in [true, false] {
        account_ui_frame(
            &ctx,
            &mut app,
            size,
            &mut frame,
            vec![
                egui::Event::PointerMoved(title),
                egui::Event::PointerButton {
                    pos: title,
                    button: egui::PointerButton::Secondary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
        );
    }
    output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
    assert!(account_ui_text_rect(&output, "Add to queue").is_some());
}

#[test]
fn disabled_track_rows_cannot_open_menus_during_a_search_transition() {
    let ctx = egui::Context::default();
    let mut app = search_test_app(&ctx);
    let track = page(1, &[71]).items.remove(0);
    for tick in 0..5 {
        let point = egui::pos2(130.0, 30.0);
        let events = if tick == 2 || tick == 3 {
            vec![
                egui::Event::PointerMoved(point),
                egui::Event::PointerButton {
                    pos: point,
                    button: egui::PointerButton::Secondary,
                    pressed: tick == 2,
                    modifiers: egui::Modifiers::NONE,
                },
            ]
        } else {
            Vec::new()
        };
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(640.0, 400.0),
                )),
                time: Some(f64::from(tick) * 0.1),
                events,
                ..Default::default()
            },
            |ui| {
                ui.add_enabled_ui(false, |ui| {
                    assert!(
                        app.track_row(ui, &track, 0, false, track_sort::Extra::default())
                            .is_none()
                    );
                });
            },
        );
        assert!(account_ui_text_rect(&output, "Copy link").is_none());
        assert!(!egui::Popup::is_any_open(&ctx));
        output.textures_delta.clear();
    }
}

fn playlist_add_reply(
    owner: i64,
    source: Track,
    target: AlbumRef,
    result: Result<(i64, i64), ApiError>,
) -> PlaylistAddRequest {
    let (sender, receiver) = mpsc::sync_channel(1);
    sender.send(result).ok().unwrap();
    PlaylistAddRequest {
        owner,
        source,
        target,
        canceled: Arc::new(AtomicBool::new(false)),
        receiver,
    }
}

#[test]
fn playlist_addition_accepts_only_current_account_results_and_preserves_playback() {
    let ctx = egui::Context::default();
    let mut app = search_test_app(&ctx);
    let mut source = page(1, &[9]).items.remove(0);
    source.library_liked = Some(false);
    let mut target = search_test_playlist(14).album;
    target.owner_id = 42;
    app.playing = Some(source.clone());
    app.play_queue = Some(vec![source.clone()]);
    app.queue_origin = Some("search:context".into());
    app.library = Library::from_cached(like_test_page(1, &[1]).items);
    for (owner, canceled, result) in [
        (43, false, Ok((43, 999))),
        (42, true, Ok((42, 999))),
        (42, false, Err(ApiError::Rejected)),
    ] {
        let request = playlist_add_reply(owner, source.clone(), target.clone(), result);
        request.canceled.store(canceled, Ordering::Release);
        app.playlist_add_request = Some(request);
        app.poll_playlist_add(&ctx);
        assert_eq!(app.library.tracks.len(), 1);
        assert_eq!(app.library.tracks[0].id, 1);
        assert!(!app.track_is_liked(&source));
    }
    assert!(matches!(app.track_menu_error, Some(ApiError::Rejected)));
    app.track_menu_error = None;
    app.playlist_add_request = Some(playlist_add_reply(
        42,
        source.clone(),
        target.clone(),
        Ok((42, 999)),
    ));
    app.poll_playlist_add(&ctx);
    assert_eq!(app.library.tracks[0].key(), (42, 999));
    assert_eq!(app.library.tracks[0].release_key, Some(source.key()));
    assert!(app.track_is_liked(&source));
    assert!(app.track_menu_notice.is_some());
    assert_eq!(app.playing.as_ref().unwrap().key(), source.key());
    assert_eq!(app.play_queue.as_ref().unwrap()[0].key(), source.key());
    assert_eq!(app.queue_origin.as_deref(), Some("search:context"));
    let request = playlist_add_reply(42, source, target, Ok((42, 999)));
    let canceled = request.canceled.clone();
    app.playlist_add_request = Some(request);
    app.reset();
    assert!(canceled.load(Ordering::Acquire));
    assert!(app.playlist_add_request.is_none());
    assert!(app.editable_playlists.is_empty() && app.track_menu_notice.is_none());
}

fn mix_reply(
    owner: i64,
    start: bool,
    seed: Option<MixSeed>,
    result: Result<MixPage, ApiError>,
) -> MixRequest {
    let (sender, receiver) = mpsc::sync_channel(1);
    sender.send(result).ok().unwrap();
    MixRequest {
        owner,
        start,
        seed,
        canceled: Arc::new(AtomicBool::new(false)),
        receiver,
    }
}

#[test]
fn vk_mix_choices_are_kept_for_their_account_and_follow_what_vk_offers() {
    use crate::vk::api::{MixCategory, MixChoice, MixOption, MixSettings};
    let ctx = egui::Context::default();
    let mut app = search_test_app(&ctx);
    let settings = |mood: &[(&str, &str)]| MixSettings {
        mix_id: "common".into(),
        categories: [
            ("mood", mood),
            ("language", &[("ru", "Русский"), ("foreign", "Иностранный")]),
        ]
        .map(|(id, options)| MixCategory {
            id: id.into(),
            title: id.into(),
            pictured: false,
            options: options
                .iter()
                .map(|(id, title)| MixOption {
                    id: (*id).into(),
                    title: (*title).into(),
                    selected: false,
                    icon_url: None,
                })
                .collect(),
        })
        .into(),
        ..Default::default()
    };
    let choice = |category: &str, option: &str, title: &str| MixChoice {
        category: category.into(),
        option: option.into(),
        title: title.into(),
    };
    let chosen = |app: &MusicApp| {
        app.mix_tuning
            .as_ref()
            .map(|tuning| tuning.choices.clone())
            .unwrap_or_default()
    };
    let saved = preferences::SavedMix {
        account_id: 42,
        mix_id: "common".into(),
        choices: vec![
            choice("mood", "holiday", "Новый год"),
            choice("language", "ru", "Russian"),
        ],
    };
    // Another account's choices are left alone.
    app.saved_mix = Some(preferences::SavedMix {
        account_id: 43,
        ..saved.clone()
    });
    app.restore_mix_tuning();
    assert!(app.mix_tuning.is_none() && app.saved_mix.is_some());
    app.saved_mix = Some(saved.clone());
    app.restore_mix_tuning();
    assert_eq!(chosen(&app), saved.choices);

    // The settings window opens on them; a mood VK no longer offers goes.
    let answer = |app: &mut MusicApp, settings: MixSettings| {
        let (sender, receiver) = mpsc::sync_channel(1);
        sender.send(Ok(settings)).unwrap();
        app.mix_settings.request = Some((Arc::new(AtomicBool::new(false)), receiver));
        app.poll_mix_settings(&ctx);
    };
    answer(&mut app, settings(&[("sad", "Грустно")]));
    assert_eq!(
        app.mix_settings.selection,
        [("language".to_owned(), "ru".to_owned())]
    );
    assert_eq!(chosen(&app), [choice("language", "ru", "Русский")]);
    assert_eq!(app.saved_mix.as_ref().unwrap().choices, chosen(&app));
    // An empty answer says nothing about them.
    answer(&mut app, MixSettings::default());
    assert_eq!(chosen(&app).len(), 1);

    // The cross brings the usual mix back, and nothing stays saved.
    app.mix_active = true;
    app.reset_mix_choices(&ctx);
    assert!(app.mix_tuning.is_none() && app.saved_mix.is_none());
    assert!(!app.mix_active, "a paused mix starts anew on Listen");
    assert!(app.mix_request.is_none(), "but not by itself");
}

#[test]
fn track_mix_switches_source_only_after_success_and_rejects_unrelated_continuations() {
    let ctx = egui::Context::default();
    let mut app = search_test_app(&ctx);
    let original = page(1, &[1]).items.remove(0);
    app.playing = Some(original.clone());
    app.play_queue = Some(vec![original]);
    app.queue_origin = Some("mix".into());
    app.mix_active = true;
    app.mix_has_more = true;
    let seed = Some(MixSeed::Track((-7, 71)));
    for result in [
        Err(ApiError::Network),
        Ok(MixPage {
            tracks: Vec::new(),
            has_more: false,
        }),
    ] {
        app.mix_request = Some(mix_reply(42, true, seed, result));
        app.poll_mix(&ctx);
        assert!(app.mix_active && app.mix_has_more);
        assert_eq!(app.mix_seed, None);
        assert_eq!(app.queue_origin.as_deref(), Some("mix"));
        assert_eq!(app.play_queue.as_ref().unwrap()[0].id, 1);
    }
    app.mix_request = Some(mix_reply(
        42,
        true,
        seed,
        Ok(MixPage {
            tracks: page(2, &[10, 11]).items,
            has_more: true,
        }),
    ));
    app.poll_mix(&ctx);
    assert_eq!(app.mix_seed, seed);
    assert_eq!(app.queue_origin.as_deref(), Some("track-mix:-7_71"));
    assert_eq!(app.play_queue.as_ref().unwrap().len(), 2);
    app.mix_request = Some(mix_reply(
        42,
        false,
        None,
        Ok(MixPage {
            tracks: page(1, &[99]).items,
            has_more: false,
        }),
    ));
    app.poll_mix(&ctx);
    assert!(app.mix_has_more);
    assert_eq!(app.play_queue.as_ref().unwrap().len(), 2);
    app.mix_request = Some(mix_reply(
        42,
        false,
        seed,
        Ok(MixPage {
            tracks: page(2, &[11, 12]).items,
            has_more: false,
        }),
    ));
    app.poll_mix(&ctx);
    assert!(!app.mix_has_more);
    assert_eq!(
        app.play_queue
            .as_ref()
            .unwrap()
            .iter()
            .map(|track| track.id)
            .collect::<Vec<_>>(),
        [10, 11, 12]
    );
    let request = mix_reply(
        42,
        true,
        None,
        Ok(MixPage {
            tracks: page(1, &[99]).items,
            has_more: true,
        }),
    );
    request.canceled.store(true, Ordering::Release);
    app.mix_request = Some(request);
    app.poll_mix(&ctx);
    assert_eq!(app.mix_seed, seed);
    assert_eq!(app.queue_origin.as_deref(), Some("track-mix:-7_71"));
}

#[test]
fn track_click_mode_changes_row_activation_but_hover_play_always_works_once() {
    for double_click in [false, true] {
        for index_button in [false, true] {
            let ctx = egui::Context::default();
            let mut app = account_ui_app(&ctx, Language::English);
            app.demo = true;
            app.double_click_to_play = double_click;
            let track = page(1, &[71]).items.remove(0);
            app.library.tracks.push(track.clone());
            let size = egui::vec2(1040.0, 720.0);
            let mut tick = 0;
            account_ui_frame(&ctx, &mut app, size, &mut tick, Vec::new());
            let output = account_ui_frame(&ctx, &mut app, size, &mut tick, Vec::new());
            let index = account_ui_text_rect(&output, "1").unwrap();
            let title = account_ui_text_rect(&output, &track.title).unwrap();
            let position = if index_button {
                index.center()
            } else {
                title.center()
            };
            let hovered = account_ui_frame(
                &ctx,
                &mut app,
                size,
                &mut tick,
                vec![egui::Event::PointerMoved(position)],
            );
            assert!(account_ui_text_rect(&hovered, "1").is_none());
            assert!(app.selected.is_none(), "Hover started playback");
            assert!(
                account_ui_shapes(&hovered).iter().any(|shape| match shape {
                    egui::Shape::Path(path) =>
                        path.fill == Color32::WHITE
                            && path.points.iter().all(|p| p.x < title.left()
                                && p.y > title.top() - 10.0
                                && p.y < title.bottom() + 32.0),
                    _ => false,
                }),
                "Hovered index is missing its white Play icon"
            );
            account_ui_click(&ctx, &mut app, size, &mut tick, position);
            if double_click && !index_button {
                assert!(
                    app.selected.is_none(),
                    "First row click must not play in double-click mode"
                );
                account_ui_click(&ctx, &mut app, size, &mut tick, position);
            }
            assert_eq!(
                app.selected,
                Some(track.key()),
                "double={double_click}, index={index_button}"
            );
            assert!(app.playback_pending.is_none());
            let away = account_ui_frame(
                &ctx,
                &mut app,
                size,
                &mut tick,
                vec![egui::Event::PointerGone],
            );
            assert!(account_ui_text_rect(&away, "1").is_some());
        }
    }
}

#[test]
fn rapid_double_clicks_on_different_tracks_do_not_depend_on_global_triple_click_counts() {
    let ctx = egui::Context::default();
    let mut app = account_ui_app(&ctx, Language::English);
    app.demo = true;
    app.double_click_to_play = true;
    let mut tracks = page(3, &[71, 72, 73]).items;
    for track in &mut tracks {
        track.title = format!("Track {}", track.id);
    }
    app.library.tracks = tracks.clone();
    let size = egui::vec2(1040.0, 720.0);
    let mut tick = 0;
    account_ui_frame(&ctx, &mut app, size, &mut tick, Vec::new());
    let output = account_ui_frame(&ctx, &mut app, size, &mut tick, Vec::new());
    let positions: Vec<_> = tracks
        .iter()
        .map(|track| {
            account_ui_text_rect(&output, &track.title)
                .unwrap()
                .center()
        })
        .collect();
    let mut previous = None;
    for (track, position) in tracks.iter().zip(positions) {
        account_ui_click(&ctx, &mut app, size, &mut tick, position);
        assert_eq!(
            app.selected, previous,
            "The first click must only begin a pair for this exact row"
        );
        account_ui_click(&ctx, &mut app, size, &mut tick, position);
        assert_eq!(app.selected, Some(track.key()));
        previous = Some(track.key());
    }
    assert!(app.playback_pending.is_none() && app.workers.is_empty());
}

#[test]
fn double_click_preference_is_an_interface_switch_and_settings_search_finds_it() {
    for language in [Language::Russian, Language::English] {
        let ctx = egui::Context::default();
        let mut app = account_ui_app(&ctx, language);
        app.settings_open = true;
        app.settings_section = SettingsSection::Interface;
        let size = egui::vec2(1040.0, 800.0);
        let mut tick = 0;
        let label = language.text("Запускать трек одним кликом", "Play track on single click");
        account_ui_frame(&ctx, &mut app, size, &mut tick, Vec::new());
        let output = account_ui_frame(&ctx, &mut app, size, &mut tick, Vec::new());
        let position = account_ui_text_rect(&output, label).unwrap().center();
        account_ui_click(&ctx, &mut app, size, &mut tick, position);
        assert!(app.double_click_to_play && !app.click_behavior_save_failed);
        account_ui_click(&ctx, &mut app, size, &mut tick, position);
        assert!(!app.double_click_to_play);
        app.settings_section = SettingsSection::General;
        app.settings_query = "double click".into();
        let output = account_ui_frame(&ctx, &mut app, size, &mut tick, Vec::new());
        assert!(account_ui_text_rect(&output, label).is_some());
        assert!(app.playing.is_none() && app.cache_pending.is_none());
    }
}

fn playlist_create_reply(
    owner: i64,
    result: Result<crate::vk::api::UserPlaylist, ApiError>,
) -> PlaylistCreateRequest {
    let (sender, receiver) = mpsc::sync_channel(1);
    sender.send(result).ok().unwrap();
    PlaylistCreateRequest {
        owner,
        canceled: Arc::new(AtomicBool::new(false)),
        receiver,
    }
}

#[test]
fn playlist_creation_keeps_errors_editable_then_inserts_the_confirmed_playlist_without_interrupting_audio()
 {
    let ctx = egui::Context::default();
    let mut app = search_test_app(&ctx);
    app.playlist_create_form = Some(PlaylistCreateForm {
        name: "New playlist".into(),
        focus_name: true,
        error: None,
    });
    let mut created = search_test_playlist(123);
    created.album.owner_id = 42;
    created.album.title = "New playlist".into();
    created.can_add_tracks = true;
    let track = page(1, &[71]).items.remove(0);
    app.playing = Some(track.clone());
    app.play_queue = Some(vec![track.clone()]);
    app.queue_origin = Some("library".into());
    app.playlist_create_request = Some(playlist_create_reply(42, Err(ApiError::Network)));
    app.poll_playlist_create(&ctx);
    let form = app.playlist_create_form.as_ref().unwrap();
    assert_eq!(form.name, "New playlist");
    assert!(matches!(form.error, Some(ApiError::Network)));
    assert!(app.playlist_items.is_empty() && app.playlist_create_request.is_none());
    for (owner, canceled) in [(43, false), (42, true)] {
        let request = playlist_create_reply(owner, Ok(created.clone()));
        request.canceled.store(canceled, Ordering::Release);
        app.playlist_create_request = Some(request);
        app.poll_playlist_create(&ctx);
        assert!(app.playlist_items.is_empty() && app.playlist_create_form.is_some());
    }
    let (old_sender, old_receiver) = mpsc::sync_channel(1);
    let old_cancel = Arc::new(AtomicBool::new(false));
    app.playlist_request = Some(PlaylistRequest {
        owner: 42,
        canceled: old_cancel.clone(),
        receiver: old_receiver,
    });
    app.playlist_create_request = Some(playlist_create_reply(42, Ok(created.clone())));
    app.poll_playlist_create(&ctx);
    assert!(app.playlist_create_form.is_none());
    assert!(old_cancel.load(Ordering::Acquire));
    assert!(old_sender.send(Ok(Vec::new())).is_err());
    assert_eq!(app.playlist_items[0].reference, created.album);
    assert_eq!(app.playlist_items[0].subtitle, created.byline);
    assert_eq!(app.editable_playlists[0], created.album);
    assert!(matches!(&app.page, MusicPage::Playlist(reference) if *reference == created.album));
    assert_eq!(app.playing.as_ref().unwrap().key(), track.key());
    assert_eq!(app.play_queue.as_ref().unwrap()[0].key(), track.key());
    assert_eq!(app.queue_origin.as_deref(), Some("library"));
    let request = playlist_create_reply(42, Ok(created));
    let canceled = request.canceled.clone();
    app.playlist_create_request = Some(request);
    app.reset();
    assert!(canceled.load(Ordering::Acquire));
    assert!(app.playlist_create_form.is_none() && app.playlist_create_request.is_none());
}

#[test]
fn playlist_dialog_blocks_player_shortcuts_and_background_history() {
    let ctx = egui::Context::default();
    let mut app = search_test_app(&ctx);
    app.session.as_mut().unwrap().music = Some(ApiClient::synthetic());
    app.library.exhausted = true;
    app.playlists_requested = true;
    app.back_history.push(NavigationLocation {
        page: MusicPage::Home,
        tab: None,
        settings: false,
        section: SettingsSection::default(),
        filter: String::new(),
    });
    let volume = app.player.snapshot().volume;
    let size = egui::vec2(1040.0, 720.0);
    let mut tick = 0;
    account_ui_frame(&ctx, &mut app, size, &mut tick, Vec::new());
    let output = account_ui_frame(&ctx, &mut app, size, &mut tick, Vec::new());
    let header = account_ui_text_rect(&output, "Library").unwrap();
    account_ui_click(
        &ctx,
        &mut app,
        size,
        &mut tick,
        egui::pos2(188.0, header.center().y),
    );
    assert!(
        app.playlist_create_form.is_some(),
        "Sidebar plus did not open the form"
    );
    let opened = account_ui_frame(&ctx, &mut app, size, &mut tick, Vec::new());
    assert!(account_ui_text_rect(&opened, "New playlist").is_some());
    assert!(app.playlist_create_request.is_none());
    app.playlist_create_form.as_mut().unwrap().name = "Draft".into();
    account_ui_frame(
        &ctx,
        &mut app,
        size,
        &mut tick,
        vec![
            egui::Event::Key {
                key: egui::Key::ArrowDown,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            },
            egui::Event::PointerButton {
                pos: egui::pos2(10.0, 10.0),
                button: egui::PointerButton::Extra1,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            },
        ],
    );
    assert_eq!(app.player.snapshot().volume, volume);
    assert!(app.page == MusicPage::Library && app.back_history.len() == 1);
    assert_eq!(app.playlist_create_form.as_ref().unwrap().name, "Draft");
}

pub(super) fn search_test_playlist(id: i64) -> crate::vk::api::UserPlaylist {
    crate::vk::api::UserPlaylist {
        release: Default::default(),
        kind: crate::vk::api::CollectionKind::Playlist,
        byline: String::new(),
        original: None,
        album: AlbumRef {
            owner_id: -42,
            id,
            title: format!("Result Playlist {id}"),
            access_key: Some("synthetic-search-access".into()),
            cover_url: None,
        },
        subtitle: "Native subtitle".into(),
        track_count: Some(12),
        can_add_tracks: false,
    }
}

fn search_test_results(ids: &[i64], next_offset: usize) -> crate::vk::api::SearchResults {
    crate::vk::api::SearchResults {
        lyrics: Vec::new(),
        album_kinds: Default::default(),
        tracks: page(ids.len(), ids).items,
        artists: Vec::new(),
        artist_images: HashMap::new(),
        albums: Vec::new(),
        playlists: Vec::new(),
        has_more: true,
        next_offset,
        more: Default::default(),
    }
}

fn search_test_reply<T>(
    query: &str,
    offset: usize,
    result: Result<T, ApiError>,
) -> SearchRequest<T> {
    let (sender, receiver) = mpsc::sync_channel(1);
    sender.send(result).ok().unwrap();
    SearchRequest {
        owner: 42,
        query: query.into(),
        offset,
        canceled: Arc::new(AtomicBool::new(false)),
        receiver,
    }
}

fn chrome_commands(output: &egui::FullOutput) -> Vec<egui::ViewportCommand> {
    output.viewport_output[&egui::ViewportId::ROOT]
        .commands
        .iter()
        .filter(|command| {
            matches!(
                command,
                egui::ViewportCommand::StartDrag
                    | egui::ViewportCommand::BeginResize(_)
                    | egui::ViewportCommand::Minimized(_)
                    | egui::ViewportCommand::Maximized(_)
                    | egui::ViewportCommand::Close
                    | egui::ViewportCommand::Decorations(_)
            )
        })
        .cloned()
        .collect()
}

#[test]
fn queued_launch_activation_waits_for_the_first_ui_frame_and_survives_window_recreation() {
    let contexts = [egui::Context::default(), egui::Context::default()];
    let mut app = account_ui_app(&contexts[0], Language::English);
    app.resume_position = Some(42.0);
    let activation = crate::platform::single_instance::Activation::default();
    app.attach_instance(activation.clone());

    for (index, ctx) in contexts.iter().enumerate() {
        if index != 0 {
            app.prepare_reopened_window(ctx);
        }
        activation.request_for_test();
        let hidden = ctx.run_logic(&egui::RawInput::default(), |ctx| {
            app.poll_instance_activation(ctx);
        });
        assert!(
            hidden
                .viewport_commands
                .get(&egui::ViewportId::ROOT)
                .is_none_or(
                    |commands| !commands.contains(&egui::ViewportCommand::Visible(true))
                        && !commands.contains(&egui::ViewportCommand::Focus)
                )
        );

        let mut first_frame = ctx.run_ui(egui::RawInput::default(), |ui| {
            ui.label("Synthetic initial frame");
        });
        first_frame.textures_delta.clear();
        let shown = ctx.run_logic(&egui::RawInput::default(), |ctx| {
            app.poll_instance_activation(ctx);
        });
        let commands = &shown.viewport_commands[&egui::ViewportId::ROOT];
        assert!(commands.contains(&egui::ViewportCommand::Visible(true)));
        assert!(commands.contains(&egui::ViewportCommand::Minimized(false)));
        assert!(commands.contains(&egui::ViewportCommand::Focus));
        assert!(!activation.take_pending());
        assert_eq!(app.resume_position, Some(42.0));
        assert_eq!(app.player.decoder_starts(), 0);
    }
}

fn custom_caption_glyphs(output: &egui::FullOutput, size: egui::Vec2) -> (egui::Rect, egui::Rect) {
    let shapes = account_ui_shapes(output);
    let minimize = shapes
        .iter()
        .find_map(|shape| match shape {
            egui::Shape::Rect(rect)
                if (rect.rect.width() - 12.0).abs() < 0.1
                    && (rect.rect.height() - 1.8).abs() < 0.1
                    && rect.rect.top() < 50.0
                    && rect.rect.left() > size.x - 130.0 =>
            {
                Some(rect.rect)
            }
            _ => None,
        })
        .expect("Custom minimize glyph");
    let maximize = shapes
        .iter()
        .find_map(|shape| match shape {
            egui::Shape::Rect(rect)
                if (rect.rect.width() - 11.0).abs() < 0.1
                    && (rect.rect.height() - 11.0).abs() < 0.1
                    && rect.rect.top() < 50.0
                    && rect.rect.left() > size.x - 85.0 =>
            {
                Some(rect.rect)
            }
            _ => None,
        })
        .expect("Custom maximize glyph");
    (minimize, maximize)
}

#[test]
fn custom_caption_buttons_share_the_toolbar_to_the_right_of_the_avatar() {
    for size in [egui::vec2(800.0, 540.0), egui::vec2(1040.0, 720.0)] {
        let ctx = egui::Context::default();
        let mut app = account_ui_app(&ctx, Language::English);
        app.system_titlebar = false;
        let mut tick = 0;
        let mut output = account_ui_frame(&ctx, &mut app, size, &mut tick, Vec::new());
        for _ in 0..3 {
            output = account_ui_frame(&ctx, &mut app, size, &mut tick, Vec::new());
        }
        let (minimize, maximize) = custom_caption_glyphs(&output, size);
        let avatar = account_ui_shapes(&output)
            .into_iter()
            .find_map(|shape| match shape {
                egui::Shape::Circle(circle) if circle.radius == 19.0 && circle.center.y < 50.0 => {
                    Some(circle.center)
                }
                _ => None,
            })
            .unwrap();
        assert!(minimize.left() > avatar.x + 19.0);
        assert!((minimize.center().y - avatar.y).abs() < 0.5);
        assert!((maximize.center().x - minimize.center().x - 36.0).abs() < 0.5);
        assert!((maximize.center().y - avatar.y).abs() < 0.5);
        let header = account_ui_shapes(&output)
            .into_iter()
            .find_map(|shape| match shape {
                egui::Shape::Rect(rect)
                    if rect.fill == theme::background()
                        && rect.rect.top() == 0.0
                        && rect.rect.left() > 250.0
                        && rect.rect.width() > 400.0 =>
                {
                    Some(rect.rect)
                }
                _ => None,
            })
            .unwrap();
        assert_eq!(
            header.height(),
            50.0,
            "Chrome must not introduce another row"
        );
        let pressed = account_ui_frame(
            &ctx,
            &mut app,
            size,
            &mut tick,
            seek_pointer(minimize.center(), true),
        );
        assert!(
            chrome_commands(&pressed).is_empty(),
            "Caption buttons must not start a background drag"
        );
        let released = account_ui_frame(
            &ctx,
            &mut app,
            size,
            &mut tick,
            seek_pointer(minimize.center(), false),
        );
        assert_eq!(
            chrome_commands(&released),
            [egui::ViewportCommand::Minimized(true)]
        );
    }
}

#[test]
fn custom_header_drag_does_not_capture_search_or_home_clicks() {
    let ctx = egui::Context::default();
    let mut app = account_ui_app(&ctx, Language::English);
    app.system_titlebar = false;
    let size = egui::vec2(1040.0, 720.0);
    let mut tick = 0;
    let mut output = account_ui_frame(&ctx, &mut app, size, &mut tick, Vec::new());
    for _ in 0..3 {
        output = account_ui_frame(&ctx, &mut app, size, &mut tick, Vec::new());
    }
    let home = account_ui_text_rect(&output, "Home").unwrap().center();
    let pressed = account_ui_frame(&ctx, &mut app, size, &mut tick, seek_pointer(home, true));
    assert!(chrome_commands(&pressed).is_empty());
    account_ui_frame(&ctx, &mut app, size, &mut tick, seek_pointer(home, false));
    assert!(app.page == MusicPage::Home);
    let search = egui::pos2(400.0, 25.0);
    let pressed = account_ui_frame(&ctx, &mut app, size, &mut tick, seek_pointer(search, true));
    assert!(chrome_commands(&pressed).is_empty());
    account_ui_frame(&ctx, &mut app, size, &mut tick, seek_pointer(search, false));
    assert!(ctx.text_edit_focused());
    let search_rect = account_ui_shapes(&output)
        .into_iter()
        .find_map(|shape| match shape {
            egui::Shape::Rect(rect)
                if rect.fill == theme::surface()
                    && rect.rect.top() < 50.0
                    && rect.rect.left() >= 252.0
                    && rect.rect.width() > 100.0 =>
            {
                Some(rect.rect)
            }
            _ => None,
        })
        .expect("Global search frame");
    let hint = account_ui_text_rect(&output, "Search all music").unwrap();
    assert!(search_rect.right() - hint.right() > 10.0);
    let caption_gap = egui::pos2(search_rect.right() + 16.0, search_rect.center().y);
    let pressed = account_ui_frame(
        &ctx,
        &mut app,
        size,
        &mut tick,
        seek_pointer(caption_gap, true),
    );
    assert_eq!(
        chrome_commands(&pressed),
        [egui::ViewportCommand::StartDrag]
    );
    account_ui_frame(
        &ctx,
        &mut app,
        size,
        &mut tick,
        seek_pointer(caption_gap, false),
    );
    let blank = egui::pos2(120.0, 12.0);
    let pressed = account_ui_frame(&ctx, &mut app, size, &mut tick, seek_pointer(blank, true));
    assert_eq!(
        chrome_commands(&pressed),
        [egui::ViewportCommand::StartDrag]
    );
}

#[test]
fn fullscreen_lyrics_keep_the_window_draggable_by_its_top() {
    let ctx = egui::Context::default();
    let mut app = account_ui_app(&ctx, Language::English);
    app.system_titlebar = false;
    app.lyrics.fullscreen = true;
    app.lyrics.open = true;
    app.lyrics.active = true;
    let size = egui::vec2(1120.0, 850.0);
    let mut tick = 0;
    account_ui_frame(&ctx, &mut app, size, &mut tick, Vec::new());
    account_ui_frame(&ctx, &mut app, size, &mut tick, Vec::new());
    let blank = egui::pos2(120.0, 12.0);
    let pressed = account_ui_frame(&ctx, &mut app, size, &mut tick, seek_pointer(blank, true));
    assert_eq!(
        chrome_commands(&pressed),
        [egui::ViewportCommand::StartDrag]
    );
    assert!(app.lyrics.fullscreen, "dragging leaves the lyrics open");
}

#[test]
fn interface_settings_switch_window_decoration_live_and_preserve_playback() {
    for language in [Language::Russian, Language::English] {
        let mut ctx = egui::Context::default();
        let mut app = account_ui_app(&ctx, language);
        app.system_titlebar = false;
        app.settings_open = true;
        app.settings_section = SettingsSection::Interface;
        let playing = page(1, &[9]).items.remove(0);
        app.playing = Some(playing.clone());
        let size = egui::vec2(1040.0, 720.0);
        let mut tick = 0;
        let mut output = account_ui_frame(&ctx, &mut app, size, &mut tick, Vec::new());
        for _ in 0..3 {
            output = account_ui_frame(&ctx, &mut app, size, &mut tick, Vec::new());
        }
        custom_caption_glyphs(&output, size);
        let label = language.text("Системный заголовок окна", "System title bar");
        let point = account_ui_text_rect(&output, label).unwrap().center();
        account_ui_frame(&ctx, &mut app, size, &mut tick, seek_pointer(point, true));
        let released =
            account_ui_frame(&ctx, &mut app, size, &mut tick, seek_pointer(point, false));
        assert!(app.system_titlebar);
        assert_eq!(chrome_commands(&released), [egui::ViewportCommand::Close]);
        assert!(app.window_reopen_requested());
        let replacement = egui::Context::default();
        app.prepare_reopened_window(&replacement);
        ctx = replacement;
        tick = 0;
        assert!(!app.window_reopen_requested());
        output = account_ui_frame(&ctx, &mut app, size, &mut tick, Vec::new());
        assert!(!account_ui_shapes(&output).iter().any(|shape|matches!(shape,egui::Shape::Rect(rect)
            if (rect.rect.width()-12.0).abs()<0.1 && (rect.rect.height()-1.8).abs()<0.1 && rect.rect.top()<50.0)));
        let point = account_ui_text_rect(&output, label).unwrap().center();
        account_ui_frame(&ctx, &mut app, size, &mut tick, seek_pointer(point, true));
        let released =
            account_ui_frame(&ctx, &mut app, size, &mut tick, seek_pointer(point, false));
        assert!(!app.system_titlebar);
        assert_eq!(chrome_commands(&released), [egui::ViewportCommand::Close]);
        assert!(!app.titlebar_save_failed);
        assert_eq!(app.playing.as_ref().unwrap().key(), playing.key());
        assert!(app.playback_pending.is_none());
    }
}

#[test]
fn window_recreation_retains_music_and_pending_requests_and_rebuilds_qr_textures() {
    let old = egui::Context::default();
    let mut app = account_ui_app(&old, Language::English);
    let (player, _receiver) = Player::test_paused(200, 73.875);
    app.player = player;
    let track = page(1, &[8]).items.remove(0);
    app.playing = Some(track.clone());
    app.library.tracks = vec![track.clone()];
    app.recent = vec![track.clone()];
    app.play_queue = Some(vec![track.clone()]);
    app.settings_open = true;
    app.settings_section = SettingsSection::Interface;
    app.search.input = "kept query".into();
    let (sender, receiver) = mpsc::sync_channel(1);
    app.pending = Some(receiver);
    app.window_reopen = true;
    app.qr_open = true;
    app.qr_url = Some("https://vk.ru/qr?synthetic=1".into());
    app.qr_texture = qr_image(&old, app.qr_url.as_deref().unwrap());
    let replacement = egui::Context::default();
    app.prepare_reopened_window(&replacement);
    assert!(!app.window_reopen_requested());
    assert_eq!(app.player.snapshot().state, PlaybackState::Paused);
    assert_eq!(app.player.snapshot().position, 73.875);
    assert_eq!(app.playing.as_ref().unwrap().key(), track.key());
    assert_eq!(app.play_queue.as_ref().unwrap()[0].key(), track.key());
    assert_eq!(app.library.tracks[0].key(), track.key());
    assert!(app.settings_open && app.settings_section == SettingsSection::Interface);
    assert_eq!(app.search.input, "kept query");
    assert!(app.qr_open && app.qr_texture.is_some());
    let mut uploaded = replacement.tex_manager().write().take_delta();
    assert!(!uploaded.is_empty());
    uploaded.clear();
    // A reply in flight while the old window closed is still accepted.
    sender.send(Ok(Reply::NoSavedSession)).ok().unwrap();
    app.poll(&replacement);
    assert!(app.pending.is_none());
    drop(app);
    old.tex_manager().write().take_delta().clear();
    replacement.tex_manager().write().take_delta().clear();
}

fn settings_search_test_frame(
    ctx: &egui::Context,
    app: &mut MusicApp,
    frame: &mut u32,
    events: Vec<egui::Event>,
) -> egui::FullOutput {
    *frame += 1;
    let mut output = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1040.0, 720.0),
            )),
            time: Some(f64::from(*frame) * 0.1),
            events,
            ..Default::default()
        },
        |ui| app.render(ui),
    );
    output.textures_delta.clear();
    output
}

#[test]
fn settings_search_filters_all_sections_and_leaves_the_volume_keys_switch_editable() {
    for language in [Language::Russian, Language::English] {
        let ctx = egui::Context::default();
        let mut app = account_ui_app(&ctx, language);
        app.settings_open = true;
        app.settings_section = SettingsSection::General;
        app.search.input = "music query stays here".into();
        let mut frame = 0;
        let mut output = settings_search_test_frame(&ctx, &mut app, &mut frame, Vec::new());
        for _ in 0..3 {
            output = settings_search_test_frame(&ctx, &mut app, &mut frame, Vec::new());
        }
        let heading =
            account_ui_text_rect(&output, language.text("Настройки", "Settings")).unwrap();
        let field = account_ui_text_rect(
            &output,
            language.text("Поиск по настройкам", "Search settings"),
        )
        .unwrap();
        assert!(heading.top() >= 60.0 && field.top() > heading.bottom());
        assert!(
            (8.0..=34.0).contains(&(field.top() - heading.bottom())),
            "The settings search should sit directly under the page heading: {heading:?}; {field:?}"
        );
        let point = field.center();
        settings_search_test_frame(&ctx, &mut app, &mut frame, seek_pointer(point, true));
        settings_search_test_frame(&ctx, &mut app, &mut frame, seek_pointer(point, false));
        output = settings_search_test_frame(
            &ctx,
            &mut app,
            &mut frame,
            vec![egui::Event::Text(
                language.text("ГРОМКОСТЬ", "VoLuMe").into(),
            )],
        );
        assert_eq!(app.settings_query, language.text("ГРОМКОСТЬ", "VoLuMe"));
        assert_eq!(app.search.input, "music query stays here");
        assert!(app.settings_section == SettingsSection::General);
        let keys = language.text(
            "Изменение громкости с помощью Ctrl + мультимедийных клавиш",
            "Adjust the volume with Ctrl + media keys",
        );
        assert!(account_ui_text_rect(&output, keys).is_some());
        assert!(account_ui_text_rect(&output, language.text("Громкость", "Volume")).is_none());
        for label in [
            language.text("Язык интерфейса", "Interface language"),
            language.text("Системный заголовок окна", "System title bar"),
            language.text("Лимит аудиокэша", "Audio cache limit"),
            language.text("Поиск по всей музыке", "Search all music"),
            "music query stays here",
        ] {
            assert!(
                account_ui_text_rect(&output, label).is_none(),
                "Unmatched or global search leaked: {label}"
            );
        }
        let point = account_ui_text_rect(&output, keys).unwrap().center();
        let volume = app.player.snapshot().volume;
        settings_search_test_frame(&ctx, &mut app, &mut frame, seek_pointer(point, true));
        settings_search_test_frame(&ctx, &mut app, &mut frame, seek_pointer(point, false));
        assert!(app.volume_keys_enabled && !app.volume_keys_save_failed);
        assert_eq!(app.player.snapshot().volume, volume);
        assert!(app.volume_save_at.is_none());
        assert!(
            app.workers.is_empty()
                && app.search.results_request.is_none()
                && app.search.hints_due.is_none()
        );
    }
}

#[test]
fn clearing_settings_search_restores_the_selected_section_without_refreshing_cache_stats() {
    let directory = CacheScheduleDirectory::new();
    let cache = AudioCache::test_at(directory.0.join("audio"), 4096).unwrap();
    let initial = cache.stats();
    cache
        .write_range(&cache_schedule_key(9), 0, &[0; 64])
        .unwrap();
    assert!(cache.stats().used_bytes > initial.used_bytes);
    let ctx = egui::Context::default();
    let mut app = account_ui_app(&ctx, Language::English);
    app.audio_cache = Some(cache);
    app.cache_stats = Some(initial);
    app.settings_open = true;
    app.settings_section = SettingsSection::Interface;
    app.settings_query = "cache".into();
    app.search.input = "untouched music search".into();
    let mut frame = 0;
    let mut output = settings_search_test_frame(&ctx, &mut app, &mut frame, Vec::new());
    for _ in 0..3 {
        output = settings_search_test_frame(&ctx, &mut app, &mut frame, Vec::new());
    }
    assert!(account_ui_text_rect(&output, "Audio cache limit").is_some());
    assert!(account_ui_text_rect(&output, "System title bar").is_none());
    assert_eq!(
        app.cache_stats.as_ref().unwrap().used_bytes,
        initial.used_bytes
    );
    let heading = account_ui_text_rect(&output, "Settings").unwrap();
    let field = account_ui_shapes(&output)
        .into_iter()
        .find_map(|shape| match shape {
            egui::Shape::Rect(rect)
                if rect.fill == theme::surface()
                    && (rect.rect.height() - 38.0).abs() < 0.5
                    && rect.rect.top() > heading.bottom()
                    && rect.rect.top() < heading.bottom() + 32.0
                    && rect.rect.width() > 400.0 =>
            {
                Some(rect.rect)
            }
            _ => None,
        })
        .unwrap();
    let clear = egui::pos2(field.right() - 24.0, field.center().y);
    settings_search_test_frame(&ctx, &mut app, &mut frame, seek_pointer(clear, true));
    settings_search_test_frame(&ctx, &mut app, &mut frame, seek_pointer(clear, false));
    assert!(app.settings_query.is_empty());
    output = settings_search_test_frame(&ctx, &mut app, &mut frame, Vec::new());
    assert!(account_ui_text_rect(&output, "System title bar").is_some());
    assert!(account_ui_text_rect(&output, "Audio cache limit").is_none());
    assert_eq!(app.search.input, "untouched music search");
    assert!(app.settings_section == SettingsSection::Interface);
    assert_eq!(
        app.cache_stats.as_ref().unwrap().used_bytes,
        initial.used_bytes
    );
    assert!(app.cache_pending.is_none() && app.workers.is_empty() && app.cache_save_at.is_none());
}

#[test]
fn shell_has_full_height_navigation_compact_toolbar_and_only_player_separator() {
    for size in [egui::vec2(800.0, 540.0), egui::vec2(1040.0, 720.0)] {
        let ctx = egui::Context::default();
        let mut app = account_ui_app(&ctx, Language::English);
        let mut frame = 0;
        let mut output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
        for _ in 0..3 {
            output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
        }
        let shapes = account_ui_shapes(&output);
        let player = shapes
            .iter()
            .find_map(|shape| match shape {
                egui::Shape::Rect(rect)
                    if rect.fill == theme::surface()
                        && (rect.rect.width() - size.x).abs() < 0.5
                        && (rect.rect.bottom() - size.y).abs() < 0.5 =>
                {
                    Some(rect.rect)
                }
                _ => None,
            })
            .unwrap();
        let sidebar = shapes
            .iter()
            .find_map(|shape| match shape {
                egui::Shape::Rect(rect)
                    if rect.fill == theme::surface()
                        && rect.rect.left() == 0.0
                        && rect.rect.top() == 0.0
                        && (rect.rect.width() - 252.0).abs() < 1.0 =>
                {
                    Some(rect.rect)
                }
                _ => None,
            })
            .expect("Navigation must reach the top edge");
        assert!((sidebar.bottom() - player.top()).abs() < 2.0);
        let header = shapes
            .iter()
            .find_map(|shape| match shape {
                egui::Shape::Rect(rect)
                    if rect.fill == theme::background()
                        && rect.rect.top() == 0.0
                        && (rect.rect.left() - 252.0).abs() < 1.0
                        && rect.rect.width() > 400.0 =>
                {
                    Some(rect.rect)
                }
                _ => None,
            })
            .expect("Toolbar must start to the right of navigation");
        assert!(header.height() <= 52.0);
        for caption in ["VK", "FAST", "prototype 0.1", "MUSIC"] {
            assert!(account_ui_text_rect(&output, caption).is_none());
        }
        let fields = shapes.iter().filter(|shape| matches!(shape,egui::Shape::Text(text) if text.galley.text()=="Search all music")).count();
        assert_eq!(fields, 1);
        let field = shapes
            .iter()
            .find_map(|shape| match shape {
                egui::Shape::Rect(rect)
                    if rect.fill == theme::surface()
                        && rect.rect.width() > 100.0
                        && header.contains_rect(rect.rect) =>
                {
                    Some(rect.rect)
                }
                _ => None,
            })
            .expect("Global search frame");
        let settings = settings_button(&shapes).expect("Settings button");
        assert!(header.contains_rect(settings));
        let avatar = shapes
            .iter()
            .find_map(|shape| match shape {
                egui::Shape::Circle(circle)
                    if circle.radius == 19.0
                        && circle.center.x > size.x - 50.0
                        && header.contains(circle.center) =>
                {
                    Some(circle.center)
                }
                _ => None,
            })
            .expect("Account avatar");
        assert!((field.height() - settings.height()).abs() < 0.5);
        assert!(
            (field.center().y - settings.center().y).abs() < 0.5
                && (field.center().y - avatar.y).abs() < 0.5
        );
        let separators: Vec<_> = shapes
            .iter()
            .filter_map(|shape| match shape {
                egui::Shape::LineSegment { points, stroke }
                    if stroke.width > 0.0 && points[0].distance(points[1]) > 200.0 =>
                {
                    Some(*points)
                }
                _ => None,
            })
            .collect();
        assert_eq!(
            separators.len(),
            1,
            "Only the player separator should remain: {separators:?}"
        );
        assert!((separators[0][0].y - player.top()).abs() < 2.0);
    }
}

#[test]
fn toolbar_search_works_from_library_and_keeps_focus_queue_and_return_location() {
    let ctx = egui::Context::default();
    let mut app = search_test_app(&ctx);
    app.library.tracks = page(2, &[1, 2]).items;
    app.library.exhausted = true;
    app.filter = "library filter".into();
    app.play_queue = Some(page(1, &[99]).items);
    let size = egui::vec2(1040.0, 720.0);
    let mut frame = 0;
    let mut output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
    for _ in 0..3 {
        output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
    }
    let input = account_ui_text_rect(&output, "Search all music").unwrap();
    assert!(input.center().y < 50.0);
    account_ui_click(&ctx, &mut app, size, &mut frame, input.center());
    account_ui_frame(
        &ctx,
        &mut app,
        size,
        &mut frame,
        vec![egui::Event::Text("nor".into())],
    );
    // Typing stays on the page: suggestions show in the popup.
    assert!(app.page == MusicPage::Library);
    assert!(app.search_popup_shown());
    account_ui_frame(
        &ctx,
        &mut app,
        size,
        &mut frame,
        vec![egui::Event::Text("t".into())],
    );
    assert_eq!(app.search.input, "nort");
    account_ui_frame(
        &ctx,
        &mut app,
        size,
        &mut frame,
        vec![egui::Event::Key {
            key: egui::Key::Enter,
            physical_key: Some(egui::Key::Enter),
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }],
    );
    assert!(matches!(&app.page,MusicPage::Search(query) if query=="nort"));
    assert_eq!(app.library.tracks.len(), 2);
    assert_eq!(app.play_queue.as_ref().unwrap()[0].id, 99);
    app.go_back(&ctx);
    assert!(app.page == MusicPage::Library);
    assert_eq!(app.filter, "library filter");
}

#[test]
fn search_defaults_to_all_and_category_content_starts_next_to_the_pills() {
    for language in [Language::Russian, Language::English] {
        let ctx = egui::Context::default();
        let mut app = search_test_app(&ctx);
        app.language = language;
        assert!(app.search.category == SearchCategory::All);
        app.page = MusicPage::Search("query".into());
        app.search.input = "query".into();
        app.search.results_query = "query".into();
        let mut results = search_test_results(&[1, 2, 3], 100);
        for (index, track) in results.tracks.iter_mut().enumerate() {
            track.title = format!("Result track {}", index + 1);
        }
        results.artists = vec![ArtistRef {
            id: "result-artist".into(),
            name: "Result Artist".into(),
        }];
        results.albums = vec![AlbumRef {
            id: 9,
            owner_id: -42,
            title: "Result Album".into(),
            access_key: None,
            cover_url: None,
        }];
        results.playlists = vec![search_test_playlist(7)];
        results.has_more = false;
        app.search.results = Some(Arc::new(results));
        let size = egui::vec2(1040.0, 1000.0);
        let mut frame = 0;
        let mut output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
        for _ in 0..3 {
            output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
        }
        for name in [
            "Result Artist",
            "Result Album",
            "Result Playlist 7",
            "Result track 1",
        ] {
            assert!(account_ui_text_rect(&output, name).is_some());
        }
        let captions = [
            language.text("Всё", "All"),
            language.text("Треки", "Tracks"),
            language.text("Исполнители", "Artists"),
            language.text("Альбомы", "Albums"),
            language.text("Плейлисты", "Playlists"),
        ];
        for (category, caption, height) in [
            (SearchCategory::Tracks, captions[1], 54.0),
            (SearchCategory::Artists, captions[2], 64.0),
            (SearchCategory::Albums, captions[3], 64.0),
            (SearchCategory::Playlists, captions[4], 64.0),
        ] {
            let target = account_ui_text_rect(&output, caption).unwrap().center();
            account_ui_click(&ctx, &mut app, size, &mut frame, target);
            assert!(app.search.category == category);
            for _ in 0..4 {
                output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
            }
            let shapes = account_ui_shapes(&output);
            for caption in &captions[1..] {
                assert_eq!(shapes.iter().filter(|shape|matches!(shape,egui::Shape::Text(text) if text.galley.text()==*caption)).count(),1,"Category heading was repeated for {caption}");
            }
            let pills_bottom = captions
                .iter()
                .map(|caption| account_ui_text_rect(&output, caption).unwrap().bottom())
                .fold(0.0, f32::max);
            let first = shapes
                .iter()
                .filter_map(|shape| match shape {
                    egui::Shape::Rect(rect)
                        if (rect.rect.height() - height).abs() < 0.5
                            && rect.rect.left() >= 252.0
                            && rect.rect.top() > pills_bottom
                            && rect.rect.width() > 150.0 =>
                    {
                        Some(rect.rect.top())
                    }
                    _ => None,
                })
                .min_by(f32::total_cmp)
                .unwrap();
            let selected_text = account_ui_text_rect(&output, caption).unwrap();
            let pill = shapes
                .iter()
                .find_map(|shape| match shape {
                    egui::Shape::Rect(rect)
                        if rect.fill == theme::selected()
                            && rect.rect.contains(selected_text.center()) =>
                    {
                        Some(rect.rect)
                    }
                    _ => None,
                })
                .expect("Selected category pill");
            let search = shapes
                .iter()
                .find_map(|shape| match shape {
                    egui::Shape::Rect(rect)
                        if rect.fill == theme::surface()
                            && rect.rect.top() < 52.0
                            && rect.rect.left() >= 252.0
                            && rect.rect.width() > 100.0 =>
                    {
                        Some(rect.rect)
                    }
                    _ => None,
                })
                .expect("Global search field");
            let before = pill.top() - search.bottom();
            let after = first - pill.bottom();
            assert!(
                (after - before).abs() < 1.0,
                "Category gaps differ: search-to-pill={before}, pill-to-content={after}"
            );
        }
        app.submit_search(&ctx, "another query");
        assert!(app.search.category == SearchCategory::All);
    }
}

#[test]
fn search_playlists_open_the_exact_playlist_from_all_and_its_own_tab_without_changing_playback() {
    for category in [SearchCategory::All, SearchCategory::Playlists] {
        let ctx = egui::Context::default();
        let mut app = search_test_app(&ctx);
        app.page = MusicPage::Search("query".into());
        app.search.input = "query".into();
        app.search.results_query = "query".into();
        app.search.category = category;
        let playlist = search_test_playlist(17);
        let reference = playlist.album.clone();
        let mut results = search_test_results(&[], 0);
        results.playlists = vec![playlist];
        results.has_more = false;
        app.search.results = Some(Arc::new(results));
        let playing = page(1, &[99]).items.remove(0);
        app.playing = Some(playing.clone());
        app.play_queue = Some(vec![playing.clone()]);
        let size = egui::vec2(1040.0, 720.0);
        let mut frame = 0;
        let mut output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
        for _ in 0..3 {
            output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
        }
        assert!(account_ui_text_rect(&output, "No results found.").is_none());
        let title = account_ui_text_rect(&output, &reference.title).unwrap();
        account_ui_click(&ctx, &mut app, size, &mut frame, title.center());
        assert!(matches!(&app.page,MusicPage::Playlist(found) if *found==reference));
        assert_eq!(app.playing.as_ref().unwrap().key(), playing.key());
        assert_eq!(app.play_queue.as_ref().unwrap()[0].key(), playing.key());
        assert!(app.playback_pending.is_none());
        assert!(!app.back_history.is_empty());
    }
}

#[test]
fn search_tabs_show_every_result_and_page_on_like_vks_show_all() {
    let ctx = egui::Context::default();
    let mut app = search_test_app(&ctx);
    app.page = MusicPage::Search("query".into());
    app.search.input = "query".into();
    app.search.results_query = "query".into();
    app.search.category = SearchCategory::Albums;
    let album = |id: i64| AlbumRef {
        id,
        owner_id: -2000,
        title: format!("Release {id}"),
        access_key: None,
        cover_url: None,
    };
    let mut results = search_test_results(&[], 0);
    results.has_more = false;
    results.albums = (1..=9).map(album).collect();
    app.search.results = Some(Arc::new(results));
    let size = egui::vec2(1040.0, 720.0);
    let mut frame = 0;
    let mut output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
    // The tab shows all nine, not the overview's six.
    assert!(account_ui_text_rect(&output, "Release 9").is_some());
    assert!(account_ui_text_rect(&output, "Could not load more.").is_none());
    // A page that fails waits for Retry instead of asking again.
    app.search.more_kind = Some(crate::vk::api::SearchKind::Albums);
    app.search.more_request = Some(search_test_reply("query", 0, Err(ApiError::Network)));
    app.poll_search(&ctx);
    assert_eq!(
        app.search.more_failed,
        Some(crate::vk::api::SearchKind::Albums)
    );
    output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
    assert!(account_ui_text_rect(&output, "Could not load more.").is_some());
    assert!(app.search.more_request.is_none());

    // A page that arrives joins the tab without repeats.
    app.search.more_failed = None;
    app.search.more_request = Some(search_test_reply(
        "query",
        0,
        Ok((
            crate::vk::api::SearchKind::Albums,
            crate::vk::api::SearchMore {
                albums: vec![album(9), album(10), album(11)],
                next: None,
                ..Default::default()
            },
        )),
    ));
    app.poll_search(&ctx);
    output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
    let results = app.search.results.as_ref().unwrap();
    assert_eq!(results.albums.len(), 11);
    assert_eq!(
        *results.more.cursor(crate::vk::api::SearchKind::Albums),
        crate::vk::api::SearchCursor::Done
    );
    assert!(account_ui_text_rect(&output, "Release 11").is_some());
    // Nothing more to ask for: no request and no failure.
    assert!(app.search.more_request.is_none() && app.search.more_failed.is_none());
    // The overview keeps its preview of six.
    app.search.category = SearchCategory::All;
    account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
    output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
    assert!(account_ui_text_rect(&output, "Release 6").is_some());
    assert!(account_ui_text_rect(&output, "Release 7").is_none());
}

#[test]
fn singles_and_eps_are_named_so_on_their_page_and_in_search() {
    use crate::vk::artist_releases::Kind;
    let ctx = egui::Context::default();
    let mut app = search_test_app(&ctx);
    let album = |id: i64| AlbumRef {
        id,
        owner_id: -2000,
        title: format!("Release {id}"),
        access_key: None,
        cover_url: None,
    };
    // Search tab cards say what each release is.
    app.page = MusicPage::Search("query".into());
    app.search.input = "query".into();
    app.search.results_query = "query".into();
    app.search.category = SearchCategory::Albums;
    let mut results = search_test_results(&[], 0);
    results.has_more = false;
    results.albums = vec![album(1), album(2), album(3)];
    results.album_kinds = HashMap::from([((-2000, 2), Kind::Single), ((-2000, 3), Kind::Ep)]);
    app.search.results = Some(Arc::new(results));
    let size = egui::vec2(1040.0, 720.0);
    let mut frame = 0;
    account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
    let output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
    for caption in ["Album", "Single", "EP"] {
        assert!(
            account_ui_text_rect(&output, caption).is_some(),
            "{caption}"
        );
    }
    // The release's page names its kind, from the page or, while it loads,
    // from what the search already said.
    for (id, data, kicker) in [
        (2, Kind::Unknown, "SINGLE"),
        (3, Kind::Ep, "EP"),
        (1, Kind::Unknown, "ALBUM"),
    ] {
        app.page = MusicPage::Album(album(id));
        let key = app.page.detail_key().unwrap();
        app.details.insert(
            key,
            Arc::new(DetailPage::Album(crate::vk::api::AlbumPage {
                unfinished: false,
                next_track: None,
                kind: data,
                album: album(id),
                artists: Vec::new(),
                year: Some(2025),
                description: None,
                creator: None,
                tracks: page(1, &[id]).items,
                total_tracks: Some(1),
                stats: Default::default(),
            })),
        );
        account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
        let output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
        assert!(account_ui_text_rect(&output, kicker).is_some(), "{kicker}");
    }
}

#[test]
fn an_empty_search_tab_says_it_is_searching_and_one_that_goes_on_does_not() {
    for (albums, told) in [(0, true), (2, false), (90, false)] {
        let ctx = egui::Context::default();
        let mut app = search_test_app(&ctx);
        app.page = MusicPage::Search("query".into());
        app.search.input = "query".into();
        app.search.results_query = "query".into();
        app.search.category = SearchCategory::Albums;
        let mut results = search_test_results(&[], 0);
        results.has_more = false;
        results.albums = (1..=albums)
            .map(|id| AlbumRef {
                id,
                owner_id: -2000,
                title: format!("Release {id}"),
                access_key: None,
                cover_url: None,
            })
            .collect();
        app.search.results = Some(Arc::new(results));
        // The next page is on its way.
        let (_sender, receiver) = mpsc::sync_channel(1);
        app.search.more_request = Some(SearchRequest {
            owner: 42,
            query: "query".into(),
            offset: 0,
            canceled: Arc::new(AtomicBool::new(false)),
            receiver,
        });
        let size = egui::vec2(1040.0, 720.0);
        let mut frame = 0;
        for _ in 0..8 {
            account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
        }
        let output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
        assert_eq!(loading_ring(&output).is_some(), told, "{albums} albums");
        assert!(app.search.more_request.is_some());
    }
}

#[test]
fn search_swipe_is_clipped_to_results_and_does_not_expand_the_page_sideways() {
    let ctx = egui::Context::default();
    let mut app = search_test_app(&ctx);
    app.page = MusicPage::Search("query".into());
    app.search.input = "query".into();
    app.search.results_query = "query".into();
    let mut results = search_test_results(&[1, 2], 100);
    results.tracks[0].title = "Swipe row".into();
    results.artists = vec![ArtistRef {
        id: "swipe-artist".into(),
        name: "Swipe Artist".into(),
    }];
    results.has_more = false;
    app.search.results = Some(Arc::new(results));
    let size = egui::vec2(1040.0, 720.0);
    let mut frame = 0;
    let mut output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
    for _ in 0..3 {
        output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
    }
    let tabs = account_ui_text_rect(&output, "Artists").unwrap();
    account_ui_click(&ctx, &mut app, size, &mut frame, tabs.center());
    output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
    let moving = output
        .shapes
        .iter()
        .filter_map(|shape| match &shape.shape {
            egui::Shape::Text(text)
                if text.galley.text() == "Swipe row" || text.galley.text() == "Swipe Artist" =>
            {
                Some((shape.clip_rect, text.visual_bounding_rect()))
            }
            _ => None,
        })
        .collect::<Vec<_>>();
    assert!(!moving.is_empty());
    for (clip, rect) in moving {
        let visible = clip.intersect(rect);
        if visible.is_positive() {
            assert!(visible.left() >= 260.0 && visible.right() <= size.x - 8.0);
        }
    }
    assert!(app.playing.is_none() && app.playback_pending.is_none());
    for _ in 0..4 {
        output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
    }
    assert!(account_ui_text_rect(&output, "Swipe Artist").is_some());
    assert!(account_ui_text_rect(&output, "Swipe row").is_none());
}

#[test]
fn tracks_found_by_their_lyrics_show_the_words_and_have_a_tab() {
    let ctx = egui::Context::default();
    let mut app = search_test_app(&ctx);
    app.page = MusicPage::Search("query".into());
    app.search.input = "query".into();
    app.search.results_query = "query".into();
    let mut results = search_test_results(&[1, 2], 100);
    results.has_more = false;
    results.lyrics = page(4, &[11, 12, 13, 14])
        .items
        .into_iter()
        .enumerate()
        .map(|(index, mut track)| {
            track.title = format!("Found {}", index + 1);
            let text = format!("words {}…", index + 1);
            crate::vk::api::LyricsMatch { track, text }
        })
        .collect();
    results.more.lyrics = crate::vk::api::SearchCursor::Done;
    app.search.results = Some(Arc::new(results));
    let size = egui::vec2(1040.0, 900.0);
    let mut frame = 0;
    let mut output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
    for _ in 0..3 {
        output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
    }
    let place = |output: &egui::FullOutput, text: &str| account_ui_text_rect(output, text);
    let quote = |number: usize| format!(" · “words {number}…”");
    // "All": three of them under their heading, before the tracks.
    let heading = place(&output, "Found in lyrics").unwrap();
    let title = place(&output, "Found 1").unwrap();
    let words = place(&output, &quote(1)).unwrap();
    assert!(heading.bottom() < title.top() && title.bottom() <= words.top());
    assert!(words.left() > title.left());
    // As tall as the tracks of any other list.
    let step = |output: &egui::FullOutput, one: &str, two: &str| {
        place(output, two).unwrap().top() - place(output, one).unwrap().top()
    };
    assert_eq!(step(&output, "Found 1", "Found 2"), 58.0);
    assert!(place(&output, "Found 3").is_some() && place(&output, "Found 4").is_none());
    // "Show all" opens the tab with the rest.
    let all = place(&output, "Show all").unwrap().center();
    account_ui_click(&ctx, &mut app, size, &mut frame, all);
    for _ in 0..90 {
        output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
    }
    assert!(app.search.category == SearchCategory::Lyrics);
    assert!(place(&output, "Found 4").is_some() && place(&output, &quote(4)).is_some());
    assert!(place(&output, "Found in lyrics").is_none());
    // Playing one queues what was found, not the tracks of the search.
    app.selected = None;
    let results = app.search.results.clone().unwrap();
    app.demo = false;
    app.play_lyrics_match(
        &ctx,
        "query",
        &results.lyrics,
        results.lyrics[1].track.key(),
    );
    let queue = app.play_queue.as_ref().unwrap();
    assert_eq!(queue.len(), 4);
    assert_eq!(app.queue_origin.as_deref(), Some("search-lyrics:query"));
}

#[test]
fn a_scrolled_lyrics_tab_asks_for_its_next_page_well_ahead() {
    use crate::vk::api::SearchKind::{Albums, Lyrics};
    // Twenty-one rows in a view of 700 points: the first page is enough.
    assert!(!search_page_due(Lyrics, 0.0, 700.0, 1218.0));
    assert!(search_page_due(Lyrics, 40.0, 700.0, 1218.0));
    // Two screens are ready below: nothing is asked for.
    assert!(!search_page_due(Lyrics, 200.0, 700.0, 2436.0));
    assert!(search_page_due(Lyrics, 300.0, 700.0, 2436.0));
    // The other tabs bring more at once and wait longer.
    assert!(!search_page_due(Albums, 300.0, 700.0, 2436.0));
    assert!(search_page_due(Albums, 1400.0, 700.0, 2436.0));
}

#[test]
fn search_has_no_tab_and_popular_queries_form_a_vertical_list() {
    let ctx = egui::Context::default();
    let mut app = search_test_app(&ctx);
    app.search.popup = true;
    app.search.popular = vec![
        "First popular query".into(),
        "Second popular query".into(),
        "Third popular query".into(),
    ];
    app.search.popular_requested = true;
    let size = egui::vec2(1040.0, 720.0);
    let mut frame = 0;
    let mut output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
    for _ in 0..3 {
        output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
    }
    let home = account_ui_text_rect(&output, "Home").unwrap();
    assert!(account_ui_text_rect(&output, "Search").is_none());
    let library = account_ui_text_rect(&output, "My music").unwrap();
    assert!(home.top() < library.top());
    let mut previous: Option<egui::Rect> = None;
    for query in &app.search.popular {
        let rect = account_ui_shapes(&output)
            .into_iter()
            .find_map(|shape| match shape {
                egui::Shape::Text(text) if text.galley.text() == query => {
                    Some(egui::Rect::from_min_size(text.pos, text.galley.size()))
                }
                _ => None,
            })
            .unwrap();
        if let Some(previous) = previous {
            assert!((rect.left() - previous.left()).abs() < 0.5 && rect.top() > previous.bottom());
        }
        previous = Some(rect);
    }
    let second = account_ui_text_rect(&output, "Second popular query")
        .unwrap()
        .center();
    account_ui_click(&ctx, &mut app, size, &mut frame, second);
    assert_eq!(app.search.input, "Second popular query");
    assert!(matches!(&app.page, MusicPage::Search(query) if query == "Second popular query"));
    assert!(app.playing.is_none());
}

#[test]
fn recent_searches_sit_above_popular_ones_and_either_list_can_be_turned_off() {
    let ctx = egui::Context::default();
    let mut app = search_test_app(&ctx);
    app.demo = false;
    let empty = |app: &mut MusicApp| {
        app.search.input.clear();
        app.search.edit();
        app.search.popup = true;
    };
    app.search.popular = vec!["Popular query".into()];
    app.search.popular_requested = true;
    let size = egui::vec2(1040.0, 720.0);
    let mut frame = 0;
    app.poll_search(&ctx);
    assert_eq!(
        app.search.history_owner,
        Some(42),
        "the account's history is read"
    );
    app.search.history = vec!["Older search".into(), "Oldest search".into()];
    app.submit_search(&ctx, "  New search ");
    assert_eq!(
        app.search.history,
        ["New search", "Older search", "Oldest search"]
    );
    empty(&mut app);
    account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
    let output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
    let recent = account_ui_text_rect(&output, "Recent searches").unwrap();
    let newest = account_ui_text_rect(&output, "New search").unwrap();
    let popular = account_ui_text_rect(&output, "Popular searches").unwrap();
    let older = account_ui_text_rect(&output, "Oldest search").unwrap();
    assert!(recent.bottom() < newest.top() && older.bottom() < popular.top());

    // A search picked from the history moves to its front.
    account_ui_click(&ctx, &mut app, size, &mut frame, older.center());
    assert!(matches!(&app.page, MusicPage::Search(query) if query == "Oldest search"));
    assert_eq!(app.search.history[0], "Oldest search");
    app.forget_search(Some("older SEARCH"));
    assert_eq!(app.search.history, ["Oldest search", "New search"]);

    // History off: nothing kept or shown, and searches are not recorded.
    app.set_search_lists(false, true);
    assert!(app.search.history.is_empty());
    app.submit_search(&ctx, "Private search");
    assert!(app.search.history.is_empty());

    // Both off: the empty field asks VK for nothing and says what to do.
    app.set_search_lists(false, false);
    app.search.popular_requested = false;
    empty(&mut app);
    let output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
    assert!(!app.search.popular_requested);
    assert!(account_ui_text_rect(&output, "Popular searches").is_none());
    assert!(account_ui_text_rect(&output, "Type a search to find music.").is_some());
}

#[test]
fn search_keyboard_selects_the_hint_before_enter_and_cancels_old_requests_on_edit() {
    let ctx = egui::Context::default();
    let mut app = search_test_app(&ctx);
    let size = egui::vec2(1040.0, 720.0);
    let mut frame = 0;
    let mut output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
    for _ in 0..3 {
        output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
    }
    let input = account_ui_text_rect(&output, "Search all music")
        .unwrap()
        .center();
    account_ui_click(&ctx, &mut app, size, &mut frame, input);
    let old = search_test_reply("old", 0, Ok(vec!["stale".into()]));
    let canceled = old.canceled.clone();
    app.search.hints_request = Some(old);
    account_ui_frame(
        &ctx,
        &mut app,
        size,
        &mut frame,
        vec![egui::Event::Text("nor".into())],
    );
    assert!(canceled.load(Ordering::Acquire));
    assert_eq!(app.search.input, "nor");
    app.search.hints = vec!["nortmirage".into(), "north".into()];
    app.search.hints_for = "nor".into();
    let key = |key| egui::Event::Key {
        key,
        physical_key: Some(key),
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    };
    account_ui_frame(
        &ctx,
        &mut app,
        size,
        &mut frame,
        vec![key(egui::Key::ArrowDown)],
    );
    assert_eq!(app.search.selected_hint, Some(0));
    account_ui_frame(
        &ctx,
        &mut app,
        size,
        &mut frame,
        vec![key(egui::Key::Enter)],
    );
    assert_eq!(app.search.input, "nortmirage");
    assert!(matches!(&app.page, MusicPage::Search(query) if query == "nortmirage"));
}

#[test]
fn search_pagination_keeps_the_library_and_playing_queue_and_rejects_stale_replies() {
    let ctx = egui::Context::default();
    let mut app = search_test_app(&ctx);
    app.library.tracks = page(1, &[99]).items;
    app.search.input = "test".into();
    app.search.results_query = "test".into();
    app.page = MusicPage::Search("test".into());
    let mut initial = search_test_results(&[1, 2], 100);
    initial.artists.push(ArtistRef {
        id: "canonical".into(),
        name: "Artist".into(),
    });
    initial.playlists.push(search_test_playlist(7));
    app.search.results = Some(Arc::new(initial));
    app.play_queue = Some(page(1, &[1]).items);
    app.search.results_request = Some(search_test_reply(
        "test",
        100,
        Ok(search_test_results(&[2, 3], 200)),
    ));
    app.poll_search(&ctx);
    let results = app.search.results.as_ref().unwrap();
    assert_eq!(
        results.tracks.iter().map(Track::key).collect::<Vec<_>>(),
        [(1, 1), (1, 2), (1, 3)]
    );
    assert_eq!(results.artists.len(), 1);
    assert_eq!(results.playlists.len(), 1);
    assert_eq!(results.playlists[0].album, search_test_playlist(7).album);
    assert_eq!(app.play_queue.as_ref().unwrap().len(), 1);
    assert_eq!(app.library.tracks[0].id, 99);
    app.search.results_request = Some(search_test_reply(
        "test",
        200,
        Ok(search_test_results(&[1, 2, 3], 300)),
    ));
    app.poll_search(&ctx);
    assert!(!app.search.results.as_ref().unwrap().has_more);
    app.search.results_request = Some(search_test_reply("test", 0, Err(ApiError::Network)));
    app.poll_search(&ctx);
    assert_eq!(app.search.failed_offset, 0);
    app.search.results_request = Some(search_test_reply("test", 100, Err(ApiError::Timeout)));
    app.poll_search(&ctx);
    assert_eq!(app.search.failed_offset, 100);
    app.search.results_request = Some(search_test_reply(
        "stale",
        0,
        Ok(search_test_results(&[8], 100)),
    ));
    app.poll_search(&ctx);
    assert_eq!(app.search.results.as_ref().unwrap().tracks.len(), 3);
    app.search.input = "new draft".into();
    app.search.edit();
    assert_eq!(
        app.view_tracks().len(),
        3,
        "typing on leaves the page as it was"
    );
}

#[test]
fn search_history_restores_the_query_and_cached_results_without_changing_playback() {
    let ctx = egui::Context::default();
    let mut app = search_test_app(&ctx);
    let results = Arc::new(search_test_results(&[1, 2], 100));
    app.search.cache.insert("test".into(), results.clone());
    app.open_search(&ctx, Some("test".into()));
    app.play_queue = Some(page(1, &[99]).items);
    app.navigate_music(
        &ctx,
        MusicPage::Artist(ArtistRef {
            id: "canonical".into(),
            name: "Artist".into(),
        }),
    );
    app.search.input = "draft".into();
    app.search.edit();
    app.go_back(&ctx);
    assert_eq!(app.search.input, "test");
    assert!(Arc::ptr_eq(app.search.results.as_ref().unwrap(), &results));
    assert_eq!(app.play_queue.as_ref().unwrap()[0].id, 99);
    assert!(app.workers.is_empty());
}

#[test]
fn search_waits_for_verified_bootstrap_and_debounces_typing_without_a_poll_loop() {
    let ctx = egui::Context::default();
    let mut app = search_test_app(&ctx);
    app.search.popup = true;
    app.search.input = "nor".into();
    app.drive_search(&ctx);
    assert!(app.search.hints_due.is_none());
    let client = ApiClient::synthetic();
    app.session.as_mut().unwrap().music = Some(client);
    app.library.offset = 100;
    let before = Instant::now();
    app.drive_search(&ctx);
    let deadline = app.search.hints_due.unwrap();
    assert!(deadline >= before + Duration::from_millis(250));
    app.drive_search(&ctx);
    assert_eq!(app.search.hints_due, Some(deadline));
    app.search.input = "north".into();
    app.search.edit();
    assert!(app.search.hints_due.is_none());
    assert!(app.workers.is_empty());
    app.reset();
    assert!(app.search.input.is_empty() && app.search.cache.is_empty());
}

#[test]
fn playlists_open_their_own_page_without_replacing_the_playing_queue() {
    let ctx = egui::Context::default();
    let mut app = search_test_app(&ctx);
    app.session.as_mut().unwrap().music = Some(ApiClient::synthetic());
    let reference = AlbumRef {
        owner_id: -99,
        id: 7,
        title: "Road playlist".into(),
        access_key: Some("synthetic-playlist-access-key".into()),
        cover_url: None,
    };
    let key = MusicPage::Playlist(reference.clone()).detail_key().unwrap();
    assert_ne!(
        key,
        MusicPage::Album(reference.clone()).detail_key().unwrap()
    );
    app.details.insert(
        key.clone(),
        Arc::new(DetailPage::Playlist(crate::vk::api::AlbumPage {
            unfinished: false,
            next_track: None,
            kind: Default::default(),
            album: reference.clone(),
            artists: Vec::new(),
            year: None,
            description: Some("Hand picked tracks".into()),
            creator: Some(crate::vk::api::PlaylistCreator {
                owner_id: -99,
                name: "Creator group".into(),
            }),
            tracks: page(2, &[1, 2])
                .items
                .into_iter()
                .map(|mut track| {
                    track.title = format!("Playlist track {}", track.id);
                    track
                })
                .collect(),
            total_tracks: None,
            stats: crate::vk::api::AlbumStats {
                plays: Some(861),
                created_at: Some(1785426660),
                updated_at: Some(1785426660),
            },
        })),
    );
    app.playlist_items = vec![playlist_ui::PlaylistItem {
        release: Default::default(),
        kind: crate::vk::api::CollectionKind::Playlist,
        reference: reference.clone(),
        subtitle: "Personal selection".into(),
        can_edit: false,
        pinned: false,
    }];
    app.playlists_requested = true;
    app.library.tracks = page(1, &[99]).items;
    app.library.exhausted = true;
    app.play_queue = Some(page(1, &[88]).items);
    app.playing = app.play_queue.as_ref().unwrap().first().cloned();
    let size = egui::vec2(1040.0, 900.0);
    let mut frame = 0;
    let mut output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
    for _ in 0..3 {
        output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
    }
    let library = account_ui_text_rect(&output, "My music").unwrap();
    let playlists = account_ui_text_rect(&output, "Library").unwrap();
    let divider = account_ui_shapes(&output)
        .into_iter()
        .find_map(|shape| match shape {
            egui::Shape::LineSegment { points, stroke }
                if stroke.width == 1.0
                    && points[0].y > library.bottom()
                    && points[0].y < playlists.top()
                    && points[1].x < 252.0 =>
            {
                Some(*points)
            }
            _ => None,
        })
        .expect("Inset divider after My music");
    assert!(divider[0].x > 18.0 && divider[1].x < 234.0);
    assert!(
        playlists.top() - divider[0].y < 20.0,
        "Playlist heading should stay near the divider"
    );
    let target = account_ui_text_rect(&output, "Road playlist")
        .unwrap()
        .center();
    account_ui_click(&ctx, &mut app, size, &mut frame, target);
    assert!(matches!(&app.page, MusicPage::Playlist(playlist) if *playlist == reference));
    assert_eq!(app.view_queue_origin(), key);
    assert_eq!(
        app.view_tracks()
            .iter()
            .map(|track| track.id)
            .collect::<Vec<_>>(),
        [1, 2]
    );
    assert_eq!(app.playing.as_ref().unwrap().id, 88);
    assert_eq!(app.play_queue.as_ref().unwrap()[0].id, 88);
    for _ in 0..3 {
        output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
    }
    assert!(account_ui_text_rect(&output, "PLAYLIST").is_some());
    let description = account_ui_text_rect(&output, "Hand picked tracks").unwrap();
    // "ALBUM" only names the track column, never the playlist itself.
    assert!(
        account_ui_shapes(&output)
            .into_iter()
            .all(|shape| match shape {
                egui::Shape::Text(text) if text.galley.text() == "ALBUM" => {
                    text.visual_bounding_rect().top() > description.bottom()
                }
                _ => true,
            })
    );
    let heading = account_ui_text_rect(&output, "Tracks").unwrap();
    let first = account_ui_text_rect(&output, &app.view_tracks()[0].title).unwrap();
    assert!(description.bottom() < heading.top() && heading.bottom() < first.top());
    let gaps = gaps_around_tracks(&output, Some("Hand picked tracks"));
    assert!(gaps.iter().all(|gap| (gap - 25.0).abs() < 1.0), "{gaps:?}");
    let stats = account_ui_shapes(&output)
        .into_iter()
        .find_map(|shape| match shape {
            egui::Shape::Text(text) if text.galley.text().starts_with("861 · updated ") => {
                Some(text.visual_bounding_rect())
            }
            _ => None,
        })
        .unwrap();
    assert!(heading.bottom() < stats.top() && stats.bottom() < first.top());
    let creator = account_ui_text_rect(&output, "Creator group")
        .unwrap()
        .center();
    let publisher = crate::vk::api::PlaylistCreator {
        owner_id: -99,
        name: "Creator group".into(),
    };
    app.details.insert(
        MusicPage::Owner(publisher.clone()).detail_key().unwrap(),
        Arc::new(DetailPage::Owner(crate::vk::api::OwnerPage {
            creator: publisher.clone(),
            image_url: None,
            description: None,
            closed: None,
            playlists: Vec::new(),
            total: Some(0),
            offset: 0,
            next_offset: None,
            playlists_error: None,
            retry_offset: None,
            tracks: Vec::new(),
            track_total: None,
            tracks_error: None,
            next_track: None,
        })),
    );
    account_ui_frame(
        &ctx,
        &mut app,
        size,
        &mut frame,
        seek_pointer(creator, true),
    );
    let released = account_ui_frame(
        &ctx,
        &mut app,
        size,
        &mut frame,
        seek_pointer(creator, false),
    );
    assert!(released.platform_output.commands.is_empty());
    assert!(app.page == MusicPage::Owner(publisher));
    assert_eq!(app.playing.as_ref().unwrap().id, 88);
    app.go_back(&ctx);
    assert!(matches!(&app.page, MusicPage::Playlist(found) if *found==reference));
    app.prepare_view_queue();
    assert_eq!(
        app.play_queue
            .as_ref()
            .unwrap()
            .iter()
            .map(|track| track.id)
            .collect::<Vec<_>>(),
        [1, 2]
    );
    assert_eq!(app.library.tracks[0].id, 99);
    app.reset();
    let output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
    assert!(account_ui_text_rect(&output, "Library").is_none());
    assert!(account_ui_text_rect(&output, "Road playlist").is_none());
}

#[test]
fn playlist_replies_are_account_bound_cancelable_and_not_retried_every_frame() {
    let ctx = egui::Context::default();
    let mut app = search_test_app(&ctx);
    let reference = AlbumRef {
        owner_id: -99,
        id: 7,
        title: "Saved playlist".into(),
        access_key: None,
        cover_url: None,
    };
    let response = || {
        vec![crate::vk::api::UserPlaylist {
            release: Default::default(),
            kind: crate::vk::api::CollectionKind::Playlist,
            byline: String::new(),
            original: None,
            album: reference.clone(),
            subtitle: "Selection".into(),
            track_count: Some(2),
            can_add_tracks: false,
        }]
    };
    let (sender, receiver) = mpsc::sync_channel(1);
    app.playlists_requested = true;
    app.playlist_request = Some(PlaylistRequest {
        owner: 42,
        canceled: Arc::new(AtomicBool::new(false)),
        receiver,
    });
    assert!(sender.send(Ok(response())).is_ok());
    app.poll_playlists(&ctx);
    assert_eq!(app.playlist_items[0].reference, reference);
    assert!(app.playlists_requested && app.playlist_request.is_none());
    app.poll_playlists(&ctx);
    assert!(app.workers.is_empty());
    app.playlist_items.clear();
    for (owner, canceled) in [(43, false), (42, true)] {
        let (sender, receiver) = mpsc::sync_channel(1);
        app.playlist_request = Some(PlaylistRequest {
            owner,
            canceled: Arc::new(AtomicBool::new(canceled)),
            receiver,
        });
        assert!(sender.send(Ok(response())).is_ok());
        app.poll_playlists(&ctx);
        assert!(app.playlist_items.is_empty());
    }
    let canceled = Arc::new(AtomicBool::new(false));
    let (sender, receiver) = mpsc::sync_channel(1);
    app.playlist_request = Some(PlaylistRequest {
        owner: 42,
        canceled: canceled.clone(),
        receiver,
    });
    app.playlist_error = Some(ApiError::Network);
    app.reset();
    assert!(canceled.load(Ordering::Acquire));
    assert!(sender.send(Ok(response())).is_err());
    assert!(!app.playlists_requested && app.playlist_error.is_none());
    app.poll_playlists(&ctx);
    assert!(app.playlist_items.is_empty());
}

#[test]
fn playlists_wait_for_the_verified_library_before_starting_a_request() {
    let ctx = egui::Context::default();
    let mut app = search_test_app(&ctx);
    app.session.as_mut().unwrap().music = Some(ApiClient::synthetic());
    app.library.tracks = page(1, &[1]).items;
    assert!(
        !app.playlist_ready(),
        "Cached rows alone are not a verified bootstrap"
    );
    app.load_playlists(&ctx, false);
    assert!(!app.playlists_requested && app.playlist_request.is_none() && app.workers.is_empty());
    app.library.offset = 100;
    assert!(app.playlist_ready());
    app.library.offset = 0;
    app.library.exhausted = true;
    assert!(
        app.playlist_ready(),
        "A verified empty library may still have playlists"
    );
    app.playlists_requested = true;
    app.load_playlists(&ctx, false);
    assert!(app.playlist_request.is_none() && app.workers.is_empty());
    app.session = None;
    assert!(!app.playlist_ready());
}

#[test]
fn release_information_is_under_the_tracks_heading_and_only_on_release_pages() {
    let ctx = egui::Context::default();
    let mut app = search_test_app(&ctx);
    let album = AlbumRef {
        owner_id: -42,
        id: 7,
        title: "Release".into(),
        access_key: None,
        cover_url: None,
    };
    let artist = ArtistRef {
        id: "canonical".into(),
        name: "Artist".into(),
    };
    let mut tracks = page(3, &[1, 2, 3]).items;
    for (index, duration) in [114, 121, 142].into_iter().enumerate() {
        tracks[index].duration = duration;
        tracks[index].title = format!("Album track {}", index + 1);
    }
    app.details.insert(
        MusicPage::Album(album.clone()).detail_key().unwrap(),
        Arc::new(DetailPage::Album(crate::vk::api::AlbumPage {
            unfinished: false,
            next_track: None,
            kind: Default::default(),
            album: album.clone(),
            artists: vec![artist.clone()],
            year: Some(2026),
            description: None,
            creator: None,
            tracks: tracks.clone(),
            total_tracks: None,
            stats: crate::vk::api::AlbumStats {
                plays: Some(861),
                created_at: Some(1785426660),
                updated_at: Some(1785426660),
            },
        })),
    );
    app.details.insert(
        MusicPage::Artist(artist.clone()).detail_key().unwrap(),
        Arc::new(DetailPage::Artist(crate::vk::api::ArtistPage {
            artist: artist.clone(),
            image_url: None,
            tracks: tracks.clone(),
            popular_source: Default::default(),
            latest_releases: Vec::new(),
            discography: Vec::new(),
            releases_error: None,
            releases_pending: false,
            related: Vec::new(),
            featuring: Vec::new(),
        })),
    );
    app.navigate_music(&ctx, MusicPage::Album(album));
    let size = egui::vec2(1040.0, 1100.0);
    let mut frame = 0;
    let mut output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
    for _ in 0..3 {
        output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
    }
    // The count and the length are beside the heading, the plays and the last
    // change under it; nothing is under the list.
    let heading = account_ui_text_rect(&output, "Tracks").unwrap();
    let totals = account_ui_text_rect(&output, "3 · 6 min").unwrap();
    assert!(totals.left() > heading.right() && totals.bottom() < heading.bottom() + 1.0);
    let stats = |output: &egui::FullOutput| {
        account_ui_shapes(output)
            .into_iter()
            .find_map(|shape| match shape {
                egui::Shape::Text(text) if text.galley.text().starts_with("861 · updated ") => {
                    Some(text.visual_bounding_rect())
                }
                _ => None,
            })
    };
    let first_track = account_ui_text_rect(&output, "Album track 1").unwrap();
    let under = stats(&output).unwrap();
    assert!(heading.bottom() < under.top() && under.bottom() < first_track.top());
    // The separators are drawn larger than the font's dot: one beside the
    // heading, one in the line under it.
    let dots: Vec<_> = account_ui_shapes(&output)
        .into_iter()
        .filter_map(|shape| match shape {
            egui::Shape::Circle(dot)
                if dot.radius < 2.5 && (totals.top()..under.bottom()).contains(&dot.center.y) =>
            {
                Some(dot.center)
            }
            _ => None,
        })
        .collect();
    assert_eq!(dots.len(), 2, "{dots:?}");
    assert!(totals.contains(dots[0]) && under.contains(dots[1]));
    let gaps = gaps_around_tracks(&output, None);
    assert!(gaps.iter().all(|gap| (gap - 25.0).abs() < 1.0), "{gaps:?}");
    app.library.tracks = tracks.clone();
    app.library.exhausted = true;
    app.recent = tracks;
    for page in [
        MusicPage::Artist(artist),
        MusicPage::Library,
        MusicPage::Recent,
        MusicPage::Search(String::new()),
    ] {
        app.navigate_music(&ctx, page);
        let output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
        assert!(account_ui_text_rect(&output, "3 · 6 min").is_none());
        assert!(stats(&output).is_none());
    }
}

#[test]
fn an_artist_page_opens_its_tracks_from_my_music_from_a_you_liked_entry() {
    let ctx = egui::Context::default();
    let mut app = account_ui_app(&ctx, Language::English);
    let artist = ArtistRef {
        id: "liked-artist".into(),
        name: "Liked Artist".into(),
    };
    let mut popular = page(1, &[900]).items;
    popular[0].title = "Popular one".into();
    app.details.insert(
        MusicPage::Artist(artist.clone()).detail_key().unwrap(),
        Arc::new(DetailPage::Artist(crate::vk::api::ArtistPage {
            artist: artist.clone(),
            image_url: None,
            tracks: popular,
            popular_source: Default::default(),
            latest_releases: Vec::new(),
            discography: Vec::new(),
            releases_error: None,
            releases_pending: false,
            related: Vec::new(),
            featuring: Vec::new(),
        })),
    );
    let ids: Vec<i64> = (1..=9).collect();
    let mut library = page(9, &ids).items;
    for (index, track) in library.iter_mut().enumerate() {
        track.title = format!("Mine {index}");
        track.artists = vec![ArtistRef {
            id: "liked-artist".into(),
            name: "Liked Artist".into(),
        }];
    }
    // Another artist's track, and one credited only by name.
    library[7].title = "Not theirs".into();
    library[7].artists = vec![ArtistRef {
        id: "someone-else".into(),
        name: "Someone Else".into(),
    }];
    library[8].title = "By name".into();
    library[8].artists = Vec::new();
    library[8].artist = "Someone Else feat. Liked Artist".into();
    app.library.tracks = library.clone();
    app.library.exhausted = true;
    app.navigate_music(&ctx, MusicPage::Artist(artist));
    let size = egui::vec2(1040.0, 1100.0);
    let mut frame = 0;
    let mut output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
    for _ in 0..3 {
        output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
    }
    let popular = account_ui_text_rect(&output, "Popular").unwrap();
    let entry = account_ui_text_rect(&output, "You liked").expect("the entry");
    assert!(entry.top() > popular.bottom(), "under Popular");
    assert!(
        account_ui_text_rect(&output, "8 songs").is_some(),
        "what it holds"
    );
    assert!(
        account_ui_text_rect(&output, "Mine 0").is_none(),
        "no list here"
    );
    account_ui_click(&ctx, &mut app, size, &mut frame, entry.center());
    assert!(matches!(&app.page, MusicPage::ArtistLibrary(opened) if opened.id == "liked-artist"));
    for _ in 0..3 {
        output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
    }
    assert!(account_ui_text_rect(&output, "You liked · Liked Artist").is_some());
    assert!(account_ui_text_rect(&output, "Not theirs").is_none());
    for title in ["Mine 0", "Mine 6", "By name"] {
        assert!(account_ui_text_rect(&output, title).is_some(), "{title}");
    }
    let row = account_ui_text_rect(&output, "Mine 1").unwrap();
    account_ui_click(&ctx, &mut app, size, &mut frame, row.center());
    // The page is the queue; this test has no session to play with.
    let queue: Vec<_> = app
        .play_queue
        .as_ref()
        .expect("the page's queue")
        .iter()
        .map(|track| track.title.clone())
        .collect();
    assert_eq!(
        queue,
        [
            "Mine 0", "Mine 1", "Mine 2", "Mine 3", "Mine 4", "Mine 5", "Mine 6", "By name"
        ]
    );
    assert_eq!(
        app.queue_origin.as_deref(),
        Some("artist-library:liked-artist")
    );
    app.go_back(&ctx);
    assert!(
        matches!(app.page, MusicPage::Artist(_)),
        "back to the artist"
    );
}

#[test]
fn an_artist_page_shows_all_popular_in_heading_and_expands_on_the_left() {
    let ctx = egui::Context::default();
    let mut app = account_ui_app(&ctx, Language::Russian);
    let artist = ArtistRef {
        id: "pop-artist".into(),
        name: "Поп Исполнитель".into(),
    };
    let ids: Vec<i64> = (1..=10).collect();
    let mut popular = page(10, &ids).items;
    for (index, track) in popular.iter_mut().enumerate() {
        track.title = format!("Хит {index}");
    }
    app.details.insert(
        MusicPage::Artist(artist.clone()).detail_key().unwrap(),
        Arc::new(DetailPage::Artist(crate::vk::api::ArtistPage {
            artist: artist.clone(),
            image_url: None,
            tracks: popular.clone(),
            popular_source: crate::vk::artist_catalog::PopularTracksSource {
                total: Some(10),
                ..Default::default()
            },
            latest_releases: Vec::new(),
            discography: Vec::new(),
            releases_error: None,
            releases_pending: false,
            related: Vec::new(),
            featuring: Vec::new(),
        })),
    );
    app.navigate_music(&ctx, MusicPage::Artist(artist));
    let size = egui::vec2(1040.0, 1100.0);
    let mut frame = 0;
    let mut output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
    for _ in 0..3 {
        output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
    }
    // Collapsed shows 6 tracks, "Показать все" in the Popular heading on the right,
    // and "Развернуть" on the left under the tracks.
    assert!(account_ui_text_rect(&output, "Хит 5").is_some());
    assert!(account_ui_text_rect(&output, "Хит 6").is_none());
    let heading = account_ui_text_rect(&output, "Популярное").expect("popular heading");
    let show_all = account_ui_text_rect(&output, "Показать все").expect("show all button");
    let expand = account_ui_text_rect(&output, "Развернуть").expect("expand button");
    assert!(
        show_all.left() > heading.right() + 200.0
            && (show_all.center().y - heading.center().y).abs() < 6.0,
        "show all sits on the right side of the Popular heading"
    );
    assert!(
        (expand.left() - heading.left()).abs() < 2.0 && expand.top() > heading.bottom(),
        "expand button sits on the left under the tracks"
    );
    // Clicking "Развернуть" keeps the inline 6/30 expand behavior and switches to "Свернуть".
    account_ui_click(&ctx, &mut app, size, &mut frame, expand.center());
    for _ in 0..6 {
        output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
    }
    assert!(matches!(app.page, MusicPage::Artist(_)));
    assert!(account_ui_text_rect(&output, "Хит 9").is_some());
    let collapse = account_ui_text_rect(&output, "Свернуть").expect("collapse button");
    account_ui_click(&ctx, &mut app, size, &mut frame, collapse.center());
    for _ in 0..6 {
        output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
    }
    assert!(account_ui_text_rect(&output, "Хит 6").is_none());
    // Clicking "Показать все" opens the full Popular list with search and back navigation.
    let show_all = account_ui_text_rect(&output, "Показать все").unwrap();
    account_ui_click(&ctx, &mut app, size, &mut frame, show_all.center());
    assert!(matches!(&app.page, MusicPage::ArtistPopular(opened) if opened.id == "pop-artist"));
    for _ in 0..3 {
        output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
    }
    assert!(account_ui_text_rect(&output, "Популярное · Поп Исполнитель").is_some());
    assert!(account_ui_text_rect(&output, "Хит 9").is_some());
    assert_eq!(app.view_queue_origin(), "artist-popular:pop-artist");
    app.go_back(&ctx);
    assert!(matches!(app.page, MusicPage::Artist(_)));
}

#[test]
fn track_versions_are_gray_next_to_the_title_in_rows_and_player() {
    for title in ["Current single", "Current single (Slowed)"] {
        let ctx = egui::Context::default();
        let mut app = account_ui_app(&ctx, Language::English);
        app.demo = true;
        let mut track = page(1, &[1]).items.remove(0);
        track.title = title.into();
        track.subtitle = Some("Slowed".into());
        app.library.tracks.push(track.clone());
        app.playing = Some(track.clone());
        let mut frame = 0;
        let mut output = account_ui_frame(
            &ctx,
            &mut app,
            egui::vec2(1040.0, 720.0),
            &mut frame,
            Vec::new(),
        );
        for _ in 0..3 {
            output = account_ui_frame(
                &ctx,
                &mut app,
                egui::vec2(1040.0, 720.0),
                &mut frame,
                Vec::new(),
            );
        }
        let labels: Vec<_> = account_ui_shapes(&output)
            .into_iter()
            .filter_map(|shape| match shape {
                egui::Shape::Text(text) if text.galley.text() == track.display_title() => {
                    Some(text)
                }
                _ => None,
            })
            .collect();
        assert_eq!(
            labels.len(),
            2,
            "Version must appear in both the row and the player"
        );
        for text in labels {
            assert_eq!(text.galley.job.sections.len(), 2);
            let version = &text.galley.job.sections[1];
            assert_eq!(version.format.color, theme::muted());
            assert_eq!(
                &text.galley.job.text[version.byte_range.start.0..version.byte_range.end.0],
                " Slowed"
            );
            assert!(text.override_text_color.is_none());
        }
    }
}

#[test]
fn compact_track_gutter_is_fixed_and_scrollbar_has_its_own_space() {
    for size in [egui::vec2(800.0, 540.0), egui::vec2(1040.0, 720.0)] {
        let ctx = egui::Context::default();
        let mut app = account_ui_app(&ctx, Language::English);
        app.demo = true;
        let scroll_style = ctx.style_of(egui::Theme::Dark).spacing.scroll;
        assert!(!scroll_style.floating);
        assert_eq!(scroll_style.bar_width, 8.0);
        assert_eq!(scroll_style.handle_min_length, 28.0);
        let mut frame = 0;
        let mut previous_width: Option<f32> = None;
        for count in [2, 60] {
            app.library.tracks = page(count, &(1..=count as i64).collect::<Vec<_>>()).items;
            let mut output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
            for _ in 0..4 {
                output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
            }
            let shapes = account_ui_shapes(&output);
            let row = shapes
                .iter()
                .find_map(|shape| match shape {
                    egui::Shape::Rect(rect)
                        if rect.rect.height() == 54.0 && rect.rect.width() > 200.0 =>
                    {
                        Some(rect.rect)
                    }
                    _ => None,
                })
                .expect("Track row");
            let art = shapes
                .iter()
                .find_map(|shape| match shape {
                    egui::Shape::Rect(rect)
                        if rect.rect.width() == 40.0
                            && rect.rect.height() == 40.0
                            && row.contains_rect(rect.rect) =>
                    {
                        Some(rect.rect)
                    }
                    _ => None,
                })
                .expect("Track artwork");
            assert!(
                (art.left() - row.left() - 34.0).abs() < 0.5,
                "Excessive left padding: {art:?} in {row:?}"
            );
            if let Some(width) = previous_width {
                // The bar (8) and its gap to the rows (6); its gap to the
                // window edge is the page's own padding.
                assert!(
                    (width - row.width() - 14.0).abs() < 0.5,
                    "Only a visible scrollbar should reserve the right gutter"
                );
            }
            if count == 2 {
                assert!(
                    (size.x - row.right() - 8.0).abs() < 0.5,
                    "Empty scrollbar gutter must not offset short pages"
                );
            }
            previous_width = Some(row.width());
            assert!(
                (row.left() - 260.0).abs() < 0.5,
                "Page left margin was not reduced"
            );
            let bar = shapes.iter().find_map(|shape| match shape {
                egui::Shape::Rect(rect)
                    if (rect.rect.width() - 8.0).abs() < 0.5
                        && rect.rect.height() >= 27.5
                        && rect.rect.left() > row.right()
                        && rect.fill == crate::ui::palette::current().scroll_handle =>
                {
                    Some(rect.rect)
                }
                _ => None,
            });
            if count == 2 {
                assert!(bar.is_none(), "Scrollbar must be hidden without overflow");
                continue;
            }
            let bar = bar.expect("Lighter scrollbar with a minimum thumb height");
            assert!(
                bar.left() - row.right() >= 5.5,
                "Scrollbar overlaps a track"
            );
            // The page's 8-point padding, as on the left.
            assert!(
                (size.x - bar.right() - 8.0).abs() < 0.5,
                "Scrollbar did not use the right margin"
            );
        }
    }
}

#[test]
fn each_artist_in_track_rows_and_player_opens_its_own_page_without_playing() {
    for footer in [false, true] {
        for target in 0..2 {
            let ctx = egui::Context::default();
            let mut app = account_ui_app(&ctx, Language::English);
            app.demo = true;
            let artists = vec![
                ArtistRef {
                    id: "canonical-one".into(),
                    name: "First, Artist".into(),
                },
                ArtistRef {
                    id: "canonical-two".into(),
                    name: "Second & Artist".into(),
                },
            ];
            let mut track = page(1, &[1]).items.remove(0);
            track.artist = "First, Artist, Second & Artist".into();
            track.artists = artists.clone();
            app.library.tracks.push(track.clone());
            if footer {
                app.playing = Some(track.clone());
            }
            let size = egui::vec2(1040.0, 720.0);
            let mut frame = 0;
            let mut output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
            for _ in 0..3 {
                output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
            }
            let mut labels: Vec<_> = account_ui_shapes(&output)
                .into_iter()
                .filter_map(|shape| match shape {
                    egui::Shape::Text(text) if text.galley.text() == artists[target].name => {
                        Some(text.visual_bounding_rect())
                    }
                    _ => None,
                })
                .collect();
            labels.sort_by(|a, b| a.top().total_cmp(&b.top()));
            let position = if footer {
                labels.last()
            } else {
                labels.first()
            }
            .unwrap()
            .center();
            account_ui_click(&ctx, &mut app, size, &mut frame, position);
            assert!(matches!(&app.page, MusicPage::Artist(artist) if *artist == artists[target]));
            assert!(app.selected.is_none(), "Artist link triggered row playback");
            assert!(app.playback_pending.is_none());
            assert_eq!(
                app.playing.as_ref().map(Track::key),
                footer.then_some(track.key())
            );
            app.go_back(&ctx);
            assert!(app.page == MusicPage::Library);
        }
    }
}

#[test]
fn player_title_opens_the_exact_release_or_at_once_the_search_without_one() {
    for known_album in [false, true] {
        let ctx = egui::Context::default();
        let mut app = account_ui_app(&ctx, Language::English);
        app.demo = true;
        let mut track = page(1, &[7]).items.remove(0);
        track.title = "Current single".into();
        let album = AlbumRef {
            id: 11,
            owner_id: -42,
            title: "Official release".into(),
            access_key: Some("synthetic".into()),
            cover_url: None,
        };
        track.album = known_album.then_some(album.clone());
        app.playing = Some(track.clone());
        app.play_queue = Some(vec![track.clone()]);
        let size = egui::vec2(1040.0, 720.0);
        let mut frame = 0;
        let mut output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
        for _ in 0..3 {
            output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
        }
        let title = account_ui_text_rect(&output, &track.title)
            .unwrap()
            .center();
        account_ui_click(&ctx, &mut app, size, &mut frame, title);
        if known_album {
            assert!(matches!(&app.page, MusicPage::Album(value) if *value == album));
        } else {
            assert!(matches!(&app.page, MusicPage::Search(query) if *query == track.title));
            assert!(app.detail_request.is_none());
            let back = app.back_history.last().unwrap();
            assert!(!matches!(back.page, MusicPage::TrackAlbum(..)));
        }
        assert_eq!(app.playing.as_ref().unwrap().key(), track.key());
        assert_eq!(app.play_queue.as_ref().unwrap()[0].key(), track.key());
        assert!(app.playback_pending.is_none());
    }
}

#[test]
fn a_cut_title_in_the_player_starts_where_the_artist_does() {
    let ctx = egui::Context::default();
    let mut app = account_ui_app(&ctx, Language::English);
    app.demo = true;
    let mut track = page(1, &[7]).items.remove(0);
    track.artist = "Footer artist".into();
    let size = egui::vec2(1040.0, 720.0);
    let mut frame = 0;
    // The cut falls inside a letter of another width each time.
    for word in ["Wide WWW ", "Illusionary ", "Moment mm "] {
        track.title = word.repeat(20);
        app.playing = Some(track.clone());
        app.play_queue = Some(vec![track.clone()]);
        let mut output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
        for _ in 0..3 {
            output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
        }
        // The first letter's place; the player's line is the lowest one.
        let left = |wanted: &dyn Fn(&egui::Galley) -> bool| {
            account_ui_shapes(&output)
                .into_iter()
                .filter_map(|shape| match shape {
                    egui::Shape::Text(text) if wanted(&text.galley) => Some(text.clone()),
                    _ => None,
                })
                .max_by(|a, b| a.pos.y.total_cmp(&b.pos.y))
                .map(|text| {
                    let row = &text.galley.rows[0];
                    text.pos.x + row.pos.x + row.glyphs[0].pos.x
                })
                .unwrap()
        };
        let title = left(&|galley| galley.elided && galley.text().starts_with(word));
        let artist = left(&|galley| galley.text() == "Footer artist");
        assert!((title - artist).abs() < 0.6, "{word}: {title} and {artist}");
    }
}

fn detail_test_error(app: &mut MusicApp, owner: i64, key: String, error: ApiError) {
    let (sender, receiver) = mpsc::sync_channel(1);
    sender.send(Err(error)).ok().unwrap();
    app.detail_request = Some(DetailRequest {
        owner,
        key,
        canceled: Arc::new(AtomicBool::new(false)),
        receiver,
    });
}

#[test]
fn unavailable_artist_opens_name_search_and_back_skips_the_failed_page() {
    for (id, error) in [
        ("canonical", ApiError::Format),
        ("canonical", ApiError::Rejected),
        ("artist-with-hyphens", ApiError::NoStream),
    ] {
        let ctx = egui::Context::default();
        let mut app = search_test_app(&ctx);
        let playing = page(1, &[99]).items.remove(0);
        app.playing = Some(playing.clone());
        app.play_queue = Some(vec![playing.clone()]);
        let artist = ArtistRef {
            id: id.into(),
            name: "Artist - without a page".into(),
        };
        app.navigate_music(&ctx, MusicPage::Artist(artist.clone()));
        let key = app.page.detail_key().unwrap();
        detail_test_error(&mut app, 42, key, error);
        app.poll_detail(&ctx);
        assert!(matches!(&app.page,MusicPage::Search(query) if query==&artist.name));
        assert_eq!(app.search.input, artist.name);
        assert!(app.search.category == SearchCategory::All);
        assert!(app.detail_error.is_none());
        assert_eq!(app.playing.as_ref().unwrap().key(), playing.key());
        assert_eq!(app.play_queue.as_ref().unwrap()[0].key(), playing.key());
        assert!(app.workers.is_empty());
        app.go_back(&ctx);
        assert!(app.page == MusicPage::Library);
    }
}

#[test]
fn artist_network_errors_and_playlist_or_stale_replies_never_redirect_to_search() {
    let ctx = egui::Context::default();
    let mut app = search_test_app(&ctx);
    let artist = ArtistRef {
        id: "canonical".into(),
        name: "Artist".into(),
    };
    app.navigate_music(&ctx, MusicPage::Artist(artist.clone()));
    let key = app.page.detail_key().unwrap();
    detail_test_error(&mut app, 42, key.clone(), ApiError::Network);
    app.poll_detail(&ctx);
    assert!(app.page == MusicPage::Artist(artist.clone()));
    assert_eq!(app.detail_error, Some(ApiError::Network));
    app.detail_error = None;
    detail_test_error(&mut app, 42, "artist:another".into(), ApiError::Format);
    app.poll_detail(&ctx);
    assert!(app.page == MusicPage::Artist(artist));
    assert!(app.detail_error.is_none());
    let album = search_test_playlist(7).album;
    app.navigate_music(&ctx, MusicPage::Playlist(album.clone()));
    let key = app.page.detail_key().unwrap();
    detail_test_error(&mut app, 42, key, ApiError::Format);
    app.poll_detail(&ctx);
    assert!(app.page == MusicPage::Playlist(album));
    assert_eq!(app.detail_error, Some(ApiError::Format));
}

fn artist_test_page(artist: ArtistRef, releases_pending: bool) -> DetailPage {
    DetailPage::Artist(crate::vk::api::ArtistPage {
        artist,
        image_url: None,
        tracks: Vec::new(),
        popular_source: Default::default(),
        latest_releases: Vec::new(),
        discography: Vec::new(),
        releases_error: None,
        releases_pending,
        related: Vec::new(),
        featuring: Vec::new(),
    })
}

#[test]
fn an_artist_page_left_before_its_discography_finished_loads_again() {
    let ctx = egui::Context::default();
    let mut app = search_test_app(&ctx);
    let artist = ArtistRef {
        id: "artist-7".into(),
        name: "Synthetic Artist".into(),
    };
    app.navigate_music(&ctx, MusicPage::Artist(artist.clone()));
    let key = app.page.data_key().unwrap();
    for (pending, loads) in [(true, true), (false, false)] {
        app.details.insert(
            key.clone(),
            Arc::new(artist_test_page(artist.clone(), pending)),
        );
        app.detail_request = None;
        // Stands for a request under way: only a new one clears it.
        app.detail_error = Some(ApiError::Network);
        app.ensure_detail(&ctx, false);
        assert_eq!(app.detail_error.is_none(), loads, "pending {pending}");
    }
    // A request failing after part of the page came stops its spinner.
    app.details.insert(
        key.clone(),
        Arc::new(artist_test_page(artist.clone(), true)),
    );
    let detail = app.page.detail_key().unwrap();
    detail_test_error(&mut app, 42, detail, ApiError::Network);
    app.poll_detail(&ctx);
    assert!(matches!(
        app.details.get(&key).map(|page| page.as_ref()),
        Some(DetailPage::Artist(page))
            if !page.releases_pending && page.releases_error == Some(ApiError::Network)
    ));
}

#[test]
fn display_only_artist_names_open_the_exactly_named_artist_by_vk_id() {
    for (id, name) in [
        ("", "Artist With Spaces"),
        ("", "Artist - With Hyphens"),
        ("Artist With Spaces", "  Artist With Spaces  "),
        ("invalid/artist", "Artist – With A Dash"),
        ("0", "A, B & C"),
    ] {
        let ctx = egui::Context::default();
        let mut app = search_test_app(&ctx);
        let playing = page(1, &[99]).items.remove(0);
        app.playing = Some(playing.clone());
        app.play_queue = Some(vec![playing.clone()]);
        app.navigate_music(
            &ctx,
            MusicPage::Artist(ArtistRef {
                id: id.into(),
                name: name.into(),
            }),
        );
        // The name is looked up as an artist, not searched right away.
        let by_name = ArtistRef {
            id: String::new(),
            name: name.trim().into(),
        };
        assert!(app.page == MusicPage::Artist(by_name.clone()));
        assert!(app.workers.is_empty());
        // VK's exact match arrives first without, then with its discography.
        let found = ArtistRef {
            id: "canonical-7".into(),
            name: by_name.name.clone(),
        };
        let (sender, receiver) = mpsc::sync_channel(2);
        app.detail_request = Some(DetailRequest {
            owner: 42,
            key: app.page.detail_key().unwrap(),
            canceled: Arc::new(AtomicBool::new(false)),
            receiver,
        });
        sender
            .send(Ok(artist_test_page(found.clone(), true)))
            .unwrap();
        app.poll_detail(&ctx);
        assert!(app.page == MusicPage::Artist(found.clone()));
        assert_eq!(
            app.detail_request.as_ref().unwrap().key,
            "artist:canonical-7"
        );
        sender
            .send(Ok(artist_test_page(found.clone(), false)))
            .unwrap();
        app.poll_detail(&ctx);
        assert!(app.detail_request.is_none() && app.detail_error.is_none());
        assert!(matches!(
            app.details.get("artist:canonical-7").map(|page| page.as_ref()),
            Some(DetailPage::Artist(page)) if !page.releases_pending
        ));
        assert_eq!(app.playing.as_ref().unwrap().key(), playing.key());
        app.go_back(&ctx);
        assert!(app.page == MusicPage::Library);
    }
}

#[test]
fn display_only_artist_names_without_an_exact_match_search_the_whole_name() {
    for (name, error) in [
        ("Artist With Spaces", ApiError::NoStream),
        ("  Artist - With Hyphens  ", ApiError::Format),
        ("A, B & C", ApiError::Rejected),
    ] {
        let ctx = egui::Context::default();
        let mut app = search_test_app(&ctx);
        app.search.category = SearchCategory::Albums;
        app.navigate_music(
            &ctx,
            MusicPage::Artist(ArtistRef {
                id: String::new(),
                name: name.into(),
            }),
        );
        let key = app.page.detail_key().unwrap();
        detail_test_error(&mut app, 42, key, error);
        app.poll_detail(&ctx);
        let query = name.trim();
        assert!(matches!(&app.page, MusicPage::Search(actual) if actual == query));
        assert_eq!(app.search.input, query);
        assert!(app.search.category == SearchCategory::All);
        assert!(app.detail_request.is_none() && app.detail_error.is_none());
        app.go_back(&ctx);
        assert!(app.page == MusicPage::Library);
    }
}

#[test]
fn missing_releases_and_tracks_without_albums_search_the_title_and_skip_failed_history() {
    let album = AlbumRef {
        title: "Missing release - Extended Mix".into(),
        ..search_test_playlist(7).album
    };
    for (target, title) in [
        (MusicPage::Album(album.clone()), album.title.clone()),
        (
            MusicPage::TrackAlbum((42, 9), "Single without release - Slowed".into()),
            "Single without release - Slowed".into(),
        ),
    ] {
        for error in [
            ApiError::Format,
            ApiError::Rejected,
            ApiError::NoAlbum,
            ApiError::NoStream,
        ] {
            let ctx = egui::Context::default();
            let mut app = search_test_app(&ctx);
            let playing = page(1, &[99]).items.remove(0);
            app.playing = Some(playing.clone());
            app.play_queue = Some(vec![playing.clone()]);
            app.navigate_music(&ctx, target.clone());
            let key = app.page.detail_key().unwrap();
            detail_test_error(&mut app, 42, key, error);
            app.poll_detail(&ctx);
            assert!(matches!(&app.page, MusicPage::Search(query) if query == &title));
            assert_eq!(app.search.input, title);
            assert!(app.detail_error.is_none() && app.detail_request.is_none());
            assert!(app.search.category == SearchCategory::All && app.workers.is_empty());
            assert_eq!(app.playing.as_ref().unwrap().key(), playing.key());
            assert_eq!(app.play_queue.as_ref().unwrap()[0].key(), playing.key());
            app.go_back(&ctx);
            assert!(app.page == MusicPage::Library);
        }
    }
}

#[test]
fn missing_unnamed_release_uses_its_source_track_or_keeps_its_page_with_the_error() {
    for has_source in [false, true] {
        let ctx = egui::Context::default();
        let mut app = search_test_app(&ctx);
        let mut album = search_test_playlist(7).album;
        album.title.clear();
        if has_source {
            let mut playing = page(1, &[99]).items.remove(0);
            playing.title = "Single - Slowed".into();
            playing.album = Some(album.clone());
            app.playing = Some(playing);
        }
        app.navigate_music(&ctx, MusicPage::Album(album));
        let key = app.page.detail_key().unwrap();
        detail_test_error(&mut app, 42, key, ApiError::NoAlbum);
        app.poll_detail(&ctx);
        assert!(app.workers.is_empty());
        if has_source {
            assert!(matches!(&app.page, MusicPage::Search(query) if query == "Single - Slowed"));
            assert_eq!(app.search.input, "Single - Slowed");
            assert!(app.detail_error.is_none());
        } else {
            assert!(matches!(&app.page, MusicPage::Album(_)));
            assert!(app.detail_error.is_some());
        }
        app.go_back(&ctx);
        assert!(app.page == MusicPage::Library);
    }
}

#[test]
fn valid_empty_release_and_playlist_pages_remain_open() {
    for playlist in [false, true] {
        let ctx = egui::Context::default();
        let mut app = search_test_app(&ctx);
        let album = search_test_playlist(7).album;
        let target = if playlist {
            MusicPage::Playlist(album.clone())
        } else {
            MusicPage::Album(album.clone())
        };
        app.navigate_music(&ctx, target.clone());
        let key = app.page.detail_key().unwrap();
        let data = crate::vk::api::AlbumPage {
            unfinished: false,
            next_track: None,
            kind: Default::default(),
            album,
            artists: Vec::new(),
            year: None,
            description: None,
            creator: None,
            tracks: Vec::new(),
            total_tracks: None,
            stats: crate::vk::api::AlbumStats::default(),
        };
        let (sender, receiver) = mpsc::sync_channel(1);
        sender
            .send(Ok(if playlist {
                DetailPage::Playlist(data)
            } else {
                DetailPage::Album(data)
            }))
            .ok()
            .unwrap();
        app.detail_request = Some(DetailRequest {
            owner: 42,
            key: key.clone(),
            canceled: Arc::new(AtomicBool::new(false)),
            receiver,
        });
        app.poll_detail(&ctx);
        assert!(app.page == target);
        assert!(app.details.get(&key).unwrap().tracks().is_empty());
        assert!(app.detail_error.is_none() && app.search.input.is_empty());
    }
}

#[test]
fn release_network_authentication_and_stale_errors_do_not_become_missing_page_searches() {
    let album = search_test_playlist(7).album;
    for target in [
        MusicPage::Artist(ArtistRef {
            id: "canonical-artist".into(),
            name: "Artist With Spaces".into(),
        }),
        MusicPage::Album(album),
        MusicPage::TrackAlbum((42, 9), "Track - Single".into()),
    ] {
        for error in [
            ApiError::Network,
            ApiError::Timeout,
            ApiError::Http(404),
            ApiError::Expired,
            ApiError::NoSession,
            ApiError::Unverified,
            ApiError::TooLarge,
            ApiError::Pagination,
        ] {
            let ctx = egui::Context::default();
            let mut app = search_test_app(&ctx);
            app.navigate_music(&ctx, target.clone());
            let key = app.page.detail_key().unwrap();
            detail_test_error(&mut app, 42, key, error.clone());
            app.poll_detail(&ctx);
            assert!(app.page == target);
            assert_eq!(app.detail_error, Some(error));
        }
        for (owner, canceled, settings) in
            [(43, false, false), (42, true, false), (42, false, true)]
        {
            let ctx = egui::Context::default();
            let mut app = search_test_app(&ctx);
            app.navigate_music(&ctx, target.clone());
            let key = app.page.detail_key().unwrap();
            app.settings_open = settings;
            detail_test_error(&mut app, owner, key, ApiError::Format);
            app.detail_request
                .as_ref()
                .unwrap()
                .canceled
                .store(canceled, Ordering::Release);
            app.poll_detail(&ctx);
            assert!(app.page == target);
            assert_eq!(app.settings_open, settings);
        }
    }
}

#[test]
fn my_music_heading_shows_the_full_count_as_smaller_muted_text_while_rows_load() {
    for language in [Language::Russian, Language::English] {
        let ctx = egui::Context::default();
        let mut app = search_test_app(&ctx);
        app.language = language;
        app.library.refresh(page(638, &[1, 2]));
        let (_sender, receiver) = mpsc::sync_channel(1);
        app.pending = Some(receiver);
        let size = egui::vec2(1040.0, 720.0);
        let mut tick = 0;
        for extra in [None, Some(3)] {
            if let Some(id) = extra {
                app.library.append(page(638, &[id]));
            }
            let mut output = account_ui_frame(&ctx, &mut app, size, &mut tick, Vec::new());
            for _ in 0..3 {
                output = account_ui_frame(&ctx, &mut app, size, &mut tick, Vec::new());
            }
            let title = account_ui_shapes(&output)
                .into_iter()
                .find_map(|shape| match shape {
                    egui::Shape::Text(text)
                        if text.galley.text() == language.text("Моя музыка", "My music")
                            && text.galley.job.sections[0].format.font_id.size == 26.0 =>
                    {
                        Some(text.visual_bounding_rect())
                    }
                    _ => None,
                })
                .unwrap();
            let badge = account_ui_shapes(&output)
                .into_iter()
                .find_map(|shape| match shape {
                    egui::Shape::Text(text) if text.galley.text() == "638" => Some(text),
                    _ => None,
                })
                .unwrap();
            assert_eq!(badge.galley.job.sections[0].format.color, theme::muted());
            assert_eq!(badge.galley.job.sections[0].format.font_id.size, 16.0);
            assert!(badge.visual_bounding_rect().left() > title.right());
            assert!(badge.visual_bounding_rect().left() - title.right() < 14.0);
            assert!(
                (badge.visual_bounding_rect().center().y - title.center().y).abs() < 3.0,
                "title={title:?}, badge={:?}",
                badge.visual_bounding_rect()
            );
            assert!(app.library.tracks.len() < 638);
        }
    }
}

#[test]
fn library_count_ignores_stale_zero_and_clears_cached_rows_for_confirmed_empty_refresh() {
    let mut library = Library::from_cached(page(100, &[1, 2]).items);
    library.total = Some(0);
    library.append(AudioPage {
        count: None,
        items: page(1, &[3]).items,
        exhausted: Some(false),
    });
    assert_eq!(library.total, None);
    assert_eq!(library.tracks.len(), 3);
    library.refresh(page(0, &[]));
    assert_eq!(library.total, Some(0));
    assert!(library.tracks.is_empty() && library.exhausted);
}

#[test]
fn detail_history_keeps_queue_and_cancels_a_different_pending_page_even_when_target_is_cached() {
    let ctx = egui::Context::default();
    let mut app = account_ui_app(&ctx, Language::English);
    let artist = ArtistRef {
        id: "canonical".into(),
        name: "Artist".into(),
    };
    let album = AlbumRef {
        id: 9,
        owner_id: -42,
        title: "Release".into(),
        access_key: None,
        cover_url: None,
    };
    let tracks = page(2, &[1, 2]).items;
    app.play_queue = Some(tracks.clone());
    app.playing = tracks.first().cloned();
    app.filter = "saved search".into();
    app.details.insert(
        MusicPage::Album(album.clone()).detail_key().unwrap(),
        Arc::new(DetailPage::Album(crate::vk::api::AlbumPage {
            unfinished: false,
            next_track: None,
            kind: Default::default(),
            album: album.clone(),
            artists: vec![artist.clone()],
            year: Some(2026),
            description: None,
            creator: None,
            total_tracks: None,
            stats: Default::default(),
            tracks,
        })),
    );
    app.navigate_music(&ctx, MusicPage::Artist(artist));
    let canceled = Arc::new(AtomicBool::new(false));
    let (_sender, receiver) = mpsc::sync_channel(1);
    app.detail_request = Some(DetailRequest {
        owner: 42,
        key: app.page.detail_key().unwrap(),
        canceled: canceled.clone(),
        receiver,
    });
    app.detail_error = Some(ApiError::Network);
    app.navigate_music(&ctx, MusicPage::Album(album));
    assert!(canceled.load(Ordering::Acquire));
    assert!(app.detail_request.is_none());
    assert!(app.detail_error.is_none());
    assert_eq!(app.view_tracks().len(), 2);
    assert_eq!(app.play_queue.as_ref().unwrap().len(), 2);
    assert_eq!(app.playing.as_ref().unwrap().key(), (1, 1));
    let mut frame = 0;
    account_ui_frame(
        &ctx,
        &mut app,
        egui::vec2(1040.0, 720.0),
        &mut frame,
        Vec::new(),
    );
    app.go_back(&ctx);
    assert!(matches!(app.page, MusicPage::Artist(_)));
    account_ui_frame(
        &ctx,
        &mut app,
        egui::vec2(1040.0, 720.0),
        &mut frame,
        Vec::new(),
    );
    app.go_back(&ctx);
    assert!(app.page == MusicPage::Library);
    assert_eq!(app.filter, "saved search");
    assert_eq!(app.play_queue.as_ref().unwrap().len(), 2);
}

#[test]
fn reset_discards_detail_metadata_and_cancels_both_types_of_request() {
    let ctx = egui::Context::default();
    let mut app = account_ui_app(&ctx, Language::English);
    let detail_cancel = Arc::new(AtomicBool::new(false));
    let metadata_cancel = Arc::new(AtomicBool::new(false));
    let (detail_sender, detail_receiver) = mpsc::sync_channel(1);
    let (metadata_sender, metadata_receiver) = mpsc::sync_channel(1);
    app.detail_request = Some(DetailRequest {
        owner: 42,
        key: "artist:old".into(),
        canceled: detail_cancel.clone(),
        receiver: detail_receiver,
    });
    app.metadata_request = Some(MetadataRequest {
        owner: 42,
        canceled: metadata_cancel.clone(),
        receiver: metadata_receiver,
    });
    app.metadata_attempted.insert((1, 1));
    app.reset();
    assert!(detail_cancel.load(Ordering::Acquire));
    assert!(metadata_cancel.load(Ordering::Acquire));
    assert!(app.metadata_attempted.is_empty());
    assert!(detail_sender.send(Err(ApiError::Network)).is_err());
    assert!(metadata_sender.send(Ok(page(1, &[1]).items)).is_err());
    app.poll_detail(&ctx);
    app.poll_metadata(&ctx);
    assert!(app.details.is_empty());
    assert!(app.library.tracks.is_empty());
}

#[test]
fn missing_saved_session_leaves_the_sign_in_screen_idle() {
    let ctx = egui::Context::default();
    let mut app = MusicApp::new(&ctx, false, Language::Russian);
    let (sender, receiver) = mpsc::sync_channel(1);
    app.pending = Some(receiver);
    assert!(sender.send(Ok(Reply::NoSavedSession)).is_ok());
    app.poll(&ctx);
    assert!(!app.restoring);
    assert!(app.pending.is_none());
    assert!(app.session.is_none());
}

#[test]
fn phone_code_input_is_available_before_the_optional_otp_status() {
    let ctx = egui::Context::default();
    let mut app = MusicApp::new(&ctx, false, Language::Russian);
    let (_sender, receiver) = mpsc::sync_channel(1);
    app.qr_pending = Some(receiver);
    app.qr_texture = qr_image(&ctx, "https://vk.ru/?synthetic=1");
    app.qr_expires = Some(Instant::now() + Duration::from_secs(60));
    for stage in [qr_auth::Stage::Scanned, qr_auth::Stage::Confirming] {
        app.qr_stage = stage;
        assert!(app.qr_accepts_code());
    }
    for stage in [qr_auth::Stage::Creating, qr_auth::Stage::Waiting] {
        app.qr_stage = stage;
        assert!(!app.qr_accepts_code());
    }
    app.qr_stage = qr_auth::Stage::Finishing;
    assert!(!app.qr_accepts_code());
    app.qr_stage = qr_auth::Stage::Scanned;
    app.qr_expires = Some(Instant::now() - Duration::from_secs(1));
    assert!(!app.qr_accepts_code());
    app.qr_expires = Some(Instant::now() + Duration::from_secs(60));
    app.cancel_qr();
    assert!(!app.qr_accepts_code());
}

#[test]
fn qr_dialog_fits_without_scrolling_and_renders_confirmation_digits() {
    fn centered_labels(shape: &egui::Shape) -> bool {
        match shape {
            egui::Shape::Text(text)
                if text.galley.text() == "Введите код"
                    || text.galley.text() == "Enter your code" =>
            {
                text.galley.job.halign == Align::Center
            }
            egui::Shape::Vec(shapes) => shapes.iter().all(centered_labels),
            _ => true,
        }
    }
    fn blue_button(shape: &egui::Shape, target: egui::Rect) -> bool {
        match shape {
            egui::Shape::Rect(rect) => {
                rect.fill == theme::primary()
                    && rect.rect.center().distance(target.center()) <= 1.0
                    && (rect.rect.width() - target.width()).abs() <= 2.0
            }
            egui::Shape::Vec(shapes) => shapes.iter().any(|shape| blue_button(shape, target)),
            _ => false,
        }
    }
    fn contains_text(shape: &egui::Shape, needle: &str) -> bool {
        match shape {
            egui::Shape::Text(text) => text.galley.text().contains(needle),
            egui::Shape::Vec(shapes) => shapes.iter().any(|shape| contains_text(shape, needle)),
            _ => false,
        }
    }
    for size in [egui::vec2(800.0, 540.0), egui::vec2(1040.0, 720.0)] {
        for language in [Language::Russian, Language::English] {
            let ctx = egui::Context::default();
            let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, size);
            let mut app = MusicApp::new(&ctx, false, language);
            let (_sender, receiver) = mpsc::sync_channel(1);
            app.qr_pending = Some(receiver);
            app.qr_open = true;
            app.qr_texture = qr_image(&ctx, "https://vk.ru/?synthetic=1");
            app.qr_expires = Some(Instant::now() + Duration::from_secs(60));
            app.qr_code_input = "012345".into();
            let mut frame = 0;
            let mut waiting_size = None;
            for stage in [
                qr_auth::Stage::Waiting,
                qr_auth::Stage::Scanned,
                qr_auth::Stage::Confirming,
                qr_auth::Stage::Finishing,
                qr_auth::Stage::Creating,
                qr_auth::Stage::Waiting,
            ] {
                for show_error in [false, true] {
                    app.qr_stage = stage;
                    app.qr_texture = (stage != qr_auth::Stage::Creating)
                        .then(|| qr_image(&ctx, "https://vk.ru/?synthetic=1").unwrap());
                    app.qr_error = show_error.then_some(UiError::QrCode(qr_auth::Error::Network));
                    let mut rects = None;
                    let mut rendered_code = false;
                    let mut shapes = Vec::new();
                    for _ in 0..4 {
                        frame += 1;
                        let mut output = ctx.run_ui(
                            egui::RawInput {
                                screen_rect: Some(screen),
                                time: Some(f64::from(frame) * 0.1),
                                ..Default::default()
                            },
                            |ui| {
                                rects = app.qr_window(ui.ctx());
                            },
                        );
                        rendered_code = output
                            .shapes
                            .iter()
                            .any(|shape| contains_text(&shape.shape, "012345"));
                        output.textures_delta.clear();
                        shapes = output.shapes;
                    }
                    let (window, content, confirmation, actions) = rects.unwrap();
                    if stage == qr_auth::Stage::Waiting && !show_error {
                        waiting_size.get_or_insert(window.size());
                    }
                    for label in [
                        language.text("Вход через QR", "Sign in via QR"),
                        language.text("Введите код", "Enter your code"),
                    ] {
                        if let Some(text) = shapes.iter().find_map(|shape| match &shape.shape {
                            egui::Shape::Text(text) if text.galley.text() == label => Some(text),
                            _ => None,
                        }) {
                            let text_rect = text.galley.rect.translate(text.pos.to_vec2());
                            assert!(
                                (text_rect.center().x - window.center().x).abs() <= 1.0,
                                "QR label is off-center: {label} at {text_rect:?} in {window:?}"
                            );
                        }
                    }
                    assert!(
                        screen.shrink(4.0).contains_rect(window),
                        "QR window outside {size:?}: {window:?}"
                    );
                    assert!(
                        window.expand(1.0).contains_rect(content),
                        "Clipped QR contents {size:?}: {content:?} in {window:?}"
                    );
                    let control_center = if confirmation.is_some() {
                        window.center().x
                    } else {
                        actions[0].center().x
                    };
                    for controls in confirmation.into_iter().chain(std::iter::once(actions)) {
                        let actual = controls[0].union(controls[1]);
                        assert!(
                            (actual.center().x - control_center).abs() <= 1.0,
                            "QR controls are off-center: {actual:?} in {window:?}"
                        );
                        assert!(
                            (controls[0].width() - controls[1].width()).abs() <= 1.0,
                            "QR controls have different widths: {controls:?}"
                        );
                        assert!(content.expand(1.0).contains_rect(actual));
                        for control in controls {
                            assert!(
                                (control.center().x - control_center).abs() <= 1.0,
                                "QR control is not individually centered: {control:?}"
                            );
                        }
                    }
                    assert!(
                        (stage == qr_auth::Stage::Finishing && !show_error)
                            || actions[1].top() >= actions[0].bottom() + 4.0,
                        "Cancel is not stacked below Refresh: {actions:?}"
                    );
                    assert!(shapes.iter().all(|shape| centered_labels(&shape.shape)));
                    if let Some([field, button]) = confirmation {
                        let waiting = waiting_size.unwrap();
                        assert!(
                            (window.size() - waiting).length() <= 1.0,
                            "Dialog must not jump between steps: {window:?}, waiting {waiting:?}"
                        );
                        assert!(
                            button.top() >= field.bottom(),
                            "Confirmation is not below its field"
                        );
                        assert!((field.center().x - window.center().x).abs() <= 1.0);
                        assert!((button.center().x - window.center().x).abs() <= 1.0);
                        assert!(
                            actions[0].top() >= button.bottom() + 4.0,
                            "Refresh is not stacked below Confirm"
                        );
                        assert!((button.width() - actions[0].width()).abs() <= 1.0);
                        assert!(
                            shapes.iter().any(|shape| blue_button(&shape.shape, button)),
                            "Confirmation is not blue"
                        );
                    }
                    assert_eq!(
                        rendered_code,
                        matches!(stage, qr_auth::Stage::Scanned | qr_auth::Stage::Confirming)
                    );
                }
            }
        }
    }
}

#[test]
fn cancel_qr_discards_a_late_signed_in_session() {
    let ctx = egui::Context::default();
    let mut app = MusicApp::new(&ctx, false, Language::Russian);
    let (sender, receiver) = mpsc::sync_channel(1);
    app.qr_pending = Some(receiver);
    app.qr_control = Some(qr_auth::Control::default());
    app.qr_open = true;
    let tokens = crate::vk::tokens::TokenSession {
        access_token: zeroize::Zeroizing::new("vk1.a.synthetic".into()),
        exchange_token: None,
    };
    let music = ApiClient::new_token(tokens.clone()).unwrap();
    app.cancel_qr();
    assert!(
        sender
            .send(Ok(QrConnected {
                resume: None,
                cached: Vec::new(),
                recent: Vec::new(),
                profile: Profile {
                    id: 42,
                    first_name: "Test".into(),
                    last_name: String::new(),
                    avatar_url: None,
                },
                tokens,
                music,
                page: page(0, &[]),
            }))
            .is_err()
    );
    app.poll_qr(&ctx);
    assert!(app.session.is_none());
    assert!(!app.qr_open);
}

#[test]
fn refresh_merges_new_tracks_and_updated_metadata_without_dropping_cached_tail() {
    let mut library = Library::from_cached(page(4, &[1, 2, 3, 4]).items);
    let mut fresh = page(6, &[9, 1]);
    fresh.exhausted = Some(false);
    fresh.items[1].title = "Updated title".into();
    library.refresh(fresh);
    assert_eq!(
        library
            .tracks
            .iter()
            .map(|track| track.id)
            .collect::<Vec<_>>(),
        [9, 1, 2, 3, 4]
    );
    assert_eq!(library.tracks[1].title, "Updated title");
    assert_eq!(library.offset, 2);
    assert_eq!(library.fresh_prefix, 2);
    let mut next = page(6, &[2, 8]);
    next.exhausted = Some(false);
    library.append(next);
    assert_eq!(
        library
            .tracks
            .iter()
            .map(|track| track.id)
            .collect::<Vec<_>>(),
        [9, 1, 2, 8, 3, 4]
    );
    assert_eq!(library.offset, 4);
    let mut refreshed = page(7, &[10, 9]);
    refreshed.exhausted = Some(false);
    library.refresh(refreshed);
    assert_eq!(
        library
            .tracks
            .iter()
            .map(|track| track.id)
            .collect::<Vec<_>>(),
        [10, 9, 1, 2, 8, 3, 4]
    );
    assert_eq!(library.offset, 2);
}

#[test]
fn queued_library_snapshots_survive_reset_and_keep_their_account() {
    let ctx = egui::Context::default();
    let mut app = account_ui_app(&ctx, Language::English);
    let (sender, receiver) = mpsc::sync_channel(1);
    app.library_save_pending = Some(receiver);
    app.library_save_current = Some((42, Arc::new(page(1, &[1]).items)));
    app.library_save_queue
        .insert(42, Arc::new(page(3, &[1, 2, 3]).items));
    app.library_save_queue
        .insert(43, Arc::new(page(2, &[7, 8]).items));
    app.reset();
    assert_eq!(app.library_save_queue[&42].len(), 3);
    assert_eq!(app.library_save_queue[&43].len(), 2);
    assert_eq!(app.restored_library(42, Vec::new()).tracks.len(), 3);
    assert_eq!(app.restored_library(43, Vec::new()).tracks.len(), 2);
    sender.send(true).unwrap();
    app.poll_library_save(&ctx);
    assert!(app.session.is_none());
    assert!(app.library_save_pending.is_some());
    let (owner, snapshot) = app.library_save_current.as_ref().unwrap();
    assert!(matches!((*owner, snapshot.len()), (42, 3) | (43, 2)));
}

#[test]
fn clicking_track_title_or_number_starts_playback_without_text_selection() {
    for label in ["T", "1"] {
        let ctx = egui::Context::default();
        let mut app = account_ui_app(&ctx, Language::English);
        app.session = Some(Session {
            profile: Profile {
                id: 42,
                first_name: "Test".into(),
                last_name: "User".into(),
                avatar_url: None,
            },
            music: None,
            cache_warning: false,
        });
        app.library.tracks = page(1, &[1]).items;
        app.library.exhausted = true;
        let mut frame = 0;
        let mut render = |app: &mut MusicApp, events| {
            frame += 1;
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1040.0, 720.0),
                    )),
                    time: Some(f64::from(frame) * 0.1),
                    events,
                    ..Default::default()
                },
                |ui| app.render(ui),
            );
            output.textures_delta.clear();
            output
        };
        let mut output = render(&mut app, Vec::new());
        for _ in 0..3 {
            output = render(&mut app, Vec::new());
        }
        let position = account_ui_text_rect(&output, label).unwrap().center();
        render(&mut app, seek_pointer(position, true));
        render(&mut app, seek_pointer(position, false));
        assert_eq!(app.playing.as_ref().map(Track::key), Some((1, 1)));
        assert_eq!(app.selected, Some((1, 1)));
        assert!(app.playback_pending.is_some());
    }
}

#[test]
fn overlapping_pages_do_not_duplicate_tracks_or_skip_the_next_offset() {
    let mut library = Library::default();
    library.append(page(5, &[1, 2]));
    library.append(page(5, &[2, 3]));
    assert_eq!(library.offset, 4);
    assert_eq!(library.tracks.len(), 3);
    assert!(!library.exhausted);
    library.append(page(5, &[]));
    assert!(library.exhausted);
}

#[test]
fn long_detail_lists_only_build_visible_widgets_and_keep_the_last_row_reachable() {
    for columns in [1, 2] {
        let ctx = egui::Context::default();
        let mut app = account_ui_app(&ctx, Language::English);
        let mut tracks = page(1001, &(1..=1001).collect::<Vec<_>>()).items;
        for track in &mut tracks {
            track.title = format!("Visible track {}", track.id);
        }
        let expected_height = tracks.len().div_ceil(columns) as f32 * 58.0 - 4.0;
        let bottom_offset = expected_height - 720.0;
        let mut tick = 0;
        for offset in [0.0, 58.0 * 200.0, bottom_offset] {
            let mut content_height = 0.0;
            let mut output = egui::FullOutput::default();
            for _ in 0..3 {
                tick += 1;
                output = ctx.run_ui(
                    egui::RawInput {
                        screen_rect: Some(egui::Rect::from_min_size(
                            egui::Pos2::ZERO,
                            egui::vec2(1040.0, 720.0),
                        )),
                        time: Some(f64::from(tick) / 144.0),
                        ..Default::default()
                    },
                    |ui| {
                        let scroll = theme::scroll_area(
                            ui,
                            egui::ScrollArea::vertical()
                                .id_salt("clipped-list-test")
                                .vertical_scroll_offset(offset)
                                .auto_shrink([false, false]),
                            |ui| {
                                app.clipped_track_rows(
                                    ui,
                                    &tracks,
                                    columns,
                                    false,
                                    "test-rows",
                                    track_sort::Extra::default(),
                                    false,
                                );
                            },
                        );
                        content_height = scroll.content_size.y;
                    },
                );
                output.textures_delta.clear();
            }
            assert!((content_height - expected_height).abs() < 1.0);
            let widgets = ctx.viewport(|viewport| {
                viewport
                    .prev_pass
                    .widgets
                    .layers()
                    .map(|(_, widgets)| widgets.len())
                    .sum::<usize>()
            });
            assert!(widgets < 500, "Off-screen rows created widgets: {widgets}");
            let labels: Vec<_> = account_ui_shapes(&output)
                .into_iter()
                .filter_map(|shape| match shape {
                    egui::Shape::Text(text) if text.galley.text().starts_with("Visible track ") => {
                        Some(text.galley.text().to_owned())
                    }
                    _ => None,
                })
                .collect();
            assert!(
                !labels.is_empty(),
                "No visible rows: columns={columns}, offset={offset}"
            );
            if offset == 0.0 {
                assert!(labels.iter().any(|label| label == "Visible track 1"));
            } else if offset == bottom_offset {
                assert!(labels.iter().any(|label| label == "Visible track 1001"));
            } else {
                let expected = format!("Visible track {}", 200 * columns + 1);
                assert!(
                    labels.contains(&expected),
                    "Incorrect row after scrolling: {labels:?}"
                );
            }
        }
        assert!(app.workers.is_empty());
    }
}

#[test]
fn reset_discards_late_results() {
    let ctx = egui::Context::default();
    let mut app = MusicApp::new(&ctx, false, Language::Russian);
    let (sender, receiver) = mpsc::sync_channel(1);
    app.pending = Some(receiver);
    app.reset();
    assert!(
        sender
            .send(Ok(Reply::Audio(page(1, &[1]), false, None)))
            .is_err()
    );
    app.poll(&ctx);
    assert!(app.library.tracks.is_empty());
}

#[test]
fn clipped_track_row_ids_and_click_keys_survive_scrolling_with_a_header_in_both_layouts() {
    fn render(
        ctx: &egui::Context,
        app: &mut MusicApp,
        tracks: &[Track],
        columns: usize,
        offset: f32,
        events: Vec<egui::Event>,
        tick: &mut u32,
    ) -> (egui::FullOutput, Option<TrackAction>) {
        *tick += 1;
        let mut action = None;
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1040.0, 720.0),
                )),
                time: Some(f64::from(*tick) / 144.0),
                focused: true,
                events,
                ..Default::default()
            },
            |ui| {
                theme::scroll_area(
                    ui,
                    egui::ScrollArea::vertical()
                        .id_salt("stable-detail-rows")
                        .vertical_scroll_offset(offset)
                        .auto_shrink([false, false]),
                    |ui| {
                        ui.allocate_space(egui::vec2(ui.available_width(), 120.0));
                        action = app.clipped_track_rows(
                            ui,
                            tracks,
                            columns,
                            false,
                            "stable-track-rows",
                            track_sort::Extra::default(),
                            false,
                        );
                    },
                );
            },
        );
        output.textures_delta.clear();
        (output, action)
    }
    fn primary_row(
        ctx: &egui::Context,
        output: &egui::FullOutput,
        title: &str,
    ) -> (egui::Id, egui::Rect) {
        let title = account_ui_text_rect(output, title).expect("Visible target track");
        ctx.viewport(|viewport| {
            viewport
                .prev_pass
                .widgets
                .layers()
                .flat_map(|(_, widgets)| widgets.iter())
                .find(|widget| {
                    widget.sense.senses_click()
                        && (widget.rect.height() - 54.0).abs() < 0.5
                        && widget.rect.contains(title.center())
                })
                .map(|widget| (widget.id, widget.rect))
                .expect("Primary track row response")
        })
    }
    for columns in [1, 2] {
        let ctx = egui::Context::default();
        let mut app = account_ui_app(&ctx, Language::English);
        ctx.all_styles_mut(|style| style.animation_time = 0.0);
        let mut tracks = page(1001, &(1..=1001).collect::<Vec<_>>()).items;
        for track in &mut tracks {
            track.title = format!("Stable track {}", track.id);
        }
        let target = &tracks[203 * columns + columns - 1];
        let mut tick = 0;
        let first_offset = 120.0 + 58.0 * 200.0;
        let mut output = egui::FullOutput::default();
        for _ in 0..3 {
            output = render(
                &ctx,
                &mut app,
                &tracks,
                columns,
                first_offset,
                Vec::new(),
                &mut tick,
            )
            .0;
        }
        let first = primary_row(&ctx, &output, &target.title);
        let second_offset = first_offset + 58.0;
        for _ in 0..3 {
            output = render(
                &ctx,
                &mut app,
                &tracks,
                columns,
                second_offset,
                Vec::new(),
                &mut tick,
            )
            .0;
        }
        let second = primary_row(&ctx, &output, &target.title);
        assert_eq!(
            first.0, second.0,
            "Primary row ID moved at {columns} columns"
        );
        assert!(
            (first.1.width() - second.1.width()).abs() < 0.5,
            "Row width changed: {first:?} to {second:?}"
        );
        assert!((first.1.top() - second.1.top() - 58.0).abs() < 0.5);
        let point = account_ui_text_rect(&output, &target.title)
            .unwrap()
            .center();
        let (_, pressed) = render(
            &ctx,
            &mut app,
            &tracks,
            columns,
            second_offset,
            seek_pointer(point, true),
            &mut tick,
        );
        assert!(pressed.is_none());
        let (_, released) = render(
            &ctx,
            &mut app,
            &tracks,
            columns,
            second_offset,
            seek_pointer(point, false),
            &mut tick,
        );
        assert!(matches!(released, Some(TrackAction::Play(key)) if key == target.key()));
        assert!(app.playback_pending.is_none() && app.workers.is_empty());
    }
}
#[test]
fn the_shuffle_row_has_as_much_room_below_as_above_on_every_list() {
    let ctx = egui::Context::default();
    let mut app = search_test_app(&ctx);
    app.recent = page(4, &[1, 2, 3, 4]).items;
    let community = crate::app::owner_page_tests::creator(-71);
    app.details.insert(
        MusicPage::Owner(community.clone()).detail_key().unwrap(),
        Arc::new(DetailPage::Owner(crate::vk::api::OwnerPage {
            tracks: page(2, &[1, 2]).items,
            next_offset: None,
            ..crate::app::owner_page_tests::page(-71, 0, &[])
        })),
    );
    let size = egui::vec2(1040.0, 900.0);
    let mut frame = 0;
    let mut gaps = Vec::new();
    for page in [MusicPage::Recent, MusicPage::Owner(community)] {
        app.page = page;
        let mut output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
        for _ in 0..3 {
            output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
        }
        let shapes = account_ui_shapes(&output);
        let shuffle = shapes
            .iter()
            .filter_map(|shape| match shape {
                egui::Shape::Text(text) if text.galley.text() == "Shuffle" => {
                    Some(text.visual_bounding_rect())
                }
                _ => None,
            })
            .max_by(|a, b| a.top().total_cmp(&b.top()))
            .expect("Shuffle over the tracks");
        let line = shapes
            .iter()
            .filter_map(|shape| match shape {
                egui::Shape::LineSegment { points, .. }
                    if points[0].y == points[1].y
                        && points[0].y < shuffle.top()
                        && points[0].y > shuffle.top() - 60.0 =>
                {
                    Some(points[0].y)
                }
                _ => None,
            })
            .next()
            .expect("column header line");
        // The first track's cover.
        let cover_top = shapes
            .iter()
            .filter_map(|shape| match shape {
                egui::Shape::Rect(rect)
                    if rect.rect.size() == egui::vec2(40.0, 40.0)
                        && rect.rect.top() > shuffle.bottom() =>
                {
                    Some(rect.rect.top())
                }
                _ => None,
            })
            .min_by(f32::total_cmp)
            .expect("first track's cover");
        let above = shuffle.top() - line;
        let below = cover_top - shuffle.bottom();
        assert!(
            (above - below).abs() <= 1.0,
            "{above} above Shuffle, {below} below it"
        );
        gaps.push(above);
    }
    assert!((gaps[0] - gaps[1]).abs() < 0.5, "{gaps:?}");
}

/// A list whose page has a "Shuffle" button does not repeat it as a line over
/// its tracks.
#[test]
fn shuffle_is_offered_once_on_every_page_with_tracks() {
    let ctx = egui::Context::default();
    let mut app = search_test_app(&ctx);
    let tracks = page(4, &[1, 2, 3, 4]).items;
    app.library.tracks = tracks.clone();
    app.library.exhausted = true;
    app.local.enabled = true;
    app.local.dir = "/synthetic/music".into();
    app.local.tracks = tracks.clone().into();
    app.local.scan = crate::app::local_music_app::Scan::Done {
        unreadable: 0,
        capped: false,
    };
    let reference = AlbumRef {
        owner_id: -99,
        id: 7,
        title: "Road collection".into(),
        access_key: None,
        cover_url: None,
    };
    let data = crate::vk::api::AlbumPage {
        unfinished: false,
        next_track: None,
        kind: Default::default(),
        album: reference.clone(),
        artists: Vec::new(),
        year: None,
        description: None,
        creator: None,
        tracks: tracks.clone(),
        total_tracks: None,
        stats: Default::default(),
    };
    let community = crate::app::owner_page_tests::creator(-71);
    let pages = [
        (
            MusicPage::Album(reference.clone()),
            Some(DetailPage::Album(data.clone())),
        ),
        (
            MusicPage::Playlist(reference),
            Some(DetailPage::Playlist(data)),
        ),
        (
            MusicPage::Owner(community),
            Some(DetailPage::Owner(crate::vk::api::OwnerPage {
                tracks,
                next_offset: None,
                ..crate::app::owner_page_tests::page(-71, 0, &[])
            })),
        ),
        (MusicPage::LocalFiles, None),
        (MusicPage::Recent, None),
        (MusicPage::Library, None),
    ];
    app.recent = page(4, &[1, 2, 3, 4]).items;
    let mut frame = 0;
    for (index, (page, data)) in pages.into_iter().enumerate() {
        if let Some(data) = data {
            app.details
                .insert(page.detail_key().unwrap(), Arc::new(data));
        }
        app.page = page;
        let size = egui::vec2(1040.0, 1100.0);
        let mut output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
        for _ in 0..3 {
            output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
        }
        let shuffles = account_ui_shapes(&output)
            .into_iter()
            .filter(
                |shape| matches!(shape, egui::Shape::Text(text) if text.galley.text() == "Shuffle"),
            )
            .count();
        // My music has it as an icon beside the title.
        let named = usize::from(app.page != MusicPage::Library);
        assert_eq!(shuffles, named, "page {index}");
    }
}

/// The clock of the header stands over the middle of the times below it, with
/// any number of buttons before them.
#[test]
fn the_clock_is_centred_over_the_times_on_every_list() {
    use crate::ui::track_buttons::Button;
    let ctx = egui::Context::default();
    let mut app = search_test_app(&ctx);
    // Enough to scroll, with the bar over the rows as outside tests.
    theme::fade_bars_in_tests(true);
    let ids: Vec<i64> = (1..=40).collect();
    let mut tracks = page(ids.len(), &ids).items;
    for track in &mut tracks {
        track.duration = 134;
    }
    app.library.tracks = tracks.clone();
    app.library.exhausted = true;
    let reference = AlbumRef {
        owner_id: -99,
        id: 7,
        title: "Road playlist".into(),
        access_key: None,
        cover_url: None,
    };
    app.details.insert(
        MusicPage::Playlist(reference.clone()).detail_key().unwrap(),
        Arc::new(DetailPage::Playlist(crate::vk::api::AlbumPage {
            unfinished: false,
            next_track: None,
            kind: Default::default(),
            album: reference.clone(),
            artists: Vec::new(),
            year: None,
            description: None,
            creator: None,
            tracks,
            total_tracks: None,
            stats: Default::default(),
        })),
    );
    let mut frame = 0;
    let mut off = Vec::new();
    for page in [MusicPage::Library, MusicPage::Playlist(reference)] {
        app.page = page;
        for (dislike, width) in [(false, 1040.0), (true, 1040.0), (true, 1500.0)] {
            app.track_buttons_lists = app.track_buttons_lists.with(Button::Dislike, dislike);
            let size = egui::vec2(width, 900.0);
            let mut output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
            for _ in 0..3 {
                output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
            }
            let shapes = account_ui_shapes(&output);
            let time = shapes
                .iter()
                .find_map(|shape| match shape {
                    egui::Shape::Text(text) if text.galley.text() == "2:14" => {
                        Some(text.visual_bounding_rect())
                    }
                    _ => None,
                })
                .expect("a row's time");
            let clock = shapes
                .iter()
                .filter_map(|shape| match shape {
                    egui::Shape::Circle(circle)
                        if (circle.radius - 5.25).abs() < 0.01
                            && circle.center.y < time.top()
                            && (circle.center.x - time.center().x).abs() < 40.0 =>
                    {
                        Some(circle.center)
                    }
                    _ => None,
                })
                .next()
                .expect("the header's clock");
            off.push(clock.x - time.center().x);
        }
    }
    theme::fade_bars_in_tests(false);
    assert!(off.iter().all(|off| off.abs() < 1.5), "{off:?}");
}

#[test]
fn a_vk_mix_batch_vk_repeats_shows_no_error_and_asks_again_later() {
    let ctx = egui::Context::default();
    let mut app = search_test_app(&ctx);
    let playing = page(1, &[1]).items.remove(0);
    app.playing = Some(playing.clone());
    app.play_queue = Some(vec![playing]);
    app.queue_origin = Some("mix".into());
    app.mix_active = true;
    app.mix_has_more = true;
    for attempt in 0..2 {
        app.mix_request = Some(mix_reply(42, false, None, Err(ApiError::Pagination)));
        app.poll_mix(&ctx);
        assert!(
            app.mix_error.is_none(),
            "no error card for a repeated batch"
        );
        assert!(app.mix_active && app.mix_has_more);
        let (at, count) = app.mix_retry.unwrap();
        assert_eq!(count, attempt);
        assert!(at > Instant::now() + Duration::from_secs(9 << attempt));
        assert!(!app.mix_retry_due(&ctx));
    }
    app.mix_request = Some(mix_reply(
        42,
        false,
        None,
        Ok(MixPage {
            tracks: page(2, &[10]).items,
            has_more: true,
        }),
    ));
    app.poll_mix(&ctx);
    assert!(app.mix_retry.is_none());
    assert!(app.mix_retry_due(&ctx));
    assert_eq!(app.play_queue.as_ref().unwrap().len(), 2);
}

/// A like pressed right before quitting still reaches VK.
#[test]
fn the_application_exits_only_after_a_pressed_like_is_sent() {
    let ctx = egui::Context::default();
    let mut app = search_test_app(&ctx);
    let canceled = Arc::new(AtomicBool::new(false));
    let (sender, receiver) = mpsc::sync_channel(1);
    app.like_request = Some(LikeRequest {
        owner: 42,
        source: page(1, &[1]).items.remove(0),
        adding: true,
        hidden: None,
        restore_index: None,
        canceled: canceled.clone(),
        receiver,
    });
    let (seen, answer) = mpsc::channel();
    app.workers.push(
        thread::Builder::new()
            .name("vk-library-action".into())
            .spawn(move || {
                thread::sleep(Duration::from_millis(100));
                let _ = seen.send(canceled.load(Ordering::Acquire));
                let _ = sender.send(Err(ApiError::Network));
            })
            .unwrap(),
    );
    drop(app);
    assert!(!answer.recv().unwrap());
}

/// Signing out, or VK ending the session, keeps the place in the track and
/// the queue for the next sign-in, as closing the application does.
#[test]
fn a_session_that_ends_saves_the_place_in_the_track() {
    let ctx = egui::Context::default();
    let mut app = resume_test_app(&ctx);
    app.restore_playback_resume(42, Some(resume_test_saved(42.75)));
    assert!(app.playback_resume_snapshot().is_some());
    app.disconnect_session("test", ApiError::Expired);
    assert!(
        app.workers
            .iter()
            .any(|worker| worker.thread().name() == Some("vk-playback-resume"))
    );
}

/// A cache that cannot be put in order is not tried on every frame.
#[cfg(unix)]
#[test]
fn a_cache_that_cannot_start_is_not_tried_over_and_over() {
    use std::os::unix::fs::PermissionsExt;
    let (directory, ctx, mut app, _) = cache_schedule_app();
    let lock = directory.0.join("audio").join(".lock");
    std::fs::write(&lock, []).unwrap();
    std::fs::set_permissions(&lock, std::fs::Permissions::from_mode(0o644)).unwrap();
    let cache = AudioCache::test_at_lazy(directory.0.join("audio"), 4096).unwrap();
    app.audio_cache = Some(cache.clone());
    app.cache_jobs = 0;
    for _ in 0..3 {
        app.sweep_audio_cache(&ctx);
        finish_cache_schedule_job(&mut app, &ctx);
    }
    assert!(cache.needs_startup(), "the start must fail here");
    assert_eq!(app.cache_jobs, 1);
}

/// A theme's file is broken while it is being edited: the dark theme shows
/// meanwhile, and the choice with its accent is not lost.
#[test]
fn a_theme_whose_file_is_broken_for_a_while_stays_chosen() {
    let ctx = egui::Context::default();
    let mut app = search_test_app(&ctx);
    app.accent = egui::Color32::from_rgb(1, 2, 3);
    app.show_chosen_theme("synthetic-broken".into());
    assert_eq!(app.theme, theme::Theme::default());
    assert_eq!(app.accent, egui::Color32::from_rgb(1, 2, 3));
    assert_eq!(app.chosen_theme(), "synthetic-broken");
    app.choose_theme(&ctx, theme::Theme::default());
    assert_eq!(app.chosen_theme(), theme::Theme::default().code());
}

/// Undoing an unlike fills the heart of the row it was pressed on, too, and
/// so does VK's word that the track is already in My music.
#[test]
fn an_undone_unlike_fills_the_heart_of_the_track_it_came_from() {
    let ctx = egui::Context::default();
    let mut app = search_test_app(&ctx);
    app.library.refresh(like_test_page(3, &[1, 2, 3]));
    let mut source = page(1, &[900]).items.remove(0);
    source.owner_id = -7;
    source.library_liked = Some(true);
    source.library_source_key = Some((42, 2));
    app.recent = vec![source.clone()];
    app.like_request = Some(like_reply(
        42,
        source.clone(),
        Ok(LibraryChange::Removed(vec![(42, 2)])),
    ));
    app.poll_like(&ctx);
    assert!(!app.track_is_liked(&app.recent[0]));
    let undo = app.library_undo.take().unwrap();
    let mut request = like_reply(42, undo.row, Ok(LibraryChange::Added((42, 2))));
    request.restore_index = undo.index;
    app.like_request = Some(request);
    app.poll_like(&ctx);
    assert!(app.track_is_liked(&app.recent[0]));

    app.removed_from_library.insert(source.key());
    app.apply_library_change(&ctx, &source, LibraryChange::AlreadyAdded);
    assert!(app.track_is_liked(&app.recent[0]));
}

/// The network drops while a list is open: its rows are asked about again.
#[test]
fn track_details_that_failed_to_load_are_asked_for_again() {
    let ctx = egui::Context::default();
    let mut app = search_test_app(&ctx);
    app.demo = false;
    app.session.as_mut().unwrap().music = Some(crate::vk::api::ApiClient::synthetic());
    app.hydrate_metadata(&ctx, vec![(1, 1)], true);
    assert!(app.metadata_attempted.contains(&(1, 1)));
    let (sender, receiver) = mpsc::sync_channel(1);
    sender.send(Err(ApiError::Network)).unwrap();
    app.metadata_request.as_mut().unwrap().receiver = receiver;
    app.poll_metadata(&ctx);
    assert!(app.metadata_request.is_none());
    assert!(!app.metadata_attempted.contains(&(1, 1)));
    // Not at once, though: offline, every frame would ask.
    app.hydrate_metadata(&ctx, vec![(1, 1)], true);
    assert!(app.metadata_request.is_none());
}
