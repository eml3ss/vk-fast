use super::*;
use crate::app::tests::{page, search_test_app};

/// VK's answer is there already.
fn answered(app: &mut MusicApp, result: Result<Vec<Track>, ApiError>) {
    let (sender, receiver) = mpsc::sync_channel(1);
    sender.send(result).unwrap();
    app.recents.request = Some(explore_app::Request {
        owner: app.session.as_ref().unwrap().profile.id,
        more: false,
        canceled: Arc::new(AtomicBool::new(false)),
        receiver,
    });
}

fn shown(app: &MusicApp) -> Vec<i64> {
    app.recent.iter().map(|track| track.id).collect()
}

#[test]
fn the_list_is_what_vk_says_and_a_failure_leaves_it() {
    let ctx = egui::Context::default();
    let mut app = search_test_app(&ctx);
    app.recent = page(2, &[1, 2]).items;
    answered(&mut app, Ok(page(3, &[7, 1, 8]).items));
    app.poll_recent(&ctx);
    assert_eq!(shown(&app), [7, 1, 8]);
    answered(&mut app, Err(ApiError::Network));
    app.poll_recent(&ctx);
    assert_eq!(shown(&app), [7, 1, 8], "what came before stays");
    assert!(app.recents.error.is_some());
    answered(&mut app, Ok(Vec::new()));
    app.poll_recent(&ctx);
    assert!(app.recent.is_empty() && app.recents.error.is_none());
    // Another account's answer is nobody's.
    answered(&mut app, Ok(page(1, &[9]).items));
    app.recents.request.as_mut().unwrap().owner += 1;
    app.poll_recent(&ctx);
    assert!(app.recent.is_empty() && app.recents.request.is_none());
}

#[test]
fn a_track_played_here_is_asked_of_vk_only_where_vk_is_told_of_it() {
    let ctx = egui::Context::default();
    let mut app = search_test_app(&ctx);
    app.demo = false;
    app.library.exhausted = true;
    app.page = MusicPage::Recent;
    app.recents.asked = true;
    app.share_listening = false;
    app.recent_played((42, 5));
    assert!(app.recents.again.is_none(), "VK does not know of it");
    app.share_listening = true;
    app.recent_played((42, 5));
    assert!(app.recent.is_empty(), "nothing is written down here");
    let at = app.recents.again.expect("the list is read again");
    app.drive_recent(&ctx);
    assert_eq!(app.recents.again, Some(at), "not at once");
    app.recents.again = Some(Instant::now());
    if app.search_ready() {
        app.drive_recent(&ctx);
        assert!(app.recents.again.is_none());
    }
}
