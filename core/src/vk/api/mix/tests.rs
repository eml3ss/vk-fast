use super::*;

mod track {
    use super::*;
    use serde_json::json;

    fn client() -> ApiClient {
        let client = ApiClient::synthetic();
        client.accept_profile(42).unwrap();
        let mut state = client.state.lock().unwrap();
        state.mix = Some(MixSession {
            token: Zeroizing::new("synthetic-token".into()),
            expires: now() + 3600,
            api_host: "web.api.vk.ru",
            previous_batch: Vec::new(),
            previous_source: MixSource::Personal,
        });
        drop(state);
        client
    }

    fn batch(ids: &[i64]) -> Zeroizing<String> {
        Zeroizing::new(
            json!({"response": ids.iter().map(|id| json!({
            "owner_id":-7,"id":id,"title":"Track","artist":"Artist","duration":180,
            "url":"https://audio.example.test/stream.mp3"
        })).collect::<Vec<_>>()})
            .to_string(),
        )
    }

    #[test]
    fn native_track_mix_uses_entity_identity_and_source_specific_continuations_without_changing_library()
     {
        let client = client();
        let canceled = AtomicBool::new(false);
        let seed = MixSource::Track((-9, 11));
        let page = client
            .stream_mix_request(42, seed, &canceled, |session, params| {
                assert!(session.previous_batch.is_empty());
                assert_eq!(
                    params,
                    vec![
                        ("mix_id", "track_mix".into()),
                        ("entity_id", "-9_11".into())
                    ]
                );
                Ok(batch(&[101]))
            })
            .unwrap();
        assert!(page.has_more);
        assert_eq!(page.tracks[0].key(), (-7, 101));
        assert!(page.tracks[0].url.is_none());
        client
            .stream_mix_request(42, seed, &canceled, |session, params| {
                assert_eq!(session.previous_batch, [(-7, 101)]);
                assert_eq!(params, seed.params());
                Ok(batch(&[102]))
            })
            .unwrap();
        // A new source may legitimately begin with the preceding source's last
        // batch; that must not be rejected as a stuck remote continuation.
        client
            .stream_mix_request(42, MixSource::Personal, &canceled, |session, params| {
                assert!(session.previous_batch.is_empty());
                assert_eq!(params, vec![("mix_id", "vk_mix".into())]);
                Ok(batch(&[102]))
            })
            .unwrap();
        client
            .stream_mix_request(42, MixSource::Track((42, 12)), &canceled, |session, _| {
                assert!(session.previous_batch.is_empty());
                Ok(batch(&[102]))
            })
            .unwrap();
        let state = client.state.lock().unwrap();

        assert!(state.streams[&(-7, 101)].original_url.is_some());
        assert!(state.mix.as_ref().unwrap().previous_source == MixSource::Track((42, 12)));
    }

    #[test]
    fn a_batch_vk_repeats_once_is_asked_again_and_the_next_one_plays() {
        let client = client();
        let canceled = AtomicBool::new(false);
        client
            .stream_mix_request(42, MixSource::Personal, &canceled, |_, _| Ok(batch(&[101])))
            .unwrap();
        let asked = std::sync::atomic::AtomicUsize::new(0);
        let page = client
            .stream_mix_request(42, MixSource::Personal, &canceled, |_, _| {
                let first = asked.fetch_add(1, Ordering::Relaxed) == 0;
                Ok(batch(if first { &[101] } else { &[102] }))
            })
            .unwrap();
        assert_eq!(asked.load(Ordering::Relaxed), 2);
        assert_eq!(page.tracks[0].key(), (-7, 102));
        assert!(page.has_more);
    }

    #[test]
    fn repeated_same_mix_batch_fails_without_committing_it_and_empty_mix_is_not_a_library_fallback()
    {
        let client = client();
        let canceled = AtomicBool::new(false);
        let seed = MixSource::Track((-9, 11));
        client
            .stream_mix_request(42, seed, &canceled, |_, _| Ok(batch(&[101])))
            .unwrap();
        let asked = std::sync::atomic::AtomicUsize::new(0);
        assert!(matches!(
            client.stream_mix_request(42, seed, &canceled, |_, _| {
                asked.fetch_add(1, Ordering::Relaxed);
                Ok(batch(&[101]))
            }),
            Err(ApiError::Pagination)
        ));
        assert_eq!(asked.load(Ordering::Relaxed), MIX_ASKS);
        let empty = client
            .stream_mix_request(42, seed, &canceled, |_, _| Ok(batch(&[])))
            .unwrap();
        assert!(empty.tracks.is_empty() && !empty.has_more);
    }

