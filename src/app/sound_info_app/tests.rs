use super::*;
use crate::app::tests::{account_ui_frame, account_ui_shapes, page, search_test_app};

const FLAC: Sound = Sound {
    codec: "FLAC",
    kbps: Some(953),
    rate: 44_100,
    bits: Some(16),
    channels: 2,
};
const MP3: Sound = Sound {
    codec: "MP3",
    kbps: Some(320),
    bits: None,
    ..FLAC
};

#[test]
fn the_pill_names_the_usual_bitrate_and_a_lossless_sound_by_its_codec() {
    for (codec, kbps, expected) in [
        ("MP3", 320, "320 MP3"),
        ("MP3", 317, "320 MP3"),
        ("MP3", 243, "256 MP3"),
        ("MP3", 191, "192 MP3"),
        ("AAC", 251, "256 AAC"),
        ("AAC", 131, "128 AAC"),
        ("Vorbis", 499, "499 Vorbis"),
        ("AAC", 12, "12 AAC"),
    ] {
        let kbps = Some(kbps);
        let sound = Sound { codec, kbps, ..MP3 };
        assert_eq!(sound.label().as_deref(), Some(expected));
    }
    // Known from the first packet; a lossy one is measured first.
    let kbps = None;
    assert_eq!(Sound { kbps, ..FLAC }.label().as_deref(), Some("FLAC"));
    assert_eq!(Sound { kbps, ..MP3 }.label(), None);
}

#[test]
fn the_details_tell_the_file_and_the_output_apart() {
    let route = Route {
        device: "Synthetic speakers".into(),
        rate: Some(48_000),
    };
    assert_eq!(
        lines(Language::Russian, &FLAC, Some(&route)),
        [
            ["FLAC · 953 кбит/с", "44,1 кГц · 16 бит · стерео"],
            ["Synthetic speakers", "Вывод · 48 кГц"],
        ]
    );
    // A lossy sound has no bit depth; a sleeping device tells no rate.
    let (channels, rate) = (1, None);
    let sound = Sound { channels, ..MP3 };
    assert_eq!(
        lines(Language::English, &sound, Some(&Route { rate, ..route })),
        [
            ["MP3 · 320 kbps", "44.1 kHz · mono"],
            ["Synthetic speakers", "Output"],
        ]
    );
    assert_eq!(lines(Language::English, &sound, None).len(), 1);
}

#[test]
fn resting_on_the_pill_shows_the_details_and_only_then_asks_for_the_device() {
    const NAME: &str = "A synthetic device whose name is much too long to fit in one line";
    static LOOKS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let ctx = egui::Context::default();
    let mut app = search_test_app(&ctx);
    app.language = Language::English;
    app.page = MusicPage::Library;
    app.show_bitrate = true;
    app.sound_output.look = || {
        LOOKS.fetch_add(1, Ordering::Relaxed);
        Some(Route {
            device: NAME.into(),
            rate: Some(96_000),
        })
    };
    // A track of its own: what was heard is kept for the whole run, and
    // another test at the same moment has track 7 in another format.
    let mut track = page(1, &[7001]).items.remove(0);
    track.duration = 200;
    app.library.tracks = vec![track.clone()];
    app.library.exhausted = true;
    app.selected = Some(track.key());
    app.playing = Some(track.clone());
    let key = app.cache_key(&track).unwrap();
    // Whatever format it plays in.
    crate::audio::playback::heard_for_test(
        key.in_format(crate::audio::quality::Format::Flac),
        FLAC,
    );
    let size = egui::vec2(1120.0, 850.0);
    let mut tick = 0;
    let texts = |output: &egui::FullOutput| -> Vec<(String, egui::Rect)> {
        let shapes = account_ui_shapes(output).into_iter();
        let texts = shapes.filter_map(|shape| match shape {
            egui::Shape::Text(text) => {
                Some((text.galley.text().to_owned(), shape.visual_bounding_rect()))
            }
            _ => None,
        });
        texts.collect()
    };
    let mut output = account_ui_frame(&ctx, &mut app, size, &mut tick, Vec::new());
    for _ in 0..3 {
        output = account_ui_frame(&ctx, &mut app, size, &mut tick, Vec::new());
    }
    let find = |texts: &[(String, egui::Rect)], wanted: &str| {
        let found = texts.iter().find(|(text, _)| text == wanted);
        found.map(|(_, rect)| *rect)
    };
    let pill = find(&texts(&output), "FLAC").expect("the pill");
    assert!(find(&texts(&output), "FLAC · 953 kbps").is_none());
    assert_eq!(LOOKS.load(Ordering::Relaxed), 0);

    let moved = vec![egui::Event::PointerMoved(pill.center())];
    account_ui_frame(&ctx, &mut app, size, &mut tick, moved);
    let started = Instant::now();
    let shown = loop {
        let output = account_ui_frame(&ctx, &mut app, size, &mut tick, Vec::new());
        let texts = texts(&output);
        if find(&texts, "Output · 96 kHz").is_some() {
            break texts;
        }
        assert!(started.elapsed() < Duration::from_secs(20), "{texts:?}");
        thread::sleep(Duration::from_millis(5));
    };
    let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, size);
    let at = |text: &str| find(&shown, text).unwrap_or_else(|| panic!("no {text}"));
    let rows = [
        at("FLAC · 953 kbps"),
        at("44.1 kHz · 16 bit · stereo"),
        at(NAME),
        at("Output · 96 kHz"),
    ];
    for rows in rows.windows(2) {
        assert!(rows[1].top() >= rows[0].bottom() - 1.0, "{rows:?}");
        assert!((rows[1].left() - rows[0].left()).abs() < 3.0, "{rows:?}");
    }
    assert!(rows.iter().all(|row| screen.contains_rect(*row)));
    // The whole long name is shown, in two lines.
    assert!(rows[2].width() <= MAX_WIDTH && rows[2].height() > 1.5 * rows[0].height());
    assert!(LOOKS.load(Ordering::Relaxed) >= 1);
}

#[test]
fn a_look_for_the_device_is_not_repeated_at_once_and_forgets_a_lost_one() {
    let ctx = egui::Context::default();
    let mut output = Output::default();
    let wait = |output: &mut Output| {
        let started = Instant::now();
        while output.pending.is_some() {
            output.route();
            assert!(started.elapsed() < Duration::from_secs(20));
            thread::sleep(Duration::from_millis(1));
        }
        output.route()
    };
    output.look = || {
        Some(Route {
            device: "Synthetic".into(),
            rate: None,
        })
    };
    output.refresh(&ctx);
    assert_eq!(wait(&mut output).unwrap().device, "Synthetic");
    output.look = || None;
    output.refresh(&ctx);
    assert!(output.pending.is_none() && output.route().is_some());
    output.asked = Instant::now().checked_sub(ROUTE_AGE);
    output.refresh(&ctx);
    assert!(wait(&mut output).is_none());
}
