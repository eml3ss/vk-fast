use super::*;
use crate::app::tests::{account_ui_app, account_ui_frame, account_ui_text_rect, page};

/// Synthetic local tracks: paths that exist nowhere, keyed as the scan
/// keys them.
fn local_tracks() -> Vec<Track> {
    page(2, &[1, 2])
        .items
        .into_iter()
        .enumerate()
        .map(|(index, mut track)| {
            let path = format!("/synthetic/music/song-{index}.mp3");
            (track.owner_id, track.id) = crate::audio::local_music::key_of(&path);
            track.url = Some(format!("local-file:{path}"));
            track.title = format!("Local song {index}");
            track.duration = 180;
            track
        })
        .collect()
}

fn texts(output: &egui::FullOutput) -> Vec<String> {
    output
        .shapes
        .iter()
        .filter_map(|shape| match &shape.shape {
            egui::Shape::Text(text) => Some(text.galley.text().to_owned()),
            _ => None,
        })
        .collect()
}

#[test]
fn the_local_files_page_is_a_playlist_whose_tracks_play_without_vk() {
    let ctx = egui::Context::default();
    let mut app = account_ui_app(&ctx, Language::English);
    assert!(app.session.is_none());
    let tracks = local_tracks();
    app.local.enabled = true;
    app.local.dir = "/synthetic/music".into();
    app.local.tracks = tracks.clone().into();
    app.local.albums = Arc::new(
        tracks
            .iter()
            .map(|track| (track.key(), "Synthetic album".to_owned()))
            .collect(),
    );
    app.local.scan = Scan::Done {
        unreadable: 1,
        capped: false,
    };
    app.page = MusicPage::LocalFiles;
    let mut frame = 0;
    let size = egui::vec2(1200.0, 800.0);
    account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
    let output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
    let shown = texts(&output);
    for text in [
        "PLAYLIST",
        "Tracks",
        "Local song 0",
        "Local song 1",
        "Listen",
    ] {
        assert!(shown.iter().any(|shown| shown == text), "Missing {text}");
    }
    // "Tracks" carries the list's count and length like "My music": smaller, muted,
    // right after it and centred on its letters.
    let heading = output
        .shapes
        .iter()
        .find_map(|shape| match &shape.shape {
            egui::Shape::Text(text) if text.galley.text() == "Tracks" => {
                Some(text.visual_bounding_rect())
            }
            _ => None,
        })
        .unwrap();
    let count = output
        .shapes
        .iter()
        .find_map(|shape| match &shape.shape {
            egui::Shape::Text(text)
                if text.galley.text().starts_with("2 · ")
                    && text.galley.job.sections[0].format.color == theme::muted() =>
            {
                Some(text)
            }
            _ => None,
        })
        .expect("No track count");
    let rect = count.visual_bounding_rect();
    assert!(count.galley.job.sections[0].format.font_id.size < 20.0);
    assert!(rect.left() > heading.right() && rect.left() - heading.right() < 12.0);
    assert!((rect.center().y - heading.center().y).abs() < 3.0);
    assert!(account_ui_text_rect(&output, "1 file could not be read").is_some());
    // The album column shows the file's tag.
    assert!(shown.iter().any(|shown| shown == "Synthetic album"));
    // Without VK the sidebar still leads to the page.
    assert!(account_ui_text_rect(&output, "Local tracks").is_some());
    assert_eq!(app.view_tracks().len(), 2);

    let key = tracks[1].key();
    app.play_from_view(&ctx, key);
    assert_eq!(app.queue_origin.as_deref(), Some("local"));
    assert_eq!(app.playing.as_ref().map(Track::key), Some(key));
    assert!(app.playback_pending.is_some(), "The file was not asked for");
    // The media keys and the tray control it without VK, too.
    app.handle_system_media_command(&ctx, crate::platform::system_media::Command::Pause);
    assert!(app.playback_pending.is_none());
    assert!(app.playback_ready(), "the player's buttons are off");
}