    #[test]
    fn track_mix_rejects_bad_identities_cancellation_wrong_accounts_and_stale_generation() {
        let client = client();
        for seed in [(0, 1), (42, 0), (i64::MIN, 1), (-7, -1)] {
            assert!(matches!(
                client.track_mix(42, seed, &AtomicBool::new(false)),
                Err(ApiError::Format)
            ));
        }
        let seed = MixSource::Track((-9, 11));
        assert!(matches!(
            client.stream_mix_request(99, seed, &AtomicBool::new(false), |_, _| panic!(
                "wrong account reached network"
            )),
            Err(ApiError::WrongAccount)
        ));
        assert!(matches!(
            client.stream_mix_request(42, seed, &AtomicBool::new(true), |_, _| panic!(
                "canceled request reached network"
            )),
            Err(ApiError::Canceled)
        ));
        let canceled = AtomicBool::new(false);
        assert!(matches!(
            client.stream_mix_request(42, seed, &canceled, |_, _| {
                canceled.store(true, Ordering::Release);
                Ok(batch(&[101]))
            }),
            Err(ApiError::Canceled)
        ));
        assert!(client.state.lock().unwrap().streams.is_empty());
        assert!(
            client
                .state
                .lock()
                .unwrap()
                .mix
                .as_ref()
                .unwrap()
                .previous_batch
                .is_empty()
        );
        let fresh = self::client();
        assert!(matches!(
            fresh.stream_mix_request(42, seed, &AtomicBool::new(false), |_, _| {
                fresh.accept_profile(42).unwrap();
                Ok(batch(&[101]))
            }),
            Err(ApiError::Unverified)
        ));
        assert!(fresh.state.lock().unwrap().streams.is_empty());
        assert!(fresh.state.lock().unwrap().mix.is_none());
    }

    fn profile(id: i64) -> Profile {
        Profile {
            id,
            first_name: "Updated".into(),
            last_name: "Viewer".into(),
            avatar_url: None,
        }
    }

    #[test]
    fn refreshing_the_same_viewer_preserves_radio_and_prefetched_foreign_audio_through_library_rebase()
     {
        let client = client();
        let generation = client.state.lock().unwrap().generation;
        {
            let mut state = client.state.lock().unwrap();
            let mix = state.mix.as_mut().unwrap();
            mix.previous_source = MixSource::Track((-9, 11));
            mix.previous_batch = vec![(-7, 101)];
            state.streams.insert(
                (-7, 101),
                StreamInfo {
                    original_url: Some(Zeroizing::new(
                        "https://audio.example.test/radio.mp3".into(),
                    )),
                    ..Default::default()
                },
            );
        }
        let refreshed = client
            .refresh_profile_request(42, || Ok(profile(42)))
            .unwrap();
        assert_eq!(refreshed.display_name(), "Updated Viewer");
        {
            let state = client.state.lock().unwrap();
            assert_eq!(state.generation, generation);
            assert_eq!(state.mix.as_ref().unwrap().previous_batch, [(-7, 101)]);
        }
        let canceled = AtomicBool::new(false);
        let (page, streams) = parse_audio_get_page(
            &json!({"count":1,"items":[{"id":9,"owner_id":42,"title":"Library track","artist":"Artist","duration":180,"url":"https://audio.example.test/library.mp3"}]}),
            0,
        )
        .unwrap();
        client
            .commit_home_streams(42, generation, streams, &canceled)
            .unwrap();
        assert_eq!(page.items.len(), 1);
        let state = client.state.lock().unwrap();
        assert_eq!(state.generation, generation);

        assert!(state.streams[&(-7, 101)].original_url.is_some());
        assert!(state.streams[&(42, 9)].original_url.is_some());
        assert!(state.mix.as_ref().unwrap().previous_source == MixSource::Track((-9, 11)));
        assert_eq!(state.mix.as_ref().unwrap().previous_batch, [(-7, 101)]);
    }

