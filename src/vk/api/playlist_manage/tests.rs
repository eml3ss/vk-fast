use super::*;

mod edit {
    use std::cell::{Cell, RefCell};

    use super::*;
    use serde_json::json;

    fn client() -> ApiClient {
        let client = ApiClient::synthetic();
        {
            let mut state = client.state.lock().unwrap();
            state.verified_owner = Some(42);
            state.generation = 7;
            state.mix = Some(MixSession {
                token: Zeroizing::new("synthetic-radio-token".into()),
                expires: now() + 3600,
                api_host: "web.api.vk.ru",
                previous_batch: vec![(42, 71)],
                previous_source: MixSource::Personal,
            });
        }
        client
    }

    fn reference(owner: i64) -> AlbumRef {
        AlbumRef {
            owner_id: owner,
            id: 10,
            title: "Playlist".into(),
            access_key: Some("synthetic-access".into()),
            cover_url: None,
        }
    }

    fn metadata(owner: i64) -> Value {
        json!({"owner_id":owner,"id":10,"title":"Playlist","description":"First<br>Second &amp; third","type":"ugc","is_following":false,"permissions":{"edit":true,"delete":true},"no_discover":false})
    }

    fn update() -> PlaylistEditUpdate {
        PlaylistEditUpdate {
            title: "  New name  ".into(),
            description: "New description\nSecond line".into(),
            discoverable: None,
            cover: PlaylistCoverChange::Keep,
        }
    }

    fn cover(width: u32, height: u32) -> Vec<u8> {
        let mut bytes = Vec::new();
        image::codecs::jpeg::JpegEncoder::new(&mut bytes)
            .encode_image(&image::DynamicImage::new_rgb8(width, height))
            .unwrap();
        bytes
    }

    #[test]
    fn metadata_verifies_identity_permissions_and_discovery_without_rewriting_originals() {
        let client = client();
        let canceled = AtomicBool::new(false);
        let (_, details) = client
            .playlist_manage_metadata(42, &reference(42), &canceled, &mut |_, method, params| {
                assert_eq!(method, "audio.getPlaylistById");
                assert_eq!(
                    params,
                    [
                        ("owner_id", "42".into()),
                        ("playlist_id", "10".into()),
                        ("access_key", "synthetic-access".into())
                    ]
                );
                Ok(metadata(42))
            })
            .unwrap();
        assert!(details.can_edit && details.can_delete && !details.is_following);
        assert_eq!(details.discoverable, Some(true));
        assert_eq!(details.description, "First\nSecond & third");
        // VK leaves out no_discover on a public playlist, and says true on a
        // private one.
        for (no_discover, discoverable) in [(None, true), (Some(true), false)] {
            let mut value = metadata(42);
            match no_discover {
                Some(hidden) => value["no_discover"] = json!(hidden),
                None => {
                    value.as_object_mut().unwrap().remove("no_discover");
                }
            }
            let (_, details) = client
                .playlist_manage_metadata(42, &reference(42), &canceled, &mut |_, _, _| {
                    Ok(value.clone())
                })
                .unwrap();
            assert_eq!(details.discoverable, Some(discoverable));
        }
        let mut saved = metadata(42);
        saved["is_following"] = json!(true);
        saved["permissions"] = json!({"edit":false,"delete":false});
        saved["original"] = json!({"owner_id":-99,"playlist_id":999});
        saved.as_object_mut().unwrap().remove("no_discover");
        let (_, details) = client
            .playlist_manage_metadata(42, &reference(42), &canceled, &mut |_, _, _| {
                Ok(saved.clone())
            })
            .unwrap();
        assert!(!details.can_edit && details.can_delete && details.is_following);
        assert_eq!(details.playlist.owner_id, 42);
        assert_eq!(details.playlist.id, 10);
        assert_eq!(details.discoverable, None);
        assert!(matches!(
            client.playlist_manage_metadata(42, &reference(42), &canceled, &mut |_, _, _| Ok(
                metadata(-99)
            )),
            Err(ApiError::Format)
        ));
    }

    #[test]
    fn metadata_only_edit_preserves_tracks_and_radio_and_sends_one_native_update() {
        let client = client();
        let calls = RefCell::new(Vec::new());
        let mut update = update();
        update.discoverable = Some(false);
        client
            .edit_playlist_request(
                42,
                &reference(42),
                &update,
                &AtomicBool::new(false),
                |_, method, params| {
                    calls.borrow_mut().push(method);
                    if method == "audio.getPlaylistById" {
                        return Ok(metadata(42));
                    }
                    assert_eq!(method, "audio.editPlaylist");
                    assert_eq!(
                        params,
                        [
                            ("owner_id", "42".into()),
                            ("playlist_id", "10".into()),
                            ("title", "New name".into()),
                            ("description", "New description\nSecond line".into()),
                            ("no_discover", "1".into())
                        ]
                    );
                    assert!(!params.iter().any(|(key, _)| *key == "audio_ids"));
                    Ok(json!(1))
                },
                |_, _, _| panic!("Metadata edit must not upload a cover"),
            )
            .unwrap();
        assert_eq!(
            *calls.borrow(),
            ["audio.getPlaylistById", "audio.editPlaylist"]
        );
        let state = client.state.lock().unwrap();
        assert_eq!(state.mix.as_ref().unwrap().previous_batch, [(42, 71)]);
    }

