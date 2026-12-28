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
    let url = client.resolve((42, 101)).expect("direct url resolve").url;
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
        client.resolve((42, 202)).unwrap().url,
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

mod anti_bot_pause {
    use super::*;
    use crate::vk::qr_auth::Error;
    use std::{cell::RefCell, rc::Rc};

    fn client() -> ApiClient {
        let client = ApiClient::new_token(TokenSession {
            access_token: Zeroizing::new("vk1.a.old".into()),
            exchange_token: Some(Zeroizing::new("synthetic-exchange".into())),
        })
        .unwrap();
        client.accept_profile(42).unwrap();
        client
    }

    /// Answers every call in VK's place and returns the methods called.
    fn record(
        mut answer: impl FnMut(&str) -> Result<Value, Error> + 'static,
    ) -> Rc<RefCell<Vec<String>>> {
        let sent = Rc::new(RefCell::new(Vec::new()));
        let log = sent.clone();
        tokens::answer_calls_with(move |method| {
            log.borrow_mut().push(method.to_owned());
            answer(method)
        });
        sent
    }

    fn renewal() -> Value {
        json!({"success": [{"user_id": 42, "access_token": "vk1.a.new"}]})
    }

    #[test]
    fn nothing_goes_out_and_the_sign_in_stays_until_the_pause_is_over() {
        let client = client();
        let canceled = AtomicBool::new(false);
        let generation = client.home_owner(42, &canceled).unwrap();
        let sent = record(|method| match method {
            "auth.refreshTokens" => Ok(renewal()),
            _ => Ok(json!([{"id": 42, "first_name": "Synthetic"}])),
        });
        // VK rejected the token just before the pause.
        client.state.lock().unwrap().token_needs_refresh = true;
        hold_vk_for(Some(Duration::from_secs(60)));

        assert_eq!(client.refresh_profile(42).err(), Some(ApiError::Temporary));
        assert_eq!(
            client.fetch_mix_session(42, &canceled).err(),
            Some(ApiError::Temporary)
        );
        assert_eq!(
            client.confirm_expired(42, ApiError::Expired),
            ApiError::Temporary,
            "a pause proves no sign-out"
        );
        assert!(sent.borrow().is_empty());
        assert_eq!(client.home_owner(42, &canceled), Ok(generation));
        assert!(client.state.lock().unwrap().token_needs_refresh);
        assert!(client.take_token_update().is_none(), "nothing to save");
        let kept = client.current_token_session().unwrap();
        assert_eq!(kept.access_token.as_str(), "vk1.a.old");
        assert!(kept.exchange_token.is_some());

        hold_vk_for(None);
        assert_eq!(client.refresh_profile(42).unwrap().id, 42);
        let renewed = client.fetch_mix_session(42, &canceled).ok().unwrap();
        assert_eq!(renewed.token.as_str(), "vk1.a.new");
        assert_eq!(*sent.borrow(), ["users.get", "auth.refreshTokens"]);
    }

    #[test]
    fn a_pause_that_starts_before_the_renewal_does_not_end_the_session() {
        let client = client();
        let sent = record(|_| {
            hold_vk_for(Some(Duration::from_secs(60)));
            Err(Error::Api(5))
        });
        assert_eq!(client.refresh_profile(42).err(), Some(ApiError::Temporary));
        hold_vk_for(None);
        assert_eq!(*sent.borrow(), ["users.get"]);
        assert_eq!(client.state.lock().unwrap().verified_owner, Some(42));
        assert!(
            client
                .current_token_session()
                .unwrap()
                .exchange_token
                .is_some()
        );
    }

