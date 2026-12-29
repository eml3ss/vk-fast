//! An artist's popular tracks and releases opened to all of them and back.
use super::*;
use crate::app::tests::{account_ui_shapes, account_ui_text_rect, page, search_test_app};
use crate::vk::artist_releases::{Kind, Release};
use eframe::egui::Rect;

/// Longer than a list takes to open, at 120 frames a second.
const WAY: usize = 50;
/// The links under the releases.
const SHOW: &str = "Show all";
const HIDE: &str = "Hide";

struct Window {
    ctx: egui::Context,
    app: MusicApp,
    size: egui::Vec2,
    time: f64,
}

impl Window {
    /// An artist with 30 popular tracks and so many releases, in a window
    /// this large.
    fn new(size: egui::Vec2, releases: i64) -> Self {
        let ctx = egui::Context::default();
        let mut app = search_test_app(&ctx);
        let artist = ArtistRef {
            id: "synthetic-artist".into(),
            name: "Synthetic".into(),
        };
        let mut tracks = page(30, &(1..=30).collect::<Vec<_>>()).items;
        for (index, track) in tracks.iter_mut().enumerate() {
            track.title = format!("Hit {index}");
        }
        let release = |id: i64| Release {
            album: AlbumRef {
                id,
                owner_id: -42,
                title: format!("Album {id}"),
                access_key: None,
                cover_url: None,
            },
            kind: Kind::Album,
            year: Some(2026),
            artists: None,
        };
        let route = MusicPage::Artist(artist.clone());
        app.details.insert(
            route.detail_key().unwrap(),
            Arc::new(DetailPage::Artist(crate::vk::api::ArtistPage {
                artist,
                image_url: None,
                tracks,
                popular_source: Default::default(),
                latest_releases: Vec::new(),
                discography: (1..=releases).map(release).collect(),
                releases_error: None,
                releases_pending: false,
                related: vec![crate::vk::api::RelatedArtist {
                    artist: ArtistRef {
                        id: "related".into(),
                        name: "Related".into(),
                    },
                    image_url: None,
                }],
                featuring: Vec::new(),
            })),
        );
        app.navigate_music(&ctx, route);
        let mut window = Self {
            ctx,
            app,
            size,
            time: 1.0,
        };
        window.way();
        window
    }

    fn frame(&mut self, events: Vec<egui::Event>) -> egui::FullOutput {
        self.time += 1.0 / 120.0;
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, self.size)),
            time: Some(self.time),
            events,
            ..Default::default()
        };
        let mut output = self.ctx.run_ui(input, |ui| self.app.render(ui));
        output.textures_delta.clear();
        output
    }

    fn way(&mut self) -> Vec<egui::FullOutput> {
        (0..WAY).map(|_| self.frame(Vec::new())).collect()
    }

    /// Clicks the link where it is now: the frame of the click.
    fn press(&mut self, output: &egui::FullOutput, label: &str) -> egui::FullOutput {
        let pos = last(output, label)
            .unwrap_or_else(|| panic!("no {label}"))
            .center();
        let button = |pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        self.frame(vec![
            egui::Event::PointerMoved(pos),
            button(true),
            button(false),
        ])
    }

    /// Clicks the link and returns the frames from the one before it on.
    fn click(&mut self, label: &str) -> Vec<egui::FullOutput> {
        let before = self.frame(Vec::new());
        let clicked = self.press(&before, label);
        let mut frames = vec![before, clicked];
        frames.extend(self.way());
        frames
    }

    fn scroll(&mut self, points: f32) {
        self.frame(vec![
            egui::Event::PointerMoved(egui::pos2(700.0, 400.0)),
            egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: egui::vec2(0.0, -points),
                phase: egui::TouchPhase::Move,
                modifiers: egui::Modifiers::NONE,
            },
        ]);
        self.way();
    }
}

/// The last text that says this: "Show all" is also over the tracks.
fn last(output: &egui::FullOutput, label: &str) -> Option<Rect> {
    account_ui_shapes(output)
        .into_iter()
        .filter_map(|shape| match shape {
            egui::Shape::Text(text) if text.galley.text() == label => {
                Some(text.visual_bounding_rect())
            }
            _ => None,
        })
        .next_back()
}

fn count(output: &egui::FullOutput, prefix: &str) -> usize {
    account_ui_shapes(output)
        .into_iter()
        .filter(
            |shape| matches!(shape, egui::Shape::Text(text) if text.galley.text().starts_with(prefix)),
        )
        .count()
}

