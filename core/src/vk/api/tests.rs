use super::*;
use serde_json::json;

#[test]
fn parses_track_artwork_from_raw_pair_and_web_object() {
    let mut row = json!([
        42,
        -7,
        "",
        "Title",
        "Artist",
        180,
        0,
        0,
        "",
        0,
        0,
        "",
        "",
        "",
        "https://images.example.test/small.jpg,https://images.example.test/player.jpg?a=1&amp;b=2"
    ]);
    let track = parse_track(&row).unwrap();
    assert_eq!(
        track.cover_url.as_deref(),
        Some("https://images.example.test/player.jpg?a=1&b=2")
    );
    row[14] = json!("https://images.example.test/only.jpg");
    assert_eq!(
        parse_track(&row).unwrap().cover_url.as_deref(),
        Some("https://images.example.test/only.jpg")
    );
    // Commas inside an address (a crop box) do not split it.
    let signed = |size: &str| {
        format!(
            "https://sun9-1.example.test/impg/a/b.jpg?size={size}&quality=95&crop=8,0,1483,1483&sign=0f&type=audio"
        )
    };
    row[14] = json!(format!("{},{}", signed("80x80"), signed("300x300")));
    assert_eq!(
        parse_track(&row).unwrap().cover_url,
        Some(signed("300x300"))
    );
    row[14] = json!(signed("80x80"));
    assert_eq!(parse_track(&row).unwrap().cover_url, Some(signed("80x80")));
    // An address cut before its signature, as older versions kept it, is
    // no cover once loaded: VK refuses it.
    let cut = "https://sun9-1.example.test/impg/a/b.jpg?size=300x300&quality=95&crop=8";
    assert!(crate::model::stored_cover_url(cut).is_none());
    assert_eq!(
        crate::model::stored_cover_url(&signed("80x80")),
        Some(signed("80x80"))
    );
    assert!(crate::model::stored_cover_url("https://images.example.test/a.jpg").is_some());
    row[14] = json!("");
    assert!(parse_track(&row).unwrap().cover_url.is_none());
    // The explicit mark: tuple flag bit 1024, or the object's field.
    assert!(!parse_track(&row).unwrap().explicit);
    row[10] = json!(1024 | 16);
    assert!(parse_track(&row).unwrap().explicit);
    row[10] = json!(16);
    assert!(!parse_track(&row).unwrap().explicit);
    for (field, value, explicit) in [
        ("is_explicit", json!(true), true),
        ("isExplicit", json!(1), true),
        ("is_explicit", json!(false), false),
    ] {
        let object = json!({"id":42,"owner_id":-7,"title":"Title","artist":"Artist","duration":180, field: value});
        assert_eq!(parse_track(&object).unwrap().explicit, explicit, "{field}");
        let api: Track = serde_json::from_value(object).unwrap();
        assert_eq!(api.explicit, explicit, "API {field}");
    }
    let object = json!({"id":42,"owner_id":-7,"title":"Title","artist":"Artist","duration":180,"coverUrl":"https://images.example.test/object.jpg"});
    assert_eq!(
        parse_track(&object).unwrap().cover_url.as_deref(),
        Some("https://images.example.test/object.jpg")
    );
    let object = json!({"id":42,"owner_id":-7,"title":"Title","artist":"Artist","duration":180,"album":{"thumb":{"photo_300":"https://images.example.test/album.jpg"}}});
    assert_eq!(
        parse_track(&object).unwrap().cover_url.as_deref(),
        Some("https://images.example.test/album.jpg")
    );
}

#[test]
fn one_odd_row_does_not_lose_the_page() {
    let good = serde_json::json!([7, 42, "", "Title", "Artist", 120]);
    let odd = serde_json::json!({"id": 8, "owner_id": 42, "title": null});
    let (tracks, streams) = home_tracks(&[odd.clone(), good.clone()]).unwrap();
    assert_eq!((tracks.len(), streams.len()), (1, 1));
    assert_eq!(tracks[0].key(), (42, 7));
    assert!(home_tracks(&[]).unwrap().0.is_empty());
    // Nothing readable at all is another format, not an empty list.
    assert_eq!(home_tracks(&[odd]).err(), Some(ApiError::Format));
}

