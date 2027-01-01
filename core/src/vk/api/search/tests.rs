use super::*;
use serde_json::json;

fn track(id: i64) -> Value {
    json!({"owner_id":42,"id":id,"artist":"Artist","title":"Song","duration":120,"url":"https://cdn.example.test/audio.mp3","subtitle":"Slowed"})
}

#[test]
fn popular_queries_follow_only_the_explicit_popular_block_and_keep_vk_order() {
    let value = json!({"catalog":{"default_section":"search","sections":[{"id":"search","blocks":[
        {"data_type":"search_suggestions","title":"История поиска","suggestions_ids":["private-history"]},
        {"data_type":"search_suggestions","title":"Популярные запросы","suggestions_ids":["two","one","duplicate"]}
    ]}]},"suggestions":[
        {"id":"one","title":"Artist &amp; Guest"}, {"id":"two","title":"Second"},
        {"id":"duplicate","title":"SECOND"}, {"id":"private-history","title":"Never show as popular"},
        {"id":"auxiliary","title":"Never show unreferenced"}
    ]});
    assert_eq!(
        parse_popular_queries(&value).unwrap(),
        ["Second", "Artist & Guest"]
    );
    let mut missing = value.clone();
    missing["suggestions"] = json!([]);
    assert!(matches!(
        parse_popular_queries(&missing),
        Err(ApiError::Format)
    ));
    let mut only_history = value;
    only_history["catalog"]["sections"][0]["blocks"]
        .as_array_mut()
        .unwrap()
        .pop();
    assert!(matches!(
        parse_popular_queries(&only_history),
        Err(ApiError::Format)
    ));
}

#[test]
fn native_search_hints_are_bounded_deduplicated_and_do_not_invent_completions() {
    assert_eq!(
        parse_query_hints(&json!({"suggestions":["nort","NORT","  nort &amp; guest  ",""]}))
            .unwrap(),
        ["nort", "nort & guest"]
    );
    assert!(parse_query_hints(&json!({"suggestions":[{"unrecognized":"shape"}]})).is_err());
    assert!(parse_query_hints(&json!({"suggestions":["bad\nquery"]})).is_err());
    assert!(matches!(
        parse_query_hints(&json!({"suggestions":vec!["query";101]})),
        Err(ApiError::TooLarge)
    ));
    assert!(
        parse_query_hints(&json!({"suggestions":[]}))
            .unwrap()
            .is_empty()
    );
}

#[test]
fn search_offsets_count_server_rows_while_tracks_deduplicate_and_urls_stay_private() {
    let value = json!({"count":150,"items":[track(2),track(2),track(1)]});
    let (page, streams) = parse_search_tracks(&value, 100).unwrap();
    assert_eq!(
        page.tracks.iter().map(Track::key).collect::<Vec<_>>(),
        [(42, 2), (42, 1)]
    );
    assert_eq!(page.next_offset, 103);
    assert!(page.has_more);
    assert_eq!(streams.len(), 2);
    assert!(page.tracks.iter().all(|track| track.url.is_none()));
    assert_eq!(page.tracks[0].subtitle.as_deref(), Some("Slowed"));
    let (empty, _) = parse_search_tracks(&json!({"count":150,"items":[]}), 100).unwrap();
    assert!(!empty.has_more);
    assert_eq!(empty.next_offset, 100);
    let (last, _) = parse_search_tracks(&json!({"count":101,"items":[track(1)]}), 100).unwrap();
    assert!(!last.has_more);
    assert!(matches!(
        parse_search_tracks(&json!({"count":1,"items":vec![track(1);101]}), 0),
        Err(ApiError::TooLarge)
    ));
}

