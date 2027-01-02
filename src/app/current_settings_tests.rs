//! Rendered regressions for the current settings and bottom list viewport.
use super::*;
use crate::app::tests::{
    account_ui_app, account_ui_click, account_ui_frame, account_ui_shapes, account_ui_text_rect,
    page,
};

fn warm(
    ctx: &egui::Context,
    app: &mut MusicApp,
    size: egui::Vec2,
    tick: &mut u32,
) -> egui::FullOutput {
    account_ui_frame(ctx, app, size, tick, Vec::new());
    account_ui_frame(ctx, app, size, tick, Vec::new());
    account_ui_frame(ctx, app, size, tick, Vec::new())
}

fn content_text(output: &egui::FullOutput, caption: &str) -> egui::Rect {
    account_ui_shapes(output)
        .into_iter()
        .find_map(|shape| match shape {
            egui::Shape::Text(text)
                if text.galley.text() == caption && text.visual_bounding_rect().left() > 252.0 =>
            {
                Some(text.visual_bounding_rect())
            }
            _ => None,
        })
        .unwrap_or_else(|| panic!("Missing settings content caption: {caption}"))
}

#[test]
fn settings_heading_shares_the_music_page_top_and_keeps_its_search_below() {
    for language in [Language::Russian, Language::English] {
        let ctx = egui::Context::default();
        let mut app = crate::app::tests::search_test_app(&ctx);
        app.language = language;
        app.demo = false;
        let size = egui::vec2(1120.0, 850.0);
        let mut tick = 0;
        app.page = MusicPage::Library;
        let library = warm(&ctx, &mut app, size, &mut tick);
        let music = content_text(&library, language.text("Моя музыка", "My music"));
        let search_top = |output: &egui::FullOutput| {
            account_ui_shapes(output)
                .into_iter()
                .filter_map(|shape| match shape {
                    egui::Shape::Rect(rect)
                        if rect.fill == theme::surface()
                            && rect.rect.left() > 252.0
                            && rect.rect.width() > 500.0
                            && (30.0..=40.0).contains(&rect.rect.height())
                            && rect.rect.top() > music.bottom() =>
                    {
                        Some(rect.rect.top())
                    }
                    _ => None,
                })
                .min_by(f32::total_cmp)
                .unwrap()
        };
        // A list with its search under the title, whose row is 2 points less tall
        // than that of My music: it has no buttons.
        app.page = MusicPage::Recent;
        let recent = warm(&ctx, &mut app, size, &mut tick);
        app.settings_open = true;
        let settings = warm(&ctx, &mut app, size, &mut tick);
        let heading = content_text(&settings, language.text("Настройки", "Settings"));
        let input = content_text(
            &settings,
            language.text("Поиск по настройкам", "Search settings"),
        );
        assert!(
            (heading.top() - music.top()).abs() <= 2.0
                && (heading.bottom() - music.bottom()).abs() < 0.5,
            "Settings title: {heading:?}; music title: {music:?}"
        );
        assert!((heading.left() - music.left()).abs() < 1.0);
        assert!(
            (search_top(&settings) - search_top(&recent) - 2.0).abs() < 0.5,
            "Search surfaces should align: settings={}, recent={}",
            search_top(&settings),
            search_top(&recent)
        );
        assert!(input.top() > heading.bottom() + 8.0);
        assert!(app.workers.is_empty());
    }
}

#[test]
fn discord_presence_switch_is_searchable_and_does_not_change_playback_or_start_user_ipc_in_tests() {
    for language in [Language::Russian, Language::English] {
        let ctx = egui::Context::default();
        let mut app = account_ui_app(&ctx, language);
        app.settings_open = true;
        app.settings_section = SettingsSection::Interface;
        app.settings_query = "discord rpc".into();
        app.discord_rpc_enabled = true;
        app.search.input = "keep music query".into();
        let size = egui::vec2(1120.0, 850.0);
        let mut tick = 0;
        let output = warm(&ctx, &mut app, size, &mut tick);
        let point = content_text(&output, "Discord Rich Presence").center();
        assert!(account_ui_text_rect(&output, language.text("Общие", "General")).is_some());
        assert!(
            account_ui_text_rect(&output, language.text("Включить логи", "Enable logging"))
                .is_none()
        );
        assert!(app.discord_rpc_enabled);
        assert!(
            account_ui_text_rect(
                &output,
                language.text(
                    "Показывать текущий трек в Discord.",
                    "Show the current track in Discord."
                )
            )
            .is_some()
        );
        let volume = app.player.snapshot().volume;
        account_ui_click(&ctx, &mut app, size, &mut tick, point);
        assert!(!app.discord_rpc_enabled && !app.discord_rpc_save_failed);
        assert_eq!(app.search.input, "keep music query");
        assert_eq!(app.player.snapshot().volume, volume);
        assert!(app.workers.is_empty() && app.cache_pending.is_none());
        account_ui_click(&ctx, &mut app, size, &mut tick, point);
        assert!(app.discord_rpc_enabled && !app.discord_rpc_save_failed);
    }
}

#[test]
fn playback_settings_offer_volume_normalization_off_by_default() {
    for language in [Language::Russian, Language::English] {
        let ctx = egui::Context::default();
        let mut app = account_ui_app(&ctx, language);
        app.settings_open = true;
        app.settings_section = SettingsSection::Playback;
        let size = egui::vec2(1120.0, 850.0);
        let mut tick = 0;
        let output = warm(&ctx, &mut app, size, &mut tick);
        let label = language.text("Нормализация громкости", "Volume normalization");
        let switch = account_ui_text_rect(&output, label).unwrap().center();
        assert!(!app.loudness_normalization);
        account_ui_click(&ctx, &mut app, size, &mut tick, switch);
        assert!(app.loudness_normalization && !app.loudness_normalization_save_failed);
        account_ui_click(&ctx, &mut app, size, &mut tick, switch);
        assert!(!app.loudness_normalization);
    }
}

#[test]
fn tray_switch_is_in_general_and_search_keeps_only_the_matching_new_setting() {
    for language in [Language::Russian, Language::English] {
        let ctx = egui::Context::default();
        let mut app = account_ui_app(&ctx, language);
        app.settings_open = true;
        app.settings_section = SettingsSection::General;
        let size = egui::vec2(1120.0, 850.0);
        let mut tick = 0;
        let output = warm(&ctx, &mut app, size, &mut tick);
        let tray = language.text(
            "Сворачивать в системный трей при закрытии",
            "Minimize to system tray when closing",
        );
        let other = language.text(
            "Включать микс, когда очередь закончится",
            "Start a mix when the queue ends",
        );
        let position = content_text(&output, tray).center();
        assert!(!app.minimize_to_tray);
        account_ui_click(&ctx, &mut app, size, &mut tick, position);
        assert!(app.minimize_to_tray && !app.tray_save_failed);
        account_ui_click(&ctx, &mut app, size, &mut tick, position);
        assert!(!app.minimize_to_tray);
        assert!(app.workers.is_empty());
        app.settings_query = "mix end of queue".into();
        let output = warm(&ctx, &mut app, size, &mut tick);
        assert!(account_ui_text_rect(&output, other).is_some());
        assert!(account_ui_text_rect(&output, tray).is_none());
        assert!(account_ui_text_rect(&output, language.text("Громкость", "Volume")).is_none());
        app.settings_query = "minimize tray closing".into();
        let output = warm(&ctx, &mut app, size, &mut tick);
        assert!(account_ui_text_rect(&output, tray).is_some());
        assert!(account_ui_text_rect(&output, other).is_none());
        assert!(!app.settings_open || app.cache_pending.is_none());
        assert!(app.workers.is_empty());
    }
}

#[test]
fn logging_is_an_opt_in_general_switch_and_search_does_not_touch_music_or_other_settings() {
    for language in [Language::Russian, Language::English] {
        let ctx = egui::Context::default();
        let mut app = account_ui_app(&ctx, language);
        app.settings_open = true;
        app.settings_section = SettingsSection::General;
        app.search.input = "keep the music query".into();
        // Tall enough for the whole section.
        let size = egui::vec2(1120.0, 1050.0);
        let mut tick = 0;
        let logging = language.text("Включить логи", "Enable logging");
        let folder = language.text("Открыть папку логов", "Open logs folder");
        let output = warm(&ctx, &mut app, size, &mut tick);
        assert!(account_ui_text_rect(&output, logging).is_some());
        assert!(account_ui_text_rect(&output, folder).is_some());
        assert!(!app.logging_enabled);
        let volume = app.player.snapshot().volume;
        let native_logging = crate::diagnostics::enabled();

        // Searching from another selected section must still find General's
        // matching field, without changing the navigation or music query.
        app.settings_section = SettingsSection::Interface;
        app.settings_query = language.text("логи", "logging debug").into();
        let output = warm(&ctx, &mut app, size, &mut tick);
        let position = content_text(&output, logging).center();
        for caption in [
            language.text("Язык интерфейса", "Interface language"),
            language.text("Системный заголовок окна", "System title bar"),
            language.text(
                "Сворачивать в системный трей при закрытии",
                "Minimize to system tray when closing",
            ),
        ] {
            assert!(
                account_ui_text_rect(&output, caption).is_none(),
                "Unexpected {caption}"
            );
        }
        account_ui_click(&ctx, &mut app, size, &mut tick, position);
        assert!(app.logging_enabled);
        assert!(!app.logging_runtime_failed && !app.logging_save_failed);
        assert!(app.settings_section == SettingsSection::Interface);
        assert_eq!(app.search.input, "keep the music query");
        assert_eq!(app.player.snapshot().volume, volume);
        assert_eq!(
            crate::diagnostics::enabled(),
            native_logging,
            "The test toggle must not open real diagnostic files"
        );
        assert!(app.workers.is_empty() && app.cache_pending.is_none());
        assert!(app.volume_save_at.is_none() && !app.minimize_to_tray);

        account_ui_click(&ctx, &mut app, size, &mut tick, position);
        assert!(!app.logging_enabled);
        assert!(!app.logging_runtime_failed && !app.logging_save_failed);
        assert_eq!(crate::diagnostics::enabled(), native_logging);
        assert!(app.workers.is_empty() && app.cache_pending.is_none());
    }
}