#[test]
fn a_local_tracks_menu_offers_only_what_needs_no_vk_and_the_heart() {
    let ctx = egui::Context::default();
    theme::install(&ctx);
    let track = local_tracks().remove(0);
    let mut output = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(400.0, 600.0),
            )),
            ..Default::default()
        },
        |ui| {
            track_menu::show(
                ui,
                track_menu::View {
                    language: Language::English,
                    track: &track,
                    liked: false,
                    like_enabled: true,
                    playlists: &[],
                    playlists_loading: false,
                    playlist_busy: false,
                    connected: false,
                    disliked: false,
                    dislike_pending: false,
                    removable_from: None,
                    downloading: false,
                },
            );
        },
    );
    output.textures_delta.clear();
    let shown = texts(&output);
    for text in [
        "Play next",
        "Add to queue",
        "Add to My music",
        "Show in folder",
        "Copy details",
    ] {
        assert!(shown.iter().any(|shown| shown == text), "Missing {text}");
    }
    for text in [
        "Add to playlist",
        "Dislike",
        "Go to track mix",
        "Go to album",
        "Download",
        "Copy link",
    ] {
        assert!(!shown.iter().any(|shown| shown == text), "VK item {text}");
    }
}

#[test]
fn turning_local_music_off_empties_the_list_and_never_scans_in_tests() {
    let ctx = egui::Context::default();
    let mut app = account_ui_app(&ctx, Language::English);
    app.local.enabled = true;
    app.local.tracks = local_tracks().into();
    app.poll_local_music(&ctx);
    assert!(app.local.library.is_none(), "Tests scan no folder");
    app.set_local_music(false, String::new());
    assert!(!app.local.enabled && app.local.tracks.is_empty());
    assert!(!app.local.save_failed);
}

fn collection(id: i64) -> crate::ui::playlist_ui::PlaylistItem {
    crate::ui::playlist_ui::PlaylistItem {
        reference: AlbumRef {
            id,
            owner_id: 42,
            title: format!("Playlist {id}"),
            access_key: None,
            cover_url: None,
        },
        kind: crate::vk::api::CollectionKind::Playlist,
        release: Default::default(),
        subtitle: String::new(),
        can_edit: true,
        pinned: false,
    }
}

fn sidebar_keys(app: &mut MusicApp) -> Vec<(i64, i64)> {
    app.refresh_local_sidebar();
    app.local
        .sidebar
        .as_ref()
        .unwrap()
        .1
        .iter()
        .map(|item| (item.reference.owner_id, item.reference.id))
        .collect()
}

