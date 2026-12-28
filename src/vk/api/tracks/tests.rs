use super::*;
use crate::audio::quality::{Format, Quality};
use serde_json::json;

fn client() -> ApiClient {
    let client = ApiClient::synthetic();
    client.accept_profile(42).unwrap();
    client
}

fn row() -> Value {
    json!({"owner_id":-200,"id":7,"artist":"Synthetic Artist","title":"Track","duration":180,"dmca_blocked":true})
}

#[test]
fn exact_track_metadata_proves_existence_without_a_stream_and_only_empty_success_proves_absence() {
    let client = client();
    let canceled = AtomicBool::new(false);
    for (value, expected) in [(json!([row()]), Ok(true)), (json!([]), Ok(false))] {
        let result =
            client.verify_track_page_request(42, (-200, 7), &canceled, |_, method, params| {
                assert_eq!(method, "audio.getById");
                assert_eq!(params, vec![("audios", "-200_7".into())]);
                Ok(value)
            });
        assert_eq!(result, expected);
    }
    for value in [
        Value::Null,
        json!({}),
        json!([{"owner_id":42,"id":7,"artist":"Other","title":"Track","duration":180}]),
        json!([{"owner_id":-200,"id":7}]),
        json!([row(), row()]),
        json!([null]),
    ] {
        assert_eq!(
            client.verify_track_page_request(42, (-200, 7), &canceled, |_, _, _| Ok(value)),
            Err(ApiError::Format)
        );
    }
    assert!(client.state.lock().unwrap().streams.is_empty());
}

#[test]
fn a_linked_track_is_asked_for_with_the_links_hash_and_keeps_it() {
    let client = client();
    let canceled = AtomicBool::new(false);
    let track = client
        .linked_track_request(
            42,
            (-200, 7),
            Some("0a1b2c"),
            &canceled,
            |_, method, params| {
                assert_eq!(method, "audio.getById");
                assert_eq!(params, vec![("audios", "-200_7_0a1b2c".into())]);
                Ok(json!([{"owner_id":-200,"id":7,"artist":"A","title":"T","duration":180}]))
            },
        )
        .unwrap();
    assert_eq!(track.key(), (-200, 7));
    // Later audio requests for the track carry the hash too.
    let generation = client.state.lock().unwrap().generation;
    assert_eq!(
        client
            .playlist_audio_id(42, generation, (-200, 7), &canceled)
            .unwrap(),
        "-200_7_0a1b2c"
    );
    // Without a hash: as before. A malformed one is refused.
    client
        .linked_track_request(42, (5, 6), None, &canceled, |_, _, params| {
            assert_eq!(params, vec![("audios", "5_6".into())]);
            Ok(json!([]))
        })
        .unwrap_err();
    assert_eq!(
        client
            .linked_track_request(42, (5, 6), Some("a,b"), &canceled, |_, _, _| {
                panic!("a malformed hash is never sent")
            })
            .unwrap_err(),
        ApiError::Format
    );
}

