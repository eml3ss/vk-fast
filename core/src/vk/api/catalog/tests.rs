use super::*;

mod playlists {
    use super::*;
    use serde_json::json;

    fn playlist(owner: i64, id: i64) -> Value {
        json!({
            "owner_id":owner,"id":id,"title":"Road &amp; Sea","count":0,
            "access_key":"synthetic-access-key",
            "description":"<b>Saved</b> &amp; followed",
            "photo":{"photo_300":"https://images.example.test/playlist.jpg"}
        })
    }

    #[test]
    fn own_library_playlists_keep_order_and_followed_reference_identity() {
        let response = json!({"count":3,"items":[
            playlist(42, 8), playlist(-99, 3), playlist(42, 8)
        ]});
        let page = parse_user_playlists(&response).unwrap();
        assert_eq!(page.total, Some(3));
        assert_eq!(page.received, 3);
        assert_eq!(
            page.items
                .iter()
                .map(|item| (item.album.owner_id, item.album.id))
                .collect::<Vec<_>>(),
            [(42, 8), (-99, 3)]
        );
        let followed = &page.items[1];
        assert_eq!(followed.album.title, "Road & Sea");
        assert_eq!(
            followed.album.access_key.as_deref(),
            Some("synthetic-access-key")
        );
        assert_eq!(
            followed.album.cover_url.as_deref(),
            Some("https://images.example.test/playlist.jpg")
        );
        assert_eq!(followed.subtitle, "Saved & followed");
        assert_eq!(followed.track_count, Some(0));
    }

    #[test]
    fn library_collection_types_and_creators_come_from_vk_metadata() {
        let value = serde_json::json!({"count":3,"items":[
            {"id":1,"owner_id":-20,"title":"Release","type":1,"permissions":{"edit":true},"main_artists":[{"id":"first","name":"First"},{"id":"second","name":"Second"}]},
            {"id":2,"owner_id":42,"title":"Mine","type":0,"album_type":0,"permissions":{"edit":true}},
            {"id":3,"owner_id":42,"title":"Saved copy","original":{"playlist_id":7,"owner_id":-99}}
        ],"profiles":[{"id":42,"first_name":"Current","last_name":"User"}],"groups":[{"id":99,"name":"Publisher"}]});
        let page = parse_user_playlists(&value).unwrap();
        assert_eq!(page.items[0].kind, CollectionKind::Album);
        assert_eq!(page.items[0].byline, "First, Second");
        assert!(!page.items[0].can_add_tracks);
        assert_eq!(page.items[1].kind, CollectionKind::Playlist);
        assert_eq!(page.items[1].byline, "Current User");
        assert!(page.items[1].can_add_tracks);
        assert_eq!(page.items[2].byline, "Publisher");
    }

    #[test]
    fn library_singles_and_eps_keep_their_release_kind() {
        let value = serde_json::json!({"count":3,"items":[
            {"id":1,"owner_id":-20,"title":"One","type":1,"album_type":"single"},
            {"id":2,"owner_id":-20,"title":"Few","type":1,"album_type":"ep"},
            {"id":3,"owner_id":-20,"title":"Long","type":1,"album_type":"main"}
        ]});
        let page = parse_user_playlists(&value).unwrap();
        let kinds: Vec<_> = page.items.iter().map(|item| item.release).collect();
        use crate::vk::artist_releases::Kind;
        assert_eq!(kinds, [Kind::Single, Kind::Ep, Kind::Album]);
        assert!(
            page.items
                .iter()
                .all(|item| item.kind == CollectionKind::Album)
        );
    }

    #[test]
    fn empty_library_is_valid_and_optional_fields_remain_optional() {
        let page = parse_user_playlists(&json!({"count":0,"items":[]})).unwrap();
        assert_eq!(page.total, Some(0));
        assert_eq!(page.received, 0);
        assert!(page.items.is_empty());
        let page = parse_user_playlists(&json!({"items":[{
            "owner_id":42,"id":1,"title":"A playlist"
        }]}))
        .unwrap();
        assert_eq!(page.total, None);
        assert_eq!(page.items[0].track_count, None);
        assert!(page.items[0].subtitle.is_empty());
    }

    #[test]
    fn pagination_addresses_requested_slots_when_vk_omits_hidden_playlists() {
        let items: Vec<_> = (1..=35).map(|id| playlist(42, id)).collect();
        let page = parse_user_playlists(&json!({"count":38,"items":items})).unwrap();
        assert_eq!(page.received, 35);
        assert_eq!(page.next_offset(0), None);
        let items: Vec<_> = (1..=98).map(|id| playlist(42, id)).collect();
        let page = parse_user_playlists(&json!({"count":206,"items":items})).unwrap();
        assert_eq!(page.next_offset(0), Some(100));
        assert_eq!(page.next_offset(100), Some(200));
        assert_eq!(page.next_offset(200), None);
    }