#[test]
fn the_local_files_row_keeps_its_place_among_collections_and_is_pinned_and_moved_like_them() {
    let ctx = egui::Context::default();
    let mut app = crate::app::tests::search_test_app(&ctx);
    app.demo = false;
    app.local.enabled = true;
    app.local.tracks = local_tracks().into();
    app.local.scan = Scan::Done {
        unreadable: 0,
        capped: false,
    };
    app.playlist_items = vec![collection(1), collection(2)];
    app.sync_playlist_pins();
    let local = crate::ui::playlist_ui::LOCAL_FILES;
    // Not moved yet: first among the unpinned, as a new playlist, not pinned.
    assert_eq!(sidebar_keys(&mut app), [local, (42, 1), (42, 2)]);
    // VK's list loads again (each start): the row keeps its place.
    app.remember_playlist_order();
    app.sync_playlist_pins();
    assert_eq!(sidebar_keys(&mut app), [local, (42, 1), (42, 2)]);
    let row = app.local.sidebar.as_ref().unwrap().1[0].clone();
    // Its subtitle names the account's VK page, as its own playlists do.
    let name = app.session.as_ref().unwrap().profile.display_name();
    assert!(!name.is_empty());
    assert!(!row.pinned && row.subtitle == name);
    let reference = row.reference.clone();
    app.playlist_sidebar_action(&ctx, playlist_ui::Action::TogglePin(reference.clone()));
    assert_eq!(sidebar_keys(&mut app), [local, (42, 1), (42, 2)]);
    assert!(app.local.sidebar.as_ref().unwrap().1[0].pinned);
    app.playlist_sidebar_action(&ctx, playlist_ui::Action::TogglePin(reference.clone()));
    assert_eq!(sidebar_keys(&mut app), [local, (42, 1), (42, 2)]);
    app.playlist_sidebar_action(
        &ctx,
        playlist_ui::Action::Reorder {
            playlist: reference.clone(),
            before: Some(collection(2).reference),
        },
    );
    assert_eq!(sidebar_keys(&mut app), [(42, 1), local, (42, 2)]);
    // Moved, it stays there when VK's list loads again, a new playlist and all.
    app.playlist_items = vec![collection(1), collection(2), collection(3)];
    app.remember_playlist_order();
    app.sync_playlist_pins();
    assert_eq!(sidebar_keys(&mut app), [(42, 3), (42, 1), local, (42, 2)]);
    app.playlist_sidebar_action(&ctx, playlist_ui::Action::Open(reference.clone()));
    assert!(app.page == MusicPage::LocalFiles);
    app.playlist_sidebar_action(&ctx, playlist_ui::Action::Shuffle(reference));
    assert_eq!(app.queue_origin.as_deref(), Some("local"));
    // Off: the collections alone.
    app.set_local_music(false, String::new());
    app.refresh_local_sidebar();
    assert!(app.local.sidebar.is_none());
}

/// The first frame drew the row alone at the top; the saved list came a frame
/// later and moved it under the pinned playlists.
#[test]
fn the_local_files_row_is_in_its_place_from_the_first_frame_of_a_start() {
    let ctx = egui::Context::default();
    let mut app = crate::app::tests::search_test_app(&ctx);
    app.demo = false;
    app.local.enabled = true;
    app.playlist_items = vec![collection(1), collection(2)];
    app.sync_playlist_pins();
    let pin = playlist_ui::Action::TogglePin(collection(2).reference);
    app.playlist_sidebar_action(&ctx, pin);
    let local = crate::ui::playlist_ui::LOCAL_FILES;
    let place = [(42, 2), local, (42, 1)];
    assert_eq!(sidebar_keys(&mut app), place);

    // The next start: no list yet, the sign-in is still being restored.
    app.playlist_items.clear();
    app.sync_playlist_pins();
    let session = app.session.take().unwrap();
    app.restoring = true;
    let shown = |app: &mut MusicApp| {
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| app.sidebar(ui));
        output.textures_delta.clear();
        let shown = texts(&output);
        shown
            .iter()
            .any(|text| text == "Локальные треки" || text == "Local tracks")
    };
    assert!(!shown(&mut app), "its place is not known yet");
    let saved = |id| crate::storage::screen_cache::SidebarItem {
        owner_id: 42,
        id,
        title: format!("Playlist {id}"),
        ..Default::default()
    };
    let library = crate::storage::screen_cache::Library {
        shortcuts: Vec::new(),
        playlists: vec![saved(1), saved(2)],
        artists: Vec::new(),
    };
    let (sender, receiver) = mpsc::sync_channel(1);
    app.pending = Some(receiver);
    let reply = Reply::Connected(
        Box::new(session),
        Some(UiError::Music(ApiError::Network)),
        false,
        Vec::new(),
        Vec::new(),
        None,
        Some(Box::new((None, Some(library), None, None, None))),
    );
    assert!(sender.send(Ok(reply)).is_ok());
    app.poll(&ctx);
    assert_eq!(sidebar_keys(&mut app), place);

    // Not signed in at all, the row stands on its own.
    app.session = None;
    assert!(shown(&mut app));
}