    #[test]
    fn a_check_or_a_limit_answered_to_these_calls_never_signs_out() {
        hold_vk_for(None);
        for (answer, expected) in [
            (Error::Http(429), ApiError::Temporary),
            (Error::Api(9), ApiError::Temporary),
            (Error::Api(29), ApiError::Temporary),
            // The check page: a redirect to it, or its text instead of JSON.
            (Error::Http(302), ApiError::Http(302)),
            (Error::InvalidResponse, ApiError::Format),
        ] {
            let client = client();
            let sent = record(move |_| Err(answer.clone()));
            assert_eq!(client.refresh_profile(42).err(), Some(expected));
            assert_ne!(
                client.confirm_expired(42, ApiError::Expired),
                ApiError::Expired
            );
            assert_eq!(*sent.borrow(), ["users.get", "users.get"]);
            assert_eq!(client.state.lock().unwrap().verified_owner, Some(42));
            assert!(client.take_token_update().is_none());
        }
    }

    /// One rejected request is no proof of a sign-out, also for a session
    /// that has nothing to renew its token with.
    #[test]
    fn a_rejected_token_that_still_works_never_signs_out() {
        hold_vk_for(None);
        for renewable in [false, true] {
            let client = client();
            if !renewable {
                client.token_session.write().unwrap().exchange_token = None;
            }
            client.state.lock().unwrap().token_needs_refresh = true;
            let sent = record(|method| match method {
                "auth.refreshTokens" => Err(Error::Api(5)),
                _ => Ok(json!([{"id": 42, "first_name": "Synthetic"}])),
            });
            let canceled = AtomicBool::new(false);
            let session = client.fetch_mix_session(42, &canceled).ok().unwrap();
            assert_eq!(session.token.as_str(), "vk1.a.old");
            assert!(!client.state.lock().unwrap().token_needs_refresh);
            assert_eq!(sent.borrow().last().unwrap(), "users.get");
        }
    }

    /// Two workers renew at once: the one VK turns down must not throw away
    /// what the other one just got.
    #[test]
    fn a_lost_race_to_renew_keeps_the_new_tokens() {
        hold_vk_for(None);
        let client = client();
        let other = client.clone();
        let _sent = record(move |_| {
            other
                .apply_renewed_tokens(TokenSession {
                    access_token: Zeroizing::new("vk1.a.newer".into()),
                    exchange_token: Some(Zeroizing::new("newer-exchange".into())),
                })
                .ok()
                .unwrap();
            Err(Error::Api(5))
        });
        let session = client.refresh_token_session(42).ok().unwrap();
        assert_eq!(session.token.as_str(), "vk1.a.newer");
        let kept = client.current_token_session().unwrap();
        assert_eq!(
            kept.exchange_token.as_deref().map(String::as_str),
            Some("newer-exchange")
        );
    }

    #[test]
    fn every_code_of_an_expired_token_renews_it() {
        for code in [5, 1114, 1116, 1117, 3610] {
            hold_vk_for(None);
            let client = client();
            let mut asked = 0;
            let _sent = record(move |method| {
                if method == "auth.refreshTokens" {
                    return Ok(renewal());
                }
                asked += 1;
                if asked == 1 {
                    Err(Error::Api(code))
                } else {
                    Ok(json!([{"id": 42, "first_name": "Synthetic"}]))
                }
            });
            assert_eq!(client.refresh_profile(42).map(|profile| profile.id), Ok(42));
        }
    }

    /// The connection drops for a moment right after the sign-in.
    #[test]
    fn the_exchange_token_is_asked_for_again_after_a_failure_that_may_pass() {
        hold_vk_for(None);
        let mut failures = vec![Error::Http(502), Error::Network];
        let sent = record(move |_| match failures.pop() {
            Some(error) => Err(error),
            None => Ok(json!({"exchange_token": "synthetic-exchange"})),
        });
        let token = tokens::exchange_token_at_sign_in("vk1.a.new", 42);
        assert_eq!(
            token.as_deref().map(String::as_str),
            Some("synthetic-exchange")
        );
        assert_eq!(sent.borrow().len(), 3);
        // A refusal is an answer.
        let sent = record(|_| Err(Error::Api(15)));
        assert!(tokens::exchange_token_at_sign_in("vk1.a.new", 42).is_none());
        assert_eq!(sent.borrow().len(), 1);
        assert!(Error::Timeout.passing() && Error::Api(6).passing());
        assert!(!Error::Held.passing() && !Error::Expired.passing());
    }
}