    #[test]
    fn invalid_library_shapes_and_references_fail_instead_of_becoming_recommendations() {
        for response in [
            json!({}),
            json!({"items":{}}),
            json!({"count":-1,"items":[]}),
            json!({"count":"3","items":[]}),
            json!({"items":[{"owner_id":0,"id":1,"title":"Invalid"}]}),
            json!({"items":[{"owner_id":42,"id":0,"title":"Invalid"}]}),
            json!({"items":[{"owner_id":42,"id":1,"title":""}]}),
            json!({"items":[{"owner_id":42,"id":1}]}),
        ] {
            assert!(matches!(
                parse_user_playlists(&response),
                Err(ApiError::Format)
            ));
        }
        assert!(matches!(
            parse_user_playlists(&json!({"items":vec![playlist(42, 1);101]})),
            Err(ApiError::TooLarge)
        ));
    }

    #[test]
    fn canceled_or_wrong_owner_playlist_requests_preserve_library_and_mix_state() {
        let client = ApiClient::synthetic();
        client.accept_profile(42).unwrap();
        {
            let mut state = client.state.lock().unwrap();
            state.streams.insert(
                (42, 7),
                StreamInfo {
                    reload_id: None,
                    original_url: Some(Zeroizing::new(
                        "https://audio.example.test/track.mp3".into(),
                    )),
                    ..Default::default()
                },
            );
            state.mix = Some(MixSession {
                token: Zeroizing::new("synthetic-token".into()),
                expires: now() + 3600,
                api_host: "web.api.vk.ru",
                previous_batch: vec![(42, 7)],
                previous_source: MixSource::Personal,
            });
        }
        assert!(matches!(
            client.playlists(42, &AtomicBool::new(true)),
            Err(ApiError::Canceled)
        ));
        assert!(matches!(
            client.playlists(99, &AtomicBool::new(false)),
            Err(ApiError::WrongAccount)
        ));
        let state = client.state.lock().unwrap();
        assert_eq!(state.streams.len(), 1);
        assert_eq!(state.mix.as_ref().unwrap().previous_batch, [(42, 7)]);
    }
}

mod details {
    use super::*;
    use serde_json::json;

    #[test]
    fn related_artists_come_only_from_the_related_links_block() {
        let value = json!({
            "links": [
                {"id": "a", "title": "Related One", "url": "https://vk.ru/artist/related_one",
                 "meta": {"content_type": "artist"},
                 "image": [{"width": 143, "url": "https://images.example.test/143.jpg"},
                           {"width": 1184, "url": "https://images.example.test/1184.jpg"}]},
                {"id": "b", "title": "Self", "url": "https://vk.ru/artist/canonical-1",
                 "meta": {"content_type": "artist"}},
                {"id": "c", "title": "Official group", "url": "https://vk.ru/club1",
                 "meta": {"content_type": "group"}},
                {"id": "d", "title": "Elsewhere", "url": "https://evil.example.test/artist/x",
                 "meta": {"content_type": "artist"}},
                {"id": "e", "title": "Pages artist", "url": "https://vk.ru/artist/pages_only",
                 "meta": {"content_type": "artist"}}
            ]
        });
        let blocks = vec![
            json!({"data_type": "links", "url": "https://vk.ru/artist/canonical-1/pages",
                   "links_ids": ["e"]}),
            json!({"data_type": "links", "url": "https://vk.ru/artist/canonical-1/related",
                   "links_ids": ["a", "b", "c", "d", "a", "missing"]}),
        ];
        assert_eq!(
            related_artists(&value, &blocks, &artist()),
            [RelatedArtist {
                artist: ArtistRef {
                    id: "related_one".into(),
                    name: "Related One".into(),
                },
                image_url: Some("https://images.example.test/143.jpg".into()),
            }]
        );
        assert!(related_artists(&value, &blocks[..1], &artist()).is_empty());
    }

    fn artist() -> ArtistRef {
        ArtistRef {
            id: "canonical-1".into(),
            name: "Canonical".into(),
        }
    }

    fn album() -> AlbumRef {
        AlbumRef {
            owner_id: -200,
            id: 3,
            title: "Album".into(),
            access_key: None,
            cover_url: None,
        }
    }

    fn track(id: i64) -> Value {
        json!({"id":id,"owner_id":-200,"artist":"Canonical","title":"Song","duration":120,
            "main_artists":[{"id":"canonical-1","name":"Canonical"}],
            "url":"https://audio.example.test/file.mp3"})
    }

