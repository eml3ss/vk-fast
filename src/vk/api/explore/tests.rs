use super::*;
use serde_json::json;
use std::cell::RefCell;

const IMAGE: &str = "https://images.example.test/picture.jpg";

fn audio(id: i64) -> Value {
    json!({"owner_id": -7, "id": id, "title": format!("Track {id}"), "artist": "Synthetic",
           "duration": 120, "access_key": "synthetic"})
}

fn playlist(id: i64, kind: &str) -> Value {
    json!({"owner_id": -7, "id": id, "title": format!("Playlist {id}"), "album_type": kind,
           "access_key": "synthetic-key", "subtitle": "About it",
           "main_artists": [{"id": "1", "name": "Synthetic"}]})
}

fn header(title: &str, section: Option<&str>) -> Value {
    let actions: Vec<Value> = section
        .map(
            |id| json!({"action": {"type": "open_section"}, "section_id": id, "title": "Show all"}),
        )
        .into_iter()
        .collect();
    json!({"id": format!("header-{title}"), "data_type": "none", "actions": actions,
           "layout": {"name": "header_extended", "title": title}})
}

fn link(id: &str, url: &str, kind: &str) -> Value {
    json!({"id": id, "url": url, "title": format!("Link {id}"), "subtitle": "Line",
           "meta": {"content_type": kind},
           "image": [{"url": IMAGE, "width": 400, "height": 400}]})
}

/// An answer to `catalog.getSection` with these blocks.
fn section(blocks: Value, next: Option<&str>) -> Value {
    json!({
        "audios": [audio(1), audio(2), audio(3), audio(4)],
        "playlists": [playlist(10, "playlist"), playlist(11, "main")],
        "section": {"id": "tab", "title": "Tab", "blocks": blocks, "next_from": next}
    })
}

fn page(value: &Value) -> ExplorePage {
    let source = ExploreSource::Section("tab".into());
    parse_page(value, &source, false).ok().unwrap().0
}

fn cards(block: &ExploreBlock) -> (ExploreLook, &[ExploreCard]) {
    match &block.items {
        ExploreItems::Cards(look, cards) => (*look, cards),
        _ => panic!("{} has no cards", block.title),
    }
}

fn keys(block: &ExploreBlock) -> Vec<i64> {
    match &block.items {
        ExploreItems::Tracks(tracks) => tracks.iter().map(|track| track.id).collect(),
        _ => panic!("{} has no tracks", block.title),
    }
}

fn client() -> ApiClient {
    ApiClient::synthetic_for(42)
}

#[test]
fn the_tabs_open_on_explore_by_its_address_and_else_on_vks_own() {
    let tabs = |url: &str, title: &str| {
        parse_tabs(&json!({"catalog": {"default_section": "home", "sections": [
            {"id": "mine", "title": "Mine", "url": "https://vk.ru/audio?section=all"},
            {"id": "home", "title": "Home", "url": "https://vk.ru/audio?section=general"},
            {"id": "third", "title": title, "url": url},
            {"id": "nameless"}
        ]}}))
        .ok()
        .unwrap()
    };
    let explore = tabs("https://vk.ru/audio?section=explore", "Anything");
    assert_eq!(explore.tabs.len(), 3);
    assert!(explore.tabs[2].source == ExploreSource::Section("third".into()));
    assert_eq!(explore.first, 2);
    assert_eq!(tabs("https://vk.ru/audio", "Обзор").first, 2);
    assert_eq!(tabs("https://vk.ru/audio?section=radio", "Radio").first, 1);
    assert!(matches!(
        parse_tabs(&json!({"catalog": {"sections": []}})),
        Err(ApiError::Format)
    ));
}