#[test]
fn search_artist_photos_are_available_without_opening_artist_pages() {
    let (artists, images) = parse_search_artists(&json!({"items":[
        {"id":"first","name":"First","photo":[{"width":100,"url":"https://images.example.test/small.jpg"},{"width":600,"url":"https://images.example.test/artist.jpg"},{"width":1200,"url":"http://localhost/private"}]},
        {"id":"second","name":"Second"},
        {"id":"first","name":"Duplicate","photo":[{"width":600,"url":"https://images.example.test/duplicate.jpg"}]}
    ]})).unwrap();
    assert_eq!(artists.len(), 2);
    assert_eq!(images.len(), 1);
    assert_eq!(
        images.get("first").map(String::as_str),
        Some("https://images.example.test/artist.jpg")
    );
}

#[test]
fn search_metadata_preserves_canonical_artist_album_identity_and_server_order() {
    let (artists, _) = parse_search_artists(&json!({"items":[{"id":"duo","name":"A & B"},{"id":"solo","name":"Other"},{"id":"duo","name":"A & B"}]})).unwrap();
    assert_eq!(artists.len(), 2);
    assert_eq!(artists[0].name, "A & B");
    let (albums, _) = parse_search_albums(&json!({"items":[{"id":3,"owner_id":-42,"title":"Official","access_key":"synthetic"},{"id":3,"owner_id":-42,"title":"Duplicate"}]})).unwrap();
    assert_eq!(albums.len(), 1);
    assert_eq!((albums[0].owner_id, albums[0].id), (-42, 3));
    assert_eq!(albums[0].access_key.as_deref(), Some("synthetic"));
}

#[test]
fn search_playlists_keep_server_order_original_identity_and_optional_metadata() {
    let value = json!({"count":3,"items":[
        {"owner_id":-42,"id":7,"title":"Mix &amp; guests","description":"  A &amp; B\ncollection ","count":53,"access_key":"synthetic-private-key",
         "original":{"owner_id":99,"playlist_id":100},"photo":{"photo_300":"https://cdn.example.test/cover.jpg"}},
        {"owner_id":-42,"id":7,"title":"Duplicate"},
        {"owner_id":99,"id":7,"title":"Same id, different owner"}
    ]});
    let playlists = parse_search_playlists(&value).unwrap();
    assert_eq!(
        playlists
            .iter()
            .map(|playlist| (playlist.album.owner_id, playlist.album.id))
            .collect::<Vec<_>>(),
        [(-42, 7), (99, 7)]
    );
    assert_eq!(playlists[0].album.title, "Mix & guests");
    assert_eq!(playlists[0].subtitle, "A & B collection");
    assert_eq!(playlists[0].track_count, Some(53));
    assert_eq!(
        playlists[0].album.access_key.as_deref(),
        Some("synthetic-private-key")
    );
    assert_eq!(
        playlists[0].album.cover_url.as_deref(),
        Some("https://cdn.example.test/cover.jpg")
    );
    assert!(playlists[1].subtitle.is_empty());
    assert_eq!(playlists[1].track_count, None);
    assert!(playlists[1].album.cover_url.is_none());
}

#[test]
fn search_playlist_empty_results_and_invalid_rows_are_skipped_but_malformed_or_oversized_lists_fail()
 {
    assert!(
        parse_search_playlists(&json!({"count":0,"items":[]}))
            .unwrap()
            .is_empty()
    );
    for value in [json!({}), json!({"items":{}})] {
        assert!(matches!(
            parse_search_playlists(&value),
            Err(ApiError::Format)
        ));
    }
    for row in [
        json!({"owner_id":0,"id":7,"title":"Invalid"}),
        json!({"owner_id":-42,"id":0,"title":"Invalid"}),
        json!({"owner_id":-42,"id":7,"title":""}),
    ] {
        assert!(
            parse_search_playlists(&json!({"items":[row]}))
                .unwrap()
                .is_empty()
        );
    }
    assert!(matches!(
        parse_search_playlists(
            &json!({"items":vec![json!({"owner_id":42,"id":1,"title":"Too many"});101]})
        ),
        Err(ApiError::TooLarge)
    ));
    let rows: Vec<_> = (1..=25)
        .map(|id| json!({"owner_id":-42,"id":id,"title":format!("Playlist {id}")}))
        .collect();
    let playlists = parse_search_playlists(&json!({"items":rows})).unwrap();
    assert_eq!(playlists.len(), 20);
    assert_eq!(playlists.last().unwrap().album.id, 20);
}