#[test]
fn every_settings_title_has_balanced_space_between_search_and_its_card() {
    for language in [Language::Russian, Language::English] {
        for section in SettingsSection::ALL {
            let ctx = egui::Context::default();
            let mut app = account_ui_app(&ctx, language);
            app.settings_open = true;
            app.settings_section = section;
            let size = egui::vec2(1120.0, 950.0);
            let mut tick = 0;
            let output = warm(&ctx, &mut app, size, &mut tick);
            let heading = content_text(&output, section.title(language));
            let surfaces: Vec<_> = account_ui_shapes(&output)
                .into_iter()
                .filter_map(|shape| match shape {
                    egui::Shape::Rect(rect)
                        if rect.fill == theme::surface()
                            && rect.rect.left() > 252.0
                            && rect.rect.width() > 500.0 =>
                    {
                        Some(rect.rect)
                    }
                    _ => None,
                })
                .collect();
            let input = surfaces
                .iter()
                .filter(|rect| rect.bottom() < heading.top())
                .max_by(|a, b| a.bottom().total_cmp(&b.bottom()))
                .expect("Settings search surface");
            let card = surfaces
                .iter()
                .filter(|rect| rect.top() > heading.bottom() && rect.height() > 50.0)
                .min_by(|a, b| a.top().total_cmp(&b.top()))
                .expect("Settings card");
            let above = heading.top() - input.bottom();
            let below = card.top() - heading.bottom();
            // Inter's visible glyph bounds differ slightly from its line box.
            assert!(
                (above - below).abs() <= 3.0,
                "{} title is off-center: above={above}, below={below}",
                section.title(language)
            );
            assert!((16.0..=24.0).contains(&above) && (16.0..=24.0).contains(&below));
        }
    }
}

#[test]
fn a_full_library_scroll_view_reaches_the_player_separator_without_a_fixed_bottom_gap() {
    let ctx = egui::Context::default();
    let mut app = account_ui_app(&ctx, Language::English);
    app.demo = true;
    app.library.tracks = page(40, &(1..=40).collect::<Vec<_>>()).items;
    app.library.exhausted = true;
    for track in &mut app.library.tracks {
        track.title = format!("Viewport row {}", track.id);
    }
    let size = egui::vec2(1120.0, 850.0);
    let mut tick = 0;
    let output = warm(&ctx, &mut app, size, &mut tick);
    let separator = account_ui_shapes(&output)
        .into_iter()
        .find_map(|shape| match shape {
            egui::Shape::LineSegment { points, .. }
                if (points[1].x - points[0].x).abs() > size.x * 0.9
                    && (points[1].y - points[0].y).abs() < 0.5
                    && points[0].y > size.y * 0.5 =>
            {
                Some(points[0].y)
            }
            _ => None,
        })
        .expect("Player separator line");
    let viewport_bottom = output
        .shapes
        .iter()
        .filter_map(|shape| match &shape.shape {
            egui::Shape::Text(text) if text.galley.text().starts_with("Viewport row ") => {
                Some(shape.clip_rect.bottom())
            }
            _ => None,
        })
        .max_by(f32::total_cmp)
        .expect("Visible library row clipping");
    assert!(
        (separator - viewport_bottom).abs() <= 2.0,
        "List ends at {viewport_bottom}, player begins at {separator}"
    );
}

#[test]
fn settings_navigation_uses_main_tab_colors_icons_and_retains_36_point_rows() {
    for language in [Language::Russian, Language::English] {
        let ctx = egui::Context::default();
        let mut app = account_ui_app(&ctx, language);
        app.settings_open = true;
        let size = egui::vec2(1120.0, 850.0);
        let mut tick = 0;
        for section in SettingsSection::ALL {
            app.settings_section = section;
            let output = warm(&ctx, &mut app, size, &mut tick);
            let selected: Vec<_> = account_ui_shapes(&output)
                .into_iter()
                .filter_map(|shape| match shape {
                    egui::Shape::Rect(rect)
                        if rect.fill == theme::selected()
                            && rect.rect.right() < 252.0
                            && (rect.rect.width() - 216.0).abs() < 0.1 =>
                    {
                        Some(rect.rect)
                    }
                    _ => None,
                })
                .collect();
            assert_eq!(selected.len(), 1);
            assert!((selected[0].height() - 36.0).abs() < 0.1);
            assert!((selected[0].width() - 216.0).abs() < 0.1);
            let caption = account_ui_shapes(&output)
                .into_iter()
                .find_map(|shape| match shape {
                    egui::Shape::Text(text)
                        if text.galley.text() == section.title(language)
                            && text.visual_bounding_rect().left() < 252.0 =>
                    {
                        Some(text.visual_bounding_rect())
                    }
                    _ => None,
                })
                .unwrap();
            assert!(caption.left() > selected[0].left() + 40.0);
        }
    }
}

#[test]
fn track_list_empty_notices_follow_vk_counts_and_align_with_heading() {
    for language in [Language::Russian, Language::English] {
        for playlist in [true, false] {
            for count in [Some(0), Some(7), None] {
                let ctx = egui::Context::default();
                let mut app = account_ui_app(&ctx, language);
                let reference = AlbumRef {
                    id: 71,
                    owner_id: 42,
                    title: "Empty state fixture".into(),
                    access_key: None,
                    cover_url: None,
                };
                let page = if playlist {
                    MusicPage::Playlist(reference.clone())
                } else {
                    MusicPage::Album(reference.clone())
                };
                let data = crate::vk::api::AlbumPage {
                    unfinished: false,
                    next_track: None,
                    kind: Default::default(),
                    album: reference,
                    artists: Vec::new(),
                    year: None,
                    description: None,
                    creator: None,
                    tracks: Vec::new(),
                    total_tracks: count,
                    stats: crate::vk::api::AlbumStats::default(),
                };
                app.details.insert(
                    page.detail_key().unwrap(),
                    Arc::new(if playlist {
                        DetailPage::Playlist(data)
                    } else {
                        DetailPage::Album(data)
                    }),
                );
                app.page = page;
                let size = egui::vec2(1120.0, 850.0);
                let mut tick = 0;
                let output = warm(&ctx, &mut app, size, &mut tick);
                let notice = match (playlist, count == Some(0)) {
                    (true, true) => language.text(
                        "В этом плейлисте пока нет треков.",
                        "This playlist is empty.",
                    ),
                    (false, true) => {
                        language.text("В этом альбоме пока нет треков.", "This album is empty.")
                    }
                    (true, false) => language.text(
                        "VK не вернул треки плейлиста.",
                        "VK did not return the playlist tracks.",
                    ),
                    (false, false) => language.text(
                        "VK не вернул треки альбома.",
                        "VK did not return the album tracks.",
                    ),
                };
                let heading = content_text(&output, language.text("Треки", "Tracks"));
                let label = content_text(&output, notice);
                assert!(
                    (heading.left() - label.left()).abs() < 1.5,
                    "{heading:?} {label:?}"
                );
                assert!(
                    account_ui_text_rect(&output, language.text("Обновить", "Refresh")).is_none()
                );
            }
        }
    }
}

#[test]
fn track_hover_shows_only_the_clipped_title_and_no_hint_for_a_fitting_title() {
    for long in [false, true] {
        let ctx = egui::Context::default();
        let mut app = account_ui_app(&ctx, Language::English);
        let mut track = page(1, &[1]).items.remove(0);
        track.title = if long {
            "A very long track title that cannot fit into this narrow music list ".repeat(4)
        } else {
            "Short track".into()
        };
        track.artist = "Artist".into();
        app.library.tracks = vec![track.clone()];
        let size = egui::vec2(800.0, 600.0);
        let mut tick = 0;
        let output = warm(&ctx, &mut app, size, &mut tick);
        let title = account_ui_shapes(&output)
            .into_iter()
            .find_map(|shape| match shape {
                egui::Shape::Text(text) if text.galley.text() == track.display_title() => {
                    Some(text.visual_bounding_rect())
                }
                _ => None,
            })
            .expect("track title");
        let point = egui::pos2(title.left() + 12.0, title.center().y);
        let mut output = output;
        account_ui_frame(
            &ctx,
            &mut app,
            size,
            &mut tick,
            vec![egui::Event::PointerMoved(point)],
        );
        for _ in 0..12 {
            output = account_ui_frame(&ctx, &mut app, size, &mut tick, Vec::new());
        }
        let labels: Vec<_> = account_ui_shapes(&output)
            .into_iter()
            .filter_map(|shape| match shape {
                egui::Shape::Text(text) => Some(text.galley.text().to_owned()),
                _ => None,
            })
            .collect();
        assert!(!labels.contains(&format!("{} — {}", track.artist, track.display_title())));
        let titles = labels
            .iter()
            .filter(|label| label.as_str() == track.display_title())
            .count();
        assert_eq!(titles, if long { 2 } else { 1 }, "{labels:?}");
    }
}