    #[test]
    fn followed_copy_removal_uses_only_the_current_users_local_identity() {
        let client = client();
        let mut saved = metadata(42);
        saved["permissions"] = json!({"edit":false,"delete":false});
        saved["is_following"] = json!(true);
        saved["original"] = json!({"owner_id":-99,"playlist_id":999});
        let calls = RefCell::new(Vec::new());
        client
            .delete_playlist_request(
                42,
                &reference(42),
                &AtomicBool::new(false),
                |_, method, params| {
                    calls.borrow_mut().push(method);
                    if method == "audio.getPlaylistById" {
                        return Ok(saved.clone());
                    }
                    assert_eq!(method, "audio.deletePlaylist");
                    assert_eq!(
                        params,
                        [("owner_id", "42".into()), ("playlist_id", "10".into())]
                    );
                    Ok(json!(1))
                },
            )
            .unwrap();
        assert_eq!(
            *calls.borrow(),
            ["audio.getPlaylistById", "audio.deletePlaylist"]
        );
        saved["owner_id"] = json!(-99);
        assert_eq!(
            client.delete_playlist_request(
                42,
                &reference(-99),
                &AtomicBool::new(false),
                |_, method, _| {
                    assert_eq!(method, "audio.getPlaylistById");
                    Ok(saved.clone())
                }
            ),
            Err(ApiError::Rejected)
        );
    }

    #[test]
    fn edit_permissions_are_fresh_and_rejected_writes_are_never_retried() {
        let client = client();
        let mut denied = metadata(42);
        denied["permissions"] = json!({"edit":false,"delete":false});
        let count = Cell::new(0);
        assert_eq!(
            client.edit_playlist_request(
                42,
                &reference(42),
                &update(),
                &AtomicBool::new(false),
                |_, method, _| {
                    count.set(count.get() + 1);
                    assert_eq!(method, "audio.getPlaylistById");
                    Ok(denied.clone())
                },
                |_, _, _| panic!("Denied edit uploaded")
            ),
            Err(ApiError::Rejected)
        );
        assert_eq!(count.get(), 1);
        assert_eq!(
            client.delete_playlist_request(
                42,
                &reference(42),
                &AtomicBool::new(false),
                |_, method, _| {
                    assert_eq!(method, "audio.getPlaylistById");
                    Ok(denied.clone())
                }
            ),
            Err(ApiError::Rejected)
        );
        count.set(0);
        assert_eq!(
            client.edit_playlist_request(
                42,
                &reference(42),
                &update(),
                &AtomicBool::new(false),
                |_, method, _| {
                    count.set(count.get() + 1);
                    if method == "audio.getPlaylistById" {
                        Ok(metadata(42))
                    } else {
                        Err(ApiError::Network)
                    }
                },
                |_, _, _| panic!()
            ),
            Err(ApiError::Network)
        );
        assert_eq!(count.get(), 2);
    }