#[test]
fn first_search_fetches_playlist_metadata_once_and_keeps_the_library_cursor() {
    let client = ApiClient::synthetic();
    client.accept_profile(42).unwrap();
    let canceled = AtomicBool::new(false);
    let calls = Mutex::new(Vec::new());
    let first=client.search_request(42,"  query  ",0,&canceled,&|_|{},|_,method,params|{
        calls.lock().unwrap().push(method);
        if method == "catalog.getAudioSearch" {
            assert!(params.contains(&("query","query".into())));
            return Ok(lyrics_catalog());
        }
        assert!(params.contains(&("q","query".into())));
        assert!(params.contains(&("offset","0".into())));
        match method {
            "audio.search"=>Ok(json!({"count":101,"items":[track(1)]})),
            "audio.searchArtists"|"audio.searchAlbums"=>Ok(json!({"items":[]})),
            "audio.searchPlaylists"=>{
                assert!(params.contains(&("count","20".into())));
                Ok(json!({"items":[{"owner_id":-77,"id":9,"title":"Actual playlist","access_key":"synthetic"}]}))
            },
            _=>panic!("Unexpected search method"),
        }
    }).unwrap();
    let mut calls = calls.into_inner().unwrap();
    calls.sort_unstable();
    assert_eq!(
        calls,
        [
            "audio.search",
            "audio.searchAlbums",
            "audio.searchArtists",
            "audio.searchPlaylists",
            "catalog.getAudioSearch"
        ]
    );
    // The words from the lyrics come with the first page, and the sections
    // of all the tabs with them.
    let found: Vec<_> = first
        .lyrics
        .iter()
        .map(|m| (m.track.id, m.text.as_str()))
        .collect();
    assert_eq!(found, [(11, "words of a song…"), (12, "more & words…")]);
    let sections = first.more.sections.as_ref().unwrap();
    assert_eq!(sections.get(SearchKind::Lyrics), Some("lyrics-section"));
    assert_eq!(sections.get(SearchKind::Albums), Some("albums-section"));
    assert_eq!(first.more.lyrics, SearchCursor::Start);
    // What VK found none of is not asked for again; the rest goes on.
    assert_eq!(first.more.artists, SearchCursor::Done);
    assert_eq!(first.more.albums, SearchCursor::Done);
    assert_eq!(first.more.playlists, SearchCursor::Start);
    assert_eq!(first.playlists.len(), 1);
    assert_eq!(
        (
            first.playlists[0].album.owner_id,
            first.playlists[0].album.id
        ),
        (-77, 9)
    );
    let next_calls = std::sync::atomic::AtomicUsize::new(0);
    let next = client
        .search_request(42, "query", 100, &canceled, &|_| {}, |_, method, params| {
            next_calls.fetch_add(1, Ordering::Relaxed);
            assert_eq!(method, "audio.search");
            assert!(params.contains(&("offset", "100".into())));
            Ok(json!({"count":101,"items":[track(2)]}))
        })
        .unwrap();
    assert_eq!(next_calls.into_inner(), 1);
    assert!(next.playlists.is_empty());
    let state = client.state.lock().unwrap();

    assert!(state.mix.is_none());
}