    fn catalog() -> Value {
        json!({"catalog":{"default_section":"main","sections":[{"id":"main","blocks":[
            {"data_type":"artist","artists_ids":["canonical-1"]},
            {"data_type":"music_audios","audios_ids":["-200_2","-200_1"]},
            {"data_type":"music_playlists","layout":{"style":"artist_releases"},"playlists_ids":["-200_3","-200_4"]},
            {"data_type":"music_playlists","playlists_ids":["-200_99"]}
        ]}]},"artists":[
            {"id":"related","name":"Other"},
            {"id":"canonical-1","name":"Canonical","photo":[
                {"width":40,"url":"https://images.example.test/small.jpg"},
                {"width":900,"url":"https://images.example.test/large.jpg"},
                {"width":1200,"url":"http://localhost/wrong.jpg"}]}
        ],"audios":[track(1),track(99),track(2)],"playlists":[
            {"id":4,"owner_id":-200,"title":"Older"},
            {"id":99,"owner_id":-200,"title":"Editorial"},
            {"id":3,"owner_id":-200,"title":"Latest","photo":{"photo_600":"https://images.example.test/album.jpg"}}
        ]})
    }

    #[test]
    fn artist_catalog_obeys_explicit_blocks_and_excludes_auxiliary_and_editorial_data() {
        let (page, streams) = parse_artist_page(&catalog(), &artist()).unwrap();
        assert_eq!(page.artist, artist());
        assert_eq!(
            page.tracks.iter().map(Track::key).collect::<Vec<_>>(),
            [(-200, 2), (-200, 1)]
        );
        assert_eq!(
            page.latest_releases
                .iter()
                .map(|release| release.album.id)
                .collect::<Vec<_>>(),
            [3, 4]
        );
        assert!(page.tracks.iter().all(|track| track.url.is_none()));
        assert_eq!(streams.len(), 2);
        assert_eq!(
            page.image_url.as_deref(),
            Some("https://images.example.test/large.jpg")
        );
        assert_eq!(
            page.latest_releases[0].album.cover_url.as_deref(),
            Some("https://images.example.test/album.jpg")
        );
        let mut missing = catalog();
        missing["audios"] = json!([track(1)]);
        assert!(matches!(
            parse_artist_page(&missing, &artist()),
            Err(ApiError::Format)
        ));
        let unrelated = ArtistRef {
            id: "related".into(),
            name: "Other".into(),
        };
        assert!(matches!(
            parse_artist_page(&catalog(), &unrelated),
            Err(ApiError::Format)
        ));
    }

    #[test]
    fn exact_name_fallback_rejects_partial_or_ambiguous_artist_search_results() {
        let results = json!({"items":[{"id":"partial","name":"Canonical Remix"},{"id":"upper","name":"CANONICAL"},{"id":"canonical-1","name":"Canonical"}]});
        assert_eq!(
            exact_artist(&results, " Canonical ").unwrap().id,
            "canonical-1"
        );
        assert_eq!(exact_artist(&results, "CANONICAL").unwrap().id, "upper");
        assert!(exact_artist(&results, "canonical").is_err());
        assert!(exact_artist(&results, "Canonical Remi").is_err());
        assert!(exact_artist(&results, "Unknown").is_err());
        let ambiguous = json!({"items":[{"id":"one","name":"Same"},{"id":"two","name":"Same"}]});
        assert!(exact_artist(&ambiguous, "Same").is_err());
        let duplicates = json!({"items":[{"id":"one","name":"Same"},{"id":"one","name":"Same"},{"id":"two","name":"Same"}]});
        assert!(exact_artist(&duplicates, "Same").is_err());
    }

    #[test]
    fn track_versions_come_from_vk_subtitle_fields_in_all_payload_shapes() {
        let mut row = json!([7, 42, "", "CICADATEKK", "Artist", 120]);
        row.as_array_mut().unwrap().resize(17, Value::Null);
        for subtitle in ["Slowed", "Sped Up", "Remix &amp; Reverb"] {
            row[16] = json!(subtitle);
            let parsed = parse_track(&row).unwrap();
            assert_eq!(parsed.title, "CICADATEKK");
            assert_eq!(
                parsed.subtitle.as_deref(),
                Some(html_escape::decode_html_entities(subtitle).as_ref())
            );
            assert!(
                parsed
                    .display_title()
                    .contains(parsed.subtitle.as_deref().unwrap())
            );
            for field in ["subtitle", "subTitle"] {
                let mut value = json!({"id":7,"owner_id":42,"title":"CICADATEKK","artist":"Artist","duration":120});
                value[field] = json!(subtitle);
                assert_eq!(
                    parse_track(&value).unwrap().display_title(),
                    parsed.display_title()
                );
            }
        }
        for missing in [
            Value::Null,
            json!(false),
            json!(""),
            json!({"unexpected":1}),
        ] {
            row[16] = missing;
            assert!(parse_track(&row).unwrap().subtitle.is_none());
        }
    }

