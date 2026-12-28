use super::*;
use crate::app::tests::{page, search_test_app};

fn row(id: i64) -> Track {
    let mut track = page(1, &[id]).items.remove(0);
    track.owner_id = 42;
    track.library_liked = Some(true);
    track
}

/// An app whose library has rows 1 to 4 while VK counts three, and where VK
/// lists what `listed` says.
fn asked(
    ctx: &egui::Context,
    listed: Result<&[i64], ApiError>,
) -> (MusicApp, mpsc::SyncSender<Result<HashSet<Key>, ApiError>>) {
    let mut app = search_test_app(ctx);
    app.library.tracks = (1..=4).map(row).collect();
    app.library.tracks[2].library_source_key = Some((-10, 30));
    app.library.total = Some(3);
    app.library.fresh_prefix = 4;
    let (sender, receiver) = mpsc::sync_channel(1);
    app.library_check.request = Some(Request {
        owner: 42,
        rows: app.library.tracks.iter().map(Track::key).collect(),
        canceled: Arc::new(AtomicBool::new(false)),
        receiver,
    });
    let listed = listed.map(|ids| ids.iter().map(|id| (42, *id)).collect());
    sender.send(listed).unwrap();
    (app, sender)
}

fn ids(app: &MusicApp) -> Vec<i64> {
    app.library.tracks.iter().map(|track| track.id).collect()
}

/// VK said a track was back and left it out: its row goes, and so do its
/// hearts in the player, Recent and on the track it was copied from.
#[test]
fn a_track_vk_does_not_list_is_not_liked_anywhere() {
    let ctx = egui::Context::default();
    let (mut app, _sender) = asked(&ctx, Ok(&[1, 2, 4]));
    let mut original = row(30);
    original.owner_id = -10;
    app.like_aliases.insert((-10, 30), (42, 3));
    app.recent = vec![original.clone(), row(4)];
    app.playing = Some(app.library.tracks[2].clone());
    assert!(app.track_is_liked(&original));
    app.check_library(&ctx);
    assert_eq!(ids(&app), [1, 2, 4]);
    assert_eq!(app.library.fresh_prefix, 3);
    let playing = app.playing.clone().unwrap();
    assert!(!app.track_is_liked(&playing));
    assert!(!app.track_is_liked(&app.recent[0]));
    assert!(app.track_is_liked(&app.recent[1]), "listed ones stay");
    // What plays goes on from its place.
    assert_eq!(app.play_queue.as_ref().unwrap().len(), 4);
}

#[test]
fn nothing_goes_without_the_whole_list_or_after_a_change() {
    let ctx = egui::Context::default();
    let (mut app, _sender) = asked(&ctx, Err(ApiError::Pagination));
    app.check_library(&ctx);
    assert_eq!(ids(&app), [1, 2, 3, 4]);

    // Added while VK was asked: the answer does not know of it.
    let (mut app, _sender) = asked(&ctx, Ok(&[1, 2, 4]));
    app.library.tracks.insert(0, row(9));
    app.check_library(&ctx);
    assert_eq!(ids(&app), [9, 1, 2, 4]);

    let (mut app, _sender) = asked(&ctx, Ok(&[1, 2, 4]));
    app.library_check.library_changed();
    app.check_library(&ctx);
    assert_eq!(ids(&app), [1, 2, 3, 4], "that answer is dropped");
}

#[test]
fn vk_is_asked_only_when_it_counts_fewer_and_once_the_library_has_settled() {
    let ctx = egui::Context::default();
    let mut app = search_test_app(&ctx);
    app.demo = false;
    // Unverified, so nothing reaches VK.
    app.session.as_mut().unwrap().music = Some(ApiClient::synthetic());
    app.library.tracks = (1..=4).map(row).collect();
    let asks = |app: &mut MusicApp| {
        app.check_library(&ctx);
        app.library_check.request.take().is_some()
    };
    app.library.total = None;
    assert!(!asks(&mut app), "VK has not counted yet");
    app.library.total = Some(4);
    assert!(!asks(&mut app));
    app.library.total = Some(3);
    app.library_check.library_changed();
    assert!(!asks(&mut app), "VK may be slow to list a new track");
    app.library_check.not_before = None;
    assert!(asks(&mut app));
    assert!(!asks(&mut app), "not again at once");
    app.library_check.not_before = None;
    app.library_check.checked = Some((3, 4));
    assert!(!asks(&mut app), "nor after a check that changed nothing");
}