#[test]
fn a_search_previews_tracks_and_artists_before_asking_for_albums_and_playlists() {
    let client = ApiClient::synthetic();
    client.accept_profile(42).unwrap();
    let canceled = AtomicBool::new(false);
    let events = Mutex::new(Vec::new());
    let previews = Mutex::new(Vec::new());
    let found = client
        .search_request(
            42,
            "query",
            0,
            &canceled,
            &|page| {
                events.lock().unwrap().push("preview");
                previews.lock().unwrap().push(page);
            },
            |_, method, _| {
                events.lock().unwrap().push(method);
                match method {
                    "audio.search" => Ok(json!({"count":1,"items":[track(1)]})),
                    "audio.searchArtists" => {
                        Ok(json!({"items":[{"id":"artist-1","name":"Synthetic artist"}]}))
                    }
                    "audio.searchPlaylists" => Ok(json!({"items":[
                        {"owner_id":-77,"id":10,"title":"Synthetic playlist"}
                    ]})),
                    _ => Ok(json!({"items":[]})),
                }
            },
        )
        .unwrap();
    let events = events.into_inner().unwrap();
    let preview_at = events.iter().position(|event| *event == "preview").unwrap();
    let mut first = events[..preview_at].to_vec();
    first.sort_unstable();
    assert_eq!(first, ["audio.search", "audio.searchArtists"]);
    let mut rest = events[preview_at + 1..].to_vec();
    rest.sort_unstable();
    assert_eq!(
        rest,
        [
            "audio.searchAlbums",
            "audio.searchPlaylists",
            "catalog.getAudioSearch"
        ]
    );
    let previews = previews.into_inner().unwrap();
    assert_eq!(previews.len(), 1);
    assert_eq!(previews[0].tracks.len(), 1);
    assert_eq!(previews[0].artists.len(), found.artists.len());
    assert!(previews[0].playlists.is_empty());
    assert_eq!(found.playlists.len(), 1);
    // The tracks are playable as soon as they are previewed.
    assert!(!client.state.lock().unwrap().streams.is_empty());

    // Later pages have only tracks and no preview.
    let paged = AtomicBool::new(false);
    client
        .search_request(
            42,
            "query",
            100,
            &canceled,
            &|_| paged.store(true, Ordering::Relaxed),
            |_, _, _| Ok(json!({"count":101,"items":[track(2)]})),
        )
        .unwrap();
    assert!(!paged.load(Ordering::Relaxed));
}

#[test]
fn stale_search_cannot_commit_tracks_but_a_failed_extra_section_keeps_them() {
    let client = ApiClient::synthetic();
    client.accept_profile(42).unwrap();
    let canceled = AtomicBool::new(false);
    let stale =
        client.search_request(
            42,
            "query",
            0,
            &canceled,
            &|_| {},
            |_, method, _| match method {
                "audio.search" => Ok(json!({"count":1,"items":[track(1)]})),
                // Before the tracks' links are kept.
                "audio.searchArtists" => {
                    client.state.lock().unwrap().generation += 1;
                    Ok(json!({"items":[]}))
                }
                _ => Ok(json!({"items":[]})),
            },
        );
    assert!(matches!(stale, Err(ApiError::Unverified)));
    assert!(client.state.lock().unwrap().streams.is_empty());

    client.accept_profile(42).unwrap();
    let found = client
        .search_request(
            42,
            "query",
            0,
            &canceled,
            &|_| {},
            |_, method, _| match method {
                // One malformed track and one odd playlist are skipped.
                "audio.search" => Ok(json!({"count":2,"items":[track(1), {"id":"bad"}]})),
                "audio.searchArtists" => Err(ApiError::Timeout),
                "audio.searchAlbums" => Ok(json!({"unexpected":true})),
                _ => Ok(json!({"items":[
                    {"owner_id":-77,"id":9,"title":""},
                    {"owner_id":-77,"id":10,"title":"Kept playlist"}
                ]})),
            },
        )
        .unwrap();
    assert_eq!(found.tracks.len(), 1);
    assert_eq!(found.next_offset, 2);
    assert!(found.artists.is_empty() && found.albums.is_empty());
    // Not known to be empty: their tabs still ask.
    assert_eq!(found.more.artists, SearchCursor::Start);
    assert_eq!(found.more.albums, SearchCursor::Start);
    assert_eq!(found.playlists.len(), 1);
    assert_eq!(found.playlists[0].album.id, 10);

    let expired =
        client.search_request(
            42,
            "query",
            0,
            &canceled,
            &|_| {},
            |_, method, _| match method {
                "audio.searchAlbums" => Err(ApiError::TokenExpired),
                _ => Ok(json!({"items":[]})),
            },
        );
    assert!(matches!(expired, Err(ApiError::TokenExpired)));
}

