use super::*;

fn playlist(id: i64) -> AlbumRef {
    AlbumRef {
        id,
        owner_id: -7,
        title: format!("Playlist {id}"),
        access_key: Some("secret".into()),
        cover_url: None,
    }
}

#[test]
fn a_card_is_named_by_its_id_and_its_access_key_stays_here() {
    let mut kept = Kept::default();
    let home = kept.take(
        HomeCatalog {
            recent: Some(playlist(3)),
            ..HomeCatalog::default()
        },
        Vec::new(),
        |_| unreachable!("no songs here"),
    );
    let card = home.recent.expect("the recent playlist");
    assert_eq!(card.id, "playlist:-7_3");
    assert!(!format!("{card:?}").contains("secret"));
    let known = kept.playlist(&card.id).expect("the playlist of the card");
    assert_eq!(known.access_key.as_deref(), Some("secret"));
}

#[test]
fn a_genre_and_a_mood_with_one_id_are_two_mixes() {
    let tile = |option: &str| MixTile {
        id: "1".into(),
        title: option.into(),
        image_url: None,
        mix: CatalogMix::Common {
            options: vec![("additionals".into(), option.into())],
        },
    };
    let mut kept = Kept::default();
    let home = kept.take(
        HomeCatalog {
            genres: vec![tile("first")],
            moods: vec![tile("second")],
            ..HomeCatalog::default()
        },
        Vec::new(),
        |_| unreachable!("no songs here"),
    );
    let (genre, mood) = (&home.genres[0], &home.moods[0]);
    assert_ne!(genre.id, mood.id);
    assert_eq!(kept.mix(&genre.id), Some(tile("first").mix));
    assert_eq!(kept.mix(&mood.id), Some(tile("second").mix));
    assert_eq!(kept.mix("genre:2"), None);
}

#[test]
fn only_so_many_opened_pages_are_kept() {
    let mut kept = Kept::default();
    for id in 0..=PAGES {
        kept.keep_page(&id.to_string(), Opened::default());
    }
    assert!(kept.pages.len() <= PAGES);
    assert!(kept.page(&PAGES.to_string()).is_some());
}

#[test]
fn numbers_read_as_people_say_them() {
    let ru = Language::Russian;
    let songs = |number| count(ru, number, ["трек", "трека", "треков"], ["track", "tracks"]);
    let said = [1, 2, 5, 11, 12, 21, 104].map(songs);
    let right = [
        "1 трек",
        "2 трека",
        "5 треков",
        "11 треков",
        "12 треков",
        "21 трек",
        "104 трека",
    ];
    assert_eq!(said, right);
    let plays = [950, 1_200, 48_300, 3_400_000].map(|number| short(ru, number));
    assert_eq!(plays, ["950", "1,2 тыс.", "48 тыс.", "3,4 млн"]);
    let lengths = [20, 2_460, 7_500].map(|seconds| length(ru, seconds));
    assert_eq!(lengths, ["1 мин", "41 мин", "2 ч 5 мин"]);
    assert_eq!(short(Language::English, 1_200), "1.2K");
}

#[test]
fn for_you_stays_off_home() {
    let collection = |playlist_id: i64| HomeCollection {
        id: format!("7_{playlist_id}"),
        owner_id: 7,
        playlist_id,
        title: "List".into(),
        subtitle: String::new(),
        cover_url: None,
        access_key: None,
    };
    let home = Kept::default().take(
        HomeCatalog::default(),
        vec![collection(-41), collection(-21), collection(-24)],
        |_| unreachable!("no songs here"),
    );
    let ids: Vec<_> = home
        .collections
        .iter()
        .map(|card| card.id.as_str())
        .collect();
    assert_eq!(ids, ["playlist:7_-41", "playlist:7_-24"]);
}

#[test]
fn home_of_the_last_run_stays_until_vk_answers_and_where_it_does_not() {
    let card = |id: i64| HomeCollection {
        id: format!("-7_{id}"),
        owner_id: -7,
        playlist_id: id,
        title: "List".into(),
        subtitle: String::new(),
        cover_url: None,
        access_key: None,
    };
    let recent = |id: i64| HomeCatalog {
        recent: Some(playlist(id)),
        ..HomeCatalog::default()
    };
    let song = |_: &Track| unreachable!("no songs here");
    let mut kept = Kept::default();
    assert_eq!(kept.known(song), None);
    kept.recall(screen_cache::Home::of(&recent(3), &[card(4)]));
    let home = kept.known(song).expect("the page of the last run");
    let id = home.recent.expect("the recent playlist").id;
    assert_eq!((id.as_str(), home.collections.len()), ("playlist:-7_3", 1));
    // It can be opened, though its key is still to come.
    assert!(kept.playlist(&id).unwrap().access_key.is_none() && !kept.fresh);
    // VK gives one half: the other stays, on the disk too.
    let saved = kept.renew(Some(recent(3)), None);
    assert_eq!((saved.cards.len(), saved.recent.is_some()), (1, true));
    assert!(
        kept.known(song)
            .is_some_and(|home| home.collections.len() == 1)
    );
    assert!(kept.playlist(&id).unwrap().access_key.is_some() && kept.fresh);
    // A late reading of the disk does not bring the old page back.
    kept.recall(screen_cache::Home::of(&recent(9), &[]));
    let home = kept.known(song).expect("the new page");
    assert_eq!(home.recent.unwrap().id, "playlist:-7_3");
}
