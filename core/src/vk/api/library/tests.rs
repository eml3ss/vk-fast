use super::*;

mod count {
    use super::*;
    use serde_json::json;

    fn client() -> ApiClient {
        let client = ApiClient::synthetic();
        client.accept_profile(42).unwrap();
        client
    }

    #[test]
    fn total_query_reads_one_native_row_without_advancing_library_or_mix() {
        let client = client();
        let canceled = AtomicBool::new(false);
        let count = client
            .library_count_request(42, &canceled, |_, params| {
                assert_eq!(
                    params,
                    vec![
                        ("owner_id", "42".into()),
                        ("count", "1".into()),
                        ("offset", "0".into())
                    ]
                );
                assert!(client.state.try_lock().is_ok());
                Ok(json!({"count":638,"items":[{"id":1}]}))
            })
            .unwrap();
        assert_eq!(count, 638);
        let state = client.state.lock().unwrap();
        assert!(state.streams.is_empty() && state.mix.is_none());
    }

    #[test]
    fn total_queries_reject_malformed_counts_cancellation_and_a_changed_account_generation() {
        let client = client();
        let canceled = AtomicBool::new(false);
        for value in [
            json!({}),
            json!({"count":null}),
            json!({"count":-1}),
            json!({"count":"638"}),
            json!({"count":1.5}),
        ] {
            assert!(matches!(
                client.library_count_request(42, &canceled, |_, _| Ok(value)),
                Err(ApiError::Format)
            ));
        }
        assert!(matches!(
            client.library_count_request(43, &canceled, |_, _| panic!(
                "Wrong account must stop before network"
            )),
            Err(ApiError::WrongAccount)
        ));
        canceled.store(true, Ordering::Release);
        assert!(matches!(
            client.library_count_request(42, &canceled, |_, _| panic!(
                "Canceled request must stop before network"
            )),
            Err(ApiError::Canceled)
        ));
        canceled.store(false, Ordering::Release);
        assert!(matches!(
            client.library_count_request(42, &canceled, |_, _| {
                client.state.lock().unwrap().generation += 1;
                Ok(json!({"count":638}))
            }),
            Err(ApiError::Unverified)
        ));
    }

    #[test]
    #[ignore = "requires a saved VK Fast session; reads count metadata only"]
    fn native_library_total_readonly() {
        let (profile, tokens) = crate::vk::music_session_store::restore_session()
            .unwrap()
            .expect("saved VK session");
        let client = ApiClient::new_token(tokens).unwrap();
        client.verify_owner(profile.id).unwrap();
        let page = client.page(profile.id, 0).unwrap();
        let native = client
            .library_count(profile.id, &AtomicBool::new(false))
            .unwrap();
        println!(
            "library total: native={}, first_page_total={:?}, first_page_rows={}",
            native,
            page.count,
            page.items.len()
        );
        assert_eq!(page.count, Some(native));
        assert!(native >= page.items.len());
    }

    #[test]
    fn track_access_key_returns_valid_alphanumeric_keys_and_survives_reload() {
        let client = ApiClient::synthetic();
        client.accept_profile(42).unwrap();
        let generation = client.state.lock().unwrap().generation;
        let canceled = AtomicBool::new(false);
        let raw = json!({
            "count": 2,
            "items": [
                {
                    "owner_id": 42,
                    "id": 101,
                    "title": "Uploaded",
                    "artist": "User",
                    "duration": 90,
                    "access_key": "0123456789abcdef12",
                    "url": "https://cdn.example.test/a.mp3"
                },
                {
                    "owner_id": 42,
                    "id": 102,
                    "title": "Bad key",
                    "artist": "User",
                    "duration": 90,
                    "access_key": "bad_key-with-punct",
                    "url": "https://cdn.example.test/b.mp3"
                }
            ]
        });
        let (_, streams) = parse_audio_get_page(&raw, 0).unwrap();
        client
            .commit_home_streams(42, generation, streams, &canceled)
            .unwrap();
        assert_eq!(
            client.track_access_key((42, 101)).as_deref(),
            Some("0123456789abcdef12")
        );
        assert_eq!(client.track_access_key((42, 102)), None);
        assert_eq!(client.track_access_key((42, 999)), None);

        // Reload metadata without access_key must preserve the known access_key.
        let reload_row = json!({
            "owner_id": 42,
            "id": 101,
            "url": "https://cdn.example.test/a-fresh.mp3"
        });
        client
            .commit_reload_metadata(42, generation, (42, 101), &reload_row)
            .unwrap();
        assert_eq!(
            client.track_access_key((42, 101)).as_deref(),
            Some("0123456789abcdef12")
        );
    }
}