    #[test]
    fn legacy_rows_keep_each_canonical_artist_and_album_without_guessing_name_separators() {
        let mut row = json!([7, 42, "", "Song", "A &amp; B, Guest", 120]);
        row.as_array_mut().unwrap().resize(20, Value::Null);
        row[17] = json!([{"id":"artist-a","name":"A &amp; B"}]);
        row[18] = json!([{"id":"artist-b","name":"Guest"}]);
        row[19] = json!([-200, 3, "private-album-key"]);
        let parsed = parse_track(&row).unwrap();
        assert_eq!(parsed.artists.len(), 2);
        assert_eq!(parsed.artists[0].name, "A & B");
        assert_eq!(parsed.artists[1].id, "artist-b");
        assert_eq!(parsed.album.as_ref().unwrap().id, 3);
        assert_eq!(
            parsed.album.unwrap().access_key.as_deref(),
            Some("private-album-key")
        );
        row[17] = Value::Null;
        row[18] = Value::Null;
        assert!(parse_track(&row).unwrap().artists.is_empty());
    }

    #[test]
    fn album_metadata_is_bound_to_requested_identity_and_keeps_new_access_key() {
        let reference = album();
        let response = json!({"id":3,"owner_id":-200,"title":"Official title","access_key":"fresh",
            "year":2026,"main_artists":[{"id":"canonical-1","name":"Canonical"}],
            "photo":{"photo_600":"https://images.example.test/album.jpg"}});
        let page = parse_album_page(&response, &reference).unwrap();
        assert_eq!(page.album.title, "Official title");
        assert_eq!(page.album.access_key.as_deref(), Some("fresh"));
        assert_eq!(page.artists, [artist()]);
        assert_eq!(page.year, Some(2026));
        let mut other = response.clone();
        other["owner_id"] = json!(-201);
        assert!(matches!(
            parse_album_page(&other, &reference),
            Err(ApiError::Format)
        ));
    }

    #[test]
    fn saved_playlists_keep_their_playback_identity_but_show_the_original_group_creator() {
        let reference = AlbumRef {
            owner_id: 42,
            id: 3,
            title: "Saved".into(),
            access_key: Some("saved-key".into()),
            cover_url: None,
        };
        let value = json!({"playlist":{"id":3,"owner_id":42,"title":"Saved","access_key":"fresh-saved-key",
            "original":{"owner_id":-200,"playlist_id":99},"description":"Description","plays":861,
            "main_artists":[{"id":"canonical-1","name":"Musical performer"}]},
            "profiles":[{"id":42,"first_name":"Local","last_name":"Viewer"},{"id":200,"name":"Wrong namespace"}],
            "groups":[{"id":200,"name":"Original &amp; creator"}]});
        let page = parse_album_page(&value, &reference).unwrap();
        assert_eq!((page.album.owner_id, page.album.id), (42, 3));
        assert_eq!(page.album.access_key.as_deref(), Some("fresh-saved-key"));
        assert_eq!(
            page.creator,
            Some(PlaylistCreator {
                owner_id: -200,
                name: "Original & creator".into()
            })
        );
        assert_eq!(page.artists[0].name, "Musical performer");
        assert_eq!(page.description.as_deref(), Some("Description"));
        assert_eq!(page.stats.plays, Some(861));
    }

    #[test]
    fn playlist_person_creators_are_exact_optional_plain_text_and_do_not_fall_back_to_the_viewer_or_artist()
     {
        let reference = album();
        let mut value = json!({"playlist":{"id":3,"owner_id":-200,"title":"Playlist",
            "original":{"owner_id":7,"playlist_id":91},"main_artists":[{"id":"canonical-1","name":"Artist"}]},
            "profiles":[{"id":7,"first_name":"<b>First</b>","last_name":"Last &amp; Guest"}],
            "groups":[{"id":7,"name":"Wrong group"},{"id":200,"name":"Local group"}]});
        assert_eq!(
            parse_album_page(&value, &reference).unwrap().creator,
            Some(PlaylistCreator {
                owner_id: 7,
                name: "First Last & Guest".into()
            })
        );
        value["profiles"] = json!([{"id":42,"first_name":"Viewer"}]);
        assert!(
            parse_album_page(&value, &reference)
                .unwrap()
                .creator
                .is_none()
        );
        value["profiles"] =
            json!([{"id":7,"first_name":"X".repeat(2000),"last_name":"Y".repeat(2000)}]);
        assert_eq!(
            parse_album_page(&value, &reference)
                .unwrap()
                .creator
                .unwrap()
                .name
                .chars()
                .count(),
            512
        );
        assert!(playlist_creator_id(&json!({"owner_id":0})).is_none());
        assert!(playlist_creator_id(&json!({"owner_id":i64::MIN})).is_none());
    }