#[test]
fn explicit_tracks_show_a_badge_before_their_artists_until_settings_turn_it_off() {
    let ctx = egui::Context::default();
    let mut app = account_ui_app(&ctx, Language::English);
    app.page = MusicPage::Library;
    let mut tracks = page(2, &[1, 2]).items;
    tracks[0].title = "Loud song".into();
    tracks[0].artist = "Rude".into();
    tracks[0].explicit = true;
    tracks[1].title = "Quiet song".into();
    tracks[1].artist = "Polite".into();
    app.library.tracks = tracks;
    let size = egui::vec2(1120.0, 850.0);
    let mut tick = 0;
    let badges = |output: &egui::FullOutput| -> Vec<egui::Rect> {
        account_ui_shapes(output)
            .into_iter()
            .filter_map(|shape| match shape {
                egui::Shape::Text(text) if text.galley.text() == "E" => {
                    Some(text.visual_bounding_rect())
                }
                _ => None,
            })
            .collect()
    };
    let output = warm(&ctx, &mut app, size, &mut tick);
    let rude = content_text(&output, "Rude");
    let polite = content_text(&output, "Polite");
    let shown = badges(&output);
    assert_eq!(shown.len(), 1, "only the explicit track: {shown:?}");
    let badge = shown[0];
    // The letter sits in the middle of its box.
    let boxed = account_ui_shapes(&output)
        .into_iter()
        .find_map(|shape| match shape {
            egui::Shape::Rect(rect)
                if rect.fill == theme::muted() && rect.rect.contains_rect(badge) =>
            {
                Some(rect.rect)
            }
            _ => None,
        })
        .expect("the badge's box");
    assert!(
        (boxed.center() - badge.center()).length() <= 0.25,
        "E off centre: {badge:?} in {boxed:?}"
    );
    // The box is centred on the artist name, capitals to baseline.
    assert!(
        (boxed.center().y - rude.center().y).abs() <= 0.5,
        "badge {boxed:?}, artist {rude:?}"
    );
    assert!(badge.right() < rude.left() && rude.left() - badge.right() < 14.0);
    assert!(
        (badge.center().y - rude.center().y).abs() < 3.0,
        "{badge:?} {rude:?}"
    );
    // The badge (14px for small captions) and its 6px gap come first.
    assert!(
        (rude.left() - polite.left() - 20.0).abs() < 1.5,
        "the artists move right by the badge: {rude:?} {polite:?}"
    );

    app.settings_open = true;
    app.settings_section = SettingsSection::Interface;
    app.settings_query = "explicit".into();
    let settings = warm(&ctx, &mut app, size, &mut tick);
    let point = content_text(&settings, "Explicit badge on tracks").center();
    assert!(app.explicit_badge);
    account_ui_click(&ctx, &mut app, size, &mut tick, point);
    assert!(!app.explicit_badge && !app.explicit_badge_save_failed);
    app.settings_open = false;
    let output = warm(&ctx, &mut app, size, &mut tick);
    assert!(badges(&output).is_empty());
    assert!((content_text(&output, "Rude").left() - polite.left()).abs() < 1.0);
}

#[test]
fn track_titles_and_artists_are_centred_on_the_cover() {
    let ctx = egui::Context::default();
    let mut app = account_ui_app(&ctx, Language::English);
    app.page = MusicPage::Library;
    let mut tracks = page(2, &[1, 2]).items;
    tracks[0].title = "Loud song".into();
    tracks[0].artist = "Rude".into();
    tracks[1].title = "Quiet song".into();
    tracks[1].artist = "Polite".into();
    app.library.tracks = tracks;
    let size = egui::vec2(1120.0, 850.0);
    let mut tick = 0;
    let output = warm(&ctx, &mut app, size, &mut tick);
    let title = content_text(&output, "Loud song");
    let artist = content_text(&output, "Rude");
    let cover = account_ui_shapes(&output)
        .into_iter()
        .filter_map(|shape| match shape {
            egui::Shape::Rect(rect)
                if (rect.rect.width() - 40.0).abs() < 0.1
                    && (rect.rect.height() - 40.0).abs() < 0.1
                    && rect.rect.right() < title.left()
                    && rect.rect.bottom() > title.top()
                    && rect.rect.top() < artist.bottom() =>
            {
                Some(rect.rect)
            }
            egui::Shape::Mesh(mesh) => {
                let r = mesh.calc_bounds();
                ((r.width() - 40.0).abs() < 0.6
                    && (r.height() - 40.0).abs() < 0.6
                    && r.right() < title.left()
                    && r.bottom() > title.top()
                    && r.top() < artist.bottom())
                .then_some(r)
            }
            _ => None,
        })
        .next();
    // From the title's capitals to the artists' baseline, the same space
    // above and below inside the cover.
    let cover = cover.expect("the row's cover");
    let top = title.top() - cover.top();
    let bottom = cover.bottom() - artist.bottom();
    assert!((top - bottom).abs() <= 1.0, "top {top}, bottom {bottom}");
}

#[test]
fn ctrl_volume_keys_switch_changes_app_volume_and_stays_grey_on_wayland() {
    use crate::platform::volume_keys::{Support, TEST_SUPPORT, press_for_test};
    let size = egui::vec2(1120.0, 850.0);
    let ctx = egui::Context::default();
    let mut app = account_ui_app(&ctx, Language::English);
    app.settings_open = true;
    app.settings_section = SettingsSection::Playback;
    app.settings_query = "volume keys".into();
    let mut tick = 0;
    let label = "Adjust the volume with Ctrl + media keys";
    let output = warm(&ctx, &mut app, size, &mut tick);
    assert!(!app.volume_keys_enabled, "off by default");
    account_ui_click(
        &ctx,
        &mut app,
        size,
        &mut tick,
        content_text(&output, label).center(),
    );
    assert!(app.volume_keys_enabled && !app.volume_keys_save_failed);

    app.player.set_volume(0.5);
    app.poll_volume_keys();
    press_for_test(2);
    app.poll_volume_keys();
    assert!((app.player.snapshot().volume - 0.6).abs() < 1e-4);
    assert!(
        app.volume_save_at.take().is_some(),
        "saved like other volume changes"
    );

    // Turned off, the combinations are released and presses change nothing.
    let output = warm(&ctx, &mut app, size, &mut tick);
    account_ui_click(
        &ctx,
        &mut app,
        size,
        &mut tick,
        content_text(&output, label).center(),
    );
    assert!(!app.volume_keys_enabled);
    app.poll_volume_keys();
    press_for_test(3);
    app.poll_volume_keys();
    assert!((app.player.snapshot().volume - 0.6).abs() < 1e-4);

    // A Wayland session takes no keys globally: the setting is not shown.
    TEST_SUPPORT.with(|support| support.set(Support::Wayland));
    app.settings_query.clear();
    let output = warm(&ctx, &mut app, size, &mut tick);
    assert!(account_ui_text_rect(&output, label).is_none());
    assert!(account_ui_text_rect(&output, "Volume normalization").is_some());
    assert!(!app.volume_keys_enabled);
    TEST_SUPPORT.with(|support| support.set(Support::Available));
    app.volume_save_at.take();
}

#[test]
fn the_scrollbar_keeps_the_same_gap_to_the_window_edge_as_the_content_on_the_left() {
    let ctx = egui::Context::default();
    let mut app = account_ui_app(&ctx, Language::English);
    app.demo = true;
    app.library.tracks = page(40, &(1..=40).collect::<Vec<_>>()).items;
    app.library.exhausted = true;
    let size = egui::vec2(1120.0, 850.0);
    let mut tick = 0;
    let output = warm(&ctx, &mut app, size, &mut tick);
    // The bar's full-height track along the right edge.
    let bar = account_ui_shapes(&output)
        .into_iter()
        .filter_map(|shape| match shape {
            egui::Shape::Rect(rect)
                if rect.rect.left() > size.x - 40.0
                    && rect.rect.height() > 300.0
                    && rect.fill.a() > 0 =>
            {
                Some(rect.rect)
            }
            _ => None,
        })
        .max_by(|a, b| a.height().total_cmp(&b.height()))
        .expect("the list's scrollbar");
    // The page's contents start 8 points after its left edge.
    let left_gap = 8.0;
    assert_eq!(size.x - bar.right(), left_gap, "bar {bar:?}");
}