mod actions {
    use super::*;
    use serde_json::json;

    fn client() -> ApiClient {
        let client = ApiClient::synthetic();
        client.accept_profile(42).unwrap();
        {
            let mut state = client.state.lock().unwrap();
            state.mix = Some(MixSession {
                token: Zeroizing::new("synthetic-token".into()),
                expires: now() + 3600,
                api_host: "web.api.vk.ru",
                previous_batch: vec![(42, 3)],
                previous_source: MixSource::Personal,
            });
        }
        client
    }

    #[test]
    fn rejected_music_key_refreshes_once_without_losing_the_verified_account_or_cursor() {
        let client = client();
        let generation = client.state.lock().unwrap().generation;
        let mut replacement = client.state.lock().unwrap().mix.clone().unwrap();
        replacement.token = Zeroizing::new("replacement-key".into());
        let mut fetched = 0;
        let mut requested = 0;
        let result = client.detail_request_with(
            42,
            generation,
            "audio.get",
            &AtomicBool::new(false),
            || {
                fetched += 1;
                Ok(replacement.clone())
            },
            |session| {
                requested += 1;
                if requested == 1 {
                    Err(ApiError::TokenExpired)
                } else {
                    assert_eq!(session.token.as_str(), "replacement-key");
                    Ok(json!({"items":[]}))
                }
            },
        );
        assert_eq!(result.unwrap(), json!({"items":[]}));
        assert_eq!((fetched, requested), (1, 2));
        let state = client.state.lock().unwrap();
        assert_eq!(state.verified_owner, Some(42));
        assert_eq!(state.generation, generation);
        assert_eq!(
            state.mix.as_ref().unwrap().token.as_str(),
            "replacement-key"
        );
    }

    #[test]
    fn the_whole_library_list_is_read_or_nothing() {
        let client = client();
        let canceled = AtomicBool::new(false);
        let rows = |ids: std::ops::Range<i64>| -> Vec<Value> {
            ids.map(|id| json!({"id": id, "owner_id": 42})).collect()
        };
        let mut offsets = Vec::new();
        let listed = client.library_keys_request(42, &canceled, |_, offset| {
            offsets.push(offset);
            let from = offset as i64 + 1;
            Ok(json!({"count": 130, "items": rows(from..(from + 100).min(131))}))
        });
        assert_eq!(offsets, [0, 100]);
        let listed = listed.unwrap();
        assert!(listed.len() == 130 && listed.contains(&(42, 130)));
        // Fewer rows than VK counts, a count that moved, a row sent twice.
        for (count, second) in [
            (130, rows(0..0)),
            (129, rows(101..130)),
            (130, rows(100..130)),
        ] {
            let listed = client.library_keys_request(42, &canceled, |_, offset| {
                Ok(if offset == 0 {
                    json!({"count": 130, "items": rows(1..101)})
                } else {
                    json!({"count": count, "items": second})
                })
            });
            assert_eq!(listed, Err(ApiError::Pagination));
        }
    }

