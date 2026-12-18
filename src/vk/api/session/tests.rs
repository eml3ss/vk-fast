use super::*;
use serde_json::json;

#[test]
fn new_token_rejects_invalid_tokens_and_tracks_renewals() {
    assert!(
        ApiClient::new_token(TokenSession {
            access_token: Zeroizing::new(String::new()),
            exchange_token: None,
        })
        .is_err()
    );
    assert!(
        ApiClient::new_token(TokenSession {
            access_token: Zeroizing::new("vk1.a.good".into()),
            exchange_token: Some(Zeroizing::new("bad exchange".into())),
        })
        .is_err()
    );

    let client = ApiClient::new_token(TokenSession {
        access_token: Zeroizing::new("vk1.a.synthetic-1".into()),
        exchange_token: Some(Zeroizing::new("synthetic-exchange-1".into())),
    })
    .expect("valid token client");
    assert!(client.take_token_update().is_none());

    let renewed = client
        .apply_renewed_tokens(TokenSession {
            access_token: Zeroizing::new("vk1.a.synthetic-2".into()),
            exchange_token: Some(Zeroizing::new("synthetic-exchange-2".into())),
        })
        .expect("apply renewal");
    assert_eq!(renewed.token.as_str(), "vk1.a.synthetic-2");
    assert_eq!(renewed.api_host, tokens::API_HOST);

    let update = client.take_token_update().expect("pending token update");
    assert_eq!(update.access_token.as_str(), "vk1.a.synthetic-2");
    assert_eq!(
        update.exchange_token.as_deref().map(String::as_str),
        Some("synthetic-exchange-2")
    );
    assert!(client.take_token_update().is_none());
}

#[test]
fn token_mode_marks_refresh_needed_on_token_expired_and_retries_read() {
    let client = ApiClient::new_token(TokenSession {
        access_token: Zeroizing::new("vk1.a.old".into()),
        exchange_token: Some(Zeroizing::new("synthetic-ex".into())),
    })
    .unwrap();
    client.accept_profile(42).unwrap();
    let canceled = AtomicBool::new(false);
    let generation = client.home_owner(42, &canceled).unwrap();
    let mut fetches = 0usize;
    let mut requests = 0usize;
    let result = client.detail_request_with(
        42,
        generation,
        "audio.get",
        &canceled,
        || {
            fetches += 1;
            let tok = if fetches == 1 {
                "vk1.a.old"
            } else {
                "vk1.a.refreshed"
            };
            Ok(MixSession {
                token: Zeroizing::new(tok.into()),
                expires: now() + 3600,
                api_host: tokens::API_HOST,
                previous_batch: Vec::new(),
                previous_source: MixSource::Personal,
            })
        },
        |session| {
            requests += 1;
            if session.token.as_str() == "vk1.a.old" {
                Err(ApiError::TokenExpired)
            } else {
                Ok(json!({"count": 1, "items": []}))
            }
        },
    );
    assert!(result.is_ok());
    assert_eq!(fetches, 2);
    assert_eq!(requests, 2);
    assert!(client.state.lock().unwrap().token_needs_refresh);
}

#[test]
fn api_library_page_and_audio_get_by_id_populate_playable_streams_without_cookies() {
    let page_value = json!({
        "count": 2,
        "items": [{
            "owner_id": 42,
            "id": 101,
            "artist": "Synthetic Artist",
            "title": "Synthetic Track",
            "duration": 180,
            "url": "https://cs1-88v4.vkuseraudio.net/p1/synthetic.mp3",
            "access_key": "synthetic-key"
        }]
    });
    let (page, streams) = parse_audio_get_page(&page_value, 0).expect("parsed api page");
    assert_eq!(page.count, Some(2));
    assert_eq!(page.exhausted, Some(false));
    assert_eq!(page.items.len(), 1);
    assert!(page.items[0].url.is_none());
    assert!(streams.contains_key(&(42, 101)));

    let client = ApiClient::new_token(TokenSession {
        access_token: Zeroizing::new("vk1.a.synthetic".into()),
        exchange_token: None,
    })
    .unwrap();
    client.accept_profile(42).unwrap();
    let canceled = AtomicBool::new(false);
    let generation = client.home_owner(42, &canceled).unwrap();
    client
        .commit_home_streams(42, generation, streams, &canceled)
        .unwrap();
    let url = client.resolve((42, 101)).expect("direct url resolve");
    assert_eq!(url, "https://cs1-88v4.vkuseraudio.net/p1/synthetic.mp3");

    let by_id = json!([{
        "owner_id": 42,
        "id": 202,
        "artist": "Synthetic Artist",
        "title": "Reloaded",
        "duration": 200,
        "url": "https://cs1-88v4.vkuseraudio.net/p2/reloaded.mp3"
    }]);
    let row = parse_audio_get_by_id_row(&by_id, (42, 202)).expect("matching row");
    client
        .commit_reload_metadata(42, generation, (42, 202), row)
        .unwrap();
    assert_eq!(
        client.resolve((42, 202)).unwrap(),
        "https://cs1-88v4.vkuseraudio.net/p2/reloaded.mp3"
    );
    assert!(parse_audio_get_by_id_row(&by_id, (42, 999)).is_err());
}

#[test]
fn api_method_url_includes_active_vk_language() {
    tokens::set_language(crate::i18n::Language::Russian);
    assert_eq!(
        ApiClient::api_method_url(tokens::API_HOST, "catalog.getAudio", tokens::api_lang(),),
        "https://api.vk.ru/method/catalog.getAudio?v=5.289&lang=ru"
    );
    tokens::set_language(crate::i18n::Language::English);
    assert_eq!(
        ApiClient::api_method_url(tokens::API_HOST, "catalog.getAudio", tokens::api_lang(),),
        "https://api.vk.ru/method/catalog.getAudio?v=5.289&lang=en"
    );
    tokens::set_language(crate::i18n::Language::Russian);
}