#[test]
fn blocks_take_the_heading_before_them_and_unknown_ones_leave_the_rest() {
    let page = page(&section(
        json!([
            header("Chart", Some("chart")),
            {"id": "buttons", "data_type": "action", "layout": {"name": "horizontal_buttons"},
             "actions": [{"action": {"type": "play_shuffled_audios_from_block"}, "title": "Mix"}]},
            {"id": "a", "data_type": "music_audios", "layout": {"name": "music_chart_list"},
             "audios_ids": ["-7_2_synthetic", "-7_1", "-7_2", "-7_99", "broken"]},
            {"id": "line", "data_type": "none", "layout": {"name": "separator"}},
            header("From the future", None),
            {"id": "b", "data_type": "holograms", "layout": {"name": "cube"}, "cube_ids": [1]},
            {"id": "c", "data_type": "music_playlists", "layout": {"name": "slider"},
             "next_from": "more", "playlists_ids": ["-7_10", "-7_11", "-7_12"]},
            {"id": "d", "data_type": "music_audios", "audios_ids": []},
            {"data_type": 5}, 7, null
        ]),
        Some("cursor"),
    ));
    assert_eq!(page.blocks.len(), 2);
    assert_eq!(page.next.as_deref(), Some("cursor"));
    let chart = &page.blocks[0];
    assert_eq!(chart.title, "Chart");
    assert!(chart.list);
    assert!(chart.all.as_ref().is_some_and(
        |all| all.title == "Chart" && all.source == ExploreSource::Section("chart".into())
    ));
    assert_eq!(keys(chart), [2, 1]);
    // The heading of the block left out is not taken by the next one, which
    // goes on by itself.
    let releases = &page.blocks[1];
    assert_eq!(releases.title, "");
    assert!(!releases.list);
    assert!(
        releases
            .all
            .as_ref()
            .is_some_and(|all| all.source == ExploreSource::Block("c".into()))
    );
    let (look, found) = cards(releases);
    assert_eq!(look, ExploreLook::Cover);
    assert_eq!(found.len(), 2);
    assert!(matches!(&found[0].target, ExploreTarget::Playlist(own)
        if own.id == 10 && own.access_key.as_deref() == Some("synthetic-key")));
    assert_eq!(found[0].subtitle, "About it");
    assert!(matches!(&found[1].target, ExploreTarget::Album(own) if own.id == 11));
    assert_eq!(found[1].subtitle, "Synthetic");
}

#[test]
fn links_open_the_apps_pages_or_vks_catalog_and_nothing_outside_music() {
    let target = |url: &str| url_target(url, "Name", &Value::Null);
    let page = |url: &str| {
        target(url).is_some_and(|target| {
            matches!(target, ExploreTarget::Page(link)
                if link.source == ExploreSource::Url(url.into()) && link.title == "Name")
        })
    };
    assert!(page("https://vk.ru/audio?section=new_releases"));
    assert!(page("https://vk.com/music/genre/rock"));
    assert!(matches!(
        target("https://vk.ru/music/album/-7_11_0a1b"),
        Some(ExploreTarget::Album(album)) if album.title == "Name" && album.id == 11
    ));
    assert!(matches!(
        target("https://vk.ru/artist/synthetic"),
        Some(ExploreTarget::Artist(artist)) if artist.name == "Name" && artist.id == "synthetic"
    ));
    for (url, owner) in [
        ("https://vk.ru/audios-71", -71),
        ("https://vk.ru/audios72", 72),
        ("https://vk.ru/club73", -73),
        ("https://vk.ru/id74", 74),
    ] {
        assert!(
            matches!(target(url), Some(ExploreTarget::Owner(found)) if found.owner_id == owner),
            "{url}"
        );
    }
    assert!(target("https://vk.ru/audio?catalog=my_audios") == Some(ExploreTarget::Library));
    assert!(target("https://vk.ru/audio?section=recent") == Some(ExploreTarget::Recent));
    assert!(
        target("https://vk.ru/audio?popup=recoms_onboarding")
            == Some(ExploreTarget::Recommendations)
    );
    for url in [
        "https://vk.ru/app123",
        "https://vk.ru/music_subscription",
        "https://vk.ru/audio?popup=subscription",
        "https://vk.ru/audio",
        "https://example.com/audio?section=explore",
        "http://vk.ru/audio?section=explore",
        "vk.ru",
    ] {
        assert!(target(url).is_none(), "{url}");
    }
    assert!(matches!(
        url_target("https://vk.ru/curator/synthetic", "Name", &json!({"track_code": "code"})),
        Some(ExploreTarget::Page(link)) if matches!(
            &link.source, ExploreSource::Curator { id, .. } if id == "code")
    ));
}

