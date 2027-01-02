//! The buttons beside a track follow the setting, and Download saves the
//! track into the chosen folder.
use super::*;
use crate::app::tests::{page, search_test_app};
use crate::ui::track_buttons::{Button, Set};

fn row(
    ctx: &egui::Context,
    app: &mut MusicApp,
    track: &Track,
    tick: &mut u32,
    events: Vec<egui::Event>,
) -> (egui::FullOutput, Option<TrackAction>) {
    *tick += 1;
    let mut action = None;
    let mut output = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(640.0, 120.0),
            )),
            time: Some(f64::from(*tick) * 0.1),
            focused: true,
            events,
            ..Default::default()
        },
        |ui| action = app.track_row(ui, track, 0, false, track_sort::Extra::default()),
    );
    output.textures_delta.clear();
    (output, action)
}

/// Clicks the button just left of the duration: the rightmost one shown.
fn click_last_button(
    ctx: &egui::Context,
    app: &mut MusicApp,
    track: &Track,
    tick: &mut u32,
) -> Option<TrackAction> {
    let (output, _) = row(ctx, app, track, tick, Vec::new());
    let duration = output
        .shapes
        .iter()
        .find_map(|shape| match &shape.shape {
            egui::Shape::Text(text) if text.galley.text() == track.duration_label() => {
                Some(egui::Rect::from_min_size(text.pos, text.galley.size()))
            }
            _ => None,
        })
        .expect("the duration");
    let at = duration.left_center() - egui::vec2(6.0 + 11.0, 0.0);
    let mut action = None;
    for pressed in [true, false] {
        let events = vec![
            egui::Event::PointerMoved(at),
            egui::Event::PointerButton {
                pos: at,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            },
        ];
        action = action.or(row(ctx, app, track, tick, events).1);
    }
    action
}

#[test]
fn a_rows_buttons_follow_the_setting_and_download_saves_into_the_folder() {
    let ctx = egui::Context::default();
    let mut app = search_test_app(&ctx);
    app.demo = false;
    let track = page(1, &[71]).items.remove(0);
    let mut tick = 0;
    // By default the heart sits next to the time (inactive without VK).
    assert!(!matches!(
        click_last_button(&ctx, &mut app, &track, &mut tick),
        Some(TrackAction::Menu(_, track_menu::Action::Download))
    ));
    // Only Download: it takes the heart's place, and the title gets the room.
    let only = Button::ALL.into_iter().fold(Set::LISTS, |set, button| {
        set.with(button, button == Button::Download)
    });
    app.track_buttons_lists = only;
    let three = Set::LISTS
        .with(Button::Dislike, true)
        .with(Button::Mix, true);
    assert_eq!(
        download_app::controls_width(three) - download_app::controls_width(only),
        2.0 * 28.0
    );
    let action = click_last_button(&ctx, &mut app, &track, &mut tick);
    assert!(matches!(
        &action,
        Some(TrackAction::Menu(clicked, track_menu::Action::Download)) if clicked.key() == track.key()
    ));

    // The download goes to the chosen folder; without a VK client or a
    // link of its own there is nothing to save, and nothing is written.
    let folder = tempfile::tempdir().unwrap();
    app.download_dir = folder.path().to_string_lossy().into_owned();
    assert_eq!(app.download_dir(), folder.path());
    app.handle_track_action(&ctx, action.unwrap());
    assert!(app.downloading(track.key()));
    for worker in std::mem::take(&mut app.workers) {
        worker.join().unwrap();
    }
    app.poll_downloads();
    assert!(!app.downloading(track.key()));
    assert_eq!(std::fs::read_dir(folder.path()).unwrap().count(), 0);
    let (notice, _) = app.track_menu_notice.clone().unwrap();
    assert_eq!(notice, "Could not download the track");

    // The default folder is the system's Downloads.
    app.download_dir.clear();
    assert_eq!(app.download_dir(), crate::audio::downloads::default_dir());
}