#[test]
fn a_local_track_goes_into_the_queue_next_or_at_the_end() {
    let ctx = egui::Context::default();
    let mut app = account_ui_app(&ctx, Language::English);
    app.demo = false;
    let tracks = local_tracks();
    app.local.enabled = true;
    app.local.tracks = tracks.clone().into();
    app.add_to_queue(&ctx, tracks[0].clone(), false);
    app.add_to_queue(&ctx, tracks[1].clone(), true);
    let notice = app.track_menu_notice.as_ref().map(|(text, _)| text.clone());
    assert_eq!(notice.as_deref(), Some("Added to the end of the queue"));
    assert!(app.queued_tracks.contains_key(&tracks[0].key()));
    assert!(app.queued_tracks.contains_key(&tracks[1].key()));
}

#[test]
fn a_liked_local_track_keeps_the_place_in_my_music_it_was_liked_at_until_unliked() {
    let ctx = egui::Context::default();
    let mut app = crate::app::tests::search_test_app(&ctx);
    app.demo = false;
    let vk = page(2, &[7, 8]).items;
    app.library.tracks = vk.clone();
    app.library.total = Some(2);
    let tracks = local_tracks();
    app.local.enabled = true;
    app.local.tracks = tracks.clone().into();
    app.page = MusicPage::Library;
    app.refresh_library_view();
    assert_eq!(app.view_tracks().len(), 2);
    assert!(!app.track_is_liked(&tracks[1]));
    app.toggle_like(&ctx, tracks[1].clone());
    app.toggle_like(&ctx, tracks[0].clone());
    assert!(app.track_is_liked(&tracks[1]));
    let keys: Vec<_> = app.view_tracks().iter().map(Track::key).collect();
    // Newest first, then VK's.
    assert_eq!(
        keys,
        [tracks[0].key(), tracks[1].key(), vk[0].key(), vk[1].key()]
    );
    assert_eq!(app.local_liked_shown(), 2);
    // A track of VK's liked later comes above them, as in VK: they keep
    // the place My music began at when they were liked.
    let newer = page(1, &[9]).items.remove(0);
    app.library.tracks.insert(0, newer.clone());
    app.track_view_cache.invalidate();
    app.refresh_library_view();
    let keys: Vec<_> = app.view_tracks().iter().map(Track::key).collect();
    assert_eq!(
        keys,
        [
            newer.key(),
            tracks[0].key(),
            tracks[1].key(),
            vk[0].key(),
            vk[1].key()
        ]
    );
    // Its track gone from My music, a like goes by VK's dates.
    for (track, added) in app.library.tracks.iter_mut().zip([300, 200, 100]) {
        track.added = Some(added);
    }
    app.local.likes[1].above = Some((5, 5));
    app.local.likes[1].at = 150;
    app.track_view_cache.invalidate();
    app.refresh_library_view();
    let keys: Vec<_> = app.view_tracks().iter().map(Track::key).collect();
    assert_eq!(
        keys,
        [
            newer.key(),
            tracks[0].key(),
            vk[0].key(),
            tracks[1].key(),
            vk[1].key()
        ]
    );
    app.library.tracks.remove(0);
    for track in &mut app.library.tracks {
        track.added = None;
    }
    app.local.likes[1].above = Some(vk[0].key());
    app.track_view_cache.invalidate();
    app.refresh_library_view();
    // Played from My music, the queue has them too.
    app.play_from_view(&ctx, tracks[1].key());
    assert_eq!(app.play_queue.as_ref().map(Vec::len), Some(4));
    assert_eq!(app.queue_origin.as_deref(), Some("library"));
    app.toggle_like(&ctx, tracks[0].clone());
    // Its row leaves at once; only its hearts elsewhere still break.
    assert!(app.heart_break.is_some() && !app.track_is_liked(&tracks[0]));
    app.refresh_library_view();
    let keys: Vec<_> = app.view_tracks().iter().map(Track::key).collect();
    assert_eq!(keys, [tracks[1].key(), vk[0].key(), vk[1].key()]);
    let liked: Vec<_> = app.local.likes.iter().map(|like| like.key).collect();
    assert_eq!(liked, [tracks[1].key()]);
    // Without local music, My music is VK's alone again.
    app.set_local_music(false, String::new());
    app.refresh_library_view();
    assert_eq!(app.view_tracks().len(), 2);
}