    #[test]
    fn optional_creator_lookup_uses_the_original_person_or_group_and_failure_cannot_block_playback()
    {
        let client = ApiClient::synthetic();
        client.accept_profile(42).unwrap();
        let canceled = AtomicBool::new(false);
        let generation = client.home_owner(42, &canceled).unwrap();
        for (owner, expected_method, expected_key, response) in [
            (
                7_i64,
                "users.get",
                "user_ids",
                json!([{"id":7,"first_name":"First","last_name":"Last"}]),
            ),
            (
                -8_i64,
                "groups.getById",
                "group_ids",
                json!({"groups":[{"id":8,"name":"Community"}]}),
            ),
        ] {
            let metadata = json!({"owner_id":42,"original":{"owner_id":owner}});
            let creator = client
                .playlist_creator_request(42, generation, &metadata, &canceled, |method, params| {
                    assert_eq!(method, expected_method);
                    assert_eq!(params, vec![(expected_key, owner.abs().to_string())]);
                    Ok(response)
                })
                .unwrap()
                .unwrap();
            assert_eq!(creator.owner_id, owner);
        }
        assert!(
            client
                .playlist_creator_request(
                    42,
                    generation,
                    &json!({"owner_id":7}),
                    &canceled,
                    |_, _| Err(ApiError::Network)
                )
                .unwrap()
                .is_none()
        );
        assert!(matches!(
            client.playlist_creator_request(
                42,
                generation,
                &json!({"owner_id":7}),
                &canceled,
                |_, _| Err(ApiError::WrongAccount)
            ),
            Err(ApiError::WrongAccount)
        ));
        canceled.store(true, Ordering::Release);
        assert!(matches!(
            client.playlist_creator_request(
                42,
                generation,
                &json!({"owner_id":7}),
                &canceled,
                |_, _| panic!("Canceled metadata lookup must not access the network")
            ),
            Err(ApiError::Canceled)
        ));
    }

    #[test]
    fn playlist_descriptions_preserve_multiline_text_and_strip_html_without_executing_it() {
        let reference = album();
        let value = json!({"id":3,"owner_id":-200,"title":"Playlist",
            "description":"<p>First &amp; second</p><p>Second<br/>third &#x2665;</p>Last &lt;3"});
        let page = parse_album_page(&value, &reference).unwrap();
        assert_eq!(
            page.description.as_deref(),
            Some("First & second\nSecond\nthird ♥\nLast <3")
        );
        let description = json!(
            "Before <b>bold</b> <a href=\"https://example.test/?q=>\">link</a><!-- don't show > this --><script>hidden()</script><style>hidden{}</style> after"
        );
        assert_eq!(
            playlist_description(Some(&description)).as_deref(),
            Some("Before bold link after")
        );
        assert_eq!(
            playlist_description(Some(&json!("One\rTwo\r\nThree\nFour"))).as_deref(),
            Some("One\nTwo\nThree\nFour")
        );
        assert_eq!(
            playlist_description(Some(&json!("I <3 music; 1 < 2"))).as_deref(),
            Some("I <3 music; 1 < 2")
        );
    }

    #[test]
    fn playlist_descriptions_are_optional_and_bounded_by_unicode_characters() {
        for value in [
            Value::Null,
            json!(true),
            json!(4),
            json!({}),
            json!([]),
            json!(" \n\t "),
            json!("<p></p>"),
            json!("<!-- only markup -->"),
        ] {
            assert!(playlist_description(Some(&value)).is_none());
        }
        assert!(playlist_description(None).is_none());
        let long = json!("я".repeat(20_000));
        let description = playlist_description(Some(&long)).unwrap();
        assert_eq!(description.chars().count(), 4096);
        let mut value = json!({"id":3,"owner_id":-200,"title":"Playlist"});
        assert!(
            parse_album_page(&value, &album())
                .unwrap()
                .description
                .is_none()
        );
        value["description"] = json!({"unexpected":"shape"});
        assert!(
            parse_album_page(&value, &album())
                .unwrap()
                .description
                .is_none()
        );
    }