#[test]
fn search_checks_cancellation_and_account_before_http_without_touching_library_cursor() {
    let client = ApiClient::synthetic();
    client.accept_profile(42).unwrap();
    let canceled = AtomicBool::new(true);
    assert!(matches!(
        client.search_popular(42, &canceled),
        Err(ApiError::Canceled)
    ));
    assert!(matches!(
        client.search_hints(42, "query", &canceled),
        Err(ApiError::Canceled)
    ));
    assert!(matches!(
        client.search(42, "query", 0, &canceled),
        Err(ApiError::Canceled)
    ));
    canceled.store(false, Ordering::Release);
    assert!(matches!(
        client.search_popular(99, &canceled),
        Err(ApiError::WrongAccount)
    ));
    assert!(matches!(
        client.search_hints(99, "query", &canceled),
        Err(ApiError::WrongAccount)
    ));
    assert!(matches!(
        client.search(99, "query", 0, &canceled),
        Err(ApiError::WrongAccount)
    ));
    assert!(matches!(
        client.search(42, "query", MAX_QUEUED_TRACKS, &canceled),
        Err(ApiError::TooLarge)
    ));
    assert!(matches!(
        client.search_hints(42, "\n", &canceled),
        Err(ApiError::Format)
    ));
    let state = client.state.lock().unwrap();
    assert!(state.streams.is_empty());
}

fn artist_link(id: &str, artist: &str) -> Value {
    json!({"id": id, "title": format!("Artist {artist}"), "url": format!("https://vk.ru/artist/{artist}"),
           "meta": {"content_type": "artist"},
           "image": [{"width": 160, "url": format!("https://sun1-1.userapi.com/{artist}.jpg")}]})
}

fn album(id: i64, count: u64) -> Value {
    json!({"owner_id": -2000, "id": id, "type": "album", "title": format!("Release {id}"), "count": count})
}

fn playlist(id: i64) -> Value {
    json!({"owner_id": 77, "id": id, "type": "ugc", "title": format!("Mix {id}"), "count": 40})
}

/// VK's search catalog, shaped like its search page: every tab heading
/// opens its section, and the user's own playlists come first without one.
fn search_catalog() -> Value {
    let header = |title: &str, section: Option<&str>| match section {
        Some(section) => {
            json!({"data_type": "none", "layout": {"name": "header", "title": title},
            "actions": [{"action": {"type": "open_section"}, "section_id": section, "title": "Show all"}]})
        }
        None => json!({"data_type": "none", "layout": {"name": "header", "title": title}}),
    };
    let separator = json!({"data_type": "none", "layout": {"name": "separator"}});
    json!({"catalog": {"sections": [{"id": "search", "blocks": [
        header("My playlists and albums", None),
        {"data_type": "music_playlists", "playlists_ids": ["-2000_1"]},
        separator.clone(),
        header("All tracks", Some("tracks-section")),
        {"data_type": "music_audios", "audios_ids": ["42_1"]},
        separator.clone(),
        header("Albums", Some("albums-section")),
        {"data_type": "music_playlists", "playlists_ids": ["-2000_1_key", "-2000_2"]},
        separator.clone(),
        header("Musicians", Some("artists-section")),
        {"data_type": "links", "links_ids": ["a"]},
        header("All playlists", Some("playlists-section")),
        {"data_type": "music_playlists", "playlists_ids": ["77_5"]},
        header("Curators", Some("curators-section")),
        {"data_type": "links", "links_ids": ["c"]}
    ]}]},
    "playlists": [album(1, 12), album(2, 1), playlist(5)],
    "links": [artist_link("a", "first"),
              {"id": "c", "title": "Curator", "url": "https://vk.ru/curator/music", "meta": {"content_type": "curator"}}]})
}