/// Only `button` beside the rows.
fn only(button: Button) -> Set {
    Set::from_bits(0).with(button, true)
}

#[test]
fn the_menus_other_items_work_as_buttons_beside_a_row() {
    let ctx = egui::Context::default();
    let mut app = search_test_app(&ctx);
    app.demo = false;
    // Unverified, so nothing reaches VK.
    app.session.as_mut().unwrap().music = Some(ApiClient::synthetic());
    let track = page(1, &[71]).items.remove(0);
    let mut tick = 0;
    for (button, expected) in [
        (Button::AddToQueue, track_menu::Action::AddToQueue),
        (Button::CopyLink, track_menu::Action::CopyLink),
    ] {
        app.track_buttons_lists = only(button);
        let action = click_last_button(&ctx, &mut app, &track, &mut tick);
        assert!(
            matches!(&action, Some(TrackAction::Menu(_, action)) if *action == expected),
            "{button:?}"
        );
    }

    // What to copy: a list opens, nothing happens yet.
    app.track_buttons_lists = only(Button::CopyDetails);
    assert!(click_last_button(&ctx, &mut app, &track, &mut tick).is_none());
    row(&ctx, &mut app, &track, &mut tick, Vec::new());
    let (output, _) = row(&ctx, &mut app, &track, &mut tick, Vec::new());
    let at = output
        .shapes
        .iter()
        .filter_map(|shape| match &shape.shape {
            egui::Shape::Text(text) if text.galley.text() == "Song title" => {
                Some(egui::Rect::from_min_size(text.pos, text.galley.size()).center())
            }
            _ => None,
        })
        .next_back()
        .expect("the list's item");
    let mut action = None;
    for pressed in [true, false] {
        let events = vec![
            egui::Event::PointerMoved(at),
            egui::Event::PointerButton {
                pos: at,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            },
        ];
        action = action.or(row(&ctx, &mut app, &track, &mut tick, events).1);
    }
    let expected = track_menu::Action::CopyDetails(track_menu::Detail::Title);
    assert!(matches!(&action, Some(TrackAction::Menu(_, action)) if *action == expected));
}

#[test]
fn lists_keep_no_place_for_buttons_their_rows_cannot_use() {
    let ctx = egui::Context::default();
    let mut app = search_test_app(&ctx);
    app.track_buttons_lists = Set::from_bits(u16::MAX);
    let wide = app.list_buttons(1200.0);
    assert!(!wide.has(Button::RemoveFromPlaylist), "not a playlist");
    assert_eq!(wide.count(), Button::ALL.len() - 1);
    let narrow = app.list_buttons(400.0);
    assert!(narrow.has(Button::Like) && narrow.count() < wide.count());
    app.page = MusicPage::LocalFiles;
    assert_eq!(
        app.list_buttons(1200.0),
        Set::from_bits(u16::MAX).for_track(true)
    );
}