#[test]
fn raw_and_object_audio_restrictions_keep_blocked_rows_without_guessing_from_the_url() {
    let base = serde_json::json!([7, 42, "", "Title", "Artist", 120]);
    assert_eq!(parse_track(&base).unwrap().unavailable, None);
    for (flags, restriction, expected) in [
        (0, 0, Some(false)),
        (4, 0, Some(true)),
        (8, 0, Some(false)),
        (0, 1, Some(true)),
        (8, 2, Some(true)),
    ] {
        let mut row = base.as_array().unwrap().clone();
        row.resize(22, Value::Null);
        row[10] = serde_json::json!(flags);
        row[21] = serde_json::json!(restriction);
        let raw = Value::Array(row);
        let (tracks, _) = home_tracks(&[raw]).unwrap();
        assert_eq!(tracks.len(), 1, "Unavailable audio must remain visible");
        assert_eq!(tracks[0].unavailable, expected);
    }
    for (extra, expected) in [
        (serde_json::json!({"dmca_blocked":true}), Some(true)),
        (serde_json::json!({"content_restricted":3}), Some(true)),
        (serde_json::json!({"content_restricted":0}), Some(false)),
        (
            serde_json::json!({"url":"https://vk.ru/mp3/audio_api_unavailable.mp3","legal_notices_type":4}),
            None,
        ),
    ] {
        let mut object = serde_json::json!({"id":7,"owner_id":42,"title":"Title","artist":"Artist","duration":120});
        object
            .as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        assert_eq!(parse_track(&object).unwrap().unavailable, expected);
    }
}

#[test]
fn keeps_reload_hashes_separate_from_track_metadata() {
    let row = json!([
        42,
        -7,
        "",
        "Title",
        "Artist",
        180,
        0,
        0,
        "",
        0,
        0,
        "",
        "",
        "/one/action/three/four/urlhash"
    ]);
    let info = stream_info(&row, (-7, 42));
    assert_eq!(
        info.reload_id.as_deref().map(|s| s.as_str()),
        Some("-7_42_action_urlhash")
    );
    assert!(info.original_url.is_none());
    let invalid = json!({"actionHash":"not,safe","urlHash":"other","url":""});
    assert!(stream_info(&invalid, (-7, 42)).reload_id.is_none());
}

#[test]
fn decodes_url_operation_vectors_without_executing_javascript() {
    let expected = "https://audio.example.test/track/index.m3u8?token=synthetic";
    let prefix = "https://vk.ru/mp3/audio_api_unavailable.mp3?extra=";
    for (data, ops) in [
        (
            "AhrOChm6lY9HDwrPBY5LEgfTCgXLlNrLC3qVDhjHy2SVAw5KzxGUBtn1od9OB2TLBJ1ZEw5OAgvOAwm",
            "",
        ),
        (
            "y2LOzwHOBNLZpw5LA29OpZH1m2OUEgvKBMKVA2nHCNqVDhnLDc5LBhbTyxHLlM9PzhvHlY86C3bODgG",
            "DG",
        ),
        (
            "iZ8/oZHXzgqQpI8IjguUmY0MoYCUzt8Uod9KpZKQkcbKiIuVlJnLjNG+C3q/jcaUjxy4mIu/iY4/iIG",
            "EaTl",
        ),
        (
            "kci/lIm/jti4DIuUicq/Dhm+EczLmY4VjsjKicGQot9KpZGUp2uUjZSMkJmUzsqIlZ4QzgrXodS/pYm",
            "DGL4cOS",
        ),
    ] {
        assert_eq!(
            decode_stream(&format!("{prefix}{data}#{ops}"), 42).unwrap(),
            expected
        );
    }
    let mut data = b"abcdefghijklmnopqrstuvwxyz".to_vec();
    shuffle(&mut data, 37).unwrap();
    assert_eq!(&data, b"fycnwadlkjboutvxzerpgmishq");
    assert!(decode_stream(&format!("{prefix}not-valid#unknown"), 42).is_err());
}