    #[test]
    #[ignore = "requires a saved VK Fast session; prints metadata-presence flags only"]
    fn native_playlist_description_and_stats_readonly() {
        let (profile, tokens) = crate::vk::music_session_store::restore_session()
            .unwrap()
            .expect("saved session");
        let client = ApiClient::new_token(tokens).unwrap();
        client.verify_owner(profile.id).unwrap();
        let canceled = AtomicBool::new(false);
        let playlists = client.playlists(profile.id, &canceled).unwrap();
        let reference = &playlists.first().expect("saved playlist").album;
        let page = client.album_page(profile.id, reference, &canceled).unwrap();
        println!(
            "playlist page metadata flags: description={}, plays={}, created={}, updated={}, creator={}, tracks={}",
            page.description.is_some(),
            page.stats.plays.is_some(),
            page.stats.created_at.is_some(),
            page.stats.updated_at.is_some(),
            page.creator.is_some(),
            page.tracks.len()
        );
        assert_eq!(
            (page.album.owner_id, page.album.id),
            (reference.owner_id, reference.id)
        );
        assert!(
            page.creator.as_ref().is_some_and(
                |creator| !creator.name.is_empty() && creator.name.chars().count() <= 512
            )
        );
    }

    #[test]
    fn release_statistics_preserve_real_values_without_inventing_missing_fields() {
        let reference = album();
        let mut response = json!({"id":3,"owner_id":-200,"title":"Release","plays":861,
            "create_time":1785430260,"update_time":1785433860,"followers":9999});
        let page = parse_album_page(&response, &reference).unwrap();
        assert_eq!(
            page.stats,
            AlbumStats {
                plays: Some(861),
                created_at: Some(1_785_430_260),
                updated_at: Some(1_785_433_860),
            }
        );
        response["plays"] = json!(0);
        assert_eq!(
            parse_album_page(&response, &reference).unwrap().stats.plays,
            Some(0)
        );
        response.as_object_mut().unwrap().remove("plays");
        response.as_object_mut().unwrap().remove("create_time");
        response.as_object_mut().unwrap().remove("update_time");
        assert_eq!(
            parse_album_page(&response, &reference).unwrap().stats,
            AlbumStats::default()
        );
        response["plays"] = json!("861");
        response["create_time"] = json!("1785430260");
        assert_eq!(
            parse_album_page(&response, &reference).unwrap().stats.plays,
            Some(861)
        );
        assert_eq!(
            parse_album_page(&response, &reference)
                .unwrap()
                .stats
                .created_at,
            Some(1_785_430_260)
        );
    }

    #[test]
    fn release_statistics_ignore_invalid_numbers_and_non_second_timestamps() {
        for invalid in [
            json!(-1),
            json!(1.5),
            json!(true),
            json!({}),
            json!("unknown"),
            Value::Null,
        ] {
            let stats =
                album_stats(&json!({"plays":invalid,"create_time":invalid,"update_time":invalid}));
            assert_eq!(stats, AlbumStats::default());
        }
        for invalid_timestamp in [0, -1, 1_785_430_260_000_i64, i64::MAX] {
            let stats = album_stats(
                &json!({"create_time":invalid_timestamp,"update_time":invalid_timestamp}),
            );
            assert!(stats.created_at.is_none() && stats.updated_at.is_none());
        }
    }

    #[test]
    fn canceled_or_wrong_account_detail_requests_stop_before_any_network_or_library_mutation() {
        let client = ApiClient::synthetic();
        client.accept_profile(42).unwrap();
        let canceled = AtomicBool::new(true);
        assert!(matches!(
            client.artist_page(42, &artist(), &canceled),
            Err(ApiError::Canceled)
        ));
        assert!(matches!(
            client.album_page(42, &album(), &canceled),
            Err(ApiError::Canceled)
        ));
        assert!(matches!(
            client.tracks_metadata(42, &[(42, 7)], &canceled),
            Err(ApiError::Canceled)
        ));
        canceled.store(false, Ordering::Release);
        assert!(matches!(
            client.artist_page(99, &artist(), &canceled),
            Err(ApiError::WrongAccount)
        ));
        assert!(matches!(
            client.album_page(99, &album(), &canceled),
            Err(ApiError::WrongAccount)
        ));
        let state = client.state.lock().unwrap();
        assert!(state.streams.is_empty());
    }
}

mod track_count {
    use super::*;
    use serde_json::json;