#[test]
fn the_tracks_count_stands_on_the_headings_baseline() {
    // Centred on the ink, the descender of "р" sat it too low; centred on
    // the letters, it floated above their bottom.
    let ctx = egui::Context::default();
    let mut app = account_ui_app(&ctx, Language::Russian);
    app.local.enabled = true;
    app.local.tracks = local_tracks().into();
    app.local.scan = Scan::Done {
        unreadable: 0,
        capped: false,
    };
    app.page = MusicPage::LocalFiles;
    let mut frame = 0;
    let size = egui::vec2(1200.0, 800.0);
    account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
    let output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
    let text = |wanted: &str| {
        output
            .shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                egui::Shape::Text(text)
                    if text.galley.text() == wanted
                        || (wanted.ends_with(" · ") && text.galley.text().starts_with(wanted)) =>
                {
                    Some(text.clone())
                }
                _ => None,
            })
            .unwrap()
    };
    let heading = text("Треки");
    let row = &heading.galley.rows[0];
    let capital = &row.row.glyphs[0];
    let baseline = heading.pos.y + row.pos.y + capital.pos.y;
    let count = text("2 · ");
    let digits = &count.galley.rows[0];
    let count_baseline = count.pos.y + digits.pos.y + digits.row.glyphs[0].pos.y;
    assert!(
        (count_baseline - baseline).abs() < 0.01,
        "count={count_baseline}, heading={baseline}"
    );
    assert!((count.visual_bounding_rect().bottom() - baseline).abs() < 1.0);
}

#[test]
fn the_local_files_own_cover_opens_large_like_any_other() {
    let opens = |cover: &str| {
        let ctx = egui::Context::default();
        let mut app = account_ui_app(&ctx, Language::English);
        app.local.enabled = true;
        app.local.tracks = local_tracks().into();
        app.local.scan = Scan::Done {
            unreadable: 0,
            capped: false,
        };
        app.local.cover = cover.to_owned();
        app.page = MusicPage::LocalFiles;
        let mut frame = 0;
        let size = egui::vec2(1200.0, 800.0);
        account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
        account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
        // The cover's click target, the one that opens it large.
        let url = crate::audio::local_music::playlist_cover_url(cover).expect("A valid cover name");
        let id = egui::Id::new(("release-cover-viewer", url.as_str())).with("open");
        ctx.read_response(id).is_some()
    };
    assert!(opens("cover0123456789abcdef.jpg"));
}

#[test]
fn the_local_files_edit_window_changes_only_the_cover() {
    let ctx = egui::Context::default();
    let mut app = account_ui_app(&ctx, Language::English);
    app.local.enabled = true;
    app.open_local_cover_editor();
    let mut frame = 0;
    let size = egui::vec2(1200.0, 800.0);
    account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
    let output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
    let shown = texts(&output);
    assert!(shown.iter().any(|text| text == "Change cover"));
    assert!(shown.iter().any(|text| text == "Save"));
    for text in ["Name", "Description", "Private playlist"] {
        assert!(!shown.iter().any(|shown| shown == text), "{text}");
    }
    // Saved with nothing chosen, it simply closes.
    app.save_local_cover(&ctx);
    assert!(app.local.editor.is_none());
}