#[test]
fn audio_streams_mp3_is_played_first_and_its_fallback_on_the_retry() {
    crate::audio::quality::set(Quality::High);
    let streams = json!({"audio_streams": [
        {"type": "aac", "url": "https://vd1.okcdn.example/?type=1"},
        {"type": "mp3", "url": "https://vd1.okcdn.example/?type=2",
            "fallback_url": "https://vd2.okcdn.example/?type=2"},
    ]});
    // A website row carries them as a JSON string at index 12.
    let mut row = vec![Value::Null; 14];
    row[2] = json!("https://psv.example/old.mp3?siren=1");
    row[12] = json!(streams.to_string());
    let info = stream_info(&Value::Array(row), (-5, 7));
    let servers = info.servers.clone().expect("read from the row");
    assert_eq!(servers.main.as_str(), "https://vd1.okcdn.example/?type=2");
    assert_eq!(
        servers.fallback.as_deref().map(String::as_str),
        Some("https://vd2.okcdn.example/?type=2")
    );
    // An object: its own field or `extra`; no known format or a bad link: none.
    assert!(media_servers(&streams, Quality::High).is_some());
    assert!(media_servers(&json!({"extra": streams}), Quality::High).is_some());
    assert!(
        media_servers(
            &json!({"audio_streams": [{"type": "hls_ts", "url": "https://a.example/"}]}),
            Quality::High
        )
        .is_none()
    );
    assert!(
        media_servers(
            &json!({"audio_streams": [{"type": "mp3", "url": "http://a.example/"}]}),
            Quality::High
        )
        .is_none()
    );

    let client = client();
    let generation = client.state.lock().unwrap().generation;
    let canceled = AtomicBool::new(false);
    client
        .commit_home_streams(42, generation, HashMap::from([((-5, 7), info)]), &canceled)
        .unwrap();
    assert_eq!(
        client.resolve((-5, 7)).unwrap().url,
        "https://vd1.okcdn.example/?type=2",
        "the site's own delivery first, not the older link"
    );
    // Nothing goes to VK here: asking for a new link fails at once.
    hold_vk_for(Some(Duration::from_secs(60)));
    assert_eq!(
        client.resolve_retry((-5, 7), &canceled).unwrap().url,
        "https://vd2.okcdn.example/?type=2"
    );
    // A later row without them keeps what was learned.
    client
        .commit_home_streams(
            42,
            generation,
            HashMap::from([(
                (-5, 7),
                StreamInfo {
                    original_url: Some("https://psv.example/new.mp3".to_owned().into()),
                    ..StreamInfo::default()
                },
            )]),
            &canceled,
        )
        .unwrap();
    assert_eq!(
        client.resolve((-5, 7)).unwrap().url,
        "https://vd1.okcdn.example/?type=2"
    );
    // No fallback server: the older link.
    let mut lone = vec![Value::Null; 14];
    lone[2] = json!("https://psv.example/old.mp3");
    lone[12] = json!({"audio_streams": [{"type": "mp3", "url": "https://vd1.okcdn.example/x"}]});
    client
        .commit_home_streams(
            42,
            generation,
            HashMap::from([((-5, 8), stream_info(&Value::Array(lone), (-5, 8)))]),
            &canceled,
        )
        .unwrap();
    assert_eq!(
        client.resolve_on((-5, 8), Server::Fallback).unwrap().url,
        "https://psv.example/old.mp3"
    );
}

#[test]
fn metadata_requests_carry_known_access_keys_and_return_album_titles() {
    let client = client();
    let generation = client.state.lock().unwrap().generation;
    client
        .commit_home_streams(
            42,
            generation,
            HashMap::from([(
                (-200, 7),
                StreamInfo {
                    access_key: Some(String::from("row-access").into()),
                    ..StreamInfo::default()
                },
            )]),
            &AtomicBool::new(false),
        )
        .unwrap();
    let tracks = client
        .tracks_metadata_request(
            42,
            &[(-200, 7), (42, 3)],
            &AtomicBool::new(false),
            |_, method, params| {
                assert_eq!(method, "audio.getById");
                assert_eq!(params, vec![("audios", "-200_7_row-access,42_3".into())]);
                Ok(
                    json!([{"owner_id":-200,"id":7,"artist":"A","title":"T","duration":180,
                "album":{"id":5,"owner_id":-9,"title":"Record","access_key":"k"}}]),
                )
            },
        )
        .unwrap();
    assert_eq!(tracks.len(), 1);
    assert_eq!(tracks[0].album.as_ref().unwrap().title, "Record");
    assert!(tracks[0].url.is_none());
}