    #[test]
    fn cover_replacement_follows_verified_native_upload_save_and_attachment_protocol() {
        let client = client();
        let calls = RefCell::new(Vec::new());
        let bytes = cover(512, 512);
        let mut update = update();
        update.cover = PlaylistCoverChange::Replace(bytes.clone());
        client.edit_playlist_request(42, &reference(42), &update, &AtomicBool::new(false), |_,method,params| {
            calls.borrow_mut().push(method);
            Ok(match method {
                "audio.getPlaylistById" => metadata(42),
                "audio.editPlaylist" => json!(1),
                "photos.getAudioPlaylistCoverUploadServer" => { assert_eq!(params,[("owner_id","42".into())]);json!({"upload_url":"https://pu.vk.ru/c123/upload?opaque=value"}) },
                "photos.saveAudioPlaylistCover" => { assert_eq!(params,[("owner_id","42".into()),("response_json",json!({"server":12,"photos_list":"opaque","hash":"upload-hash"}).to_string())]);json!({"hash":"saved-hash","photo":{"id":12}}) },
                "audio.setPlaylistCoverPhoto" => { assert_eq!(params,[("hash","saved-hash".into()),("photo",json!({"id":12}).to_string()),("playlist_id","10".into()),("playlist_owner_id","42".into())]);json!({"photo_300":"https://sun9-1.userapi.com/cover.jpg"}) },
                _ => panic!("Unexpected method"),
            })
        }, |_,url,image| {
            calls.borrow_mut().push("upload");
            assert_eq!(url,"https://pu.vk.ru/c123/upload?opaque=value");
            assert_eq!(image,bytes);
            Ok(json!({"server":12,"photos_list":"opaque","hash":"upload-hash"}))
        }).unwrap();
        assert_eq!(
            *calls.borrow(),
            [
                "audio.getPlaylistById",
                "audio.editPlaylist",
                "photos.getAudioPlaylistCoverUploadServer",
                "upload",
                "photos.saveAudioPlaylistCover",
                "audio.setPlaylistCoverPhoto"
            ]
        );
        update.cover = PlaylistCoverChange::Remove;
        client
            .edit_playlist_request(
                42,
                &reference(42),
                &update,
                &AtomicBool::new(false),
                |_, method, params| {
                    if method == "audio.getPlaylistById" {
                        return Ok(metadata(42));
                    }
                    assert!(matches!(
                        method,
                        "audio.editPlaylist" | "audio.deletePlaylistCoverPhoto"
                    ));
                    if method == "audio.deletePlaylistCoverPhoto" {
                        assert_eq!(
                            params,
                            [("owner_id", "42".into()), ("playlist_id", "10".into())]
                        );
                    }
                    Ok(json!(1))
                },
                |_, _, _| panic!(),
            )
            .unwrap();
    }

    #[test]
    fn canceled_or_stale_management_cannot_continue_to_a_write_or_cover_attachment() {
        let client = client();
        assert!(matches!(
            client.playlist_manage_metadata(
                43,
                &reference(42),
                &AtomicBool::new(false),
                &mut |_, _, _| panic!()
            ),
            Err(ApiError::WrongAccount)
        ));
        assert!(matches!(
            client.playlist_manage_metadata(
                42,
                &reference(42),
                &AtomicBool::new(true),
                &mut |_, _, _| panic!()
            ),
            Err(ApiError::Canceled)
        ));
        let canceled = AtomicBool::new(false);
        assert_eq!(
            client.edit_playlist_request(
                42,
                &reference(42),
                &update(),
                &canceled,
                |_, method, _| {
                    assert_eq!(method, "audio.getPlaylistById");
                    canceled.store(true, Ordering::Release);
                    Ok(metadata(42))
                },
                |_, _, _| panic!()
            ),
            Err(ApiError::Canceled)
        );
        let client = self::client();
        assert_eq!(
            client.delete_playlist_request(
                42,
                &reference(42),
                &AtomicBool::new(false),
                |_, method, _| {
                    assert_eq!(method, "audio.getPlaylistById");
                    client.state.lock().unwrap().generation += 1;
                    Ok(metadata(42))
                }
            ),
            Err(ApiError::Unverified)
        );
        let client = self::client();
        let canceled = AtomicBool::new(false);
        let mut update = update();
        update.cover = PlaylistCoverChange::Replace(cover(512, 512));
        assert_eq!(
            client.edit_playlist_request(
                42,
                &reference(42),
                &update,
                &canceled,
                |_, method, _| Ok(match method {
                    "audio.getPlaylistById" => metadata(42),
                    "audio.editPlaylist" => json!(1),
                    "photos.getAudioPlaylistCoverUploadServer" =>
                        json!({"upload_url":"https://pu.vk.ru/upload"}),
                    _ => panic!("Canceled upload progressed to {method}"),
                }),
                |_, _, _| {
                    canceled.store(true, Ordering::Release);
                    Ok(json!({"server":1}))
                }
            ),
            Err(ApiError::Canceled)
        );
    }

    #[test]
    fn invalid_names_images_and_untrusted_upload_destinations_fail_before_sending_data() {
        for invalid in [
            "http://pu.vk.ru/upload",
            "https://pu.vk.ru.evil.test/upload",
            "https://evilvk.ru/upload",
            "https://user:pass@pu.vk.ru/upload",
            "https://pu.vk.ru:444/upload",
            "https://127.0.0.1/upload",
            "file:///tmp/cover",
            "https://pu.vk.ru/upload#fragment",
        ] {
            assert!(!valid_upload_url(invalid), "{invalid}");
        }
        assert!(valid_upload_url("https://pu.vk.ru/upload?opaque=1"));
        assert_eq!(validate_cover(b"invalid"), Err(ApiError::Format));
        assert_eq!(
            validate_cover(&vec![0; COVER_MAX_BYTES + 1]),
            Err(ApiError::TooLarge)
        );
        assert_eq!(validate_cover(&cover(299, 512)), Err(ApiError::Format));
        let client = client();
        for title in [
            String::new(),
            " ".into(),
            "a".repeat(101),
            "Control\0name".into(),
        ] {
            let mut update = update();
            update.title = title;
            assert_eq!(
                client.edit_playlist_request(
                    42,
                    &reference(42),
                    &update,
                    &AtomicBool::new(false),
                    |_, _, _| panic!(),
                    |_, _, _| panic!()
                ),
                Err(ApiError::Format)
            );
        }
        let mut update = update();
        update.cover = PlaylistCoverChange::Replace(b"invalid".to_vec());
        assert_eq!(
            client.edit_playlist_request(
                42,
                &reference(42),
                &update,
                &AtomicBool::new(false),
                |_, _, _| panic!(),
                |_, _, _| panic!()
            ),
            Err(ApiError::Format)
        );
    }
}

