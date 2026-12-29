use super::*;
use serde_json::json;

fn audio(owner: i64, id: i64, title: &str) -> Value {
    json!({
        "owner_id": owner, "id": id, "title": title, "artist": "Synthetic Artist",
        "duration": 120, "url": format!("https://audio.example.test/{owner}_{id}.mp3"),
        "access_key": "synthetic"
    })
}

fn catalog() -> Value {
    json!({
        "audios": [audio(7, 1, "First"), audio(7, 2, "Second"), audio(7, 3, "Third"), audio(7, 4, "Fourth")],
        "playlists": [{"owner_id": 7, "id": 36, "title": "Friend list", "access_key": "synthetic-key"}],
        "profiles": [{"id": 7, "first_name": "Synthetic", "last_name": "Friend",
                      "photo_50": "https://images.example.test/friend.jpg"}],
        "recommended_playlists": [{
            "owner_id": 7, "id": 36, "percentage": 0.96, "color": "#3681FF",
            "cover": "https://images.example.test/cover.png",
            "audios": ["7_1", "7_2", "7_3", "7_4"]
        }],
        "catalog": {
            "default_section": "home",
            "sections": [
                {"id": "other", "blocks": []},
                {"id": "home", "blocks": [
                    {"data_type": "none", "layout": {"name": "header_extended", "title": "Anything"}},
                    {"data_type": "action", "meta": {"anchor": "genres"}, "layout": {"name": "crop_slider"},
                     "actions": [
                        {"action": {"type": "play_vk_mix"}, "id": "pop_genre", "title": "Поп",
                         "mix_id": "common", "mix_options": "{\"additionals\":[\"pop\"]}"},
                        {"action": {"type": "play_vk_mix"}, "id": "pop_genre", "title": "Duplicate",
                         "mix_id": "common", "mix_options": "{\"additionals\":[\"pop\"]}"},
                        {"action": {"type": "open_url"}, "id": "link", "title": "Not a mix",
                         "mix_id": "common", "mix_options": "{\"additionals\":[\"x\"]}"},
                        {"action": {"type": "play_vk_mix"}, "id": "bad", "title": "Injected",
                         "mix_id": "common", "mix_options": "{\"additionals\":[\"a\\\"b\"]}"}
                     ]},
                    {"data_type": "action", "meta": {"anchor": "vibes"}, "layout": {"name": "crop_slider"},
                     "actions": [{"action": {"type": "play_vk_mix"}, "id": "happy_vibe", "title": "Радостно",
                                  "mix_id": "common", "mix_options": "{\"vibes\":[\"happy\"]}",
                                  "images": [{"url": "http://example.com/plain.png", "width": 608, "height": 145},
                                             {"url": "https://example.com/small.png", "width": 150, "height": 36},
                                             {"url": "https://example.com/card.png", "width": 608, "height": 145}]}]},
                    {"data_type": "music_recommended_playlists", "meta": {"anchor": "listenothers"},
                     "playlists_ids": ["7_36", "7_99"]},
                    {"data_type": "action", "layout": {"name": "large_slider", "style": "artist_mix"},
                     "actions": [{"action": {"type": "play_vk_mix", "style": "artist_mix"},
                                  "entity_id": "3424231346320955355", "title": "Synthetic Artist",
                                  "description": "A, B, C", "mix_id": "artist_mix",
                                  "images": [{"width": 320, "height": 392, "url": "https://images.example.test/background.jpg"}],
                                  "foreground_images": [
                                    {"width": 72, "height": 72, "url": "https://images.example.test/72.jpg"},
                                    {"width": 240, "height": 240, "url": "https://images.example.test/240.jpg"},
                                    {"width": 1080, "height": 1080, "url": "https://images.example.test/1080.jpg"}]}]}
                ]}
            ]
        }
    })
}