#[test]
fn account_bound_url_operations_use_native_bigint_math_without_truncating_new_vk_ids() {
    // Golden vectors generated by the first-party BigInt branch in
    // common.1151d726.js module238725, not by this Rust decoder. `s` still
    // uses the distinct JS Number/i32 branch covered by the preceding test.
    let expected = "https://audio.example.test/track/index.m3u8?token=synthetic";
    for (viewer, data, operations) in [
        (
            42,
            "ChbOzgvZp21HB3qUzweUAxH1Ahr0C3rRlMLLB3rUBc9LDc8Vl3nOBwvPywnUztHKExiZDt1REhrUyZ0=",
            "AqSZnW==",
        ),
        (
            3_000_000_001,
            "DgTLDgG4zhnUywLUCgvLCY5PCMf1Bc94Dc5TB3LWAs8VyZ9OmZP4DgvZDhrLy2qVBNvHps50zw1OA28=",
            "AqSXnW==",
        ),
        (
            4_294_967_301,
            "Ac8VBw1WC3HOzhrOC3j5Axn4zwfOlI9LDdnPogXLyw9OpZ1OAwnRBI46BMfWB3vOBNvLyY50zwrLl2S=",
            "AqS3mW==",
        ),
        (
            9_007_199_254_740_991,
            "AgvWl29Ol3rLlI9KDhHZpw55C2vHl2vZm29Oyw5TDwT1y3bOAwLOBI46BgLLlMrLCMnHp3H0Dg1OogS=",
            "AqSTmty=",
        ),
        (
            42,
            "AgvUDgvTEhbVy2rZy3i6Dgv5lI9Ol3nVCgLOptm4DhmVDwuVyw54DgfRBhq/zwqUAxvUys50zw1PA3q=",
            "AqS5mda3mtK5mJuOnZqWotKZ",
        ),
    ] {
        let data = data.trim_end_matches('=');
        let operations = operations.trim_end_matches('=');
        let url = format!("https://vk.ru/mp3/audio_api_unavailable.mp3?extra={data}#{operations}");
        assert_eq!(
            decode_stream(&url, viewer).unwrap(),
            expected,
            "viewer={viewer}"
        );
    }
    let mut legacy = decode_vk_base64(
        "DgTLDgG4zhnUywLUCgvLCY5PCMf1Bc94Dc5TB3LWAs8VyZ9OmZP4DgvZDhrLy2qVBNvHps50zw1OA28=",
    )
    .unwrap();
    shuffle(&mut legacy, i64::from(17_i32 ^ 3_000_000_001_u32 as i32)).unwrap();
    assert_ne!(
        String::from_utf8_lossy(&legacy),
        expected,
        "The old 32-bit path must expose the regression"
    );
}

#[test]
fn cached_resolution_waits_for_initial_verification_and_can_be_canceled_without_http() {
    let client = ApiClient::synthetic();
    let worker_client = client.clone();
    let worker =
        thread::spawn(move || worker_client.resolve_cached((42, 7), &AtomicBool::new(false)));
    thread::sleep(Duration::from_millis(30));
    {
        let mut state = client.state.lock().unwrap();
        state.verified_owner = Some(42);
        state.generation = state.generation.wrapping_add(1);
        state.streams.insert(
            (42, 7),
            StreamInfo {
                reload_id: None,
                original_url: Some(Zeroizing::new("https://cdn.example.test/test.mp3".into())),
                ..Default::default()
            },
        );
    }
    assert_eq!(
        worker.join().unwrap().unwrap().url,
        "https://cdn.example.test/test.mp3"
    );
    client.reset_verification().unwrap();
    let worker_client = client.clone();
    let flag = Arc::new(AtomicBool::new(false));
    let worker_flag = flag.clone();
    let worker = thread::spawn(move || worker_client.resolve_cached((42, 7), &worker_flag));
    flag.store(true, Ordering::Release);
    assert_eq!(worker.join().unwrap().err(), Some(ApiError::Canceled));
}

