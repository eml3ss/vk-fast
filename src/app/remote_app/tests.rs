use super::*;
use crate::app::tests::{
    account_ui_click, account_ui_frame, account_ui_text_rect, search_test_app,
};
use std::net::{Ipv4Addr, SocketAddrV4};

const SIZE: egui::Vec2 = egui::vec2(1200.0, 900.0);

fn phone(folder: &std::path::Path) -> Remote {
    Remote::start("Test phone", Kind::Phone, &folder.join("phone.json"), || {}).unwrap()
}

fn playing() -> Now {
    Now {
        track: Some(RemoteTrack {
            id: "one".into(),
            key: Some((-71, 901)),
            title: "Phone song".into(),
            artist: "Phone band".into(),
            cover_url: None,
            // Of no other track here.
            duration: 1234,
        }),
        playing: true,
        position: 50.0,
        volume: Some(0.5),
        shuffle: false,
        repeat: RepeatMode::Off,
    }
}

/// The application with the setting on, and a phone linked to it.
pub(crate) fn linked(ctx: &egui::Context, folder: &std::path::Path) -> (MusicApp, Remote) {
    let mut app = search_test_app(ctx);
    app.demo = false;
    app.language = Language::English;
    app.remote = State::new(true);
    let own = Remote::start(
        "Test computer",
        Kind::Computer,
        &folder.join("computer.json"),
        || {},
    )
    .unwrap();
    let phone = phone(folder);
    let address = SocketAddrV4::new(Ipv4Addr::LOCALHOST, own.port());
    phone.found(Some(own.id()), address);
    until("linked", || {
        !own.peers().is_empty() && !phone.peers().is_empty()
    });
    app.remote.service = Some(own);
    (app, phone)
}

#[track_caller]
pub(crate) fn until(what: &str, mut done: impl FnMut() -> bool) {
    let start = Instant::now();
    while !done() {
        assert!(start.elapsed() < Duration::from_secs(15), "never: {what}");
        thread::sleep(Duration::from_millis(5));
    }
}

/// Pairs the application with `phone`, both users agreeing.
pub(crate) fn pair(app: &mut MusicApp, phone: &Remote) {
    let own = app.remote.service.as_ref().unwrap();
    phone.pair(own.id());
    until("the code is there", || {
        let shown =
            |remote: &Remote| matches!(remote.peers()[0].pairing, Some(Pairing::Code { .. }));
        shown(phone) && shown(own)
    });
    phone.confirm(own.id());
    own.confirm(phone.id());
    until("paired", || {
        own.peers()[0].paired && phone.peers()[0].paired
    });
}

fn says(output: &egui::FullOutput, words: &str) -> Option<egui::Pos2> {
    account_ui_text_rect(output, words).map(|rect| rect.center())
}

/// Draws until `words` are on the screen and where they stand still.
#[track_caller]
fn see(ctx: &egui::Context, app: &mut MusicApp, tick: &mut u32, words: &str) -> egui::Pos2 {
    let mut before = None;
    for _ in 0..400 {
        app.poll_remote(ctx);
        let output = account_ui_frame(ctx, app, SIZE, tick, Vec::new());
        let at = says(&output, words);
        if let Some(at) = at.filter(|_| at == before) {
            return at;
        }
        before = at;
        thread::sleep(Duration::from_millis(5));
    }
    panic!("no {words:?}");
}