/// The catalog of a search with words found in lyrics, as VK's app gets it:
/// compact headings that switch to a section, and the words beside the tracks.
fn lyrics_catalog() -> Value {
    let header = |section: &str| {
        json!({"data_type": "none", "layout": {"name": "header_compact", "title": "Heading"},
            "actions": [{"action": {"type": "switch_section"}, "section_id": section, "title": "Show all"}]})
    };
    json!({"catalog": {"sections": [
        {"id": "all", "blocks": [
            header("tracks-section"),
            {"data_type": "music_audios", "layout": {"name": "triple_stacked_slider"}, "audios_ids": ["42_1"]},
            header("albums-section"),
            {"data_type": "music_playlists", "playlists_ids": ["-2000_1"]},
            header("lyrics-section"),
            {"data_type": "music_audios", "layout": {"name": "list", "style": "found_by_lyrics"},
             "audios_ids": ["42_11", "42_12", "42_11", "42_13", "42_99", "odd"]}]},
        {"id": "lyrics-section", "title": "Found in lyrics"}]},
    "playlists": [album(1, 12)],
    "audios": [track(1), track(11), track(12), track(13)],
    "texts": [{"id": "42_11", "text": "words\n of a  song..."}, {"id": "42_12", "text": "more &amp; words..."},
              {"id": "42_13", "text": " "}, {"id": "42_1", "text": "not found by it"}]})
}

#[test]
fn tracks_found_by_their_lyrics_page_on_and_are_playable() {
    let client = ApiClient::synthetic();
    client.accept_profile(42).unwrap();
    let canceled = AtomicBool::new(false);
    let sections = parse_search_sections(&lyrics_catalog());
    let more = client
        .search_more_request(
            42,
            "query",
            SearchKind::Lyrics,
            Some(sections),
            None,
            &canceled,
            |_, method, params| {
                assert_eq!(method, "catalog.getSection");
                assert!(params.contains(&("section_id", "lyrics-section".into())));
                Ok(json!({"section": {"next_from": "page-2", "blocks": [
                    {"data_type": "music_audios", "layout": {"style": "found_by_lyrics"},
                     "audios_ids": ["42_11", "42_14_key"]}]},
                    "audios": [track(11), track(14)],
                    "texts": [{"id": "42_11", "text": "again"}, {"id": "42_14", "text": "other"}]}))
            },
        )
        .unwrap();
    assert!(more.lyrics.iter().all(|found| found.track.url.is_none()));
    assert!(client.state.lock().unwrap().streams.contains_key(&(42, 14)));
    let blocks = lyrics_catalog();
    let mut results = SearchResults {
        lyrics: parse_lyrics_matches(&blocks, catalog_blocks(&blocks)).0,
        ..SearchResults::default()
    };
    assert_eq!(results.extend_with(SearchKind::Lyrics, more), 1);
    let ids: Vec<_> = results.lyrics.iter().map(|m| m.track.id).collect();
    assert_eq!(ids, [11, 12, 14]);
    assert_eq!(results.more.lyrics, SearchCursor::Next("page-2".into()));
}

#[test]
fn show_all_sections_are_found_by_what_their_blocks_hold() {
    let sections = parse_search_sections(&search_catalog());
    assert_eq!(sections.get(SearchKind::Albums), Some("albums-section"));
    assert_eq!(sections.get(SearchKind::Artists), Some("artists-section"));
    assert_eq!(
        sections.get(SearchKind::Playlists),
        Some("playlists-section")
    );
    // A search without such blocks has no sections to page through.
    let empty = parse_search_sections(&json!({"catalog": {"sections": []}}));
    assert_eq!(empty, SearchSections::default());
}