#[test]
fn the_equalizer_is_shaped_on_its_graph_and_keeps_presets_of_its_own() {
    let ctx = egui::Context::default();
    let mut app = account_ui_app(&ctx, Language::English);
    app.settings_open = true;
    app.settings_section = SettingsSection::Equalizer;
    let size = egui::vec2(1120.0, 950.0);
    let mut tick = 0;
    let output = warm(&ctx, &mut app, size, &mut tick);
    assert!(
        !app.equalizer.enabled
            && app.equalizer.builtin() == Some(crate::audio::equalizer::Builtin::Flat)
    );
    // The graph's panel; its ±12 dB lines sit 16 points inside it.
    let graph = account_ui_shapes(&output)
        .into_iter()
        .find_map(|shape| match shape {
            egui::Shape::Rect(rect)
                if rect.fill == crate::ui::theme::background()
                    && (rect.rect.height() - 190.0).abs() < 0.5 =>
            {
                Some(rect.rect)
            }
            _ => None,
        })
        .expect("the graph");
    let (top, bottom) = (graph.top() + 16.0, graph.bottom() - 16.0);
    assert!(
        account_ui_text_rect(&output, "+12").is_none(),
        "no scale labels"
    );
    let x = account_ui_text_rect(&output, "1k").unwrap().center().x;
    let zero = (top + bottom) * 0.5;
    let button = |pos, pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    // Dragging the 1 kHz point to the top boosts it fully and turns the
    // equalizer on for the playing sound.
    let start = egui::pos2(x, zero);
    account_ui_frame(
        &ctx,
        &mut app,
        size,
        &mut tick,
        vec![egui::Event::PointerMoved(start), button(start, true)],
    );
    for step in 1..=6 {
        let at = egui::pos2(x, zero + (top - 4.0 - zero) * step as f32 / 6.0);
        account_ui_frame(
            &ctx,
            &mut app,
            size,
            &mut tick,
            vec![egui::Event::PointerMoved(at)],
        );
    }
    account_ui_frame(
        &ctx,
        &mut app,
        size,
        &mut tick,
        vec![button(egui::pos2(x, top - 4.0), false)],
    );
    let mut boosted = [0.0; 10];
    boosted[5] = 12.0;
    assert_eq!(app.equalizer.gains, boosted);
    assert!(app.equalizer.enabled);
    assert_eq!(app.player.equalizer(), (true, boosted));
    assert!(
        app.equalizer_save_at.take().is_some(),
        "saved once the drag settles"
    );
    let output = warm(&ctx, &mut app, size, &mut tick);
    assert!(account_ui_text_rect(&output, "+12").is_some());
    // A preset from the list replaces the curve.
    let picker = account_ui_text_rect(&output, "Custom").expect("the curve is custom");
    account_ui_click(&ctx, &mut app, size, &mut tick, picker.center());
    let output = warm(&ctx, &mut app, size, &mut tick);
    let bass = account_ui_text_rect(&output, "More bass").expect("built-in presets listed");
    account_ui_click(&ctx, &mut app, size, &mut tick, bass.center());
    assert_eq!(
        app.equalizer.gains,
        crate::audio::equalizer::Builtin::Bass.gains()
    );
    assert_eq!(
        app.player.equalizer().1,
        crate::audio::equalizer::Builtin::Bass.gains()
    );
    // A changed curve can be saved under a name of the user's.
    let output = warm(&ctx, &mut app, size, &mut tick);
    let x = account_ui_text_rect(&output, "2k").unwrap().center().x;
    account_ui_click(&ctx, &mut app, size, &mut tick, egui::pos2(x, bottom));
    assert_eq!(app.equalizer.gains[6], -12.0);
    let output = warm(&ctx, &mut app, size, &mut tick);
    let save = account_ui_text_rect(&output, "Save as preset").expect("save offered");
    account_ui_click(&ctx, &mut app, size, &mut tick, save.center());
    warm(&ctx, &mut app, size, &mut tick);
    account_ui_frame(
        &ctx,
        &mut app,
        size,
        &mut tick,
        vec![egui::Event::Text("Late bass".into())],
    );
    account_ui_frame(
        &ctx,
        &mut app,
        size,
        &mut tick,
        vec![egui::Event::Key {
            key: egui::Key::Enter,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }],
    );
    assert_eq!(app.equalizer.presets.len(), 1);
    assert_eq!(app.equalizer.presets[0].name, "Late bass");
    assert_eq!(app.equalizer.custom(), Some(0));
    let output = warm(&ctx, &mut app, size, &mut tick);
    assert!(
        account_ui_text_rect(&output, "Late bass").is_some(),
        "shown as the current preset"
    );
    // Reset returns to flat; the saved preset stays until deleted.
    let reset = account_ui_text_rect(&output, "Reset").unwrap();
    account_ui_click(&ctx, &mut app, size, &mut tick, reset.center());
    assert_eq!(
        app.equalizer.builtin(),
        Some(crate::audio::equalizer::Builtin::Flat)
    );
    assert_eq!(app.equalizer.presets.len(), 1);
    app.equalizer.gains = app.equalizer.presets[0].gains;
    let output = warm(&ctx, &mut app, size, &mut tick);
    let delete = account_ui_text_rect(&output, "Delete preset").unwrap();
    account_ui_click(&ctx, &mut app, size, &mut tick, delete.center());
    assert!(app.equalizer.presets.is_empty());
    // Off: the player plays the file as it is again.
    let output = warm(&ctx, &mut app, size, &mut tick);
    // The switch's label, not the navigation item or the section title.
    let switch = account_ui_shapes(&output)
        .into_iter()
        .filter_map(|shape| match shape {
            egui::Shape::Text(text)
                if text.galley.text() == "Equalizer"
                    && text.visual_bounding_rect().left() > 252.0 =>
            {
                Some(text.visual_bounding_rect())
            }
            _ => None,
        })
        .max_by(|a, b| a.top().total_cmp(&b.top()))
        .unwrap();
    account_ui_click(&ctx, &mut app, size, &mut tick, switch.center());
    assert!(!app.equalizer.enabled && !app.player.equalizer().0);
}

#[test]
fn settings_search_finds_the_equalizer_by_sound_words() {
    for (language, query) in [(Language::Russian, "басы"), (Language::English, "treble")] {
        let ctx = egui::Context::default();
        let mut app = account_ui_app(&ctx, language);
        app.settings_open = true;
        app.settings_query = query.into();
        let size = egui::vec2(1120.0, 950.0);
        let mut tick = 0;
        let output = warm(&ctx, &mut app, size, &mut tick);
        let title = SettingsSection::Equalizer.title(language);
        assert!(account_ui_shapes(&output).into_iter().any(|shape| matches!(
            shape,
            egui::Shape::Text(text) if text.galley.text() == title && text.visual_bounding_rect().left() > 252.0
        )));
        assert!(
            account_ui_text_rect(&output, SettingsSection::Playback.title(language))
                .is_some_and(|rect| rect.left() < 252.0)
        );
    }
}

#[test]
fn interface_scale_applies_from_settings_and_follows_the_zoom_keys() {
    let ctx = egui::Context::default();
    let mut app = account_ui_app(&ctx, Language::English);
    let size = egui::vec2(1100.0, 800.0);
    let mut tick = 0;
    app.settings_open = true;
    app.settings_section = SettingsSection::Interface;
    app.settings_query = "scale".into();
    let settings = warm(&ctx, &mut app, size, &mut tick);
    content_text(&settings, "Interface scale: 100 %");

    app.apply_ui_scale(&ctx, 125);
    assert!(app.ui_scale_save_at.is_some());
    // egui puts a new zoom into effect from the next frame; until then the
    // old one is not taken for a zoom key.
    app.follow_keyboard_zoom(&ctx);
    assert_eq!(app.ui_scale, 125);
    let settings = warm(&ctx, &mut app, size, &mut tick);
    assert_eq!(ctx.zoom_factor(), 1.25);
    content_text(&settings, "Interface scale: 125 %");
    // Back to 100 % from its own button.
    let reset = content_text(&settings, "Reset").center();
    account_ui_click(&ctx, &mut app, size, &mut tick, reset);
    warm(&ctx, &mut app, size, &mut tick);
    assert_eq!((app.ui_scale, ctx.zoom_factor()), (100, 1.0));

    // egui's zoom keys: kept, within the same range.
    ctx.set_zoom_factor(1.1);
    warm(&ctx, &mut app, size, &mut tick);
    app.follow_keyboard_zoom(&ctx);
    assert_eq!((app.ui_scale, app.ui_scale_applied), (110, 110));
    ctx.set_zoom_factor(4.0);
    warm(&ctx, &mut app, size, &mut tick);
    app.follow_keyboard_zoom(&ctx);
    assert_eq!(app.ui_scale, 250);
    warm(&ctx, &mut app, size, &mut tick);
    assert_eq!(ctx.zoom_factor(), 2.5);
}

#[test]
fn the_monitor_s_resolution_sets_the_scale_beyond_the_system_s_own() {
    for (short_side, native, percent) in [
        (1080.0, 1.0, 100),
        (1440.0, 1.0, 135),
        (2160.0, 1.0, 200),
        (4320.0, 1.0, 250),
        // The system already scales: only what is missing is added.
        (2160.0, 2.0, 100),
        (2160.0, 1.5, 135),
        // Never below the system's own scale.
        (1080.0, 1.25, 100),
        (720.0, 1.0, 100),
    ] {
        assert_eq!(
            monitor_scale(short_side, native),
            percent,
            "{short_side} {native}"
        );
    }
}

/// One frame on a monitor of `size` points at a system scale of 1.
fn monitor_frame(ctx: &egui::Context, app: &mut MusicApp, size: egui::Vec2, tick: &mut u32) {
    *tick += 1;
    let mut output = ctx.run_ui(
        egui::RawInput {
            time: Some(f64::from(*tick) * 0.1),
            viewports: std::iter::once((
                egui::ViewportId::ROOT,
                egui::ViewportInfo {
                    native_pixels_per_point: Some(1.0),
                    monitor_size: Some(size / ctx.zoom_factor()),
                    ..Default::default()
                },
            ))
            .collect(),
            ..Default::default()
        },
        |_| {},
    );
    output.textures_delta.clear();
    app.follow_keyboard_zoom(ctx);
    app.follow_monitor_scale(ctx);
}