#[test]
fn a_phone_is_paired_by_its_code_and_controlled_from_the_list() {
    let ctx = egui::Context::default();
    let folder = tempfile::tempdir().unwrap();
    let (mut app, phone) = linked(&ctx, folder.path());
    let computer = app.remote.service.as_ref().unwrap().id().to_owned();
    let mut tick = 0;
    // The phone asks: the code comes up by itself.
    let output = account_ui_frame(&ctx, &mut app, SIZE, &mut tick, Vec::new());
    assert!(says(&output, "Test phone").is_none());
    phone.pair(&computer);
    see(&ctx, &mut app, &mut tick, "Test phone");
    let Some(Pairing::Code { code, .. }) = phone.peers().remove(0).pairing else {
        panic!("no code on the phone");
    };
    let shown = format!("{} {}", &code[..3], &code[3..]);
    see(&ctx, &mut app, &mut tick, &shown);
    let same = see(&ctx, &mut app, &mut tick, "It matches");
    account_ui_click(&ctx, &mut app, SIZE, &mut tick, same);
    see(
        &ctx,
        &mut app,
        &mut tick,
        "Now confirm the code on the other device.",
    );
    phone.confirm(&computer);
    see(&ctx, &mut app, &mut tick, "Nothing is playing");

    phone.publish(playing());
    see(&ctx, &mut app, &mut tick, "Phone song");
    see(&ctx, &mut app, &mut tick, "Phone band");
    let time = see(&ctx, &mut app, &mut tick, "20:34");
    // The list has grown upwards: all of it stands over the player.
    let volume_row = time.y + 74.0;
    assert!(volume_row < SIZE.y - 100.0, "{time:?}");
    // Along its track, and the button under it.
    let bar = time - egui::vec2(140.0, 0.0);
    account_ui_click(&ctx, &mut app, SIZE, &mut tick, bar);
    let mut asked = Vec::new();
    until("the seek comes", || {
        asked.extend(phone.take_commands().into_iter().map(|asked| asked.command));
        !asked.is_empty()
    });
    assert!(
        matches!(&asked[..], [Command::Seek { track, position }]
            if track == "one" && (300.0..900.0).contains(position)),
        "{asked:?}"
    );
    let button = egui::pos2(time.x - 137.0, time.y + 34.0);
    account_ui_click(&ctx, &mut app, SIZE, &mut tick, button);
    until(
        "the pause comes",
        || matches!(&phone.take_commands()[..], [asked] if matches!(asked.command, Command::Pause)),
    );
}

#[test]
fn a_paired_phone_controls_this_player_and_is_told_what_plays() {
    let ctx = egui::Context::default();
    let folder = tempfile::tempdir().unwrap();
    let (mut app, phone) = linked(&ctx, folder.path());
    let own = app.remote.service.as_ref().unwrap();
    let computer = own.id().to_owned();
    let mut track = demo_tracks().remove(0);
    track.duration = 200;
    app.playing = Some(track.clone());
    app.player.set_volume(0.5);
    // A stranger is told nothing.
    app.publish_remote();
    assert!(phone.peers()[0].now.is_none());

    pair(&mut app, &phone);
    let mut told = None;
    until("the track is told", || {
        app.publish_remote();
        told = phone.peers()[0].now.clone();
        told.is_some()
    });
    let told = told.unwrap();
    let seen = told.track.unwrap();
    assert_eq!(seen.title, track.display_title());
    assert_eq!((seen.duration, told.volume), (200, Some(0.5)));
    assert!(seen.cover_url.is_none_or(|url| url.starts_with("https://")));

    phone.send(&computer, Command::Volume(0.25));
    phone.send(&computer, Command::Repeat(RepeatMode::One));
    until("it is done", || {
        app.poll_remote(&ctx);
        app.play_order.repeat() == RepeatMode::One
    });
    assert_eq!(app.player.snapshot().volume, 0.25);
    app.volume_save_at = None;
}

#[test]
fn covers_of_own_files_stay_on_this_computer() {
    let snapshot = |cover: &str| Snapshot {
        track: Some(crate::platform::system_media::TrackMetadata {
            id: "id".into(),
            title: "Title".into(),
            artist: "Artist".into(),
            album: None,
            cover_url: Some(cover.into()),
            duration: None,
        }),
        ..Snapshot::default()
    };
    let cover = |url| told(snapshot(url), None).track.unwrap().cover_url;
    assert_eq!(cover("file:///music/cover.jpg"), None);
    let public = "https://images.example.test/cover.jpg";
    assert_eq!(cover(public).as_deref(), Some(public));
}

#[test]
fn the_button_is_there_only_while_it_is_wanted() {
    let ctx = egui::Context::default();
    let mut app = search_test_app(&ctx);
    app.language = Language::English;
    let mut tick = 0;
    for size in [egui::vec2(800.0, 540.0), SIZE] {
        let mut shapes = [0, 0];
        for (on, count) in [false, true].into_iter().zip(&mut shapes) {
            app.remote = State::new(on);
            account_ui_frame(&ctx, &mut app, size, &mut tick, Vec::new());
            let output = account_ui_frame(&ctx, &mut app, size, &mut tick, Vec::new());
            // What is drawn of the volume's side, all of it in the window.
            *count = output
                .shapes
                .iter()
                .filter(|shape| {
                    let place = shape.shape.visual_bounding_rect();
                    place.top() > size.y - 90.0 && place.left() > size.x * 0.6
                })
                .count();
        }
        assert!(shapes[1] > shapes[0], "{size:?}: {shapes:?}");
    }
}