#[test]
fn album_verification_only_reads_keyless_metadata_and_preserves_unknown_malformed_responses() {
    let client = client();
    let canceled = AtomicBool::new(false);
    let album = json!({"owner_id":-200,"id":9,"title":"Album","access_key":"synthetic-private-response-key"});
    for value in [album.clone(), json!({"playlist":album})] {
        assert_eq!(
            client.verify_album_page_request(42, -200, 9, &canceled, |_, method, params| {
                assert_eq!(method, "audio.getPlaylistById");
                // Exact parameters prohibit access_key, extra_fields,
                // creator lookups and any count/offset or audio.get walk.
                assert_eq!(
                    params,
                    vec![("owner_id", "-200".into()), ("playlist_id", "9".into())]
                );
                Ok(value)
            }),
            Ok(true)
        );
    }
    for value in [
        Value::Null,
        json!({}),
        json!([]),
        json!({"playlist":null}),
        json!({"playlist":{}}),
        json!({"playlist":[]}),
    ] {
        assert_eq!(
            client.verify_album_page_request(42, -200, 9, &canceled, |_, _, _| Ok(value)),
            Ok(false)
        );
    }
    for value in [
        json!(false),
        json!(""),
        json!({"items":[]}),
        json!({"playlist":{"owner_id":42,"id":9,"title":"Wrong owner"}}),
        json!({"owner_id":-200,"id":8,"title":"Wrong album"}),
        json!({"owner_id":-200,"title":"Missing identity"}),
        json!({"playlist":"unexpected"}),
    ] {
        assert_eq!(
            client.verify_album_page_request(42, -200, 9, &canceled, |_, _, _| Ok(value)),
            Err(ApiError::Format)
        );
    }
    assert!(client.state.lock().unwrap().streams.is_empty());
}

#[test]
fn verification_errors_remain_unknown_and_preflight_rejects_invalid_scope_without_requests() {
    let client = client();
    let canceled = AtomicBool::new(false);
    for error in [
        ApiError::Network,
        ApiError::Timeout,
        ApiError::NoStream,
        ApiError::Rejected,
        ApiError::Http(404),
        ApiError::Format,
    ] {
        assert_eq!(
            client.verify_track_page_request(
                42,
                (-200, 7),
                &canceled,
                |_, _, _| Err(error.clone())
            ),
            Err(error.clone())
        );
        assert_eq!(
            client.verify_album_page_request(42, -200, 9, &canceled, |_, _, _| Err(error.clone())),
            Err(error)
        );
    }
    for key in [(0, 7), (-200, 0), (-200, -1)] {
        assert_eq!(
            client.verify_track_page_request(42, key, &canceled, |_, _, _| panic!(
                "invalid track requested metadata"
            )),
            Err(ApiError::Format)
        );
    }
    for key in [(0, 9), (-200, 0), (-200, -1)] {
        assert_eq!(
            client.verify_album_page_request(42, key.0, key.1, &canceled, |_, _, _| panic!(
                "invalid album requested metadata"
            )),
            Err(ApiError::Format)
        );
    }
    canceled.store(true, Ordering::Release);
    assert_eq!(
        client.verify_track_page(42, (-200, 7), &canceled),
        Err(ApiError::Canceled)
    );
    assert_eq!(
        client.verify_album_page(42, -200, 9, &canceled),
        Err(ApiError::Canceled)
    );
    canceled.store(false, Ordering::Release);
    assert_eq!(
        client.verify_track_page(99, (-200, 7), &canceled),
        Err(ApiError::WrongAccount)
    );
    assert_eq!(
        client.verify_album_page(99, -200, 9, &canceled),
        Err(ApiError::WrongAccount)
    );
    assert!(client.state.lock().unwrap().streams.is_empty());
}

#[test]
fn late_cancellation_and_account_generation_changes_cannot_confirm_or_remove_links() {
    for album in [false, true] {
        for change in 0..3 {
            let client = client();
            let canceled = AtomicBool::new(false);
            let request = |_, _, _| {
                match change {
                    0 => canceled.store(true, Ordering::Release),
                    1 => client.accept_profile(99).unwrap(),
                    _ => client.state.lock().unwrap().generation += 1,
                }
                // Even successful absence must not overwrite a new scope.
                Ok(if album { Value::Null } else { json!([]) })
            };
            let result = if album {
                client.verify_album_page_request(42, -200, 9, &canceled, request)
            } else {
                client.verify_track_page_request(42, (-200, 7), &canceled, request)
            };
            assert_eq!(
                result,
                Err(if change == 0 {
                    ApiError::Canceled
                } else {
                    ApiError::Unverified
                })
            );
            assert!(client.state.lock().unwrap().streams.is_empty());
        }
    }
}

