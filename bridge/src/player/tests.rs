use std::sync::Arc;

use vk_fast_core::{model::Profile, vk::tokens::TokenSession};

use super::*;

struct Quiet;
impl Events for Quiet {
    fn playback_changed(&self) {}
    fn page_changed(&self, _: String) {}
    fn signed_out(&self, _: String) {}
}

pub(crate) fn app() -> (Arc<VkFast>, Arc<Signed>) {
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

pub(crate) fn track(owner_id: i64, id: i64, liked: Option<bool>) -> Track {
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

pub(crate) fn page(ids: std::ops::RangeInclusive<i64>) -> crate::home::Opened {
    let mut page = crate::home::Opened::default();
    page.tracks = ids.map(|id| track(5, id, None)).collect();
    page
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
    signed.play_list(new, "new", vec![track(5, 2, None)], None, None, false);
    signed.play_list(old, "old", vec![track(5, 1, None)], None, None, false);
    let now = app.now();
    assert_eq!(now.from, "new");
    assert_eq!(now.song.expect("the newer list's track").id, "5_2");
    assert!(!now.endless);
}

#[test]
fn what_plays_says_where_it_plays_from() {
    let (app, signed) = app();
    lock(&signed.home).keep_page(
        "library",
        crate::home::Opened::named("Mine", vec![track(5, 1, None)]),
    );
    app.play_songs("library".into(), vec!["5_1".into()], Some(0));
    let now = app.now();
    assert_eq!(
        (now.from.as_str(), now.from_title.as_str()),
        ("library-part", "Mine")
    );
}

#[test]
fn an_opened_page_plays_from_the_chosen_track() {
    let (app, signed) = app();
    lock(&signed.home).keep_page("page", page(1..=3));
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
    let mix = Some(MixSource::Own(None));
    signed.play_list(number, OWN_MIX, vec![track(5, 1, None)], None, mix, true);
    let now = app.now();
    assert!(now.endless);
    assert_eq!((now.shuffle, now.repeat), (false, Repeat::Off));
}

#[test]
fn a_mix_waits_longer_after_every_failure() {
    let waits: Vec<_> = (0..6).map(|attempt| pause(attempt).as_secs()).collect();
    assert_eq!(waits, [10, 20, 40, 80, 120, 120]);
}

#[test]
fn a_song_of_a_page_can_be_put_next_or_last() {
    let (app, signed) = app();
    lock(&signed.home).keep_page("page", page(1..=4));
    lock(&signed.home).keep_page("other", page(8..=9));
    app.play_from("page".into(), 1);
    app.play_next("other".into(), 0);
    app.play_last("other".into(), 1);
    app.play_next("other".into(), 7);
    let next = app.upcoming(10);
    let ids: Vec<_> = next.iter().map(|next| next.song.id.as_str()).collect();
    assert_eq!(ids, ["5_8", "5_3", "5_4", "5_9"]);
}

#[test]
fn a_playing_page_goes_on_with_the_songs_that_come_later() {
    let (app, signed) = app();
    let number = signed.claim();
    signed.play_list(number, "page", vec![track(5, 1, None)], None, None, true);
    signed.grow_list("other", vec![track(5, 2, None)], true);
    assert!(app.upcoming(10).is_empty());
    signed.grow_list("page", vec![track(5, 3, None)], false);
    assert_eq!(app.upcoming(10)[0].song.id, "5_3");
}

/// Runs a call the screens would await.
pub(crate) fn wait<T>(call: impl Future<Output = T>) -> T {
    let mut call = std::pin::pin!(call);
    let mut context = std::task::Context::from_waker(std::task::Waker::noop());
    loop {
        if let std::task::Poll::Ready(result) = call.as_mut().poll(&mut context) {
            return result;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
}

#[test]
fn a_song_on_a_card_plays_with_the_rest_of_its_playlist() {
    let (app, signed) = app();
    lock(&signed.home).keep_page("page", page(1..=4));
    wait(app.play_page_from("page".into(), "5_3".into())).expect("an opened page");
    assert_eq!(app.now().song.expect("the chosen song").id, "5_3");
    assert_eq!(app.upcoming(10).len(), 1);
    wait(app.play_page_from("page".into(), "5_9".into())).expect("an opened page");
    assert_eq!(app.now().song.expect("the first song").id, "5_1");
}

#[test]
fn a_queued_song_added_by_hand_moves_and_one_of_the_list_plays_twice() {
    let (app, signed) = app();
    lock(&signed.home).keep_page("page", page(1..=3));
    app.play_from("page".into(), 0);
    let ids = || {
        let next = app.upcoming(9).into_iter().map(|next| next.song.id);
        next.collect::<Vec<_>>()
    };
    app.queue_next(Some(1));
    assert_eq!(ids(), ["5_3", "5_2", "5_3"]);
    app.queue_last(Some(0));
    assert_eq!(ids().len(), 3, "the added one moved");
}