mod actions {
    use super::*;
    use serde_json::json;

    #[test]
    #[ignore = "requires a saved VK Fast session and only reads native playlist permissions"]
    fn native_playlist_edit_permissions_readonly() {
        let (profile, tokens) = crate::vk::music_session_store::restore_session()
            .unwrap()
            .unwrap();
        let client = ApiClient::new_token(tokens).unwrap();
        client.verify_owner(profile.id).unwrap();
        let canceled = AtomicBool::new(false);
        let generation = client.home_owner(profile.id, &canceled).unwrap();
        let response = client
            .detail_request(
                profile.id,
                generation,
                "audio.getPlaylists",
                vec![
                    ("owner_id", profile.id.to_string()),
                    ("count", "100".into()),
                    ("offset", "0".into()),
                ],
                &canceled,
            )
            .unwrap();
        let rows = response.get("items").and_then(Value::as_array).unwrap();
        println!(
            "playlist permissions: rows={}, permissions_present={}, edit_true={}, edit_false={}, following={}, original={}, own={}, albums={}",
            rows.len(),
            rows.iter()
                .filter(|row| row.get("permissions").is_some())
                .count(),
            rows.iter()
                .filter(|row| row["permissions"]["edit"] == true)
                .count(),
            rows.iter()
                .filter(|row| row["permissions"]["edit"] == false)
                .count(),
            rows.iter()
                .filter(|row| row["is_following"] == true)
                .count(),
            rows.iter()
                .filter(|row| row.get("original").is_some())
                .count(),
            rows.iter()
                .filter(|row| row["owner_id"].as_i64() == Some(profile.id))
                .count(),
            rows.iter().filter(|row| row["type"] == "album").count()
        );
    }

    fn client() -> ApiClient {
        let client = ApiClient::synthetic();
        client.accept_profile(42).unwrap();
        {
            let mut state = client.state.lock().unwrap();
            state.mix = Some(MixSession {
                token: Zeroizing::new("synthetic-native-token".into()),
                expires: now() + 3600,
                api_host: "web.api.vk.ru",
                previous_batch: vec![(-200, 1)],
                previous_source: MixSource::Personal,
            });
            state.streams.insert(
                (-200, 7),
                StreamInfo {
                    access_key: Some(Zeroizing::new("source-access".into())),
                    original_url: Some(Zeroizing::new(
                        "https://audio.example.test/source.mp3".into(),
                    )),
                    ..Default::default()
                },
            );
        }
        client
    }

    fn playlist(owner: i64) -> AlbumRef {
        AlbumRef {
            owner_id: owner,
            id: 10,
            title: "Editable".into(),
            access_key: Some("playlist-access".into()),
            cover_url: None,
        }
    }

    fn editable(owner: i64) -> Value {
        json!({"owner_id":owner,"id":10,"title":"Editable","type":"playlist","permissions":{"edit":true}})
    }

    #[test]
    fn playlist_edit_permission_never_follows_local_owner_or_saved_copy_identity() {
        let cases = [
            (editable(42), true),
            (editable(-200), true),
            (
                json!({"owner_id":42,"id":10,"title":"Missing permission"}),
                false,
            ),
            (
                json!({"owner_id":42,"id":10,"title":"Following","permissions":{"edit":true},"is_following":true,
                "original":{"owner_id":-9,"playlist_id":2}}),
                false,
            ),
            (
                json!({"owner_id":42,"id":10,"title":"Album","type":"album","permissions":{"edit":true}}),
                false,
            ),
            (
                json!({"owner_id":42,"id":10,"title":"Album","type":1,"permissions":{"edit":true}}),
                false,
            ),
            (
                json!({"owner_id":42,"id":-10,"title":"Generated","permissions":{"edit":true}}),
                false,
            ),
            (
                json!({"owner_id":42,"id":10,"title":"String permission","permissions":{"edit":"true"}}),
                false,
            ),
        ];
        // Independent rows check the field while retaining read-only rows for
        // the sidebar/search rather than filtering those public lists away.
        for (row, expected) in cases {
            assert_eq!(playlist_can_add_tracks(&row), expected);
            let parsed = parse_user_playlists(&json!({"items":[row]})).unwrap();
            assert_eq!(parsed.items.len(), 1);
            assert_eq!(parsed.items[0].can_add_tracks, expected);
        }
    }