/// Checks that what is seen of `label` goes straight to where it stands.
fn straight(frames: &[egui::FullOutput], label: &str) -> (f32, f32) {
    let path: Vec<f32> = frames
        .iter()
        .filter_map(|output| Some(last(output, label)?.top()))
        .collect();
    let (from, to) = (path[0], path[path.len() - 1]);
    for pair in path.windows(2) {
        let step = pair[1] - pair[0];
        assert!(
            step * (to - from).signum() >= -0.01 && step.abs() <= (to - from).abs() / 10.0 + 1.0,
            "{label}: {step} on the way from {from} to {to}"
        );
    }
    (from, to)
}

#[test]
fn tracks_and_releases_open_and_close_with_all_below_them() {
    // All of the page fits into the window.
    let size = egui::vec2(1100.0, 4000.0);
    for (rows, open, close, first, all) in [
        ("Hit ", "Expand", "Collapse", 6, 30),
        ("Album ", SHOW, HIDE, 8, 24),
    ] {
        let mut window = Window::new(size, 24);
        let closed = window.frame(Vec::new());
        assert_eq!(count(&closed, rows), first);
        let opening = window.click(open);
        let below = straight(&opening, "You may also like");
        assert!(below.1 > below.0 + 300.0, "{below:?}");
        // The frame of the click and the one after it stand.
        assert_eq!(last(&opening[1], "Related"), last(&closed, "Related"));
        // They come one after another, and none that is there moves.
        let counts: Vec<usize> = opening.iter().map(|output| count(output, rows)).collect();
        assert!(
            counts.windows(2).all(|pair| pair[0] <= pair[1]),
            "{counts:?}"
        );
        assert_eq!(counts[counts.len() - 1], all);
        assert!(counts.iter().any(|count| *count > first && *count < all));
        let one = format!("{rows}{}", first + 1);
        let places: Vec<Rect> = opening
            .iter()
            .filter_map(|output| last(output, &one))
            .collect();
        assert!(places.iter().all(|place| *place == places[0]));
        let closing = window.click(close);
        assert_eq!(straight(&closing, "You may also like"), (below.1, below.0));
        assert_eq!(count(&closing[closing.len() - 1], rows), first);
    }
}

#[test]
fn a_list_turned_midway_goes_back_from_where_it_is() {
    let mut window = Window::new(egui::vec2(1100.0, 4000.0), 24);
    let place = |output: &egui::FullOutput| last(output, "Related").unwrap().top();
    let closed = place(&window.frame(Vec::new()));
    let opening = window.click(SHOW);
    let open = place(&opening[opening.len() - 1]);
    window.click(HIDE);
    let output = window.frame(Vec::new());
    window.press(&output, SHOW);
    let mut midway = window.frame(Vec::new());
    for _ in 0..8 {
        midway = window.frame(Vec::new());
    }
    assert!(place(&midway) > closed + 50.0 && place(&midway) < open - 50.0);
    let output = window.press(&midway, HIDE);
    let mut frames = vec![output];
    frames.extend(window.way());
    assert_eq!(place(&frames[WAY]), closed, "it turned back");
    let top = frames.iter().map(place).fold(0.0, f32::max);
    assert!(top < open - 50.0, "it did not open first: {top}");
}

#[test]
fn the_end_of_a_page_stays_while_a_long_list_above_it_closes() {
    // 200 releases: 40 rows close under a page scrolled to its end.
    let mut window = Window::new(egui::vec2(1100.0, 900.0), 200);
    window.scroll(2000.0);
    let opening = window.click(SHOW);
    // It does not open past the window in the first few frames.
    let seen = opening
        .iter()
        .filter(|output| last(output, HIDE).is_some())
        .count();
    assert!((10..WAY).contains(&seen), "{seen}");
    window.scroll(20_000.0);
    let output = window.frame(Vec::new());
    let end = last(&output, "Related").expect("the end of the page");
    let closing = window.click(HIDE);
    for output in &closing {
        let place = last(output, "Related").expect("it never leaves");
        assert!((place.top() - end.top()).abs() < 1.01, "{place:?} {end:?}");
    }
    assert!(account_ui_text_rect(&closing[closing.len() - 1], "Album 8").is_some());
    assert!(account_ui_text_rect(&closing[closing.len() - 1], "Album 9").is_none());
}
