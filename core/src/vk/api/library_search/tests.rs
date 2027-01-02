use super::*;
use serde_json::json;
use std::cell::RefCell;

fn audio(owner: i64, id: i64) -> Value {
    json!({"owner_id": owner, "id": id, "title": format!("Track {id}"), "artist": "Synthetic",
           "duration": 120, "access_key": "synthetic"})
}

fn block(id: &str, keys: &[&str], next: Option<&str>) -> Value {
    json!({"id": id, "data_type": "music_audios", "layout": {"name": "list"},
           "audios_ids": keys, "next_from": next})
}

fn answer(blocks: Value, next: Option<&str>) -> Value {
    json!({"audios": [audio(42, 1), audio(42, 2), audio(-7, 3)],
           "catalog": {"default_section": "mine", "sections": [
               {"id": "other", "blocks": [block("x", &["-7_3"], None)]},
               {"id": "mine", "blocks": blocks, "next_from": next}]}})
}

fn ids(found: &LibraryFound) -> Vec<i64> {
    found.tracks.iter().map(|track| track.id).collect()
}

#[test]
fn vk_looks_through_my_music_and_goes_on_from_where_it_stopped() {
    let client = ApiClient::synthetic_for(42);
    let canceled = AtomicBool::new(false);
    let asked = RefCell::new(Vec::new());
    let ask = |more: Option<&LibraryMore>| {
        client.search_library_with(42, " song ", more, &canceled, |_, method, params| {
            asked.borrow_mut().push((method, params));
            Ok(match method {
                "catalog.getAudioSearch" => {
                    answer(json!([block("a", &["42_1"], None)]), Some("further"))
                }
                _ => json!({"audios": [audio(42, 2)],
                            "section": {"id": "mine", "blocks": [block("b", &["42_2"], None)]}}),
            })
        })
    };
    let first = ask(None).unwrap();
    assert_eq!(ids(&first), [1]);
    let second = ask(first.next.as_ref()).unwrap();
    assert_eq!(ids(&second), [2]);
    assert!(second.next.is_none());
    let asked = asked.into_inner();
    assert_eq!(asked[0].0, "catalog.getAudioSearch");
    for own in [
        ("query", "song"),
        ("requested_section_id", "search_owned_audios"),
    ] {
        assert!(asked[0].1.contains(&(own.0, own.1.to_owned())));
    }
    assert_eq!(asked[1].0, "catalog.getSection");
    assert!(asked[1].1.contains(&("section_id", "mine".to_owned())));
    assert!(asked[1].1.contains(&("start_from", "further".to_owned())));
}

#[test]
fn only_own_tracks_are_found_and_an_answer_not_understood_is_an_error() {
    let client = ApiClient::synthetic_for(42);
    let canceled = AtomicBool::new(false);
    let ask = |value: Value| {
        client.search_library_with(42, "song", None, &canceled, |_, _, _| Ok(value.clone()))
    };
    // VK's whole music beside them: its continuation is not theirs, but
    // their own block's is.
    let mixed = json!([
        block("a", &["42_1"], Some("deeper")),
        block("b", &["-7_3"], None)
    ]);
    let found = ask(answer(mixed, Some("further"))).unwrap();
    assert_eq!(ids(&found), [1]);
    let own = ExploreSource::Block("a".into());
    assert!(
        found
            .next
            .is_some_and(|next| next.source == own && next.from.is_none())
    );
    // VK took no notice of where to look, or put them where none are known.
    let others = answer(json!([block("b", &["-7_3"], None)]), None);
    assert!(matches!(ask(others), Err(ApiError::Format)));
    assert!(matches!(
        ask(answer(json!([]), None)),
        Err(ApiError::Format)
    ));
    let mut nothing = answer(json!([]), None);
    nothing["audios"] = json!([]);
    assert!(ask(nothing).unwrap().tracks.is_empty());
    assert!(matches!(ask(json!({})), Err(ApiError::Format)));
}