#[test]
fn advertising_never_gets_onto_the_page() {
    let banner = |id: i64, url: &str| {
        json!({"id": id, "title": format!("Banner {id}"), "text": "Text",
               "click_action": {"action": {"type": "open_url", "url": url}},
               "images": [{"url": IMAGE, "width": 1200, "height": 500}]})
    };
    let mut marked = banner(3, "https://vk.ru/music/playlist/-7_10");
    marked["is_ad"] = json!(1);
    let mut value = section(
        json!([
            header("Picks", None),
            {"id": "banners", "data_type": "catalog_banners", "layout": {"name": "banner"},
             "catalog_banner_ids": [1, 2, 3, 4]},
            header("Offer", None),
            {"id": "only", "data_type": "catalog_banners", "catalog_banner_ids": [2]},
            header("Links", None),
            {"id": "links", "data_type": "links", "links_ids": ["shop", "genre", "sold"]},
            {"id": "ads", "data_type": "music_ads", "links_ids": ["genre"]},
            {"id": "paid", "data_type": "music_audios", "audios_ids": ["-7_1"],
             "ad_data": {"any": 1}}
        ]),
        None,
    );
    value["catalog_banners"] = json!([
        banner(1, "https://vk.ru/music/playlist/-7_10"),
        banner(2, "https://example.com/buy"),
        marked,
        banner(4, "https://vk.ru/app123"),
    ]);
    value["links"] = json!([
        link("shop", "https://example.com/shop", ""),
        link("genre", "https://vk.ru/audio?section=genre", ""),
        link("sold", "https://vk.ru/audio?section=offer", "ads"),
    ]);
    let page = page(&value);
    let titles: Vec<_> = page
        .blocks
        .iter()
        .map(|block| block.title.as_str())
        .collect();
    assert_eq!(titles, ["Picks", "Links"], "an offer takes its heading too");
    let (look, banners) = cards(&page.blocks[0]);
    assert_eq!((look, banners.len()), (ExploreLook::Banner, 1));
    assert_eq!(banners[0].title, "Banner 1");
    let (look, links) = cards(&page.blocks[1]);
    assert_eq!((look, links.len()), (ExploreLook::Chip, 1));
    assert_eq!(links[0].title, "Link genre");
    // Ordinary words with these letters are not advertising.
    assert!(!advertising(
        &json!({"data_type": "music_audios", "layout": {"name": "header_shadow"}})
    ));
}

#[test]
fn people_mixes_and_friends_playlists_get_cards_of_their_own() {
    let mut value = section(
        json!([
            {"id": "artists", "data_type": "links", "links_ids": ["one", "two"]},
            {"id": "owners", "data_type": "music_owners", "music_owners_ids": ["owner"]},
            {"id": "groups", "data_type": "groups", "layout": {"name": "groups_list"},
             "group_items": [{"id": 71}]},
            {"id": "curators", "data_type": "curator", "curators_ids": [5]},
            {"id": "genres", "data_type": "action", "actions": [
                {"action": {"type": "play_vk_mix"}, "id": "pop", "title": "Pop",
                 "mix_id": "common", "mix_options": "{\"additionals\":[\"pop\"]}"}]},
            {"id": "sections", "data_type": "action", "actions": [
                {"action": {"type": "open_section"}, "section_id": "new", "title": "New"},
                {"action": {"type": "unheard_of"}, "title": "What"}]},
            {"id": "friends", "data_type": "music_recommended_playlists",
             "playlists_ids": ["-7_10"]},
            {"id": "tall", "data_type": "music_playlists", "layout": {"name": "recomms_slider"},
             "playlists_ids": ["-7_10"]}
        ]),
        None,
    );
    value["links"] = json!([
        link("one", "https://vk.ru/artist/one", "artist"),
        link("two", "https://vk.ru/artist/two", "artist"),
    ]);
    value["music_owners"] = json!([link("owner", "https://vk.ru/audios-70", "")]);
    value["groups"] = json!([{"id": 71, "name": "Community", "photo_200": IMAGE}]);
    value["curators"] = json!([{"id": 5, "name": "Curator", "url": "https://vk.ru/curator/5"}]);
    value["recommended_playlists"] = json!([{"owner_id": -7, "id": 10, "percentage": 0.97,
                                             "cover": IMAGE}]);
    let page = page(&value);
    let ids: Vec<_> = page.blocks.iter().map(|block| block.id.as_str()).collect();
    assert_eq!(
        ids,
        [
            "artists", "owners", "groups", "curators", "genres", "sections", "friends", "tall"
        ]
    );
    for block in &page.blocks[..4] {
        assert_eq!(cards(block).0, ExploreLook::Round, "{}", block.id);
    }
    assert!(matches!(
        &cards(&page.blocks[2]).1[0].target,
        ExploreTarget::Owner(owner) if owner.owner_id == -71
    ));
    assert!(matches!(&page.blocks[4].items, ExploreItems::Mixes(tiles) if tiles.len() == 1));
    let (look, sections) = cards(&page.blocks[5]);
    assert_eq!((look, sections.len()), (ExploreLook::Chip, 1));
    assert!(page.blocks[5].all.is_none(), "its buttons are the cards");
    let friend = &cards(&page.blocks[6]).1[0];
    assert_eq!(friend.subtitle, "97% · About it");
    assert_eq!(friend.image_url.as_deref(), Some(IMAGE));
    assert_eq!(cards(&page.blocks[7]).0, ExploreLook::Poster);
}