    #[test]
    fn playlist_add_confirms_permission_sends_source_access_identity_and_retains_new_owner() {
        for target_owner in [42, -50] {
            let client = client();
            let target = playlist(target_owner);
            let mut calls = Vec::new();
            let owned = client
                .add_to_playlist_request(
                    42,
                    &target,
                    (-200, 7),
                    &AtomicBool::new(false),
                    |_, method, params| {
                        calls.push(method);
                        if method == "audio.getPlaylistById" {
                            assert_eq!(
                                params,
                                vec![
                                    ("owner_id", target_owner.to_string()),
                                    ("playlist_id", "10".into()),
                                    ("access_key", "playlist-access".into())
                                ]
                            );
                            Ok(json!({"playlist":editable(target_owner)}))
                        } else {
                            assert_eq!(method, "audio.addToPlaylist");
                            assert_eq!(
                                params,
                                vec![
                                    ("owner_id", target_owner.to_string()),
                                    ("playlist_id", "10".into()),
                                    ("audio_ids", "-200_7_source-access".into())
                                ]
                            );
                            Ok(json!([{"audio_id":901,"track_code":"new-tracking"}]))
                        }
                    },
                )
                .unwrap();
            assert_eq!(calls, ["audio.getPlaylistById", "audio.addToPlaylist"]);
            assert_eq!(owned, (target_owner, 901));
            let state = client.state.lock().unwrap();

            assert_eq!(state.mix.as_ref().unwrap().previous_batch, vec![(-200, 1)]);
            let new = state.streams.get(&owned).unwrap();
            assert_eq!(new.track_code.as_deref(), Some("new-tracking"));
            assert!(
                new.original_url.is_none() && new.reload_id.is_none() && new.access_key.is_none(),
                "A new owned audio must not inherit the source's credentials or reload identity"
            );
        }
    }

    #[test]
    fn playlist_removal_confirms_permission_and_sends_the_row_access_identity() {
        let client = client();
        let target = playlist(42);
        let mut calls = Vec::new();
        client
            .remove_from_playlist_request(
                42,
                &target,
                (-200, 7),
                &AtomicBool::new(false),
                |_, method, params| {
                    calls.push(method);
                    if method == "audio.getPlaylistById" {
                        Ok(json!({"playlist":editable(42)}))
                    } else {
                        assert_eq!(method, "audio.removeFromPlaylist");
                        assert_eq!(
                            params,
                            vec![
                                ("owner_id", "42".into()),
                                ("playlist_id", "10".into()),
                                ("audio_ids", "-200_7_source-access".into())
                            ]
                        );
                        Ok(json!(1))
                    }
                },
            )
            .unwrap();
        assert_eq!(calls, ["audio.getPlaylistById", "audio.removeFromPlaylist"]);
        // An explicit refusal fails; a read-only playlist is never written.
        for (metadata, reply, writes) in [
            (editable(42), json!(0), 1),
            (
                json!({"owner_id":42,"id":10,"title":"Saved","permissions":{"edit":false}}),
                json!(1),
                0,
            ),
        ] {
            let mut written = 0;
            let result = client.remove_from_playlist_request(
                42,
                &target,
                (-200, 7),
                &AtomicBool::new(false),
                |_, method, _| {
                    if method == "audio.getPlaylistById" {
                        Ok(json!({"playlist":metadata.clone()}))
                    } else {
                        written += 1;
                        Ok(reply.clone())
                    }
                },
            );
            assert_eq!(result, Err(ApiError::Rejected));
            assert_eq!(written, writes);
        }
    }