    #[test]
    fn too_many_requests_waits_and_retries_reads_but_never_writes() {
        assert_eq!(
            detail_response("audio.add", r#"{"error":{"error_code":6}}"#),
            Err(ApiError::TooOften)
        );
        let client = client();
        let generation = client.state.lock().unwrap().generation;
        let mut requested = 0;
        let result = client.detail_request_with(
            42,
            generation,
            "catalog.getAudioArtist",
            &AtomicBool::new(false),
            || panic!("the cached key stays valid"),
            |_| {
                requested += 1;
                if requested < 3 {
                    Err(ApiError::TooOften)
                } else {
                    Ok(json!({"items":[]}))
                }
            },
        );
        assert_eq!(result.unwrap(), json!({"items":[]}));
        assert_eq!(requested, 3);

        let mut writes = 0;
        let result = client.detail_request_with(
            42,
            generation,
            "audio.add",
            &AtomicBool::new(false),
            || panic!("the cached key stays valid"),
            |_| {
                writes += 1;
                Err(ApiError::TooOften)
            },
        );
        assert_eq!(result, Err(ApiError::TooOften));
        assert_eq!(writes, 1, "a write is never repeated");
    }

    #[test]
    fn late_key_rejection_cannot_erase_concurrently_refreshed_credentials() {
        let client = client();
        let generation = client.state.lock().unwrap().generation;
        let mut requested = 0;
        client
            .detail_request_with(
                42,
                generation,
                "audio.getPlaylists",
                &AtomicBool::new(false),
                || panic!("The concurrent refresh must be reused"),
                |session| {
                    requested += 1;
                    if requested == 1 {
                        let mut replacement = session.clone();
                        replacement.token = Zeroizing::new("concurrent-key".into());
                        replacement.previous_batch = vec![(42, 19)];
                        client.state.lock().unwrap().mix = Some(replacement);
                        Err(ApiError::TokenExpired)
                    } else {
                        assert_eq!(session.token.as_str(), "concurrent-key");
                        assert_eq!(session.previous_batch, [(42, 19)]);
                        Ok(json!([]))
                    }
                },
            )
            .unwrap();
        assert_eq!(requested, 2);
    }

    #[test]
    fn key_refresh_is_bounded_and_never_repeats_a_mutation_or_network_failure() {
        for (method, error, attempts) in [
            ("audio.get", ApiError::TokenExpired, 2),
            ("audio.get", ApiError::Network, 1),
            ("audio.add", ApiError::TokenExpired, 1),
            ("audio.save", ApiError::TokenExpired, 1),
            ("audio.editPlaylist", ApiError::TokenExpired, 1),
            ("audio.futureMethod", ApiError::TokenExpired, 1),
        ] {
            let client = client();
            let generation = client.state.lock().unwrap().generation;
            let replacement = client.state.lock().unwrap().mix.clone().unwrap();
            let mut requested = 0;
            let result = client.detail_request_with(
                42,
                generation,
                method,
                &AtomicBool::new(false),
                || Ok(replacement.clone()),
                |_| {
                    requested += 1;
                    Err(error.clone())
                },
            );
            assert_eq!(result, Err(error));
            assert_eq!(requested, attempts, "{method}");
            let state = client.state.lock().unwrap();
            assert_eq!(state.verified_owner, Some(42));
            assert_eq!(state.generation, generation);
        }
    }

    #[test]
    fn canceled_or_replaced_account_cannot_retry_a_rejected_music_key() {
        for change_account in [false, true] {
            let client = client();
            let generation = client.state.lock().unwrap().generation;
            let canceled = AtomicBool::new(false);
            let result = client.detail_request_with(
                42,
                generation,
                "audio.get",
                &canceled,
                || panic!("A stale request must not refresh credentials"),
                |_| {
                    if change_account {
                        client.accept_profile(99).unwrap();
                    } else {
                        canceled.store(true, Ordering::Release);
                    }
                    Err(ApiError::TokenExpired)
                },
            );
            assert_eq!(
                result,
                Err(if change_account {
                    ApiError::Unverified
                } else {
                    ApiError::Canceled
                })
            );
            assert_eq!(
                client.state.lock().unwrap().verified_owner,
                Some(if change_account { 99 } else { 42 })
            );
        }
    }

    #[test]
    fn api_key_errors_are_distinct_from_website_session_expiration() {
        for code in [5, 27, 28] {
            let response = json!({"error":{"error_code":code}}).to_string();
            assert_eq!(
                detail_response("audio.add", &response),
                Err(ApiError::TokenExpired)
            );
            assert!(matches!(
                parse_mix_page(&response),
                Err(ApiError::TokenExpired)
            ));
        }
    }

    fn audio(owner: i64, id: i64, release: Option<&str>) -> Value {
        json!({"id":id,"owner_id":owner,"title":"Identical title","artist":"Identical artist",
            "duration":120,"release_audio_id":release})
    }

    /// Opt-in, read-only protocol diagnostic. Prints counts, never account IDs,
    /// track titles, private response bodies, credentials, or request URLs.
    #[test]
    #[ignore = "requires a saved VK Fast session and reads the current catalog"]
    fn native_library_like_counts_readonly() {
        let (profile, tokens) = crate::vk::music_session_store::restore_session()
            .expect("saved session should be readable")
            .expect("this opt-in diagnostic requires a saved session");
        let client = ApiClient::new_token(tokens).expect("saved session should be valid");
        client
            .verify_owner(profile.id)
            .expect("saved account should match VK");
        let canceled = AtomicBool::new(false);
        let generation = client.home_owner(profile.id, &canceled).unwrap();
        let native = client
            .detail_request(
                profile.id,
                generation,
                "audio.get",
                vec![
                    ("owner_id", profile.id.to_string()),
                    ("count", "100".into()),
                    ("offset", "0".into()),
                ],
                &canceled,
            )
            .expect("read-only native library request should succeed");
        let (tracks, _) = home_tracks(native["items"].as_array().unwrap()).unwrap();
        let report = |label: &str, tracks: &[Track]| {
            println!(
                "{label}: total={}, own={}, like_true={}, like_false={}, like_missing={}, own_false={}, release_ids={}",
                tracks.len(),
                tracks
                    .iter()
                    .filter(|track| track.owner_id == profile.id)
                    .count(),
                tracks
                    .iter()
                    .filter(|track| track.library_liked == Some(true))
                    .count(),
                tracks
                    .iter()
                    .filter(|track| track.library_liked == Some(false))
                    .count(),
                tracks
                    .iter()
                    .filter(|track| track.library_liked.is_none())
                    .count(),
                tracks
                    .iter()
                    .filter(
                        |track| track.owner_id == profile.id && track.library_liked == Some(false)
                    )
                    .count(),
                tracks
                    .iter()
                    .filter(|track| track.release_key.is_some())
                    .count()
            );
        };
        report("native own library first100", &tracks);
        let legacy = client
            .page_batch(profile.id, 0, 100)
            .expect("read-only website library request should succeed");
        report("legacy own library first100", &legacy.items);
        if let Some(first) = tracks.first() {
            let search = client
                .search(profile.id, &first.title, 0, &canceled)
                .expect("read-only search should succeed");
            report("native search first page", &search.tracks);
            if let Some(liked) = search
                .tracks
                .iter()
                .find(|track| track.library_liked == Some(true))
            {
                let fresh = client
                    .track_metadata(profile.id, liked.key(), &canceled)
                    .expect("read-only original metadata should succeed");
                report("fresh getById saved search source", &[fresh]);
            }
        }
        if let Some(album) = tracks.iter().find_map(|track| track.album.as_ref()) {
            let response = client
                .detail_request(
                    profile.id,
                    generation,
                    "audio.get",
                    vec![
                        ("owner_id", album.owner_id.to_string()),
                        ("playlist_id", album.id.to_string()),
                        ("access_key", album.access_key.clone().unwrap_or_default()),
                        ("count", "100".into()),
                        ("offset", "0".into()),
                    ],
                    &canceled,
                )
                .expect("read-only album request should succeed");
            let (rows, _) = home_tracks(response["items"].as_array().unwrap()).unwrap();
            report("native album first100", &rows);
        }
    }

    #[test]
    fn native_add_returns_owned_identity_and_delete_validates_every_reported_copy() {
        assert_eq!(
            parse_library_add(&json!({"items":[{"new_audio_id":901}]}), 42),
            Ok((42, 901))
        );
        assert_eq!(parse_library_add(&json!(901), 42), Ok((42, 901)));
        for invalid in [
            json!({"items":[]}),
            json!({"items":[{"new_audio_id":0}]}),
            json!(true),
            json!({"items":[{"new_audio_id":3},{"new_audio_id":4}]}),
        ] {
            assert_eq!(parse_library_add(&invalid, 42), Err(ApiError::Format));
        }
        assert_eq!(
            parse_library_remove(
                &json!({"audio_ids":["42_901","42_902","42_901"]}),
                42,
                (42, 901)
            ),
            Ok(vec![(42, 901), (42, 902)])
        );
        assert_eq!(
            parse_library_remove(&json!(1), 42, (42, 901)),
            Ok(vec![(42, 901)])
        );
        assert_eq!(
            parse_library_remove(&json!({"audio_ids":["99_901"]}), 42, (42, 901)),
            Err(ApiError::WrongAccount)
        );
        for invalid in [
            json!({"audio_ids":[]}),
            json!({"audio_ids":["42_902"]}),
            json!({"audio_ids":["42_901_extra"]}),
            json!(0),
        ] {
            assert_eq!(
                parse_library_remove(&invalid, 42, (42, 901)),
                Err(ApiError::Format)
            );
        }
        assert_eq!(parse_library_restore(&json!(1), (42, 901)), Ok((42, 901)));
        assert_eq!(
            parse_library_restore(&json!({"owner_id":42,"id":901}), (42, 901)),
            Ok((42, 901))
        );
        assert_eq!(
            parse_library_restore(&json!({"owner_id":99,"id":901}), (42, 901)),
            Err(ApiError::Format)
        );
    }

    #[test]
    fn mutation_transport_uses_source_credentials_and_restores_without_duplicate_add() {
        let client = client();
        let info = stream_info(
            &json!({"access_key":"synthetic_access","track_code":"synthetic/tracking=code"}),
            (-200, 7),
        );
        client.state.lock().unwrap().streams.insert((-200, 7), info);
        let response = client
            .library_action_request(
                42,
                (-200, 7),
                LibraryAction::Add,
                &AtomicBool::new(false),
                |_, method, params| {
                    assert_eq!(method, "audio.add");
                    assert_eq!(
                        params,
                        vec![
                            ("audio_id", "7".into()),
                            ("owner_id", "-200".into()),
                            ("access_key", "synthetic_access".into()),
                            ("track_code", "synthetic/tracking=code".into())
                        ]
                    );
                    Ok(json!({"items":[{"new_audio_id":901}]}))
                },
            )
            .unwrap();
        assert_eq!(parse_library_add(&response, 42), Ok((42, 901)));
        client
            .library_action_request(
                42,
                (42, 901),
                LibraryAction::Restore,
                &AtomicBool::new(false),
                |_, method, params| {
                    assert_eq!(method, "audio.restore");
                    assert_eq!(
                        params,
                        vec![("audio_id", "901".into()), ("owner_id", "42".into())]
                    );
                    Ok(json!(1))
                },
            )
            .unwrap();
        client
            .library_action_request(
                42,
                (42, 901),
                LibraryAction::Remove,
                &AtomicBool::new(false),
                |_, method, params| {
                    assert_eq!(method, "audio.delete");
                    assert_eq!(
                        params,
                        vec![("audio_id", "901".into()), ("owner_id", "42".into())]
                    );
                    Ok(json!({"audio_ids":["42_901"]}))
                },
            )
            .unwrap();
        let state = client.state.lock().unwrap();

        assert_eq!(state.mix.as_ref().unwrap().previous_batch, vec![(42, 3)]);
    }

    #[test]
    fn invalid_account_cancellation_and_stale_session_cannot_commit_library_actions() {
        let client = client();
        for (owner, key, action, canceled, expected) in [
            (
                99,
                (-200, 7),
                LibraryAction::Add,
                false,
                ApiError::WrongAccount,
            ),
            (
                42,
                (99, 7),
                LibraryAction::Remove,
                false,
                ApiError::WrongAccount,
            ),
            (
                42,
                (99, 7),
                LibraryAction::Restore,
                false,
                ApiError::WrongAccount,
            ),
            (42, (-200, 7), LibraryAction::Add, true, ApiError::Canceled),
            (42, (-200, 0), LibraryAction::Add, false, ApiError::Format),
        ] {
            assert_eq!(
                client.library_action_request(
                    owner,
                    key,
                    action,
                    &AtomicBool::new(canceled),
                    |_, _, _| panic!("invalid action must not reach HTTP")
                ),
                Err(expected)
            );
        }
        let mut requests = 0;
        assert_eq!(
            client.library_action_request(
                42,
                (-200, 7),
                LibraryAction::Add,
                &AtomicBool::new(false),
                |_, _, _| {
                    requests += 1;
                    Err(ApiError::Timeout)
                }
            ),
            Err(ApiError::Timeout)
        );
        assert_eq!(requests, 1);
        let canceled = AtomicBool::new(false);
        assert_eq!(
            client.library_action_request(
                42,
                (-200, 7),
                LibraryAction::Add,
                &canceled,
                |_, _, _| {
                    canceled.store(true, Ordering::Release);
                    Ok(json!({"items":[{"new_audio_id":901}]}))
                }
            ),
            Err(ApiError::Canceled)
        );
        assert_eq!(
            client.library_action_request(
                42,
                (-200, 7),
                LibraryAction::Add,
                &AtomicBool::new(false),
                |_, _, _| {
                    client.accept_profile(99).unwrap();
                    Ok(json!({"items":[{"new_audio_id":901}]}))
                }
            ),
            Err(ApiError::Unverified)
        );
    }

    #[test]
    fn source_delete_checks_fresh_membership_and_returns_only_exact_owned_copies() {
        let client = client();
        let read = std::cell::Cell::new(false);
        let result = client
            .remove_source_from_library_request(
                42,
                (-200, 7),
                &AtomicBool::new(false),
                || {
                    read.set(true);
                    let mut source = audio(-200, 7, None);
                    source["like"] = json!(true);
                    parse_track(&source)
                },
                |_, method, params| {
                    assert!(read.get());
                    assert_eq!(method, "audio.delete");
                    assert_eq!(
                        params,
                        vec![("audio_id", "7".into()), ("owner_id", "-200".into())]
                    );
                    Ok(json!({"audio_ids":["42_901","42_902"]}))
                },
            )
            .unwrap();
        assert_eq!(result, vec![(42, 901), (42, 902)]);
        let state = client.state.lock().unwrap();

        assert_eq!(state.mix.as_ref().unwrap().previous_batch, vec![(42, 3)]);
        assert_eq!(
            parse_library_source_remove(&json!({"audio_ids":["42_901","99_902"]}), 42),
            Err(ApiError::WrongAccount)
        );
        assert_eq!(
            parse_library_source_remove(&json!(1), 42),
            Err(ApiError::Format)
        );
        assert_eq!(
            parse_library_source_remove(&json!({"audio_ids":[]}), 42),
            Err(ApiError::Format)
        );
    }

    #[test]
    fn source_delete_rejects_unknown_or_stale_membership_before_mutation() {
        let client = client();
        let flag = AtomicBool::new(false);
        for like in [None, Some(false)] {
            let mut source = audio(-200, 7, None);
            source["like"] = json!(like);
            assert_eq!(
                client.remove_source_from_library_request(
                    42,
                    (-200, 7),
                    &flag,
                    || parse_track(&source),
                    |_, _, _| panic!("unknown membership cannot mutate")
                ),
                Err(ApiError::Rejected)
            );
        }
        assert_eq!(
            client.remove_source_from_library_request(
                99,
                (-200, 7),
                &flag,
                || panic!("wrong account cannot read"),
                |_, _, _| panic!("wrong account cannot mutate")
            ),
            Err(ApiError::WrongAccount)
        );
        assert_eq!(
            client.remove_source_from_library_request(
                42,
                (-200, 7),
                &AtomicBool::new(true),
                || panic!("canceled action cannot read"),
                |_, _, _| panic!("canceled action cannot mutate")
            ),
            Err(ApiError::Canceled)
        );
        assert_eq!(
            client.remove_source_from_library_request(
                42,
                (-200, 7),
                &flag,
                || {
                    let mut source = audio(-200, 7, None);
                    source["like"] = json!(true);
                    client.accept_profile(99).unwrap();
                    parse_track(&source)
                },
                |_, _, _| panic!("stale session cannot mutate")
            ),
            Err(ApiError::Unverified)
        );
    }

    #[test]
    fn legacy_tuple_retains_native_like_release_and_only_volatile_action_credentials() {
        let mut row = json!([7, -200, "", "Song", "Artist", 120]);
        row.as_array_mut().unwrap().resize(27, Value::Null);
        row[12] = json!("{\"like\":true}");
        row[20] = json!("tracking/context");
        row[24] = json!("synthetic_access");
        row[26] = json!("-200_777");
        let track = parse_track(&row).unwrap();
        assert_eq!(track.library_liked, Some(true));
        assert_eq!(track.release_key, Some((-200, 777)));
        let info = stream_info(&row, track.key());
        assert_eq!(
            info.access_key.as_ref().unwrap().as_str(),
            "synthetic_access"
        );
        assert_eq!(info.track_code.as_deref(), Some("tracking/context"));
        let native=parse_track(&json!({"id":7,"owner_id":-200,"title":"Song","artist":"Artist","duration":120,"like":false,"release_audio_id":"-200_777"})).unwrap();
        assert_eq!(native.library_liked, Some(false));
        assert_eq!(native.release_key, Some((-200, 777)));
    }
}