#[test]
fn catalog_blocks_are_recognized_by_vk_metadata_and_validated() {
    let (catalog, streams) = parse_home_catalog(&catalog()).unwrap();
    assert_eq!(
        catalog.genres,
        [MixTile {
            id: "pop_genre".into(),
            title: "Поп".into(),
            image_url: None,
            mix: CatalogMix::Common {
                options: vec![("additionals".into(), "pop".into())]
            },
        }]
    );
    assert_eq!(catalog.moods.len(), 1);
    assert_eq!(catalog.moods[0].title, "Радостно");
    assert_eq!(
        catalog.moods[0].image_url.as_deref(),
        Some("https://example.com/card.png"),
        "the sharp HTTPS picture, not a plain HTTP or tiny one"
    );
    let friend = &catalog.friends[..];
    assert_eq!(friend.len(), 1, "an unknown playlist id is skipped");
    assert_eq!(friend[0].playlist.title, "Friend list");
    assert_eq!(
        friend[0].playlist.access_key.as_deref(),
        Some("synthetic-key")
    );
    assert_eq!(friend[0].owner_name, "Synthetic Friend");
    assert_eq!(friend[0].match_percent, Some(96));
    assert_eq!(friend[0].color, Some([0x36, 0x81, 0xFF]));
    assert_eq!(
        friend[0].tracks.iter().map(Track::key).collect::<Vec<_>>(),
        [(7, 1), (7, 2), (7, 3)]
    );
    assert_eq!(catalog.artist_mixes.len(), 1);
    assert_eq!(
        catalog.artist_mixes[0].photo_url.as_deref(),
        Some("https://images.example.test/240.jpg")
    );
    assert_eq!(
        catalog.artist_mixes[0].background_url.as_deref(),
        Some("https://images.example.test/background.jpg")
    );
    assert!(streams.contains_key(&(7, 1)));
}

#[test]
fn the_album_played_lately_is_taken_from_vks_shortcuts() {
    let link = |id: &str, name: &str, url: &str| {
        json!({"id": id, "analytic_name": name, "url": url, "title": "Synthetic album",
               "image": [{"url": "https://images.example.test/album.jpg", "width": 1200, "height": 1200}]})
    };
    let reply = |links: Vec<Value>| {
        let ids: Vec<Value> = links.iter().map(|link| link["id"].clone()).collect();
        json!({
            "links": links,
            "catalog": {"default_section": "home", "sections": [{"id": "home", "blocks": [
                {"data_type": "links", "layout": {"name": "featured_list"}, "links_ids": ids}
            ]}]}
        })
    };
    let lists = [
        link("a", "year_results", "https://vk.ru/app1?ref=block_general"),
        link("b", "collection", "https://vk.ru/audio?catalog=my_audios"),
        link("c", "recent_tracks", "https://vk.ru/audio?section=recent"),
    ];
    let mut links = lists.to_vec();
    links.push(link(
        "d",
        "recent",
        "https://vk.ru/music/playlist/-2000123_456_0a1b2c",
    ));
    let recent = parse_home_catalog(&reply(links)).unwrap().0.recent;
    assert_eq!(
        recent,
        Some(AlbumRef {
            id: 456,
            owner_id: -2000123,
            title: "Synthetic album".into(),
            access_key: Some("0a1b2c".into()),
            cover_url: Some("https://images.example.test/album.jpg".into()),
        })
    );
    // The lists have cards of their own, and other sites never become one.
    let mut links = lists.to_vec();
    links.push(link(
        "d",
        "recent",
        "https://example.com/music/playlist/-1_2",
    ));
    assert_eq!(parse_home_catalog(&reply(links)).unwrap().0.recent, None);
}