    #[test]
    fn empty_items_without_zero_count_do_not_establish_an_empty_playlist() {
        let reference = AlbumRef {
            id: 71,
            owner_id: 42,
            title: "Fixture".into(),
            access_key: None,
            cover_url: None,
        };
        for count in [Some(0), Some(7), None] {
            let mut source = json!({"id":71,"owner_id":42,"title":"Fixture"});
            if let Some(count) = count {
                source["count"] = json!(count);
            }
            let mut page = parse_album_page(&source, &reference).unwrap();
            assert_eq!(page.confirmed_empty(), count == Some(0));
            page.observe_track_count(Some(0));
            assert_eq!(page.confirmed_empty(), count != Some(7));
            if count == Some(7) {
                assert_eq!(page.total_tracks, Some(7));
            }
        }
    }
}

mod collection_tracks {
    use super::*;
    use serde_json::json;

    fn row(id: usize) -> Value {
        json!({"id": id, "owner_id": -200, "artist": "Artist", "title": "Song", "duration": 120,
            "url": "https://audio.example.test/file.mp3"})
    }

    /// The result, the track IDs, and each request's `count` and `offset`.
    type Loaded = (Result<(), ApiError>, Vec<i64>, Vec<(usize, usize)>);

    /// Loads a playlist from `answer`, which gets `count` and `offset`.
    fn load(answer: impl FnMut(usize, usize) -> Result<Value, ApiError>) -> Loaded {
        load_page(None, usize::MAX, None::<fn(AlbumPage)>, answer).0
    }

    /// The same for a playlist VK said has `total` tracks, whose first ones
    /// go to `first`.
    fn load_page(
        total: Option<usize>,
        enough: usize,
        first: Option<impl FnMut(AlbumPage)>,
        mut answer: impl FnMut(usize, usize) -> Result<Value, ApiError>,
    ) -> (Loaded, Option<usize>) {
        let client = ApiClient::synthetic();
        client.accept_profile(42).unwrap();
        let canceled = AtomicBool::new(false);
        let generation = client.home_owner(42, &canceled).unwrap();
        let reference = AlbumRef {
            id: 71,
            owner_id: 42,
            title: "Fixture".into(),
            access_key: Some("synthetic-key".into()),
            cover_url: None,
        };
        let source = json!({"id": 71, "owner_id": 42, "title": "Fixture"});
        let mut page = parse_album_page(&source, &reference).unwrap();
        page.total_tracks = total;
        let mut asked = Vec::new();
        let result = client.collection_tracks_request(
            42,
            generation,
            &mut page,
            (enough, &canceled),
            |params| {
                assert_eq!(
                    params[..3],
                    [
                        ("owner_id", "42".to_owned()),
                        ("playlist_id", "71".to_owned()),
                        ("access_key", "synthetic-key".to_owned()),
                    ]
                );
                let value = |name| {
                    let found = params.iter().find(|(key, _)| *key == name).unwrap();
                    found.1.parse::<usize>().unwrap()
                };
                asked.push((value("count"), value("offset")));
                assert!(asked.len() < 50, "the list must end");
                answer(value("count"), value("offset"))
            },
            first,
        );
        assert!(page.tracks.iter().all(|track| track.url.is_none()));
        let state = client.state.lock().unwrap();
        assert!(
            page.tracks
                .iter()
                .all(|track| state.streams.contains_key(&track.key()))
        );
        drop(state);
        let ids = page.tracks.iter().map(|track| track.id).collect();
        ((result, ids, asked), page.next_track)
    }

    /// The rows VK sends for one request of a list of `total` tracks.
    fn rows(total: usize, limit: usize, offset: usize) -> Vec<Value> {
        (offset..total.min(offset + limit))
            .map(|index| row(index + 1))
            .collect()
    }

    fn ids(total: usize) -> Vec<i64> {
        (1..=total as i64).collect()
    }

    #[test]
    fn a_long_playlist_takes_one_request_per_thousand_tracks() {
        let (result, tracks, asked) =
            load(|count, offset| Ok(json!({"count": 2300, "items": rows(2300, count, offset)})));
        assert_eq!(result, Ok(()));
        assert_eq!(tracks, ids(2300));
        assert_eq!(asked, [(1000, 0), (1000, 1000), (1000, 2000)]);
    }