    #[test]
    fn reorder_moves_next_to_a_neighbour_in_my_music_or_an_own_playlist() {
        let client = client();
        for (playlist, neighbour, expected) in [
            (
                None,
                Neighbour::After((42, 5)),
                vec![
                    ("audio_id", "7".to_string()),
                    ("owner_id", "42".into()),
                    ("after", "5".into()),
                ],
            ),
            (
                Some(playlist(42)),
                Neighbour::Before((-200, 9)),
                vec![
                    ("audio_id", "7".to_string()),
                    ("owner_id", "-200".into()),
                    ("playlist_id", "10".into()),
                    ("before", "9".into()),
                ],
            ),
        ] {
            let audio = if playlist.is_some() {
                (-200, 7)
            } else {
                (42, 7)
            };
            let mut calls = Vec::new();
            client
                .reorder_audio_request(
                    42,
                    audio,
                    playlist.as_ref(),
                    neighbour,
                    &AtomicBool::new(false),
                    |_, method, params| {
                        calls.push(method);
                        if method == "audio.getPlaylistById" {
                            Ok(json!({"playlist":editable(42)}))
                        } else {
                            assert_eq!(params, expected);
                            Ok(json!(1))
                        }
                    },
                )
                .unwrap();
            assert_eq!(calls.last(), Some(&"audio.reorder"));
            assert_eq!(calls.len(), if playlist.is_some() { 2 } else { 1 });
        }
        let never = |_: u64,
                     _: &'static str,
                     _: Vec<(&'static str, String)>|
         -> Result<Value, ApiError> { panic!("no request expected") };
        // Foreign rows in My music, foreign playlists and self-neighbours
        // are refused before any request.
        assert_eq!(
            client.reorder_audio_request(
                42,
                (-1, 7),
                None,
                Neighbour::After((42, 5)),
                &AtomicBool::new(false),
                never
            ),
            Err(ApiError::WrongAccount)
        );
        assert_eq!(
            client.reorder_audio_request(
                42,
                (42, 7),
                Some(&playlist(-50)),
                Neighbour::After((42, 5)),
                &AtomicBool::new(false),
                never
            ),
            Err(ApiError::WrongAccount)
        );
        assert_eq!(
            client.reorder_audio_request(
                42,
                (42, 7),
                None,
                Neighbour::Before((42, 7)),
                &AtomicBool::new(false),
                never
            ),
            Err(ApiError::Format)
        );
        let refused = client.reorder_audio_request(
            42,
            (42, 7),
            None,
            Neighbour::After((42, 5)),
            &AtomicBool::new(false),
            |_, _, _| Ok(json!(0)),
        );
        assert_eq!(refused, Err(ApiError::Rejected));
    }

    #[test]
    fn release_titles_come_from_the_release_itself() {
        let client = client();
        let mut ep = playlist(-2000);
        ep.access_key = Some("ep-access".into());
        for (reply, expected) in [
            (
                json!({"playlist":{"owner_id":-2000,"id":10,"title":"BANANATEKK - Versions"}}),
                Ok(Some("BANANATEKK - Versions".to_string())),
            ),
            (
                json!({"owner_id":-2000,"id":10,"title":"Unnamed"}),
                Ok(None),
            ),
            (
                json!({"owner_id":-2000,"id":11,"title":"Other"}),
                Err(ApiError::Format),
            ),
        ] {
            let title = client.collection_title_request(
                42,
                &ep,
                &AtomicBool::new(false),
                |_, method, params| {
                    assert_eq!(method, "audio.getPlaylistById");
                    assert_eq!(
                        params,
                        vec![
                            ("owner_id", "-2000".to_string()),
                            ("playlist_id", "10".into()),
                            ("access_key", "ep-access".into()),
                        ]
                    );
                    Ok(reply.clone())
                },
            );
            assert_eq!(title, expected);
        }
    }

    #[test]
    fn stale_or_read_only_playlist_metadata_is_rejected_before_any_write() {
        let client = client();
        let target = playlist(42);
        for metadata in [
            json!({"owner_id":42,"id":10,"title":"Saved","permissions":{"edit":false}}),
            json!({"owner_id":42,"id":10,"title":"Saved","permissions":{"edit":true},"is_following":true}),
            editable(99),
        ] {
            let mut calls = 0;
            let result = client.add_to_playlist_request(
                42,
                &target,
                (-200, 7),
                &AtomicBool::new(false),
                |_, method, _| {
                    calls += 1;
                    assert_eq!(method, "audio.getPlaylistById");
                    Ok(metadata.clone())
                },
            );
            assert!(matches!(result, Err(ApiError::Rejected | ApiError::Format)));
            assert_eq!(calls, 1);
        }
        assert!(
            !client
                .state
                .lock()
                .unwrap()
                .streams
                .contains_key(&(42, 901))
        );
    }

    #[test]
    fn playlist_add_rejects_invalid_account_cancel_or_generation_before_mutation() {
        let client = client();
        let target = playlist(42);
        assert!(matches!(
            client.add_to_playlist_request(
                99,
                &target,
                (-200, 7),
                &AtomicBool::new(false),
                |_, _, _| panic!("wrong account reached request")
            ),
            Err(ApiError::WrongAccount)
        ));
        assert!(matches!(
            client.add_to_playlist_request(
                42,
                &target,
                (-200, 7),
                &AtomicBool::new(true),
                |_, _, _| panic!("canceled request reached API")
            ),
            Err(ApiError::Canceled)
        ));
        let canceled = AtomicBool::new(false);
        let mut calls = 0;
        assert!(matches!(
            client.add_to_playlist_request(42, &target, (-200, 7), &canceled, |_, method, _| {
                calls += 1;
                assert_eq!(method, "audio.getPlaylistById");
                canceled.store(true, Ordering::Release);
                Ok(editable(42))
            }),
            Err(ApiError::Canceled)
        ));
        assert_eq!(calls, 1);
        let stale = self::client();
        let mut calls = 0;
        assert!(matches!(
            stale.add_to_playlist_request(
                42,
                &target,
                (-200, 7),
                &AtomicBool::new(false),
                |_, method, _| {
                    calls += 1;
                    assert_eq!(method, "audio.getPlaylistById");
                    stale.accept_profile(42).unwrap();
                    Ok(editable(42))
                }
            ),
            Err(ApiError::Unverified)
        ));
        assert_eq!(calls, 1);
    }

    #[test]
    fn playlist_add_never_retries_failures_and_requires_a_confirmed_new_audio_id() {
        let client = client();
        let target = playlist(42);
        let mut calls = 0;
        assert!(matches!(
            client.add_to_playlist_request(
                42,
                &target,
                (-200, 7),
                &AtomicBool::new(false),
                |_, method, _| {
                    calls += 1;
                    if method == "audio.getPlaylistById" {
                        Ok(editable(42))
                    } else {
                        Err(ApiError::Network)
                    }
                }
            ),
            Err(ApiError::Network)
        ));
        assert_eq!(calls, 2);
        for value in [
            json!(true),
            json!(1),
            json!([]),
            json!([{"audio_id":0}]),
            json!([{"audio_id":9},{"audio_id":10}]),
            json!([{"audio_id":9,"owner_id":99}]),
        ] {
            assert!(matches!(
                parse_playlist_add(&value, 42),
                Err(ApiError::Format)
            ));
        }
        assert_eq!(
            parse_playlist_add(&json!([{"audio_id":"901"}]), 42).unwrap(),
            ((42, 901), None)
        );
        assert!(
            !client
                .state
                .lock()
                .unwrap()
                .streams
                .contains_key(&(42, 901))
        );
    }

    #[test]
    fn playlist_add_cannot_append_multiple_audio_ids_through_an_access_key() {
        let client = client();
        client
            .state
            .lock()
            .unwrap()
            .streams
            .get_mut(&(-200, 7))
            .unwrap()
            .access_key = Some(Zeroizing::new("key,99_123".into()));
        let mut calls = 0;
        assert!(matches!(
            client.add_to_playlist_request(
                42,
                &playlist(42),
                (-200, 7),
                &AtomicBool::new(false),
                |_, method, _| {
                    calls += 1;
                    assert_eq!(method, "audio.getPlaylistById");
                    Ok(editable(42))
                }
            ),
            Err(ApiError::Format)
        ));
        assert_eq!(calls, 1);
    }
}

mod creation {
    use super::*;
    use serde_json::json;