#[test]
fn a_page_goes_on_in_its_last_list_and_stops_at_a_repeated_cursor() {
    let list = |id: &str, tracks: Value, next: Option<&str>| {
        let source = ExploreSource::Section("tab".into());
        let value = section(
            json!([{"id": id, "data_type": "music_audios", "layout": {"name": "list"},
                    "audios_ids": tracks}]),
            next,
        );
        parse_page(&value, &source, true).ok().unwrap().0
    };
    let mut page = page(&section(
        json!([{"id": "a", "data_type": "music_audios", "audios_ids": ["-7_1", "-7_2"]}]),
        Some("one"),
    ));
    assert!(page.blocks[0].list, "a page of one block shows it in full");
    assert_eq!(
        page.extend(list("b", json!(["-7_2", "-7_3"]), Some("two"))),
        1
    );
    assert_eq!(page.blocks.len(), 1);
    assert_eq!(keys(&page.blocks[0]), [1, 2, 3]);
    assert_eq!(page.next.as_deref(), Some("two"));
    // Blocks the app cannot show do not end the page at once.
    assert_eq!(page.extend(list("c", json!([]), Some("three"))), 0);
    assert_eq!(page.next.as_deref(), Some("three"));
    assert_eq!(page.extend(list("d", json!(["-7_4"]), Some("three"))), 1);
    assert_eq!(page.next, None, "VK repeats its cursor");

    page.next = Some("again".into());
    for (index, open) in [(0, true), (1, true), (2, false)] {
        let cursor = format!("empty-{index}");
        page.extend(list("e", json!([]), Some(&cursor)));
        assert_eq!(page.next.is_some(), open, "{index}");
    }
}

#[test]
fn pages_are_asked_for_by_section_block_and_address() {
    let client = client();
    let canceled = AtomicBool::new(false);
    let calls = RefCell::new(Vec::new());
    let blocks = json!([{"id": "a", "data_type": "music_audios", "audios_ids": ["-7_1"]}]);
    let ask = |source: &ExploreSource, cursor: Option<&str>, bare: bool| {
        calls.borrow_mut().clear();
        client
            .explore_page_with(42, source, cursor, &canceled, |_, method, params| {
                let get = |key: &str| {
                    params
                        .iter()
                        .find(|(own, _)| *own == key)
                        .map(|(_, value)| value.clone())
                };
                let id = get("section_id").or(get("block_id")).or(get("url"));
                calls
                    .borrow_mut()
                    .push((method, id.unwrap(), get("start_from")));
                let mut value = section(blocks.clone(), Some("next"));
                match method {
                    "catalog.getSection" => {}
                    "catalog.getBlockItems" => {
                        value["block"] = json!({"id": "a", "data_type": "music_audios",
                            "layout": {"title": "Again"}, "audios_ids": ["-7_1"],
                            "next_from": "deeper"});
                    }
                    _ => {
                        let mut opened = value["section"].take();
                        opened["id"] = json!("found");
                        if bare {
                            opened.as_object_mut().unwrap().remove("blocks");
                        }
                        value["catalog"] = json!({"default_section": "found", "sections": [
                            {"id": "other", "blocks": []}, opened]});
                    }
                }
                Ok(value)
            })
            .ok()
            .unwrap()
    };
    let tab = ExploreSource::Section("tab".into());
    assert_eq!(ask(&tab, Some("cursor"), false).blocks.len(), 1);
    assert_eq!(
        calls.borrow()[..],
        [(
            "catalog.getSection",
            "tab".to_owned(),
            Some("cursor".to_owned())
        )]
    );
    let block = ask(&ExploreSource::Block("a".into()), None, false);
    assert_eq!(block.next.as_deref(), Some("deeper"));
    assert_eq!(block.blocks[0].title, "", "the page is called that");
    let address = "https://vk.ru/audio?section=genre".to_owned();
    let url = ExploreSource::Url(address.clone());
    let page = ask(&url, None, false);
    assert_eq!(calls.borrow().len(), 1);
    assert_eq!(page.blocks.len(), 1);
    assert!(page.source == ExploreSource::Section("found".into()));
    // VK may leave the blocks out: the section is then asked for itself.
    assert_eq!(ask(&url, None, true).blocks.len(), 1);
    assert_eq!(
        calls.borrow()[..],
        [
            ("catalog.getAudio", address, None),
            ("catalog.getSection", "found".to_owned(), None)
        ]
    );
    let refused =
        client.explore_page_with(42, &tab, None, &canceled, |_, _, _| Err(ApiError::Rejected));
    assert!(matches!(refused, Err(ApiError::Rejected)));
    let odd = client.explore_page_with(42, &tab, None, &canceled, |_, _, _| Ok(json!({})));
    assert!(matches!(odd, Err(ApiError::Format)));
}