    #[test]
    fn fewer_rows_than_asked_do_not_end_the_list_early() {
        for limit in [100, 200] {
            for total in [30, 200, 350] {
                let (result, tracks, _) = load(|count, offset| {
                    Ok(json!({"count": total, "items": rows(total, count.min(limit), offset)}))
                });
                assert_eq!((result, tracks), (Ok(()), ids(total)));

                // Without a count the end is an empty page...
                let (result, tracks, asked) = load(|count, offset| {
                    Ok(json!({"items": rows(total, count.min(limit), offset)}))
                });
                assert_eq!((result, tracks), (Ok(()), ids(total)));
                assert_eq!(asked.last(), Some(&(1000, total)));

                // ...or VK's last page once more.
                let (result, tracks, _) = load(|count, offset| {
                    let offset = offset.min((total - 1) / limit * limit);
                    Ok(json!({"items": rows(total, count.min(limit), offset)}))
                });
                assert_eq!((result, tracks), (Ok(()), ids(total)));
            }
        }
    }

    #[test]
    fn a_long_list_is_shown_from_its_first_twenty_tracks() {
        let shown = |total: usize, known: Option<usize>| {
            let mut early = Vec::new();
            let ((result, tracks, asked), next) = load_page(
                known,
                usize::MAX,
                Some(|page: AlbumPage| {
                    assert!(page.unfinished);
                    assert_eq!(page.total_tracks, Some(total));
                    assert!(page.tracks.iter().all(|track| track.url.is_none()));
                    early.push(page.tracks.len());
                }),
                |count, offset| Ok(json!({"count": total, "items": rows(total, count, offset)})),
            );
            assert_eq!((result, tracks, next), (Ok(()), ids(total), None));
            (early, asked)
        };
        for known in [Some(1500), None] {
            assert_eq!(
                shown(1500, known),
                (vec![20], vec![(20, 0), (1000, 20), (1000, 1020)])
            );
        }
        // Nothing to wait for: one request, and no page in between.
        assert_eq!(shown(12, Some(12)), (vec![], vec![(1000, 0)]));
        assert_eq!(shown(40, Some(40)), (vec![], vec![(1000, 0)]));
        assert_eq!(shown(20, None), (vec![], vec![(20, 0)]));
    }

    #[test]
    fn of_a_very_long_list_only_the_beginning_is_read() {
        let open = |total: usize, enough| {
            let mut early = 0;
            let ((result, tracks, asked), next) = load_page(
                Some(total),
                enough,
                Some(|_: AlbumPage| early += 1),
                |count, offset| Ok(json!({"count": total, "items": rows(total, count, offset)})),
            );
            assert_eq!((result, early), (Ok(()), 1));
            assert_eq!(tracks, ids(tracks.len()));
            (tracks.len(), next, asked)
        };
        assert_eq!(open(5000, 200), (200, Some(200), vec![(20, 0), (180, 20)]));
        // As much as was shown before it was read again.
        assert_eq!(
            open(5000, 1500),
            (1500, Some(1500), vec![(20, 0), (1000, 20), (480, 1020)])
        );
        // One more reply brings all there is.
        assert_eq!(open(1000, 200), (1000, None, vec![(20, 0), (1000, 20)]));
    }

    #[test]
    fn a_reply_that_is_too_large_is_asked_again_in_small_pages() {
        let (result, tracks, asked) = load(|count, offset| {
            if offset >= 1000 && count > 100 {
                return Err(ApiError::TooLarge);
            }
            Ok(json!({"count": 1150, "items": rows(1150, count, offset)}))
        });
        assert_eq!(result, Ok(()));
        assert_eq!(tracks, ids(1150));
        assert_eq!(asked, [(1000, 0), (1000, 1000), (100, 1000), (100, 1100)]);

        let (result, _, asked) = load(|_, _| Err(ApiError::TooLarge));
        assert_eq!(result, Err(ApiError::TooLarge));
        assert_eq!(asked, [(1000, 0), (100, 0)]);
    }

    #[test]
    fn rows_vk_counts_but_does_not_send_end_the_list_and_a_repeated_page_is_an_error() {
        // Tracks 4, 8 and 10 of ten are not sent.
        let (result, tracks, _) = load(|count, offset| {
            let rows: Vec<_> = rows(10, count, offset)
                .into_iter()
                .filter(|row| ![4, 8, 10].contains(&row["id"].as_u64().unwrap()))
                .collect();
            Ok(json!({"count": 10, "items": rows}))
        });
        assert_eq!((result, tracks), (Ok(()), vec![1, 2, 3, 5, 6, 7, 9]));

        // VK has more but keeps sending the first page.
        let (result, _, asked) = load(|_, _| Ok(json!({"count": 500, "items": rows(500, 200, 0)})));
        assert_eq!(result, Err(ApiError::Pagination));
        assert_eq!(asked, [(1000, 0), (1000, 200)]);
        let (result, _, _) = load(|count, _| Ok(json!({"items": rows(5000, count, 0)})));
        assert_eq!(result, Err(ApiError::Pagination));
    }
}