    #[test]
    fn viewer_refresh_preserves_existing_music_on_network_error_and_verifies_an_initial_client() {
        let client = client();
        let generation = client.state.lock().unwrap().generation;
        assert!(matches!(
            client.refresh_profile_request(42, || Err(ApiError::Network)),
            Err(ApiError::Network)
        ));
        {
            let state = client.state.lock().unwrap();
            assert_eq!(state.generation, generation);
            assert_eq!(state.verified_owner, Some(42));
            assert!(state.mix.is_some());
        }
        client.reset_verification().unwrap();
        let generation = client.state.lock().unwrap().generation;
        assert_eq!(
            client
                .refresh_profile_request(42, || Ok(profile(42)))
                .unwrap()
                .id,
            42
        );
        let state = client.state.lock().unwrap();
        assert_eq!(state.verified_owner, Some(42));
        assert!(state.generation > generation);
        assert!(state.mix.is_none() && state.streams.is_empty());
    }

    #[test]
    fn checks_during_a_pause_keep_it_and_checks_right_after_one_double_it() {
        hold_vk_for(None);
        note_challenge();
        let first = with_hold(|slot| *slot).flatten().unwrap();
        assert_eq!(first.strikes, 1);
        // Requests already on their way when the pause began.
        note_challenge();
        let same = with_hold(|slot| *slot).flatten().unwrap();
        assert_eq!((same.strikes, same.until), (1, first.until));
        // The pause is over and VK still sends the app to its check.
        with_hold(|slot| {
            *slot = Some(Hold {
                until: Instant::now() - Duration::from_secs(1),
                strikes: 1,
            })
        });
        assert_eq!(vk_hold_left(), None);
        note_challenge();
        assert_eq!(with_hold(|slot| *slot).flatten().unwrap().strikes, 2);
        assert!(vk_hold_left().unwrap() > HOLD_FIRST);
        assert_eq!(hold_length(1), HOLD_FIRST);
        assert_eq!(hold_length(2), HOLD_FIRST * 2);
        assert_eq!(hold_length(40), HOLD_LONGEST);
        hold_vk_for(None);
    }

    /// Two requests go out together: one is sent to the check, the other,
    /// already on its way, is still answered.
    #[test]
    fn an_answer_to_an_earlier_request_does_not_end_the_pause() {
        hold_vk_for(None);
        note_challenge();
        clear_challenge();
        assert!(vk_hold_left().is_some());
        // Over by itself, VK answers: the next check counts anew.
        with_hold(|slot| {
            *slot = Some(Hold {
                until: Instant::now() - Duration::from_secs(1),
                strikes: 2,
            })
        });
        clear_challenge();
        assert!(with_hold(|slot| *slot).flatten().is_none());
    }

    #[test]
    fn a_redirect_to_the_check_and_too_many_requests_begin_the_pause() {
        for (status, location, check) in [
            (
                302,
                Some("https://vk.ru/challenge.html?hash=synthetic"),
                true,
            ),
            (302, Some("/429.html"), true),
            (429, None, true),
            (302, Some("https://vk.ru/login"), false),
            (302, None, false),
            (200, Some("/challenge.html"), false),
            (503, None, false),
        ] {
            assert_eq!(is_check(status, location), check, "{status} {location:?}");
        }
    }