#[test]
fn auto_scale_follows_the_monitor_until_a_zoom_key_and_is_hidden_on_wayland() {
    let ctx = egui::Context::default();
    let mut app = account_ui_app(&ctx, Language::English);
    let size = egui::vec2(1100.0, 800.0);
    let mut tick = 0;
    app.settings_open = true;
    app.settings_section = SettingsSection::Interface;
    app.settings_query = "scale".into();
    // Off by default: a 1440p monitor changes nothing.
    for _ in 0..4 {
        monitor_frame(&ctx, &mut app, egui::vec2(2560.0, 1440.0), &mut tick);
    }
    assert_eq!(ctx.zoom_factor(), 1.0);
    let settings = warm(&ctx, &mut app, size, &mut tick);
    let switch = content_text(&settings, "Scale to the monitor's resolution").center();
    account_ui_click(&ctx, &mut app, size, &mut tick, switch);
    assert!(app.auto_ui_scale);
    for _ in 0..4 {
        monitor_frame(&ctx, &mut app, egui::vec2(2560.0, 1440.0), &mut tick);
    }
    assert_eq!((app.ui_scale_applied, ctx.zoom_factor()), (135, 1.35));
    // The user's own scale is kept apart, for when it is turned off.
    assert_eq!(app.ui_scale, 100);
    // Another monitor, another scale.
    for _ in 0..4 {
        monitor_frame(&ctx, &mut app, egui::vec2(3840.0, 2160.0), &mut tick);
    }
    assert_eq!(app.ui_scale_applied, 200);
    // A zoom key hands the scale back to the user.
    ctx.set_zoom_factor(2.2);
    for _ in 0..4 {
        monitor_frame(&ctx, &mut app, egui::vec2(3840.0, 2160.0), &mut tick);
    }
    assert!(!app.auto_ui_scale);
    assert_eq!((app.ui_scale, app.ui_scale_applied), (220, 220));
    assert_eq!(ctx.zoom_factor(), 2.2);

    // Wayland: the compositor scales; no switch, and the scale is left alone.
    crate::platform::volume_keys::TEST_SUPPORT.with(|support| {
        support.set(crate::platform::volume_keys::Support::Wayland);
    });
    app.auto_ui_scale = true;
    for _ in 0..4 {
        monitor_frame(&ctx, &mut app, egui::vec2(2560.0, 1440.0), &mut tick);
    }
    assert_eq!(app.ui_scale_applied, 220);
    let settings = warm(&ctx, &mut app, size, &mut tick);
    assert!(
        !account_ui_shapes(&settings)
            .iter()
            .any(|shape| matches!(shape,
            egui::Shape::Text(text) if text.galley.text().starts_with("Scale to the monitor")))
    );
    crate::platform::volume_keys::TEST_SUPPORT.with(|support| {
        support.set(crate::platform::volume_keys::Support::Available);
    });
}

#[test]
fn the_fullscreen_lyrics_switches_turn_on_from_settings() {
    let ctx = egui::Context::default();
    let mut app = account_ui_app(&ctx, Language::English);
    assert!(!app.cover_opens_fullscreen);
    app.settings_open = true;
    app.settings_section = SettingsSection::Interface;
    app.settings_query = "cover fullscreen".into();
    let size = egui::vec2(1120.0, 850.0);
    let mut tick = 0;
    let settings = warm(&ctx, &mut app, size, &mut tick);
    let point = content_text(&settings, "Open fullscreen from the cover").center();
    account_ui_click(&ctx, &mut app, size, &mut tick, point);
    assert!(app.cover_opens_fullscreen && !app.cover_opens_fullscreen_save_failed);
    // Fullscreen lyrics within the window: off by default.
    assert!(!app.fullscreen_in_window);
    app.settings_query = "lyrics within window".into();
    let settings = warm(&ctx, &mut app, size, &mut tick);
    let point = content_text(&settings, "Fullscreen lyrics within the window").center();
    account_ui_click(&ctx, &mut app, size, &mut tick, point);
    assert!(app.fullscreen_in_window && !app.fullscreen_in_window_save_failed);
    // Hiding the player in fullscreen lyrics: off by default too.
    assert!(!app.hide_player_in_fullscreen);
    app.settings_query = "hide player".into();
    let settings = warm(&ctx, &mut app, size, &mut tick);
    let point = content_text(&settings, "Hide the player in fullscreen lyrics").center();
    account_ui_click(&ctx, &mut app, size, &mut tick, point);
    assert!(app.hide_player_in_fullscreen && !app.hide_player_in_fullscreen_save_failed);
}

#[test]
fn the_bitrate_pill_follows_its_switch_and_sits_on_the_titles_letters() {
    let ctx = egui::Context::default();
    // Signed in, so the playing track has its cache key; demo keeps the
    // test from loading anything.
    let mut app = crate::app::tests::search_test_app(&ctx);
    app.page = MusicPage::Library;
    let mut track = page(1, &[7]).items.remove(0);
    track.title = "Little title".into();
    track.duration = 200;
    app.library.tracks = vec![track.clone()];
    app.library.exhausted = true;
    app.playing = Some(track.clone());
    app.selected = Some(track.key());
    let account = app.session.as_ref().unwrap().profile.id;
    crate::audio::playback::heard_for_test(
        crate::audio::audio_cache::CacheKey {
            account_id: account,
            owner_id: track.owner_id,
            track_id: track.id,
            duration: track.duration,
            format: crate::audio::quality::Format::Mp3,
        },
        crate::audio::media_decoder::Sound {
            codec: "AAC",
            kbps: Some(251),
            rate: 44_100,
            bits: None,
            channels: 2,
        },
    );
    let size = egui::vec2(1120.0, 850.0);
    let mut tick = 0;
    let label = |output: &egui::FullOutput| {
        account_ui_shapes(output)
            .into_iter()
            .find_map(|shape| match shape {
                egui::Shape::Text(text) if text.galley.text() == "256 AAC" => Some(text.clone()),
                _ => None,
            })
    };
    // Off by default.
    assert!(!app.show_bitrate);
    assert!(label(&warm(&ctx, &mut app, size, &mut tick)).is_none());
    // The switch, in Settings (opened signed out: Settings ask the cache
    // size of a signed-in account).
    {
        let ctx = egui::Context::default();
        let mut settings_app = account_ui_app(&ctx, Language::English);
        settings_app.settings_open = true;
        settings_app.settings_section = SettingsSection::Interface;
        settings_app.settings_query = "bitrate".into();
        let mut tick = 0;
        let settings = warm(&ctx, &mut settings_app, size, &mut tick);
        let point = content_text(&settings, "Show track quality").center();
        account_ui_click(&ctx, &mut settings_app, size, &mut tick, point);
        assert!(settings_app.show_bitrate && !settings_app.show_bitrate_save_failed);
    }
    app.show_bitrate = true;
    let output = warm(&ctx, &mut app, size, &mut tick);
    let text = label(&output).expect("the pill's text");
    let letters = text.visual_bounding_rect();
    // The player's title: the lowest one on screen.
    let title = account_ui_shapes(&output)
        .into_iter()
        .filter_map(|shape| match shape {
            egui::Shape::Text(text) if text.galley.text() == "Little title" => Some(text.clone()),
            _ => None,
        })
        .max_by(|a, b| a.pos.y.total_cmp(&b.pos.y))
        .expect("the player's title");
    let row = &title.galley.rows[0];
    let glyph = &row.glyphs[0];
    let baseline = title.pos.y + row.pos.y + glyph.pos.y;
    let cap = title.visual_bounding_rect().top();
    let pill = account_ui_shapes(&output)
        .into_iter()
        .find_map(|shape| match shape {
            egui::Shape::Rect(rect)
                if rect.rect.contains_rect(letters) && (rect.rect.height() - 17.0).abs() < 0.5 =>
            {
                Some(rect.rect)
            }
            _ => None,
        })
        .expect("the pill");
    assert!(pill.left() > title.visual_bounding_rect().right());
    // Between the middles of its capitals and small letters, with the pill's
    // own letters on the title's line.
    let middle = baseline.round() - 14.0 * INTER_MIDDLE;
    assert!(
        (middle - pill.center().y).abs() <= 0.55,
        "pill {pill:?}, title letters {cap}..{baseline}"
    );
    assert!(
        (letters.bottom() - baseline).abs() <= 1.0,
        "{letters:?} on {baseline}"
    );
    assert!(
        (letters.center() - pill.center()).length() <= 0.75,
        "{letters:?} in {pill:?}"
    );
}

#[test]
fn a_search_in_my_music_loads_the_rest_of_it() {
    let ctx = egui::Context::default();
    // Signed in without a music client: a page request fails at once,
    // nothing reaches VK.
    let mut app = crate::app::tests::search_test_app(&ctx);
    app.demo = false;
    app.page = MusicPage::Library;
    app.library.tracks = page(100, &(1..=100).collect::<Vec<_>>()).items;
    app.library.exhausted = false;
    let size = egui::vec2(1120.0, 850.0);
    let mut tick = 0;
    let mut render = |app: &mut MusicApp| {
        tick += 1;
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
                time: Some(f64::from(tick) * 0.1),
                ..Default::default()
            },
            |ui| app.render(ui),
        );
        output.textures_delta.clear();
        output
    };
    // At the top of a long list nothing more loads.
    render(&mut app);
    render(&mut app);
    assert!(app.pending.is_none());
    // A search that finds nothing among the loaded tracks asks for more
    // and says so.
    app.filter = "nothing like this".into();
    let output = render(&mut app);
    assert!(app.pending.is_some(), "the next page was requested");
    assert!(
        account_ui_shapes(&output).into_iter().any(|shape| matches!(
            shape,
            egui::Shape::Text(text) if text.galley.text() == "Searching the rest of your tracks…"
        )) || {
            let output = render(&mut app);
            account_ui_shapes(&output).into_iter().any(|shape| matches!(
                shape,
                egui::Shape::Text(text) if text.galley.text() == "Searching the rest of your tracks…"
            ))
        }
    );
    for worker in app.workers.drain(..) {
        let _ = worker.join();
    }
}