#[test]
fn a_show_all_page_keeps_vk_order_with_singles_and_eps_among_albums() {
    let page = json!({"section": {"id": "albums-section", "next_from": "page-2", "blocks": [
        {"data_type": "music_playlists", "playlists_ids": ["-2000_3", "-2000_4", "77_5", "-2000_6"]}
    ]}, "playlists": [album(3, 14), album(4, 1), playlist(5), album(6, 4)]});
    let albums = parse_search_section(&page, SearchKind::Albums).unwrap();
    // The single and the EP are albums too; a user playlist is not.
    assert_eq!(
        albums.albums.iter().map(|a| a.id).collect::<Vec<_>>(),
        [3, 4, 6]
    );
    assert_eq!(albums.next.as_deref(), Some("page-2"));
    let playlists = parse_search_section(&page, SearchKind::Playlists).unwrap();
    assert_eq!(
        playlists
            .playlists
            .iter()
            .map(|p| p.album.id)
            .collect::<Vec<_>>(),
        [5]
    );

    let artists = json!({"section": {"id": "artists-section", "blocks": [
        {"data_type": "links", "links_ids": ["b", "c", "x"]}
    ]}, "links": [artist_link("b", "second"), artist_link("x", "third"),
        {"id": "c", "title": "Curator", "url": "https://vk.ru/curator/music", "meta": {"content_type": "curator"}}]});
    let artists = parse_search_section(&artists, SearchKind::Artists).unwrap();
    assert_eq!(
        artists
            .artists
            .iter()
            .map(|a| a.id.as_str())
            .collect::<Vec<_>>(),
        ["second", "third"]
    );
    assert!(artists.artist_images.contains_key("second"));
    // The last page has no cursor.
    assert_eq!(artists.next, None);
    assert!(parse_search_section(&json!({}), SearchKind::Albums).is_err());
}

#[test]
fn found_singles_and_eps_keep_the_kind_vk_marks_them_with() {
    use crate::vk::artist_releases::Kind;
    let marked = |id: i64, kind: &str| {
        json!({"owner_id": -2000, "id": id, "type": "album", "title": format!("Release {id}"),
               "album": {"type": kind, "view": "main_only"}})
    };
    let (albums, kinds) = parse_search_albums(&json!({"items": [
        marked(1, "album"), marked(2, "ep"), marked(3, "single")
    ]}))
    .unwrap();
    assert_eq!(albums.len(), 3);
    assert_eq!(kinds.get(&(-2000, 1)), Some(&Kind::Album));
    assert_eq!(kinds.get(&(-2000, 2)), Some(&Kind::Ep));
    assert_eq!(kinds.get(&(-2000, 3)), Some(&Kind::Single));
    let page = json!({"section": {"blocks": [
        {"data_type": "music_playlists", "playlists_ids": ["-2000_4"]}
    ]}, "playlists": [marked(4, "ep")]});
    let more = parse_search_section(&page, SearchKind::Albums).unwrap();
    assert_eq!(more.album_kinds.get(&(-2000, 4)), Some(&Kind::Ep));
    let mut results = SearchResults::default();
    results.extend_with(SearchKind::Albums, more);
    assert_eq!(results.album_kinds.get(&(-2000, 4)), Some(&Kind::Ep));
    // The album page itself carries the same mark.
    let reference = AlbumRef::from_value(&marked(5, "single")).unwrap();
    let album = parse_album_page(&json!({"playlist": marked(5, "single")}), &reference).unwrap();
    assert_eq!(album.kind, Kind::Single);
    let plain = json!({"playlist": {"owner_id": -2000, "id": 5, "title": "Release 5"}});
    assert_eq!(
        parse_album_page(&plain, &reference).unwrap().kind,
        Kind::Unknown
    );
}