#[test]
fn liked_local_tracks_are_moved_in_my_music_without_vk_and_show_their_like_date() {
    let ctx = egui::Context::default();
    let mut app = crate::app::tests::search_test_app(&ctx);
    app.demo = false;
    let vk = page(2, &[7, 8]).items;
    app.library.tracks = vk.clone();
    let tracks = local_tracks();
    app.local.enabled = true;
    app.local.tracks = tracks.clone().into();
    app.page = MusicPage::Library;
    app.toggle_like(&ctx, tracks[1].clone());
    app.toggle_like(&ctx, tracks[0].clone());
    let (t0, t1, v7, v8) = (tracks[0].key(), tracks[1].key(), vk[0].key(), vk[1].key());
    let keys = |app: &MusicApp| -> Vec<_> { app.view_tracks().iter().map(Track::key).collect() };
    assert_eq!(keys(&app), [t0, t1, v7, v8]);
    // The date column shows when each was saved.
    assert!(
        app.view_tracks()[0]
            .added
            .is_some_and(|added| added > 1_600_000_000)
    );
    // To the very end, then between VK's two.
    app.place_local_likes(&[t1, v7, v8, t0]);
    assert_eq!(keys(&app), [t1, v7, v8, t0]);
    app.place_local_likes(&[v7, t1, v8, t0]);
    assert_eq!(keys(&app), [v7, t1, v8, t0]);
    // A track of VK's liked later still comes on top, and the files keep
    // their places among the others.
    let newer = page(1, &[9]).items.remove(0);
    app.library.tracks.insert(0, newer.clone());
    app.track_view_cache.invalidate();
    app.refresh_library_view();
    assert_eq!(keys(&app), [newer.key(), v7, t1, v8, t0]);
    // Two at one place keep the order they were dropped in.
    app.place_local_likes(&[newer.key(), v7, t0, t1, v8]);
    assert_eq!(keys(&app), [newer.key(), v7, t0, t1, v8]);
    let places: Vec<_> = app.local.likes.iter().map(|like| like.above).collect();
    assert_eq!(places, [Some(v8), Some(v8)]);
}

#[test]
fn local_files_are_reordered_on_their_page_and_keep_that_order_on_rescan() {
    let ctx = egui::Context::default();
    let mut app = crate::app::tests::search_test_app(&ctx);
    app.demo = false;
    let tracks = local_tracks();
    let keys: Vec<_> = tracks.iter().map(Track::key).collect();
    app.local.enabled = true;
    app.local.tracks = tracks.clone().into();
    app.page = MusicPage::LocalFiles;
    assert!(app.local_reorderable());
    app.reorder_view(&ctx, crate::app::row_drag::Move { from: 0, to: 1 });
    let shown = |app: &MusicApp| -> Vec<_> { app.view_tracks().iter().map(Track::key).collect() };
    assert_eq!(shown(&app), [keys[1], keys[0]]);
    assert_eq!(app.local.order, [keys[1], keys[0]]);
    // A rescan keeps it, with a file new since then after the others.
    let mut new = tracks[0].clone();
    new.id = -99;
    let scanned: Arc<[Track]> = vec![new.clone(), tracks[0].clone(), tracks[1].clone()].into();
    let order = super::local_music_app::ordered(scanned, &app.local.order);
    let order: Vec<_> = order.iter().map(Track::key).collect();
    assert_eq!(order, [keys[1], keys[0], new.key()]);
    // A sorted list keeps its rows in place.
    app.set_sort(track_sort::Column::Title);
    assert!(!app.local_reorderable());
}

#[test]
fn a_local_file_playing_at_exit_reopens_paused_at_its_place_once_scanned() {
    let ctx = egui::Context::default();
    let tracks = local_tracks();
    let mut app = crate::app::tests::resume_test_app(&ctx);
    app.local.enabled = true;
    app.local.tracks = tracks.clone().into();
    app.play_queue = Some(tracks.clone());
    app.queue_origin = Some("local".into());
    app.playing = Some(tracks[1].clone());
    app.resume_position = Some(61.5);
    let (owner, saved) = app.playback_resume_snapshot().unwrap();
    // A fresh start: the folder is not scanned yet.
    let mut restarted = crate::app::tests::resume_test_app(&ctx);
    restarted.local.enabled = true;
    restarted.restore_playback_resume(owner, Some(saved));
    assert!(restarted.playing.is_none() && restarted.local.resume.is_some());
    restarted.local.tracks = tracks.clone().into();
    restarted.local.scan = Scan::Done {
        unreadable: 0,
        capped: false,
    };
    restarted.resume_local_file();
    let playing = restarted.playing.clone().unwrap();
    assert_eq!(playing.key(), tracks[1].key());
    assert_eq!(playing.url, tracks[1].url, "plays from its file");
    assert_eq!(restarted.queue_origin.as_deref(), Some("local"));
    assert_eq!(restarted.play_queue.as_ref().unwrap().len(), 2);
    let shown = restarted.playback_snapshot();
    assert_eq!(shown.state, PlaybackState::Paused);
    assert_eq!(shown.position, 61.5);
    assert!(restarted.local.resume.is_none() && restarted.workers.is_empty());
}