#[test]
fn mix_requests_match_the_first_party_player() {
    let genre = CatalogMix::Common {
        options: vec![("additionals".into(), "pop".into())],
    };
    assert_eq!(
        genre.params(3_342_033_616_310),
        [
            ("mix_id", "common".to_owned()),
            (
                "options",
                r#"{"id":3342033616310,"additionals":["pop"]}"#.to_owned()
            )
        ]
    );
    let artist = CatalogMix::Artist {
        entity_id: "3424231346320955355".into(),
    };
    assert_eq!(
        artist.params(1),
        [
            ("mix_id", "artist_mix".to_owned()),
            ("entity_id", "3424231346320955355".to_owned())
        ]
    );
    assert_eq!(mix_options(r#"{"id":["x"]}"#), None);
    assert_eq!(mix_options(r#"{"vibes":"happy"}"#), None);
    assert_eq!(mix_options("[]"), None);
}

#[test]
fn a_catalog_without_sections_is_a_format_error() {
    assert!(matches!(
        parse_home_catalog(&json!({"audios": []})),
        Err(ApiError::Format)
    ));
    let (empty, _) =
        parse_home_catalog(&json!({"catalog": {"sections": [{"id": "x", "blocks": []}]}})).unwrap();
    assert!(empty.is_empty());
}

#[test]
fn home_collections_extract_catalog_playlists_and_skip_friend_duplicates() {
    let mut data = catalog();
    data["playlists"].as_array_mut().unwrap().push(json!({
        "owner_id": -2000123,
        "id": 99,
        "title": "Daily Mix",
        "subtitle": "Updated today",
        "access_key": "synthetic-key-99",
        "photo": {"photo_300": "https://images.example.test/daily.jpg"}
    }));
    data["catalog"]["sections"][1]["blocks"]
        .as_array_mut()
        .unwrap()
        .push(json!({
            "data_type": "music_playlists",
            "playlists_ids": ["-2000123_99"]
        }));
    let parsed = parse_home_collections(&data).expect("home collections");
    assert_eq!(parsed.collections.len(), 1);
    let first = &parsed.collections[0];
    assert_eq!(first.owner_id, -2000123);
    assert_eq!(first.playlist_id, 99);
    assert_eq!(first.title, "Daily Mix");
    assert_eq!(first.subtitle, "Updated today");
    assert_eq!(
        first.access_key.as_deref().map(String::as_str),
        Some("synthetic-key-99")
    );
    assert!(first.cover_url.is_some());
    assert!(parsed.streams.contains_key(&(7, 1)));
}

#[test]
fn home_collections_picks_only_recomms_slider_and_prefers_tall_photo_1200() {
    let data = json!({
        "playlists": [
            {
                "owner_id": 7, "id": -24, "title": "Открытия", "subtitle": "В вашем вкусе",
                "type": "generated", "access_key": "k24",
                "photo": {
                    "photo_600": "https://images.example.test/discovery-600.jpg",
                    "photo_1200": "https://images.example.test/discovery-1200.jpg"
                }
            },
            {
                "owner_id": -2000100, "id": 500, "title": "New Album", "type": "album",
                "photo": {"photo_1200": "https://images.example.test/album.jpg"}
            },
            {
                "owner_id": -2000200, "id": 600, "title": "Editorial", "type": "ugc",
                "photo": {"photo_1200": "https://images.example.test/editorial.jpg"}
            }
        ],
        "catalog": {
            "default_section": "main",
            "sections": [{
                "id": "main",
                "blocks": [
                    {"data_type": "music_playlists", "layout": {"name": "large_slider"}, "playlists_ids": ["-2000100_500"]},
                    {"data_type": "music_playlists", "layout": {"name": "recomms_slider"}, "playlists_ids": ["7_-24"]},
                    {"data_type": "music_playlists", "layout": {"name": "large_slider"}, "playlists_ids": ["-2000200_600"]}
                ]
            }]
        }
    });
    let parsed = parse_home_collections(&data).expect("collections");
    assert_eq!(parsed.collections.len(), 1);
    assert_eq!(parsed.collections[0].title, "Открытия");
    assert_eq!(
        parsed.collections[0].cover_url.as_deref(),
        Some("https://images.example.test/discovery-1200.jpg"),
        "photo_1200 keeps the tall 594x720 card aspect ratio"
    );
}

#[test]
fn a_seasonal_collection_stays_before_the_personal_one() {
    let order = |slider: &[i64]| {
        let playlist = |id: &i64| json!({"owner_id": 42, "id": id, "title": id.to_string()});
        let reply = json!({
            "playlists": slider.iter().map(playlist).collect::<Vec<_>>(),
            "catalog": {"default_section": "main", "sections": [{"id": "main", "blocks": [{
                "data_type": "music_playlists",
                "layout": {"name": "recomms_slider"},
                "playlists_ids": slider.iter().map(|id| format!("42_{id}")).collect::<Vec<_>>(),
            }]}]}
        });
        let canceled = AtomicBool::new(false);
        let answer = |method: &str| match method {
            "catalog.getAudio" => Ok(reply.clone()),
            _ => Ok(playlist(&-21)),
        };
        verified_client()
            .home_with(
                42,
                &canceled,
                &canceled,
                |_| {},
                |_, method, _, _| answer(method),
            )
            .expect("collections")
            .iter()
            .map(|collection| collection.playlist_id)
            .collect::<Vec<_>>()
    };
    assert_eq!(order(&[-41, -24, -23, -25]), [-41, -21, -24, -23, -25]);
    assert_eq!(order(&[-24, -23]), [-21, -24, -23]);
    // Wherever VK names either of them.
    assert_eq!(order(&[-41, -21, -24]), [-41, -21, -24]);
    assert_eq!(order(&[-24, -41, -23]), [-41, -21, -24, -23]);
    // Another season VK leads with; a new usual one is not taken for it.
    assert_eq!(order(&[-45, -24]), [-45, -21, -24]);
    assert_eq!(order(&[-24, -30]), [-21, -24, -30]);
}

/// A Home reply with both parts: blocks and one collection.
fn home_reply() -> Value {
    let mut reply = catalog();
    let playlist = json!({"owner_id": -2000123, "id": 99, "title": "Daily Mix"});
    reply["playlists"].as_array_mut().unwrap().push(playlist);
    let block = json!({"data_type": "music_playlists", "playlists_ids": ["-2000123_99"]});
    reply["catalog"]["sections"][1]["blocks"]
        .as_array_mut()
        .unwrap()
        .push(block);
    reply
}

fn verified_client() -> ApiClient {
    let client = ApiClient::synthetic();
    client.accept_profile(42).unwrap();
    client
}

#[test]
fn one_request_fills_the_blocks_first_and_then_the_collections() {
    let client = verified_client();
    let canceled = AtomicBool::new(false);
    let blocks = std::cell::RefCell::new(None);
    let mut asked = Vec::new();
    let collections = client
        .home_with(
            42,
            &canceled,
            &canceled,
            |catalog| *blocks.borrow_mut() = Some(catalog),
            |_, method, params, _| {
                asked.push(method);
                match method {
                    "catalog.getAudio" => {
                        assert_eq!(params, [("need_blocks", "1".to_owned())]);
                        Ok(home_reply())
                    }
                    "audio.getPlaylistById" => {
                        assert!(blocks.borrow().is_some(), "the blocks do not wait for it");
                        Ok(json!({"owner_id": 42, "id": -21, "title": "For you"}))
                    }
                    _ => panic!("unexpected request {method}"),
                }
            },
        )
        .expect("collections");
    assert_eq!(asked, ["catalog.getAudio", "audio.getPlaylistById"]);
    assert_eq!(
        collections
            .iter()
            .map(|collection| collection.title.as_str())
            .collect::<Vec<_>>(),
        ["For you", "Daily Mix"]
    );
    let blocks = blocks.into_inner().unwrap().expect("blocks");
    assert_eq!((blocks.genres.len(), blocks.moods.len()), (1, 1));
    assert!(
        client.state.lock().unwrap().streams.contains_key(&(7, 1)),
        "previews become playable"
    );
}

#[test]
fn giving_up_the_collections_keeps_the_blocks_that_came_with_them() {
    let client = verified_client();
    let (reply_canceled, canceled) = (AtomicBool::new(false), AtomicBool::new(false));
    let mut blocks = None;
    let result = client.home_with(
        42,
        &reply_canceled,
        &canceled,
        |catalog| blocks = Some(catalog),
        |_, method, _, request_canceled| {
            assert_eq!(method, "catalog.getAudio", "nothing more is asked");
            // A collection was opened while VK was answering.
            canceled.store(true, Ordering::Release);
            assert!(!request_canceled.load(Ordering::Acquire));
            Ok(home_reply())
        },
    );
    assert!(matches!(result, Err(ApiError::Canceled)));
    assert_eq!(blocks.unwrap().expect("blocks").genres.len(), 1);
}

#[test]
fn a_failed_home_request_reaches_both_parts_and_a_missing_for_you_neither() {
    let client = verified_client();
    let canceled = AtomicBool::new(false);
    for error in [ApiError::Temporary, ApiError::Expired] {
        let mut blocks = None;
        let result = client.home_with(
            42,
            &canceled,
            &canceled,
            |catalog| blocks = Some(catalog),
            |_, _, _, _| Err(error.clone()),
        );
        assert_eq!(result.err(), Some(error.clone()));
        assert_eq!(blocks.unwrap().err(), Some(error));
    }
    let mut blocks = None;
    let collections = client
        .home_with(
            42,
            &canceled,
            &canceled,
            |catalog| blocks = Some(catalog),
            |_, method, _, _| match method {
                "catalog.getAudio" => Ok(home_reply()),
                _ => Err(ApiError::Rejected),
            },
        )
        .expect("collections");
    assert_eq!(collections.len(), 1);
    assert!(blocks.unwrap().is_ok());
}

/// Opt-in, read-only check of Home collections, genres, moods, friends and
/// artist mixes against VK; prints only counts and non-sensitive flags.
#[test]
#[ignore = "requires a saved VK Fast session; reads Home catalog only"]
fn home_and_catalog_readonly() {
    let (profile, tokens) = crate::vk::music_session_store::restore_session()
        .expect("saved session should be readable")
        .expect("requires a saved session");
    let client = ApiClient::new_token(tokens).expect("valid token session");
    client.verify_owner(profile.id).expect("verify owner");
    let canceled = AtomicBool::new(false);
    let mut catalog = None;
    let collections = client
        .home(profile.id, &canceled, &canceled, |blocks| {
            catalog = Some(blocks)
        })
        .expect("home");
    let catalog = catalog.unwrap().expect("home catalog");
    println!(
        "collections={} (first_has_cover={}), genres={} (first_has_img={}), moods={} (first_has_img={}), friends={}, artist_mixes={} (first_has_photo={}, first_has_bg={})",
        collections.len(),
        collections
            .first()
            .is_some_and(|item| item.cover_url.is_some()),
        catalog.genres.len(),
        catalog
            .genres
            .first()
            .is_some_and(|item| item.image_url.is_some()),
        catalog.moods.len(),
        catalog
            .moods
            .first()
            .is_some_and(|item| item.image_url.is_some()),
        catalog.friends.len(),
        catalog.artist_mixes.len(),
        catalog
            .artist_mixes
            .first()
            .is_some_and(|item| item.photo_url.is_some()),
        catalog
            .artist_mixes
            .first()
            .is_some_and(|item| item.background_url.is_some()),
    );
    assert!(!collections.is_empty());
    assert!(!catalog.genres.is_empty());
    assert!(!catalog.moods.is_empty());
    assert!(!catalog.artist_mixes.is_empty());
    assert!(catalog.artist_mixes[0].background_url.is_some());
    let genre_mix = client
        .catalog_mix(profile.id, &catalog.genres[0].mix, 1, &canceled)
        .expect("genre mix should start");
    assert!(!genre_mix.tracks.is_empty());
    let artist_mix = client
        .catalog_mix(profile.id, &catalog.artist_mixes[0].mix, 2, &canceled)
        .expect("artist mix should start");
    assert!(!artist_mix.tracks.is_empty());
    println!(
        "mix playback verified: genre_batch={}, artist_batch={}",
        genre_mix.tracks.len(),
        artist_mix.tracks.len()
    );
    assert_eq!(collections[0].playlist_id, -21);
    let for_you_tracks = client
        .album_page(profile.id, &collections[0].playlist(), &canceled)
        .expect("for-you (-21) playlist tracks should load")
        .tracks;
    assert!(!for_you_tracks.is_empty());
    println!("for-you (-21) verified: tracks={}", for_you_tracks.len());
}

#[test]
fn the_page_with_more_friends_playlists_is_found_wherever_vk_names_it() {
    let section = |id: &str| Some(ExploreSource::Section(id.into()));
    let friends = json!({"id": "friends", "data_type": "music_recommended_playlists",
                         "url": "https://vk.ru/audios7?section=general&block=recommended_playlists",
                         "playlists_ids": ["7_36"]});
    let with = |before: Value, block: &Value, after: Value| {
        let mut value = catalog();
        value["catalog"]["sections"][1]["blocks"] = json!([before, block, after]);
        let (catalog, _) = parse_home_catalog(&value).unwrap();
        assert_eq!(catalog.friends.len(), 1);
        catalog.friends_all
    };
    let gap = json!({"data_type": "none", "layout": {"name": "separator"}});
    let heading = json!({"data_type": "none", "layout": {"name": "header_extended"}, "actions": [
        {"action": {"type": "open_section"}, "section_id": "heading", "title": "More"}]});
    let under = |kind: &str| {
        json!({"data_type": "action", "layout": {"name": "horizontal_buttons"}, "actions": [
            {"action": {"type": kind}, "section_id": "under", "title": "More"}]})
    };
    assert!(with(heading, &friends, gap.clone()) == section("heading"));
    assert!(with(gap.clone(), &friends, under("open_section")) == section("under"));
    assert!(with(gap.clone(), &friends, under("something_new")) == section("under"));
    // Its address is Home itself: that is no page of its own.
    assert!(with(gap.clone(), &friends, gap.clone()).is_none());
    // The buttons of what comes after are not its own.
    let mixes = json!({"data_type": "action", "layout": {"name": "large_slider"}, "actions": [
        {"action": {"type": "open_section"}, "section_id": "mixes", "title": "Mixes"}]});
    assert!(with(gap.clone(), &friends, mixes).is_none());
    let mut goes_on = friends.clone();
    goes_on["next_from"] = json!("cursor");
    let rest = with(gap.clone(), &goes_on, gap);
    assert!(rest == Some(ExploreSource::Block("friends".into())));
}