    fn client() -> ApiClient {
        let client = ApiClient::synthetic();
        client.accept_profile(42).unwrap();
        client
    }

    fn created() -> Value {
        json!({"owner_id":42,"id":71,"title":"My &amp; music","description":"","count":0,"permissions":{"edit":true}})
    }

    #[test]
    fn creation_sends_one_native_empty_playlist_request_and_keeps_library_and_radio_state() {
        let client = client();
        let generation = {
            let mut state = client.state.lock().unwrap();
            state.streams.insert(
                (-9, 7),
                StreamInfo {
                    original_url: Some(Zeroizing::new(
                        "https://audio.example.test/song.mp3".into(),
                    )),
                    ..Default::default()
                },
            );
            state.mix = Some(MixSession {
                token: Zeroizing::new("synthetic-radio-token".into()),
                expires: now() + 3600,
                api_host: "web.api.vk.ru",
                previous_batch: vec![(-9, 7)],
                previous_source: MixSource::Personal,
            });
            state.generation
        };
        let mut calls = 0;
        let playlist = client
            .create_playlist_request(
                42,
                "  My & music  ",
                &AtomicBool::new(false),
                |returned_generation, method, params| {
                    calls += 1;
                    assert_eq!(returned_generation, generation);
                    assert_eq!(method, "audio.createPlaylist");
                    assert_eq!(
                        params,
                        [
                            ("owner_id", "42".into()),
                            ("title", "My & music".into()),
                            ("description", String::new()),
                            ("audio_ids", String::new())
                        ]
                    );
                    Ok(created())
                },
            )
            .unwrap();
        assert_eq!(calls, 1);
        assert_eq!((playlist.album.owner_id, playlist.album.id), (42, 71));
        assert_eq!(playlist.album.title, "My & music");
        assert_eq!(playlist.track_count, Some(0));
        assert!(playlist.can_add_tracks);
        assert!(playlist.subtitle.is_empty());
        let state = client.state.lock().unwrap();
        assert_eq!(state.generation, generation);

        assert_eq!(state.streams.len(), 1);
        assert_eq!(state.mix.as_ref().unwrap().previous_batch, [(-9, 7)]);
    }