#[test]
fn liked_local_track_keeps_heart_and_duration_aligned_with_vk_tracks() {
    let duration_lefts = |list_buttons: crate::ui::track_buttons::Set| {
        let ctx = egui::Context::default();
        let mut app = crate::app::tests::search_test_app(&ctx);
        app.demo = false;
        app.page = MusicPage::Library;
        app.track_buttons_lists = list_buttons;
        let mut vk = page(1, &[7]).items.remove(0);
        vk.duration = 128; // 2:08
        vk.added = Some(1_765_200_000);
        let mut local = local_tracks().remove(0);
        local.duration = 74; // 1:14
        local.added = Some(1_765_200_000);
        let extra = track_sort::Extra {
            album: true,
            date: true,
            header: true,
        };
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1000.0, 200.0),
                )),
                focused: true,
                ..Default::default()
            },
            |ui| {
                ui.vertical(|ui| {
                    app.track_row(ui, &local, 0, false, extra);
                    app.track_row(ui, &vk, 1, false, extra);
                });
            },
        );
        output.textures_delta.clear();
        let text_x = |label: &str| {
            output
                .shapes
                .iter()
                .find_map(|shape| match &shape.shape {
                    egui::Shape::Text(text) if text.galley.text() == label => Some(text.pos.x),
                    _ => None,
                })
                .unwrap_or_else(|| panic!("missing duration {label}"))
        };
        (text_x("1:14"), text_x("2:08"))
    };

    // Four buttons enabled: Download, Mix, Dislike slots stay reserved for the local track.
    let (local_left, vk_left) = duration_lefts(crate::ui::track_buttons::Set::from_bits(0b1111));
    assert!(
        (local_left - vk_left).abs() < 0.01,
        "all buttons: local={local_left}, vk={vk_left}"
    );

    // Heart disabled, only VK buttons enabled: local duration still aligns with VK rows.
    let (local_left, vk_left) = duration_lefts(crate::ui::track_buttons::Set::from_bits(0b1110));
    assert!(
        (local_left - vk_left).abs() < 0.01,
        "vk-only buttons: local={local_left}, vk={vk_left}"
    );
}