#[test]
fn tabs_grow_without_repeats_and_stop_when_vk_has_no_more() {
    let mut results = SearchResults {
        albums: vec![AlbumRef::from_value(&album(1, 12)).unwrap()],
        ..SearchResults::default()
    };
    let more = |ids: &[i64], next: Option<&str>| SearchMore {
        albums: ids
            .iter()
            .map(|id| AlbumRef::from_value(&album(*id, 10)).unwrap())
            .collect(),
        next: next.map(str::to_owned),
        ..SearchMore::default()
    };
    // The section's first page repeats the search's own albums.
    assert_eq!(
        results.extend_with(SearchKind::Albums, more(&[1], Some("2"))),
        0
    );
    assert_eq!(
        *results.more.cursor(SearchKind::Albums),
        SearchCursor::Next("2".into())
    );
    assert_eq!(
        results.extend_with(SearchKind::Albums, more(&[1, 2, 3], Some("3"))),
        2
    );
    assert_eq!(
        results.albums.iter().map(|a| a.id).collect::<Vec<_>>(),
        [1, 2, 3]
    );
    // A later page that adds nothing ends the tab, cursor or not.
    assert_eq!(
        results.extend_with(SearchKind::Albums, more(&[2, 3], Some("4"))),
        0
    );
    assert_eq!(*results.more.cursor(SearchKind::Albums), SearchCursor::Done);
    // Other tabs are untouched.
    assert_eq!(
        *results.more.cursor(SearchKind::Artists),
        SearchCursor::Start
    );
    let mut ended = SearchResults::default();
    ended.extend_with(SearchKind::Albums, more(&[7], None));
    assert_eq!(*ended.more.cursor(SearchKind::Albums), SearchCursor::Done);
}

#[test]
fn show_all_asks_the_search_catalog_once_then_pages_its_section() {
    let client = ApiClient::synthetic();
    client.accept_profile(42).unwrap();
    let canceled = AtomicBool::new(false);
    let calls = Mutex::new(Vec::new());
    let answer = |method: &str, params: &[(&str, String)]| -> Result<Value, ApiError> {
        calls.lock().unwrap().push((
            method.to_owned(),
            params
                .iter()
                .find(|(key, _)| *key == "start_from")
                .map(|(_, v)| v.clone()),
        ));
        match method {
            "catalog.getAudioSearch" => {
                assert!(params.contains(&("query", "query".into())));
                Ok(search_catalog())
            }
            "catalog.getSection" => {
                assert!(params.contains(&("section_id", "albums-section".into())));
                Ok(json!({"section": {"next_from": "page-2", "blocks": [
                    {"data_type": "music_playlists", "playlists_ids": ["-2000_8"]}]},
                    "playlists": [album(8, 1)]}))
            }
            _ => panic!("Unexpected method"),
        }
    };
    let first = client
        .search_more_request(
            42,
            " query ",
            SearchKind::Albums,
            None,
            None,
            &canceled,
            |_, m, p| answer(m, &p),
        )
        .unwrap();
    assert_eq!(first.albums[0].id, 8);
    let next = client
        .search_more_request(
            42,
            "query",
            SearchKind::Albums,
            Some(first.sections.clone()),
            Some("page-2"),
            &canceled,
            |_, m, p| answer(m, &p),
        )
        .unwrap();
    assert_eq!(next.next.as_deref(), Some("page-2"));
    assert_eq!(
        calls.into_inner().unwrap(),
        [
            ("catalog.getAudioSearch".to_owned(), None),
            ("catalog.getSection".to_owned(), None),
            ("catalog.getSection".to_owned(), Some("page-2".to_owned())),
        ]
    );
    // A search without the tab's section has nothing more, and asks nothing.
    let none = client
        .search_more_request(
            42,
            "query",
            SearchKind::Albums,
            Some(SearchSections::default()),
            None,
            &canceled,
            |_, _, _| panic!("No request without a section"),
        )
        .unwrap();
    assert!(none.albums.is_empty() && none.next.is_none());
}