    #[test]
    fn creation_validates_names_before_dispatch_and_counts_unicode_characters() {
        let client = client();
        for title in [
            String::new(),
            " \t\n ".into(),
            "Name\ninside".into(),
            "nul\0name".into(),
            "a".repeat(PLAYLIST_TITLE_MAX_CHARS + 1),
        ] {
            assert!(matches!(
                client.create_playlist_request(
                    42,
                    &title,
                    &AtomicBool::new(false),
                    |_, _, _| panic!("Invalid name reached API")
                ),
                Err(ApiError::Format)
            ));
        }
        let title = "Я".repeat(PLAYLIST_TITLE_MAX_CHARS);
        let playlist = client
            .create_playlist_request(42, &title, &AtomicBool::new(false), |_, _, params| {
                assert_eq!(params[1].1, title);
                Ok(json!({"owner_id":42,"id":71,"title":title,"count":0}))
            })
            .unwrap();
        assert_eq!(
            playlist.album.title.chars().count(),
            PLAYLIST_TITLE_MAX_CHARS
        );
        assert!(
            !playlist.can_add_tracks,
            "Missing native permission must wait for the sidebar refresh"
        );
    }

    #[test]
    fn creation_rejects_wrong_owner_and_cancellation_without_dispatching() {
        let client = client();
        for owner in [0, -42, 43] {
            assert!(matches!(
                client.create_playlist_request(
                    owner,
                    "Playlist",
                    &AtomicBool::new(false),
                    |_, _, _| panic!("Wrong account reached API")
                ),
                Err(ApiError::WrongAccount)
            ));
        }
        assert!(matches!(
            client.create_playlist_request(
                42,
                "Playlist",
                &AtomicBool::new(true),
                |_, _, _| panic!("Canceled request reached API")
            ),
            Err(ApiError::Canceled)
        ));
    }

    #[test]
    fn creation_discards_canceled_or_stale_generation_replies() {
        let client = client();
        let canceled = AtomicBool::new(false);
        assert!(matches!(
            client.create_playlist_request(42, "Playlist", &canceled, |_, _, _| {
                canceled.store(true, Ordering::Release);
                Ok(created())
            }),
            Err(ApiError::Canceled)
        ));
        assert!(matches!(
            client.create_playlist_request(42, "Playlist", &AtomicBool::new(false), |_, _, _| {
                client.accept_profile(42).unwrap();
                Ok(created())
            }),
            Err(ApiError::Unverified)
        ));
    }

    #[test]
    fn creation_requires_direct_confirmed_account_playlist_metadata_and_native_permission() {
        let client = client();
        for response in [
            json!(1),
            json!(null),
            json!({"playlist":created()}),
            json!({"owner_id":42,"id":0,"title":"Invalid"}),
            json!({"owner_id":42,"id":-71,"title":"Generated"}),
            json!({"owner_id":42,"id":71}),
            json!({"owner_id":42,"id":71,"title":"   "}),
        ] {
            assert!(matches!(
                client.create_playlist_request(
                    42,
                    "Playlist",
                    &AtomicBool::new(false),
                    |_, _, _| Ok(response.clone())
                ),
                Err(ApiError::Format)
            ));
        }
        for owner in [0, -42, 43] {
            assert!(matches!(
                client.create_playlist_request(
                    42,
                    "Playlist",
                    &AtomicBool::new(false),
                    |_, _, _| Ok(json!({"owner_id":owner,"id":71,"title":"Other owner"}))
                ),
                Err(ApiError::WrongAccount)
            ));
        }
        let playlist = client
            .create_playlist_request(42, "Playlist", &AtomicBool::new(false), |_, _, _| {
                Ok(json!({"owner_id":42,"id":71,"title":"Playlist","permissions":{"edit":false}}))
            })
            .unwrap();
        assert!(!playlist.can_add_tracks);
    }

    #[test]
    fn creation_never_retries_an_ambiguous_or_rejected_mutation() {
        let client = client();
        for error in [
            ApiError::Network,
            ApiError::Timeout,
            ApiError::Rejected,
            ApiError::Expired,
        ] {
            let mut calls = 0;
            let returned = client.create_playlist_request(
                42,
                "Playlist",
                &AtomicBool::new(false),
                |_, _, _| {
                    calls += 1;
                    Err(error.clone())
                },
            );
            assert!(matches!(returned, Err(actual) if actual == error));
            assert_eq!(calls, 1);
        }
    }
}