#[test]
fn the_sorted_local_files_follow_every_scan_and_play_the_row_clicked() {
    use crate::app::track_sort::{Column, Sort};
    const COUNT: i64 = 23;
    // The folder as scan `round` finds it: the same files with other tags.
    let scan = |round: i64| -> Arc<[Track]> {
        page(COUNT as usize, &(1..=COUNT).collect::<Vec<_>>())
            .items
            .into_iter()
            .map(|mut track| {
                let path = format!("/synthetic/music/{}.mp3", track.id);
                let id = track.id + round;
                (track.owner_id, track.id) = crate::audio::local_music::key_of(&path);
                track.url = Some(format!("local-file:{path}"));
                track.title = format!("File {:02}", id * 7 % COUNT);
                track.duration = (60 + id * 11 % COUNT) as u32;
                track.added = Some(1_700_000_000 + (id * 5 % COUNT) * 86_400);
                track
            })
            .collect()
    };
    let ctx = egui::Context::default();
    let mut app = account_ui_app(&ctx, Language::English);
    app.local.enabled = true;
    app.local.dir = "/synthetic/music".into();
    app.local.scan = Scan::Done {
        unreadable: 0,
        capped: false,
    };
    app.local.tracks = scan(0);
    app.page = MusicPage::LocalFiles;
    app.double_click_to_play = false;
    let mut tick = 0;
    let mut frame = |app: &mut MusicApp, events| {
        tick += 1;
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1100.0, 900.0),
                )),
                time: Some(f64::from(tick) * 0.1),
                events,
                ..Default::default()
            },
            |ui| app.local_files_content(ui),
        );
        output.textures_delta.clear();
        let mut rows: Vec<_> = output
            .shapes
            .iter()
            .filter_map(|shape| match &shape.shape {
                egui::Shape::Text(text) if text.galley.text().starts_with("File ") => {
                    Some((text.galley.text().to_owned(), text.visual_bounding_rect()))
                }
                _ => None,
            })
            .collect();
        rows.sort_by(|a, b| a.1.top().total_cmp(&b.1.top()));
        rows
    };
    let sorted_anew = |app: &MusicApp| -> Vec<Track> {
        let tracks = &app.local.tracks;
        track_sort::order(tracks, 0..tracks.len(), app.current_sort())
            .into_iter()
            .map(|index| tracks[index].clone())
            .collect()
    };
    let check = |app: &MusicApp, rows: &[(String, egui::Rect)], when: &str| {
        let expected: Vec<_> = sorted_anew(app)
            .into_iter()
            .map(|track| track.title)
            .collect();
        let titles: Vec<_> = rows.iter().map(|row| row.0.clone()).collect();
        assert!(
            titles.len() > 3 && expected.starts_with(&titles),
            "{when}: {titles:?} of {expected:?}"
        );
    };
    frame(&mut app, Vec::new());
    for column in [Column::Title, Column::Added, Column::Duration] {
        for descending in [false, true] {
            app.track_sorts
                .insert("local".into(), Sort { column, descending });
            // The rows slide to their places first.
            for _ in 0..5 {
                frame(&mut app, Vec::new());
            }
            let rows = frame(&mut app, Vec::new());
            check(&app, &rows, "sorted");
            let kept = app.page_order.as_ref().unwrap().rows().indices;
            frame(&mut app, Vec::new());
            assert!(
                Arc::ptr_eq(&kept, &app.page_order.as_ref().unwrap().rows().indices),
                "a frame without a change sorted the files again"
            );
            // Scans of as many files, one after another: the old list goes
            // before the new one comes, and only its tags differ.
            for round in 1..8 {
                app.local.tracks = Arc::default();
                app.local.tracks = scan(round);
                let rows = frame(&mut app, Vec::new());
                check(&app, &rows, "after a scan");
            }
            // The heart leaves the list and its order alone.
            let liked = app.local.tracks[3].clone();
            app.toggle_local_like(&ctx, &liked);
            let rows = frame(&mut app, Vec::new());
            check(&app, &rows, "after a like");
        }
    }
    // A row of the folder's own order dragged, then the same sort again.
    let sort = app.track_sorts.remove("local").unwrap();
    frame(&mut app, Vec::new());
    assert!(app.page_order.is_none());
    app.reorder_local_files(&ctx, row_drag::Move { from: 0, to: 9 });
    app.track_sorts.insert("local".into(), sort);
    for _ in 0..5 {
        frame(&mut app, Vec::new());
    }
    let rows = frame(&mut app, Vec::new());
    check(&app, &rows, "after a dragged row");

    let expected = sorted_anew(&app);
    let pos = rows[2].1.center();
    for pressed in [true, false] {
        frame(
            &mut app,
            vec![
                egui::Event::PointerMoved(pos),
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
        );
    }
    assert_eq!(
        app.playing.as_ref().map(Track::key),
        Some(expected[2].key())
    );
    let queue: Vec<_> = app.play_queue.iter().flatten().map(Track::key).collect();
    assert_eq!(queue, expected.iter().map(Track::key).collect::<Vec<_>>());
    app.set_local_music(false, app.local.dir.clone());
    assert!(app.page_order.is_none());
}
