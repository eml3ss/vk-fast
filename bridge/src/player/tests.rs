use std::sync::Arc;

use vk_fast_core::{model::Profile, vk::tokens::TokenSession};

use super::*;

struct Quiet;
impl Events for Quiet {
    fn playback_changed(&self) {}
    fn signed_out(&self, _: String) {}
}

fn app() -> (Arc<VkFast>, Arc<Signed>) {
    let app = VkFast::new("0".into(), "en".into(), Arc::new(Quiet));
    let profile = Profile {
        id: 7,
        first_name: "Test".into(),
        last_name: "Listener".into(),
        avatar_url: None,
    };
    let tokens = TokenSession {
        access_token: zeroize::Zeroizing::new("vk1.a.synthetic".into()),
        exchange_token: None,
    };
    app.accept(&profile, tokens).expect("an account");
    let signed = app.signed().expect("the account just accepted");
    (app, signed)
}

fn track(owner_id: i64, id: i64, liked: Option<bool>) -> Track {
    Track {
        id,
        owner_id,
        artist: "Artist".into(),
        title: "Title".into(),
        subtitle: Some("Live".into()),
        duration: 100,
        url: None,
        cover_url: None,
        artists: Vec::new(),
        album: None,
        library_liked: liked,
        release_key: None,
        library_source_key: None,
        unavailable: None,
        added: None,
        explicit: false,
    }
}

#[test]
fn nothing_plays_before_signing_in() {
    let app = VkFast::new("0".into(), "en".into(), Arc::new(Quiet));
    let now = app.now();
    assert_eq!((now.song, now.status), (None, Status::Nothing));
    assert!(app.upcoming(10).is_empty());
    app.toggle();
    app.play_from("playlist:1_1".into(), 0);
}

#[test]
fn a_song_is_liked_by_what_vk_says_unless_changed_here() {
    let (_app, signed) = app();
    assert!(signed.song(&track(7, 1, None)).liked, "the listener's own");
    assert!(!signed.song(&track(5, 1, None)).liked);
    assert!(signed.song(&track(5, 1, Some(true))).liked);
    lock(&signed.likes).changed.insert((5, 1), false);
    let song = signed.song(&track(5, 1, Some(true)));
    assert!(!song.liked);
    assert_eq!(
        (song.id.as_str(), song.title.as_str()),
        ("5_1", "Title (Live)")
    );
}

#[test]
fn a_list_that_loads_late_does_not_replace_a_newer_one() {
    let (app, signed) = app();
    let (old, new) = (signed.claim(), signed.claim());
    signed.play_list(new, "new", vec![track(5, 2, None)], None, None);
    signed.play_list(old, "old", vec![track(5, 1, None)], None, None);
    let now = app.now();
    assert_eq!(now.from, "new");
    assert_eq!(now.song.expect("the newer list's track").id, "5_2");
    assert!(!now.endless);
}

#[test]
fn an_opened_page_plays_from_the_chosen_track() {
    let (app, signed) = app();
    let tracks = (1..=3).map(|id| track(5, id, None)).collect();
    lock(&signed.home).keep_page("page", tracks);
    app.play_from("page".into(), 1);
    assert_eq!(app.now().song.expect("the chosen track").id, "5_2");
    let next: Vec<_> = app
        .upcoming(10)
        .into_iter()
        .map(|next| next.song.id)
        .collect();
    assert_eq!(next, ["5_3"]);
    assert_eq!(app.song_before().expect("the track before").id, "5_1");
    app.play_before();
    assert_eq!(app.now().song.expect("the track before").id, "5_1");
}

#[test]
fn a_mix_is_endless_and_takes_shuffle_and_repeat_off() {
    let (app, signed) = app();
    app.set_shuffle(true);
    app.set_repeat(Repeat::One);
    let number = signed.claim();
    let mix = Some((MixSource::Own, true));
    signed.play_list(number, OWN_MIX, vec![track(5, 1, None)], None, mix);
    let now = app.now();
    assert!(now.endless);
    assert_eq!((now.shuffle, now.repeat), (false, Repeat::Off));
}

#[test]
fn a_mix_waits_longer_after_every_failure() {
    let waits: Vec<_> = (0..6).map(|attempt| pause(attempt).as_secs()).collect();
    assert_eq!(waits, [10, 20, 40, 80, 120, 120]);
}