#[test]
fn vk_mix_settings_and_tuning_follow_the_web_player_format() {
    let settings = parse_mix_settings(
        &json!({"response":{"settings":{
        "title":"Настроить VK Микс","subtitle":"","multi_select":false,
        "mix_categories":[
            {"id":"mood","title":"Настроение","type":"pictured_button_horizontal_group","options":[
                {"id":"happy","title":"Радостно","icon":"https://images.example.test/a.json"},
                {"id":"sad","title":"Грустно","icon":"http://insecure.example.test/b.json","selected":true}]},
            {"id":"language","title":"Язык","type":"button_horizontal_group","options":[
                {"id":"ru","title":"Русский","icon":"https://images.example.test/ignored.json"},
                {"id":"","title":"Broken"}]},
            {"id":"empty","title":"Empty","options":[]},
            {"id":"activity","title":"","options":[{"id":"workout","title":"Workout"}]},
            {"id":"other","options":[{"id":"games","title":"Games"}]}
        ]}}})
        .to_string(),
    )
    .unwrap();
    assert_eq!(settings.title, "Настроить VK Микс");
    assert_eq!(
        settings
            .categories
            .iter()
            .map(|category| (
                category.id.as_str(),
                category.pictured,
                category.options.len()
            ))
            .collect::<Vec<_>>(),
        [("mood", true, 2), ("language", false, 1)]
    );
    assert_eq!(
        settings.categories[0].options[0].icon_url.as_deref(),
        Some("https://images.example.test/a.json")
    );
    assert_eq!(settings.categories[0].options[1].icon_url, None);
    assert_eq!(settings.categories[1].options[0].icon_url, None);
    assert!(settings.categories[0].options[1].selected);
    assert!(!settings.categories[0].options[0].selected);
    assert_eq!(
        parse_mix_settings(r#"{"response":{"settings":null}}"#).unwrap(),
        MixSettings::default()
    );
    assert_eq!(
        parse_mix_settings(r#"{"error":{"error_code":5}}"#),
        Err(ApiError::TokenExpired)
    );
    let tuning = MixTuning {
        mix_id: "common".into(),
        id: 1_234_567_890_123,
        choices: [("mood", "sad", "Грустно"), ("language", "ru", "Русский")]
            .map(|(category, option, title)| MixChoice {
                category: category.into(),
                option: option.into(),
                title: title.into(),
            })
            .into(),
    };
    let options: Value = serde_json::from_str(&tuning.options()).unwrap();
    assert_eq!(
        options,
        json!({"id":1_234_567_890_123_u64,"mood":["sad"],"language":["ru"]})
    );
}

#[test]
fn accepting_a_fresh_profile_discards_old_pagination_and_stream_credentials() {
    let client = ApiClient::synthetic();
    {
        let mut state = client.state.lock().unwrap();
        state.verified_owner = Some(99);
        state.streams.insert(
            (99, 1),
            StreamInfo {
                reload_id: Some(Zeroizing::new("synthetic-hash".into())),
                original_url: None,
                ..Default::default()
            },
        );
        state.mix = Some(MixSession {
            token: Zeroizing::new("synthetic-token".into()),
            expires: now() + 3600,
            api_host: "web.api.vk.ru",
            previous_batch: vec![(99, 1)],
            previous_source: MixSource::Personal,
        });
    }
    client.reset_verification().unwrap();
    assert!(client.state.lock().unwrap().verified_owner.is_none());
    client.accept_profile(42).unwrap();
    let state = client.state.lock().unwrap();
    assert_eq!(state.verified_owner, Some(42));
    assert!(state.streams.is_empty());
    assert!(state.mix.is_none());
}

#[test]
fn mix_parses_real_api_audio_batches_and_never_accepts_home_as_a_mix() {
    let track = json!({
        "id":1001,"owner_id":-7,"title":"A &amp; B","artist":"Performer","duration":180,
        "url":"https://audio.example.test/current.mp3",
        "album":{"thumb":{"photo_300":"https://images.example.test/album.jpg"}}
    });
    let response = json!({"response":[track.clone(),track]}).to_string();
    let (tracks, streams) = parse_mix_page(&response).unwrap();
    assert_eq!(tracks.len(), 1);
    assert_eq!(tracks[0].key(), (-7, 1001));
    assert_eq!(tracks[0].title, "A & B");
    assert!(streams[&(-7, 1001)].original_url.is_some());
    assert!(parse_mix_page(r#"{"response":[]}"#).unwrap().0.is_empty());
    let home = json!({"payload":[0,["",{"playlist":{"type":"playlist","list":[[1001, -7, "", "Track"]]}}]]}).to_string();
    assert!(matches!(parse_mix_page(&home), Err(ApiError::Format)));
    assert!(matches!(
        parse_mix_page(r#"{"error":{"error_code":5}}"#),
        Err(ApiError::TokenExpired)
    ));
    assert!(matches!(
        parse_mix_page(r#"{"error":{"error_code":15}}"#),
        Err(ApiError::Rejected)
    ));
}

#[test]
fn mix_rejects_another_account_or_cancellation_before_touching_library_state() {
    let client = ApiClient::synthetic();
    client.accept_profile(42).unwrap();
    {
        let mut state = client.state.lock().unwrap();
        state.streams.insert(
            (42, 1),
            StreamInfo {
                reload_id: Some(Zeroizing::new("existing".into())),
                original_url: None,
                ..Default::default()
            },
        );
    }
    let canceled = AtomicBool::new(false);
    assert!(matches!(
        client.vk_mix(99, &canceled),
        Err(ApiError::WrongAccount)
    ));
    canceled.store(true, Ordering::Release);
    assert!(matches!(
        client.vk_mix(42, &canceled),
        Err(ApiError::Canceled)
    ));
    let state = client.state.lock().unwrap();
    assert!(state.streams.contains_key(&(42, 1)));
    assert!(state.mix.is_none());
}