#[test]
fn the_player_and_lists_choose_their_buttons_separately_in_settings() {
    let ctx = egui::Context::default();
    let mut app = search_test_app(&ctx);
    let mut tick = 0;
    let mut frame = |app: &mut MusicApp, events: Vec<egui::Event>| {
        tick += 1;
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(640.0, 700.0),
                )),
                time: Some(f64::from(tick) * 0.1),
                events,
                ..Default::default()
            },
            |ui| app.track_buttons_settings(ui),
        );
        output.textures_delta.clear();
        output
    };
    let output = frame(&mut app, Vec::new());
    let text = |label: &str| {
        output.shapes.iter().find_map(|shape| match &shape.shape {
            egui::Shape::Text(text) if text.galley.text() == label => {
                Some(egui::Rect::from_min_size(text.pos, text.galley.size()))
            }
            _ => None,
        })
    };
    let download = text("Download").expect("the Download row");
    let lists = text("In lists").expect("the lists column");
    // The check box in the Download row, centred under "In lists".
    let at = egui::pos2(lists.center().x, download.center().y);
    for pressed in [true, false] {
        frame(
            &mut app,
            vec![
                egui::Event::PointerMoved(at),
                egui::Event::PointerButton {
                    pos: at,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
        );
    }
    assert!(app.track_buttons_lists.has(Button::Download));
    assert!(
        !app.track_buttons_player.has(Button::Download),
        "only lists"
    );
    // A check box is the app's own: a rounded square, accent when on.
    let output = frame(&mut app, Vec::new());
    let boxes: Vec<_> = output
        .shapes
        .iter()
        .filter_map(|shape| match &shape.shape {
            egui::Shape::Rect(rect) if rect.rect.size() == egui::vec2(22.0, 22.0) => Some(rect),
            _ => None,
        })
        .collect();
    assert_eq!(boxes.len(), 2 * Button::ALL.len(), "two places");
    assert!(boxes.iter().all(|rect| rect.corner_radius == 7.0.into()));
}

#[test]
fn the_downloading_notice_stays_while_the_download_runs() {
    let ctx = egui::Context::default();
    let mut app = search_test_app(&ctx);
    let (sender, receiver) = mpsc::sync_channel(1);
    app.downloads.push(DownloadJob {
        stop: Cancellation::default(),
        key: (1, 2),
        receiver,
    });
    // Its 3 s are nearly over: pushed on while the download runs.
    let soon = Instant::now() + Duration::from_millis(100);
    app.track_menu_notice = Some(("Downloading the track…".into(), soon));
    app.poll_downloads();
    let (_, until) = app.track_menu_notice.clone().unwrap();
    assert!(until > Instant::now() + Duration::from_secs(2));
    // A newer notice is left as it is.
    app.track_menu_notice = Some(("Added to queue".into(), soon));
    app.poll_downloads();
    assert_eq!(app.track_menu_notice.clone().unwrap().1, soon);
    // Done: the result replaces it.
    app.track_menu_notice = Some(("Downloading the track…".into(), soon));
    sender.send(Err(())).unwrap();
    app.poll_downloads();
    let (notice, _) = app.track_menu_notice.clone().unwrap();
    assert_eq!(notice, "Could not download the track");
}

#[test]
fn a_whole_list_plays_next_in_order_and_downloads_or_stops_as_one() {
    let ctx = egui::Context::default();
    let mut app = search_test_app(&ctx);
    app.demo = false;
    // Unverified, so nothing reaches VK.
    app.session.as_mut().unwrap().music = Some(ApiClient::synthetic());
    let mut tracks = page(1, &[71, 72, 73, 74]).items;
    tracks[1].unavailable = Some(true);
    let keys = [tracks[0].key(), tracks[2].key(), tracks[3].key()];

    let more = app.more_view(&tracks, false);
    assert!(more.play_next && more.download && !more.downloading);
    let loading = app.more_view(&tracks, true);
    assert!(!loading.play_next && !loading.download);

    // The playable tracks, in the list's order.
    app.play_list_next(&ctx, &tracks);
    let queued: Vec<_> = app
        .play_order
        .queued()
        .iter()
        .map(|entry| entry.key)
        .collect();
    assert_eq!(queued, keys);
    assert!(keys.iter().all(|key| app.queued_tracks.contains_key(key)));
    let notice = app.track_menu_notice.clone().unwrap().0;
    assert_eq!(notice, "Playing next: 3 tracks");

    // One list, and the same tracks are not downloaded twice.
    let folder = tempfile::tempdir().unwrap();
    app.download_dir = folder.path().to_string_lossy().into_owned();
    app.download_list(&ctx, &tracks);
    assert_eq!(app.download_lists.len(), 1);
    assert!(keys.iter().all(|key| app.downloading(*key)));
    assert!(!app.downloading(tracks[1].key()));
    assert!(app.more_view(&tracks, false).downloading);
    app.download_list(&ctx, &tracks);
    assert_eq!(app.download_lists.len(), 1);
    // Another list's menu does not stop this one.
    app.stop_download_list(&page(1, &[90]).items);
    assert!(app.more_view(&tracks, false).downloading);
    for worker in std::mem::take(&mut app.workers) {
        worker.join().unwrap();
    }
    app.poll_downloads();
    assert!(app.download_lists.is_empty());
    // Nothing could be had without VK, and it says so.
    let notice = app.track_menu_notice.clone().unwrap().0;
    assert_eq!(notice, "Tracks downloaded: 0 / 3");
    assert_eq!(std::fs::read_dir(folder.path()).unwrap().count(), 0);

    app.download_list(&ctx, &tracks);
    app.stop_download_list(&tracks);
    assert!(!app.more_view(&tracks, false).downloading);
    for worker in std::mem::take(&mut app.workers) {
        worker.join().unwrap();
    }
    app.poll_downloads();
    let notice = app.track_menu_notice.clone().unwrap().0;
    assert_eq!(notice, "Download stopped: 0 / 3");
}

/// Quitting does not wait for a file that is still coming.
#[test]
fn the_application_exits_without_finishing_a_download() {
    let ctx = egui::Context::default();
    let mut app = search_test_app(&ctx);
    let stop = Cancellation::default();
    let (_sender, receiver) = mpsc::sync_channel(1);
    app.downloads.push(DownloadJob {
        key: (42, 1),
        receiver,
        stop: stop.clone(),
    });
    drop(app);
    assert!(stop.is_canceled());
}

#[test]
fn a_row_dragged_in_settings_changes_the_order_of_the_buttons_and_clicks_still_check() {
    let ctx = egui::Context::default();
    let mut app = search_test_app(&ctx);
    let mut tick = 0;
    let mut frame = |app: &mut MusicApp, at: egui::Pos2, pressed: Option<bool>| {
        tick += 1;
        let mut events = vec![egui::Event::PointerMoved(at)];
        events.extend(pressed.map(|pressed| egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        }));
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(640.0, 700.0),
            )),
            time: Some(f64::from(tick) * 0.1),
            events,
            ..Default::default()
        };
        let mut output = ctx.run_ui(input, |ui| app.track_buttons_settings(ui));
        output.textures_delta.clear();
        output
            .shapes
            .iter()
            .filter_map(|shape| match &shape.shape {
                egui::Shape::Text(text) => Some((
                    text.galley.text().to_owned(),
                    egui::Rect::from_min_size(text.pos, text.galley.size()).center(),
                )),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    let text = |rows: &[(String, egui::Pos2)], label: &str| {
        rows.iter().find(|(text, _)| text == label).unwrap().1
    };
    let nowhere = egui::pos2(600.0, 690.0);
    let rows = frame(&mut app, nowhere, None);
    let (from, first) = (text(&rows, "Download"), text(&rows, "Add to My music"));
    frame(&mut app, from, None);
    frame(&mut app, from, Some(true));
    // Aside of the list too: the row stays in the hand.
    let over = egui::pos2(600.0, first.y - 4.0);
    frame(&mut app, from - egui::vec2(0.0, 20.0), None);
    let rows = frame(&mut app, over, None);
    assert!(
        (text(&rows, "Download").y - over.y).abs() < 2.0,
        "it follows"
    );
    frame(&mut app, over, Some(false));
    let mut expected = vec![Button::Download];
    expected.extend(
        Button::ALL
            .into_iter()
            .filter(|button| *button != Button::Download),
    );
    assert_eq!(app.track_button_order.to_vec(), expected);
    assert_eq!(app.track_buttons_player, Set::PLAYER, "nothing was checked");
    let mut rows = frame(&mut app, nowhere, None);
    for _ in 0..4 {
        rows = frame(&mut app, nowhere, None);
    }
    assert!((text(&rows, "Download").y - first.y).abs() < 1.0);
    assert!(text(&rows, "Add to My music").y > first.y + 20.0);
    // What fits a narrow list follows the order.
    app.track_buttons_lists = Set::from_bits(u16::MAX);
    assert!(app.list_buttons(270.0).has(Button::Download));
    assert_eq!(app.list_buttons(270.0).count(), 1);
}