/// All the formats VK may name for a track, with FLAC only when it has one.
fn every_format(flac: bool) -> Value {
    let formats = ["aac", "aac_low", "dash", "flac", "hls_range", "mp3"];
    let streams: Vec<_> = formats
        .iter()
        .filter(|format| flac || **format != "flac")
        .map(|format| json!({"type": format, "url": format!("https://cdn.example/{format}")}))
        .collect();
    json!({"id": 7, "owner_id": -5, "url": "https://psv.example/old.mp3", "audio_streams": streams})
}

#[test]
fn each_quality_takes_its_own_format_or_the_next_best() {
    for (quality, flac, format) in [
        (Quality::Lossless, true, Format::Flac),
        (Quality::Lossless, false, Format::Mp3),
        (Quality::High, true, Format::Mp3),
        (Quality::Medium, true, Format::Aac),
        (Quality::Low, true, Format::AacLow),
    ] {
        let servers = media_servers(&every_format(flac), quality).unwrap();
        assert_eq!(servers.format, format, "{quality:?}");
        let link = servers.link(Server::Main).unwrap();
        assert_eq!(
            link.url,
            format!("https://cdn.example/{}", format.vk_name())
        );
        // A FLAC brings its MP3 along, to measure the loudness by.
        assert_eq!(
            link.twin.as_deref().map(String::as_str),
            (format == Format::Flac).then_some("https://cdn.example/mp3")
        );
    }
    // A track that has only one format plays in it, whatever is chosen.
    let lone = json!({"audio_streams": [{"type": "aac", "url": "https://cdn.example/aac"}]});
    for quality in Quality::ALL {
        assert_eq!(media_servers(&lone, quality).unwrap().format, Format::Aac);
    }
}

#[test]
fn a_new_quality_asks_vk_again_and_the_old_link_plays_only_without_an_answer() {
    let client = client();
    let generation = client.state.lock().unwrap().generation;
    let key = (-5, 7);
    let canceled = AtomicBool::new(false);
    let learn = || {
        client
            .commit_reload_metadata(42, generation, key, &every_format(true))
            .unwrap()
    };
    crate::audio::quality::set(Quality::High);
    learn();
    // Nothing goes to VK here: asking it fails at once.
    hold_vk_for(Some(Duration::from_secs(60)));
    let format = || client.resolve_cached(key, &canceled).unwrap().format;
    assert_eq!(format(), Format::Mp3);
    crate::audio::quality::set(Quality::Lossless);
    assert_eq!(format(), Format::Mp3, "VK did not answer");
    learn();
    assert_eq!(format(), Format::Flac);
    // A file to keep is asked for in its own quality.
    crate::audio::quality::set(Quality::Low);
    learn();
    assert_eq!(format(), Format::AacLow);
    let saved = |quality| client.resolve_to_save(key, quality, &canceled, false);
    assert_eq!(saved(Quality::Low).unwrap().format, Format::AacLow);
    assert_eq!(saved(Quality::High).err(), Some(ApiError::Temporary));
}

/// A link kept since yesterday no longer plays: the retry takes the new one
/// VK gives, and the other server only when the link is still the same.
#[test]
fn a_retry_takes_a_new_link_before_the_other_server() {
    let client = client();
    let generation = client.state.lock().unwrap().generation;
    let key = (-5, 7);
    let row = |link: &str| {
        json!({"id": 7, "owner_id": -5, "audio_streams": [
            {"type": "mp3", "url": link, "fallback_url": "https://vd2.okcdn.example/?x=1"},
        ]})
    };
    let learn = |link: &str| {
        client
            .commit_reload_metadata(42, generation, key, &row(link))
            .unwrap()
    };
    let old = "https://vd1.okcdn.example/?expires=1";
    learn(old);
    let retry = |failed: &str| {
        let server = client.server_after(key, Some(failed)).unwrap();
        client.resolve_on(key, server).unwrap().url
    };
    assert_eq!(retry(old), "https://vd2.okcdn.example/?x=1");
    learn("https://vd1.okcdn.example/?expires=2");
    assert_eq!(retry(old), "https://vd1.okcdn.example/?expires=2");
}