    #[test]
    fn a_mix_asked_to_slow_down_rests_alone_and_a_captcha_starts_the_pause() {
        for (code, pause) in [(9, false), (14, true), (29, false)] {
            let text = format!(r#"{{"error":{{"error_code":{code}}}}}"#);
            hold_vk_for(None);
            end_method_rests();
            let refusal = if pause {
                ApiError::Limited
            } else {
                ApiError::TooOften
            };
            assert_eq!(parse_mix_page(&text).err(), Some(refusal.clone()));
            assert_eq!(vk_hold_left().is_some(), pause);
            assert_eq!(method_rests("audio.getStreamMixAudios"), !pause);
            assert!(!method_rests("audio.getStreamMixSettings"));
            hold_vk_for(None);
            assert_eq!(parse_mix_settings(&text).err(), Some(refusal));
            assert_eq!(vk_hold_left().is_some(), pause);
            assert_eq!(method_rests("audio.getStreamMixSettings"), !pause);
        }
        hold_vk_for(None);
        end_method_rests();
    }

    /// Likes taken back and given again a few times in a row: VK refuses
    /// that one action and goes on answering everything else.
    #[test]
    fn a_refused_action_does_not_stop_the_app() {
        hold_vk_for(None);
        end_method_rests();
        let client = client();
        let session = client.state.lock().unwrap().mix.clone().unwrap();
        for code in [9, 29] {
            let refused = format!(r#"{{"error":{{"error_code":{code}}}}}"#);
            for method in ["audio.restore", "audio.getPlaylistById"] {
                assert_eq!(detail_response(method, &refused), Err(ApiError::TooOften));
                assert_eq!(vk_hold_left(), None, "everything else still loads");
                assert!(method_rests(method) && !method_rests("audio.get"));
                // Background fills leave it alone; a press asks VK again.
                let sent = || client.post_api_method(&session, method, &[]).err();
                assert_eq!(crate::vk::pace::background(sent), Some(ApiError::TooOften));
                assert!(!crate::vk::pace::in_background());
                end_method_rests();
            }
        }
    }

    #[test]
    fn requests_held_back_during_a_pause_report_vk_s_limit() {
        assert_eq!(network(crate::vk::http::Error::held()), ApiError::Limited);
    }

    #[test]
    fn a_captcha_starts_the_pause_and_refusals_stop_retries() {
        hold_vk_for(None);
        end_method_rests();
        assert_eq!(
            detail_response("audio.getById", r#"{"error":{"error_code":14}}"#),
            Err(ApiError::Limited)
        );
        assert!(vk_hold_left().is_some());
        // An active hold prevents detail_request_with from sleeping and retrying.
        let client = client();
        let generation = client.state.lock().unwrap().generation;
        let mut calls = 0;
        let result = client.detail_request_with(
            42,
            generation,
            "audio.getById",
            &AtomicBool::new(false),
            || panic!("cached key stays valid"),
            |_| {
                calls += 1;
                Err(ApiError::Limited)
            },
        );
        assert_eq!(result, Err(ApiError::Limited));
        assert_eq!(calls, 1, "active vk_hold must stop read retry loop");
        hold_vk_for(None);
        // So does a method VK refused as called too often.
        let mut calls = 0;
        let result = client.detail_request_with(
            42,
            generation,
            "audio.getById",
            &AtomicBool::new(false),
            || panic!("cached key stays valid"),
            |_| {
                calls += 1;
                detail_response("audio.getById", r#"{"error":{"error_code":9}}"#)
            },
        );
        assert_eq!((result, calls), (Err(ApiError::TooOften), 1));
        end_method_rests();
    }

    #[test]
    fn expired_music_requests_sign_out_only_after_the_viewer_page_confirms_it() {
        let client = client();
        assert_eq!(
            client.confirm_expired(42, ApiError::Network),
            ApiError::Network
        );
        // The session is alive: keep it and restore a verification that a
        // failed refresh invalidated.
        client.reset_verification().unwrap();
        assert_eq!(
            client.confirm_expired_request(42, || Ok(profile(42))),
            ApiError::Temporary
        );
        assert_eq!(client.state.lock().unwrap().verified_owner, Some(42));
        for (fetched, expected) in [
            (Err(ApiError::Unverified), ApiError::Temporary),
            (Err(ApiError::Temporary), ApiError::Temporary),
            (Err(ApiError::Timeout), ApiError::Timeout),
            (Err(ApiError::Expired), ApiError::Expired),
            (Err(ApiError::NoSession), ApiError::NoSession),
            (Ok(profile(99)), ApiError::WrongAccount),
        ] {
            assert_eq!(client.confirm_expired_request(42, || fetched), expected);
        }
        client.accept_profile(99).unwrap();
        assert_eq!(
            client.confirm_expired_request(42, || Ok(profile(42))),
            ApiError::WrongAccount
        );
    }

    #[test]
    fn viewer_refresh_invalidates_an_account_change_but_cannot_erase_a_fresh_generation() {
        for error in [None, Some(ApiError::Expired)] {
            let client = client();
            let generation = client.state.lock().unwrap().generation;
            let result = client.refresh_profile_request(42, || match error.clone() {
                Some(error) => Err(error),
                None => Ok(profile(99)),
            });
            assert_eq!(result.err(), Some(error.unwrap_or(ApiError::WrongAccount)));
            let state = client.state.lock().unwrap();
            assert!(
                state.verified_owner.is_none() && state.mix.is_none() && state.streams.is_empty()
            );
            assert!(state.generation > generation);
        }
        let mismatch = client();
        assert!(matches!(
            mismatch
                .refresh_profile_request(99, || panic!("mismatched caller must stop before HTTP")),
            Err(ApiError::WrongAccount)
        ));
        assert!(mismatch.state.lock().unwrap().verified_owner.is_none());
        let stale = client();
        let result = stale.refresh_profile_request(42, || {
            stale.accept_profile(99).unwrap();
            Ok(profile(42))
        });
        assert_eq!(result.err(), Some(ApiError::Unverified));
        assert_eq!(stale.state.lock().unwrap().verified_owner, Some(99));
    }

    #[test]
    #[ignore = "requires a saved VK Fast session; only fetches music recommendations"]
    fn native_track_mix_readonly() {
        let (profile, tokens) = crate::vk::music_session_store::restore_session()
            .unwrap()
            .unwrap();
        let client = ApiClient::new_token(tokens).unwrap();
        client.verify_owner(profile.id).unwrap();
        let first = client.page(profile.id, 0).unwrap();
        let seed = first
            .items
            .iter()
            .find(|track| !track.artists.is_empty())
            .or_else(|| first.items.first())
            .unwrap();
        let canceled = AtomicBool::new(false);
        let mix = client.track_mix(profile.id, seed.key(), &canceled).unwrap();
        let next = client.track_mix(profile.id, seed.key(), &canceled).unwrap();
        println!(
            "track mix recommendations: first={}, next={}, has_more={}, next_has_more={}",
            mix.tracks.len(),
            next.tracks.len(),
            mix.has_more,
            next.has_more
        );
        assert!(!mix.tracks.is_empty());
        client.resolve(mix.tracks[0].key()).unwrap();
        println!("track mix first stream resolved without playback");
    }
}

mod playlist {
    use super::*;
    use serde_json::json;

    fn client() -> ApiClient {
        let client = ApiClient::synthetic();
        client.accept_profile(42).unwrap();
        let mut state = client.state.lock().unwrap();
        state.mix = Some(MixSession {
            token: Zeroizing::new("synthetic-web-token".into()),
            expires: now() + 3600,
            api_host: "web.api.vk.ru",
            previous_batch: Vec::new(),
            previous_source: MixSource::Personal,
        });
        drop(state);
        client
    }

    fn playlist() -> AlbumRef {
        AlbumRef {
            owner_id: -9,
            id: 11,
            title: "Playlist".into(),
            access_key: Some("synthetic-access-key-must-stay-private".into()),
            cover_url: None,
        }
    }

    fn batch(ids: &[i64]) -> Zeroizing<String> {
        Zeroizing::new(
            json!({"response": ids.iter().map(|id| json!({
                "owner_id":-7,"id":id,"title":"Recommendation","artist":"Artist","duration":180,
                "url":"https://audio.example.test/playlist-mix.mp3"
            })).collect::<Vec<_>>()})
            .to_string(),
        )
    }

    #[test]
    fn native_playlist_mix_uses_playlist_identity_and_keeps_its_continuation_separate() {
        let client = client();
        let canceled = AtomicBool::new(false);
        let reference = playlist();
        let seed = MixSource::Playlist((reference.owner_id, reference.id));
        let first = client
            .stream_mix_request(42, seed, &canceled, |session, params| {
                assert!(session.previous_batch.is_empty());
                assert_eq!(
                    params,
                    vec![
                        ("mix_id", "playlist_mix".into()),
                        ("entity_id", "-9_11".into()),
                    ]
                );
                assert!(!params.iter().any(|(_, value)| value.contains("access-key")));
                Ok(batch(&[101]))
            })
            .unwrap();
        assert!(first.has_more);
        assert_eq!(first.tracks[0].key(), (-7, 101));
        assert!(first.tracks[0].url.is_none());
        client
            .stream_mix_request(42, seed, &canceled, |session, params| {
                assert_eq!(session.previous_batch, [(-7, 101)]);
                assert_eq!(params, seed.params());
                Ok(batch(&[102]))
            })
            .unwrap();
        // Equal owner/id pairs in different domains are not the same radio source.
        client
            .stream_mix_request(42, MixSource::Track((-9, 11)), &canceled, |session, _| {
                assert!(session.previous_batch.is_empty());
                Ok(batch(&[102]))
            })
            .unwrap();
        client
            .stream_mix_request(42, seed, &canceled, |session, _| {
                assert!(session.previous_batch.is_empty());
                Ok(batch(&[102]))
            })
            .unwrap();
        assert!(matches!(
            client.stream_mix_request(42, seed, &canceled, |_, _| Ok(batch(&[102]))),
            Err(ApiError::Pagination)
        ));
        let state = client.state.lock().unwrap();
        assert!(state.streams[&(-7, 101)].original_url.is_some());
        assert!(state.mix.as_ref().unwrap().previous_source == seed);
    }

    #[test]
    fn playlist_mix_validates_source_account_cancellation_and_generation_before_committing() {
        let client = client();
        for (owner, id) in [(0, 1), (i64::MIN, 1), (42, 0), (-9, -1)] {
            let mut reference = playlist();
            reference.owner_id = owner;
            reference.id = id;
            assert!(matches!(
                client.playlist_mix(42, &reference, &AtomicBool::new(false)),
                Err(ApiError::Format)
            ));
        }
        assert!(matches!(
            client.playlist_mix(99, &playlist(), &AtomicBool::new(false)),
            Err(ApiError::WrongAccount)
        ));
        assert!(matches!(
            client.playlist_mix(42, &playlist(), &AtomicBool::new(true)),
            Err(ApiError::Canceled)
        ));
        let seed = MixSource::Playlist((-9, 11));
        let canceled = AtomicBool::new(false);
        assert!(matches!(
            client.stream_mix_request(42, seed, &canceled, |_, _| {
                canceled.store(true, Ordering::Release);
                Ok(batch(&[201]))
            }),
            Err(ApiError::Canceled)
        ));
        assert!(client.state.lock().unwrap().streams.is_empty());
        canceled.store(false, Ordering::Release);
        assert!(matches!(
            client.stream_mix_request(42, seed, &canceled, |_, _| {
                client.accept_profile(99).unwrap();
                Ok(batch(&[202]))
            }),
            Err(ApiError::Unverified)
        ));
        assert!(client.state.lock().unwrap().streams.is_empty());
    }

    #[test]
    fn verified_viewer_refresh_preserves_the_active_playlist_radio_and_prefetched_streams() {
        let client = client();
        let seed = MixSource::Playlist((-9, 11));
        client
            .stream_mix_request(42, seed, &AtomicBool::new(false), |_, _| Ok(batch(&[301])))
            .unwrap();
        let generation = client.state.lock().unwrap().generation;
        client
            .refresh_profile_request(42, || {
                Ok(Profile {
                    id: 42,
                    first_name: "Synthetic".into(),
                    last_name: "User".into(),
                    avatar_url: None,
                })
            })
            .unwrap();
        let state = client.state.lock().unwrap();
        assert_eq!(state.generation, generation);
        assert!(state.mix.as_ref().unwrap().previous_source == seed);
        assert_eq!(state.mix.as_ref().unwrap().previous_batch, [(-7, 301)]);
        assert!(state.streams[&(-7, 301)].original_url.is_some());
    }

    #[test]
    #[ignore = "requires a saved VK Fast session; only fetches playlist recommendations"]
    fn native_playlist_mix_readonly() {
        let (profile, tokens) = crate::vk::music_session_store::restore_session()
            .unwrap()
            .unwrap();
        let client = ApiClient::new_token(tokens).unwrap();
        client.verify_owner(profile.id).unwrap();
        let canceled = AtomicBool::new(false);
        let playlists = client.playlists(profile.id, &canceled).unwrap();
        let reference = &playlists
            .iter()
            .find(|playlist| playlist.track_count.is_some_and(|count| count > 0))
            .expect("A nonempty saved playlist")
            .album;
        let mix = client
            .playlist_mix(profile.id, reference, &canceled)
            .unwrap();
        let next = client
            .playlist_mix(profile.id, reference, &canceled)
            .unwrap();
        println!(
            "playlist mix recommendations: first={}, next={}, has_more={}",
            mix.tracks.len(),
            next.tracks.len(),
            next.has_more
        );
        assert!(!mix.tracks.is_empty());
        client.resolve(mix.tracks[0].key()).unwrap();
        println!("playlist mix stream resolved without playback");
    }
}
