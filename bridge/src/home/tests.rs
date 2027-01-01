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
        kept.keep_page(&id.to_string(), Vec::new());
    }
    assert!(kept.pages.len() <= PAGES);
    assert!(kept.page(&PAGES.to_string()).is_some());
}