#[test]
fn create_theme_draws_the_window_in_its_draft_and_keeps_it_only_on_save() {
    let ctx = egui::Context::default();
    let mut app = crate::app::tests::search_test_app(&ctx);
    app.language = Language::English;
    app.settings_open = true;
    app.settings_section = SettingsSection::Appearance;
    let size = egui::vec2(1120.0, 1400.0);
    let mut tick = 0;
    let open = |app: &mut MusicApp, tick: &mut u32| {
        let output = warm(&ctx, app, size, tick);
        let create = account_ui_text_rect(&output, "Create theme").expect("Create theme card");
        account_ui_click(
            &ctx,
            app,
            size,
            tick,
            create.center() - egui::vec2(0.0, 40.0),
        );
        assert!(app.theme_editor.is_some());
        warm(&ctx, app, size, tick)
    };

    // «Открыть папку с темами» closes the section, under the accent colour. Tests
    // never click it: it would open a real file manager.
    let output = warm(&ctx, &mut app, size, &mut tick);
    let folder = account_ui_text_rect(&output, "Open themes folder").expect("themes folder");
    let accent = account_ui_text_rect(&output, "Accent colour").unwrap();
    let create = account_ui_text_rect(&output, "Create theme").unwrap();
    assert!(folder.top() > accent.bottom() + 40.0 && folder.top() > create.bottom());

    // The editor starts from the window as it is, and draws it in its draft.
    let output = open(&mut app, &mut tick);
    // It has a page of its own: nothing of the settings is around it.
    assert!(account_ui_text_rect(&output, "New theme").is_some());
    for gone in [
        "Settings",
        "Theme",
        "Open themes folder",
        "Interface scale: 100 %",
    ] {
        assert!(account_ui_text_rect(&output, gone).is_none(), "{gone}");
    }
    let original = crate::ui::palette::current();
    assert_eq!(
        crate::ui::palette::draft().map(|draft| draft.background),
        Some(original.background)
    );
    assert!(account_ui_text_rect(&output, "Accent colour").is_none());
    assert!(account_ui_text_rect(&output, "Light theme").is_none());
    // A change shows in egui's own widgets too.
    let page = egui::Color32::from_rgb(0xf4, 0xf1, 0xea);
    let editor = app.theme_editor.as_mut().unwrap();
    editor.palette.background = page;
    theme::preview(&ctx, Some(editor.palette));
    assert_eq!(ctx.global_style().visuals.panel_fill, page);
    // Cancel after a change asks first: Stay keeps the editor and the draft.
    let output = warm(&ctx, &mut app, size, &mut tick);
    let cancel = account_ui_text_rect(&output, "Cancel").unwrap();
    account_ui_click(&ctx, &mut app, size, &mut tick, cancel.center());
    let output = warm(&ctx, &mut app, size, &mut tick);
    assert!(app.theme_editor.is_some());
    assert!(account_ui_text_rect(&output, "Leave without saving?").is_some());
    let stay = account_ui_text_rect(&output, "Stay").unwrap();
    account_ui_click(&ctx, &mut app, size, &mut tick, stay.center());
    let output = warm(&ctx, &mut app, size, &mut tick);
    assert!(app.theme_editor.is_some());
    assert!(account_ui_text_rect(&output, "Leave without saving?").is_none());
    assert_eq!(ctx.global_style().visuals.panel_fill, page);
    // Leave leaves nothing behind.
    account_ui_click(&ctx, &mut app, size, &mut tick, cancel.center());
    let output = warm(&ctx, &mut app, size, &mut tick);
    let leave = account_ui_text_rect(&output, "Leave").unwrap();
    account_ui_click(&ctx, &mut app, size, &mut tick, leave.center());
    assert!(app.theme_editor.is_none());
    assert_eq!(crate::ui::palette::draft(), None);
    assert_eq!(ctx.global_style().visuals.panel_fill, original.background);
    assert!(app.saved_theme.is_none());

    // The mouse's Back button leaves the editor, not the settings.
    open(&mut app, &mut tick);
    let back = |pressed| egui::Event::PointerButton {
        pos: egui::pos2(700.0, 600.0),
        button: egui::PointerButton::Extra1,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    account_ui_frame(&ctx, &mut app, size, &mut tick, vec![back(true)]);
    account_ui_frame(&ctx, &mut app, size, &mut tick, vec![back(false)]);
    assert!(app.theme_editor.is_none());
    assert!(app.settings_open);
    assert!(app.settings_section == SettingsSection::Appearance);
    assert_eq!(crate::ui::palette::draft(), None);
    let output = warm(&ctx, &mut app, size, &mut tick);
    assert!(account_ui_text_rect(&output, "Create theme").is_some());
    // After a change it asks first, and Back again does not slip past it.
    open(&mut app, &mut tick);
    app.theme_editor.as_mut().unwrap().name = "Dusk".into();
    account_ui_frame(&ctx, &mut app, size, &mut tick, vec![back(true)]);
    account_ui_frame(&ctx, &mut app, size, &mut tick, vec![back(false)]);
    account_ui_frame(&ctx, &mut app, size, &mut tick, vec![back(true)]);
    let output = account_ui_frame(&ctx, &mut app, size, &mut tick, vec![back(false)]);
    assert!(app.theme_editor.is_some() && app.settings_open);
    assert!(account_ui_text_rect(&output, "Leave without saving?").is_some());
    assert!(account_ui_text_rect(&output, "Dusk").is_some());
    let leave = account_ui_text_rect(&output, "Leave").unwrap();
    account_ui_click(&ctx, &mut app, size, &mut tick, leave.center());
    assert!(app.theme_editor.is_none() && app.settings_open);

    // Save needs a name, then keeps the draft under an id made from it.
    open(&mut app, &mut tick);
    let output = warm(&ctx, &mut app, size, &mut tick);
    let save = account_ui_text_rect(&output, "Save").unwrap();
    account_ui_click(&ctx, &mut app, size, &mut tick, save.center());
    assert!(app.theme_editor.is_some(), "no theme without a name");
    let output = warm(&ctx, &mut app, size, &mut tick);
    let name = account_ui_text_rect(&output, "My theme").unwrap();
    account_ui_click(&ctx, &mut app, size, &mut tick, name.center());
    account_ui_frame(
        &ctx,
        &mut app,
        size,
        &mut tick,
        vec![egui::Event::Text("Ночная дорога".into())],
    );
    let violet = egui::Color32::from_rgb(0x6f, 0x2f, 0xdb);
    app.theme_editor.as_mut().unwrap().palette.accent = violet;
    let output = warm(&ctx, &mut app, size, &mut tick);
    let save = account_ui_text_rect(&output, "Save").unwrap();
    account_ui_click(&ctx, &mut app, size, &mut tick, save.center());
    assert!(app.theme_editor.is_none());
    assert_eq!(crate::ui::palette::draft(), None);
    let saved = app.saved_theme.take().expect("saved theme");
    assert_eq!(saved.id, "nochnaya-doroga");
    assert_eq!(saved.title(Language::Russian), "Ночная дорога");
    assert_eq!(saved.title(Language::English), "Ночная дорога");
    assert_eq!(saved.palette.accent, violet);
    assert_eq!(saved.palette.background, original.background);
}

#[test]
fn every_way_out_of_an_edited_theme_asks_first_and_then_goes_there() {
    let ctx = egui::Context::default();
    let mut app = crate::app::tests::search_test_app(&ctx);
    app.language = Language::English;
    app.page = MusicPage::Library;
    let size = egui::vec2(1120.0, 850.0);
    let mut tick = 0;
    let artist = || {
        MusicPage::Artist(ArtistRef {
            id: "7".into(),
            name: "Synthetic".into(),
        })
    };
    type Way = fn(&mut MusicApp, &egui::Context, MusicPage);
    type There = fn(&MusicApp) -> bool;
    let ways: [(&str, Way, There); 6] = [
        (
            "cancel",
            |app, ctx, _| app.leave_theme_editor(ctx),
            |app| app.settings_open && app.settings_query == "theme",
        ),
        (
            "another section",
            |app, ctx, _| {
                app.show_settings_section(ctx, SettingsSection::Cache, String::new());
            },
            |app| {
                app.settings_open
                    && app.settings_section == SettingsSection::Cache
                    && app.settings_query.is_empty()
            },
        ),
        (
            "back to music",
            |app, ctx, _| app.go_back(ctx),
            |app| !app.settings_open && app.page == MusicPage::Library,
        ),
        (
            "back",
            |app, ctx, _| app.step_back_page(ctx),
            |app| app.settings_open,
        ),
        (
            "forward",
            |app, ctx, _| app.go_forward(ctx),
            |app| !app.settings_open && app.page == MusicPage::Recent,
        ),
        (
            "an artist in the player",
            |app, ctx, page| app.navigate_music(ctx, page),
            |app| !app.settings_open && matches!(app.page, MusicPage::Artist(_)),
        ),
    ];
    for (name, leave, there) in ways {
        for changed in [false, true] {
            app.page = MusicPage::Library;
            app.back_history.clear();
            app.settings_open = true;
            app.settings_section = SettingsSection::Appearance;
            app.settings_query = "theme".into();
            app.forward_history = vec![NavigationLocation {
                page: MusicPage::Recent,
                tab: None,
                settings: false,
                section: SettingsSection::General,
                filter: String::new(),
            }];
            app.open_theme_editor(&ctx, None);
            if changed {
                app.theme_editor.as_mut().unwrap().name = "Dusk".into();
            }
            warm(&ctx, &mut app, size, &mut tick);
            leave(&mut app, &ctx, artist());
            if changed {
                assert!(app.settings_open && app.theme_editor.is_some(), "{name}");
                assert_eq!(app.forward_history.len(), 1, "{name}");
                // Stay forgets where it was going.
                let output = warm(&ctx, &mut app, size, &mut tick);
                let stay = account_ui_text_rect(&output, "Stay").expect(name);
                account_ui_click(&ctx, &mut app, size, &mut tick, stay.center());
                assert!(app.theme_editor.is_some() && app.theme_exit.is_none());
                warm(&ctx, &mut app, size, &mut tick);
                leave(&mut app, &ctx, artist());
                let output = warm(&ctx, &mut app, size, &mut tick);
                let sure = account_ui_text_rect(&output, "Leave").expect(name);
                account_ui_click(&ctx, &mut app, size, &mut tick, sure.center());
            }
            assert!(app.theme_editor.is_none(), "{name} changed={changed}");
            assert_eq!(crate::ui::palette::draft(), None, "{name}");
            assert!(there(&app), "{name} changed={changed}");
            assert!(app.saved_theme.is_none());
        }
    }
}

#[test]
fn the_settings_wait_behind_the_theme_editor_where_they_were_scrolled() {
    let ctx = egui::Context::default();
    let mut app = crate::app::tests::search_test_app(&ctx);
    app.language = Language::English;
    app.settings_open = true;
    app.settings_section = SettingsSection::Appearance;
    let size = egui::vec2(1120.0, 700.0);
    let mut tick = 0;
    warm(&ctx, &mut app, size, &mut tick);
    // A little further than the section's heading.
    for _ in 0..4 {
        account_ui_frame(
            &ctx,
            &mut app,
            size,
            &mut tick,
            vec![
                egui::Event::PointerMoved(egui::pos2(600.0, 400.0)),
                egui::Event::MouseWheel {
                    unit: egui::MouseWheelUnit::Point,
                    delta: egui::vec2(0.0, -20.0),
                    phase: egui::TouchPhase::Move,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
        );
    }
    for _ in 0..12 {
        warm(&ctx, &mut app, size, &mut tick);
    }
    let before = app.settings_scroll.position();
    assert!(before > 0.0);
    app.open_theme_editor(&ctx, None);
    warm(&ctx, &mut app, size, &mut tick);
    app.leave_theme_editor(&ctx);
    warm(&ctx, &mut app, size, &mut tick);
    assert!((app.settings_scroll.position() - before).abs() < 0.5);
}

#[test]
fn the_themes_folder_is_read_again_each_time_the_settings_are_opened() {
    let ctx = egui::Context::default();
    let mut app = crate::app::tests::search_test_app(&ctx);
    app.language = Language::English;
    let size = egui::vec2(1120.0, 850.0);
    let mut tick = 0;
    warm(&ctx, &mut app, size, &mut tick);
    assert_eq!(app.theme_reloads, 0);
    app.settings_open = true;
    warm(&ctx, &mut app, size, &mut tick);
    app.settings_section = SettingsSection::Appearance;
    warm(&ctx, &mut app, size, &mut tick);
    assert_eq!(app.theme_reloads, 1, "once per opening, not every frame");
    app.settings_open = false;
    warm(&ctx, &mut app, size, &mut tick);
    app.settings_open = true;
    warm(&ctx, &mut app, size, &mut tick);
    assert_eq!(app.theme_reloads, 2);
}

#[test]
fn changed_theme_files_are_read_once_they_settle_on_any_page() {
    let ctx = egui::Context::default();
    let mut app = crate::app::tests::search_test_app(&ctx);
    let changed = |app: &MusicApp| {
        app.theme_files_changed
            .store(true, std::sync::atomic::Ordering::Relaxed);
    };
    // A save is a few changes in a row: read once, after the last one.
    changed(&app);
    app.poll_theme_files(&ctx);
    std::thread::sleep(Duration::from_millis(200));
    changed(&app);
    app.poll_theme_files(&ctx);
    std::thread::sleep(Duration::from_millis(200));
    app.poll_theme_files(&ctx);
    assert_eq!(app.theme_reloads, 0, "still settling");
    std::thread::sleep(Duration::from_millis(150));
    app.poll_theme_files(&ctx);
    assert_eq!(app.theme_reloads, 1);
    app.poll_theme_files(&ctx);
    assert_eq!(app.theme_reloads, 1);
    assert!(!app.settings_open, "no need to open «Оформление»");
}

/// VK's limits have their own notice, and no notice speaks of the sign-in
/// unless signing in again is what helps.
#[test]
fn a_refused_like_says_whose_limit_it_is() {
    let ctx = egui::Context::default();
    let mut app = account_ui_app(&ctx, Language::English);
    app.page = MusicPage::Library;
    let size = egui::vec2(1120.0, 850.0);
    let mut tick = 0;
    for (error, title) in [
        (ApiError::TooOften, "VK asks to slow down"),
        (ApiError::Limited, "VK is limiting requests for now"),
        (ApiError::Temporary, "Could not update My music"),
        (ApiError::Network, "Could not update My music"),
    ] {
        app.like_error = Some(error.clone());
        let output = warm(&ctx, &mut app, size, &mut tick);
        assert!(account_ui_text_rect(&output, title).is_some(), "{error:?}");
        let message = error.localized(Language::English);
        assert!(account_ui_text_rect(&output, &message).is_some());
        assert!(!message.contains("sign") && !message.contains("account"));
    }
    app.like_error = None;
    app.track_menu_error = Some(ApiError::TooOften);
    let output = warm(&ctx, &mut app, size, &mut tick);
    assert!(account_ui_text_rect(&output, "VK asks to slow down").is_some());
    assert!(account_ui_text_rect(&output, "Could not complete the action").is_none());
}

#[test]
fn an_anti_bot_check_shows_the_pause_and_when_the_app_tries_again() {
    let ctx = egui::Context::default();
    let mut app = account_ui_app(&ctx, Language::English);
    app.page = MusicPage::Library;
    app.audio_error = Some(UiError::Music(ApiError::Limited));
    let size = egui::vec2(1120.0, 850.0);
    let mut tick = 0;
    crate::vk::api::hold_vk_for(None);
    let output = warm(&ctx, &mut app, size, &mut tick);
    assert!(account_ui_text_rect(&output, "Could not load music").is_some());
    assert!(account_ui_text_rect(&output, "VK is limiting requests for now").is_none());

    // VK sent the app to its check: the card says VK limits requests and
    // when the app tries again; there is nothing to click.
    crate::vk::api::hold_vk_for(Some(Duration::from_secs(4 * 60 + 52)));
    let output = warm(&ctx, &mut app, size, &mut tick);
    assert!(account_ui_text_rect(&output, "VK is limiting requests for now").is_some());
    assert!(account_ui_text_rect(&output, "Next try in 4:52").is_some());
    assert!(account_ui_text_rect(&output, "Could not load music").is_none());

    // Any other error keeps the usual card.
    app.audio_error = Some(UiError::Music(ApiError::Rejected));
    let output = warm(&ctx, &mut app, size, &mut tick);
    assert!(account_ui_text_rect(&output, "Could not load music").is_some());
    assert!(account_ui_text_rect(&output, "VK is limiting requests for now").is_none());
    crate::vk::api::hold_vk_for(None);
    app.vk_hold_seen = false;
}

#[test]
fn the_open_page_loads_again_by_itself_once_vk_s_pause_is_over() {
    let ctx = egui::Context::default();
    let mut app = crate::app::tests::search_test_app(&ctx);
    app.demo = false;
    app.session.as_mut().unwrap().music = Some(crate::vk::api::ApiClient::synthetic());
    app.page = MusicPage::Home;
    app.home_error = Some(ApiError::Limited);
    crate::vk::api::hold_vk_for(Some(Duration::from_secs(60)));
    app.follow_vk_hold(&ctx);
    assert!(app.vk_hold_seen && app.home_request.is_none());
    crate::vk::api::hold_vk_for(None);
    app.follow_vk_hold(&ctx);
    assert!(!app.vk_hold_seen);
    assert!(app.home_request.is_some() && app.home_error.is_none());

    // A page with nothing wrong is left as it is.
    app.home_request = None;
    app.vk_hold_seen = true;
    app.follow_vk_hold(&ctx);
    assert!(app.home_request.is_none());
}

#[test]
fn the_animations_section_turns_each_one_off_and_times_it() {
    use crate::ui::animations::{self, Kind};
    let ctx = egui::Context::default();
    let mut app = account_ui_app(&ctx, Language::English);
    app.settings_open = true;
    app.settings_section = SettingsSection::Animations;
    let size = egui::vec2(1120.0, 1500.0);
    let mut tick = 0;
    let output = warm(&ctx, &mut app, size, &mut tick);
    for kind in Kind::ALL {
        content_text(&output, kind.label(Language::English));
    }
    // Every adjustable one shows its length.
    let lengths = account_ui_shapes(&output)
        .into_iter()
        .filter(|shape| matches!(shape, egui::Shape::Text(text) if text.galley.text().starts_with("Length: ")))
        .count();
    assert_eq!(
        lengths,
        Kind::ALL.iter().filter(|kind| kind.timed()).count()
    );
    // The heart keeps its own length; the mix card has none.
    assert!(!Kind::MixCard.timed());
    // Shown as it is: opening the section neither rounds nor saves it.
    assert!(account_ui_text_rect(&output, "Length: 0.25 s").is_some());
    assert_eq!(animations::current(), animations::Settings::default());

    // The animated fullscreen background moved here from Interface.
    content_text(&output, "Animated fullscreen background");

    // Reset takes a changed length back to its own.
    let mut slower = animations::current();
    slower.set(Kind::Selection, animations::Setting { on: true, ms: 1000 });
    animations::apply(slower);
    let output = warm(&ctx, &mut app, size, &mut tick);
    assert!(account_ui_text_rect(&output, "Length: 1.00 s").is_some());
    let reset = account_ui_shapes(&output)
        .into_iter()
        .filter_map(|shape| match shape {
            egui::Shape::Text(text) if text.galley.text() == "Reset" => {
                Some(text.visual_bounding_rect().center())
            }
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(reset.len(), 1, "only the changed one offers Reset");
    account_ui_click(&ctx, &mut app, size, &mut tick, reset[0]);
    assert_eq!(animations::current(), animations::Settings::default());
    let output = warm(&ctx, &mut app, size, &mut tick);

    // Off, it finishes at once and its length is hidden.
    let switch = content_text(&output, Kind::Selection.label(Language::English)).center();
    account_ui_click(&ctx, &mut app, size, &mut tick, switch);
    let output = warm(&ctx, &mut app, size, &mut tick);
    assert!(!animations::on(Kind::Selection));
    assert_eq!(animations::seconds(Kind::Selection), None);
    assert!(account_ui_text_rect(&output, "Length: 0.25 s").is_none());
    assert!(!app.animations_save_failed);

    // Turned on, its length shows and the rows below move down: their
    // switches stay where they are, none seems to flick and come back.
    let mut off = animations::Settings::default();
    for kind in [Kind::AlbumCover, Kind::Selection] {
        off.set(
            kind,
            animations::Setting {
                on: false,
                ms: kind.default_ms(),
            },
        );
    }
    animations::apply(off);
    let output = warm(&ctx, &mut app, size, &mut tick);
    let switch = content_text(&output, Kind::AlbumCover.label(Language::English)).center();
    let clicked = account_ui_click(&ctx, &mut app, size, &mut tick, switch);
    assert!(animations::on(Kind::AlbumCover));
    let shapes = account_ui_shapes(&clicked);
    let pills: Vec<egui::Rect> = shapes
        .iter()
        .filter_map(|shape| match shape {
            egui::Shape::Rect(rect) if rect.rect.size() == egui::vec2(38.0, 22.0) => {
                Some(rect.rect)
            }
            _ => None,
        })
        .collect();
    let knobs: Vec<egui::Pos2> = shapes
        .iter()
        .filter_map(|shape| match shape {
            egui::Shape::Circle(circle) if circle.radius == 8.0 => Some(circle.center),
            _ => None,
        })
        .collect();
    let mut still = 0;
    for pill in &pills {
        if (pill.center().y - switch.y).abs() < 13.0 {
            continue;
        }
        let knob = knobs
            .iter()
            .find(|knob| pill.contains(**knob))
            .expect("a knob in every switch");
        let along = knob.x - pill.left();
        assert!(
            (along - 11.0).abs() < 0.5 || (along - 27.0).abs() < 0.5,
            "a switch below moves: {along}"
        );
        still += 1;
    }
    assert!(still >= Kind::ALL.len());
    animations::apply(animations::Settings::default());
}

#[test]
fn settings_search_finds_the_animations() {
    use crate::ui::settings_search::{Query, Setting};
    assert!(Query::new("анимации").matches(Setting::Animations));
    assert!(Query::new("animation speed").matches(Setting::Animations));
    assert!(!Query::new("анимации").matches(Setting::Equalizer));
}

#[test]
fn the_animated_background_is_under_animations_not_interface() {
    let ctx = egui::Context::default();
    let mut app = account_ui_app(&ctx, Language::English);
    app.settings_open = true;
    let size = egui::vec2(1120.0, 6000.0);
    let mut tick = 0;
    let output = warm(&ctx, &mut app, size, &mut tick);
    let background = content_text(&output, "Animated fullscreen background");
    let cover = content_text(&output, "Open fullscreen from the cover");
    let heading =
        |section: SettingsSection| content_text(&output, section.title(Language::English));
    assert!(cover.bottom() < heading(SettingsSection::Appearance).top());
    assert!(background.top() > heading(SettingsSection::Animations).bottom());
    assert!(background.bottom() < heading(SettingsSection::Playback).top());
}

#[test]
fn the_sections_are_one_page_that_their_menu_scrolls_and_follows() {
    let ctx = egui::Context::default();
    let mut app = account_ui_app(&ctx, Language::English);
    app.settings_open = true;
    let size = egui::vec2(1120.0, 850.0);
    let mut tick = 0;
    let title = |section: SettingsSection| section.title(Language::English);
    let menu = |output: &egui::FullOutput, section| {
        account_ui_shapes(output)
            .into_iter()
            .find_map(|shape| match shape {
                egui::Shape::Text(text)
                    if text.galley.text() == title(section) && text.pos.x < 252.0 =>
                {
                    Some(text.visual_bounding_rect().center())
                }
                _ => None,
            })
            .unwrap()
    };
    let output = warm(&ctx, &mut app, size, &mut tick);
    let top = content_text(&output, title(SettingsSection::General)).top();

    // A click glides there: on the way at first, then the heading is where
    // the first one was, and the section clicked is current all along.
    let playback = menu(&output, SettingsSection::Playback);
    account_ui_click(&ctx, &mut app, size, &mut tick, playback);
    let offset = |app: &MusicApp| app.settings_scroll.position();
    let early = offset(&app);
    for _ in 0..12 {
        account_ui_frame(&ctx, &mut app, size, &mut tick, Vec::new());
        assert!(app.settings_section == SettingsSection::Playback);
    }
    assert!(early < offset(&app) - 1.0, "it jumped instead of gliding");
    let output = warm(&ctx, &mut app, size, &mut tick);
    let heading = content_text(&output, title(SettingsSection::Playback));
    assert!((heading.top() - top).abs() < 1.5, "{heading:?} from {top}");

    // The last section is short: its place is the end of the page, and it
    // stays current there.
    let about = menu(&output, SettingsSection::About);
    account_ui_click(&ctx, &mut app, size, &mut tick, about);
    for _ in 0..15 {
        account_ui_frame(&ctx, &mut app, size, &mut tick, Vec::new());
    }
    assert!(app.settings_section == SettingsSection::About);

    // Scrolled by hand, the menu follows section by section to the top.
    let mut seen = vec![app.settings_section];
    let wheel = || {
        vec![
            egui::Event::PointerMoved(egui::pos2(600.0, 500.0)),
            egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: egui::vec2(0.0, 60.0),
                phase: egui::TouchPhase::Move,
                modifiers: egui::Modifiers::NONE,
            },
        ]
    };
    for _ in 0..200 {
        account_ui_frame(&ctx, &mut app, size, &mut tick, wheel());
        if seen.last() != Some(&app.settings_section) {
            seen.push(app.settings_section);
        }
    }
    seen.reverse();
    assert!(seen == SettingsSection::ALL);
    assert_eq!(offset(&app), 0.0);

    // A section chosen elsewhere is shown at once.
    app.settings_section = SettingsSection::Animations;
    let output = account_ui_frame(&ctx, &mut app, size, &mut tick, Vec::new());
    let heading = content_text(&output, title(SettingsSection::Animations));
    assert!((heading.top() - top).abs() < 1.5, "{heading:?} from {top}");
}

#[test]
fn the_page_at_start_sits_under_the_interface_language_and_opens_that_page() {
    let ctx = egui::Context::default();
    let mut app = account_ui_app(&ctx, Language::English);
    app.settings_open = true;
    app.settings_section = SettingsSection::General;
    let size = egui::vec2(1120.0, 950.0);
    let mut tick = 0;
    let output = warm(&ctx, &mut app, size, &mut tick);
    let language = content_text(&output, "Interface language");
    let start = content_text(&output, "Page at start");
    let tray = content_text(&output, "Minimize to system tray when closing");
    assert!(language.top() < start.top() && start.top() < tray.top());
    assert_eq!(app.start_page, preferences::StartPage::Home);
    // Found by its own words in the settings search.
    assert!(crate::ui::settings_search::Query::new("стартовая").matches(Setting::StartPage));
    assert!(MusicPage::start(preferences::StartPage::Home) == MusicPage::Home);
    assert!(MusicPage::start(preferences::StartPage::Library) == MusicPage::Library);
}

#[test]
fn changing_interface_language_updates_vk_user_agent_and_invalidates_vk_cached_views() {
    let ctx = egui::Context::default();
    let mut app = account_ui_app(&ctx, Language::Russian);
    assert_eq!(crate::vk::tokens::api_lang(), "ru");
    assert!(crate::vk::tokens::mobile_user_agent().ends_with("; VK; ru)"));

    app.home_requested = true;
    app.search.popular_requested = true;
    app.language = Language::English;
    app.apply_language();

    assert_eq!(crate::vk::tokens::api_lang(), "en");
    assert!(crate::vk::tokens::mobile_user_agent().ends_with("; VK; en)"));
    assert!(!app.home_requested);
    assert!(!app.search.popular_requested);
    assert!(app.details.is_empty());

    // Startup with English sets the English VK language before any requests.
    let _en_app = account_ui_app(&ctx, Language::English);
    assert_eq!(crate::vk::tokens::api_lang(), "en");
    assert!(crate::vk::tokens::mobile_user_agent().ends_with("; VK; en)"));
}

#[test]
fn about_links_to_the_licenses_beside_its_own() {
    for (language, label) in [
        (Language::Russian, "Лицензии компонентов"),
        (Language::English, "Third-party licenses"),
    ] {
        let ctx = egui::Context::default();
        let mut app = account_ui_app(&ctx, language);
        app.settings_open = true;
        app.settings_section = SettingsSection::About;
        app.settings_query = "gpl".into();
        let mut tick = 0;
        let size = egui::vec2(1120.0, 850.0);
        let mut output = egui::FullOutput::default();
        for _ in 0..4 {
            output = account_ui_frame(&ctx, &mut app, size, &mut tick, Vec::new());
        }
        let own = account_ui_text_rect(&output, "GPL-3.0-only").unwrap();
        let link = account_ui_text_rect(&output, label).unwrap();
        assert!(link.left() > own.right() && (link.center().y - own.center().y).abs() < 1.5);
    }
}
