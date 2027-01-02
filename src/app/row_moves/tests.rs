use super::*;
use crate::app::tests::{account_ui_text_rect, page, search_test_app};
use crate::app::*;
use crate::vk::api::AlbumPage;

/// Longer than the rows take to their places, at 120 frames a second.
const WAY: usize = 50;

struct Window {
    ctx: Context,
    app: MusicApp,
    time: f64,
}

/// Their titles run against their order: sorted by title the list is turned
/// around.
fn tracks(count: i64) -> Vec<Track> {
    (1..=count)
        .map(|id| {
            let mut track = page(1, &[id]).items.remove(0);
            track.title = format!("Song {:03}", count - id);
            track.artist = if id % 5 == 0 { "Fifth" } else { "Band" }.into();
            track.artists.clear();
            track
        })
        .collect()
}

fn lists() -> [MusicPage; 3] {
    let playlist = AlbumRef {
        owner_id: -99,
        id: 1,
        title: "Collection".into(),
        access_key: None,
        cover_url: None,
    };
    [
        MusicPage::Library,
        MusicPage::Playlist(playlist),
        MusicPage::LocalFiles,
    ]
}

impl Window {
    fn new(route: MusicPage, count: i64) -> Self {
        let ctx = Context::default();
        let mut app = search_test_app(&ctx);
        app.library.tracks = tracks(count);
        app.library.exhausted = true;
        app.local.enabled = true;
        app.local.dir = "/synthetic/music".into();
        app.local.tracks = tracks(count).into();
        app.local.scan = local_music_app::Scan::Done {
            unreadable: 0,
            capped: false,
        };
        if let MusicPage::Playlist(album) = &route {
            let data = DetailPage::Playlist(AlbumPage {
                unfinished: false,
                next_track: None,
                kind: Default::default(),
                album: album.clone(),
                artists: Vec::new(),
                year: None,
                description: None,
                creator: None,
                tracks: tracks(count),
                total_tracks: None,
                stats: Default::default(),
            });
            app.details
                .insert(route.detail_key().unwrap(), Arc::new(data));
        }
        app.navigate_music(&ctx, route);
        let mut window = Self {
            ctx,
            app,
            time: 1.0,
        };
        window.settle();
        window
    }

    fn frame(&mut self, events: Vec<egui::Event>) -> egui::FullOutput {
        self.time += 1.0 / 120.0;
        let size = egui::vec2(1100.0, 900.0);
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, size)),
            time: Some(self.time),
            events,
            ..Default::default()
        };
        let mut output = self.ctx.run_ui(input, |ui| self.app.render(ui));
        output.textures_delta.clear();
        output
    }

    fn settle(&mut self) {
        for _ in 0..WAY {
            self.frame(Vec::new());
        }
    }

    fn rows(&self) -> Vec<Row> {
        self.app.row_moves.drawn.clone()
    }

    fn sort_by_title(&mut self) {
        self.app.set_sort(track_sort::Column::Title);
    }

    /// Every frame of the way after a change that was just made, from the
    /// frame before it. Checked: that frame's rows are where they were, and
    /// all go straight to where they stand.
    fn way(&mut self) -> Vec<Vec<Row>> {
        let mut way = vec![self.rows()];
        for _ in 0..WAY {
            self.frame(Vec::new());
            way.push(self.rows());
        }
        assert_eq!(by_key(&way[0]), by_key(&way[1]), "the change does not move");
        let mut keys: Vec<Key> = way.iter().flatten().map(|row| row.key).collect();
        keys.sort_unstable();
        keys.dedup();
        for key in keys {
            let path: Vec<Row> = way
                .iter()
                .filter_map(|rows| rows.iter().find(|row| row.key == key).copied())
                .collect();
            let (first, last) = (path[0], path[path.len() - 1]);
            for pair in path.windows(2) {
                // A twelfth of the way at the most, which a leaving row is not
                // seen to the end of, and whole pixels.
                let far = (last.y - first.y).abs().max(DRIFT) / 12.0 + 1.0;
                for (step, whole, most) in [
                    (pair[1].y - pair[0].y, last.y - first.y, far),
                    (
                        pair[1].shown - pair[0].shown,
                        last.shown - first.shown,
                        0.13,
                    ),
                ] {
                    assert!(
                        step * whole.signum() >= -0.001 && step.abs() <= most,
                        "{key:?}: {step} of {whole}"
                    );
                }
            }
        }
        let stand = &way[WAY];
        assert!(stand.iter().all(|row| row.shown == 1.0));
        for pair in stand.windows(2) {
            assert!((pair[1].y - pair[0].y - STRIDE).abs() < 0.01);
        }
        way
    }
}

/// Without their numbers: those are new at once.
fn by_key(rows: &[Row]) -> Vec<Row> {
    let mut rows: Vec<Row> = rows.iter().map(|row| Row { number: 0, ..*row }).collect();
    rows.sort_by_key(|row| row.key);
    rows
}

fn find(rows: &[Row], id: i64) -> Option<Row> {
    rows.iter().find(|row| row.key.1 == id).copied()
}

#[test]
fn sorted_rows_slide_to_their_places_and_the_others_change_over() {
    for route in lists() {
        // All of a short list stays in view and only moves.
        let mut window = Window::new(route.clone(), 6);
        window.sort_by_title();
        let way = window.way();
        for rows in &way {
            assert_eq!(rows.len(), 6);
            assert!(rows.iter().all(|row| row.shown == 1.0));
        }
        let ids: Vec<i64> = way[WAY].iter().map(|row| row.key.1).collect();
        assert_eq!(ids, [6, 5, 4, 3, 2, 1]);
        let ends = |id| (find(&way[0], id).unwrap().y, find(&way[WAY], id).unwrap().y);
        assert_eq!(ends(1), (ends(6).1, ends(6).0), "they changed places");

        // Of a long one, others come: from below, where they were.
        let mut window = Window::new(route, 300);
        window.sort_by_title();
        let way = window.way();
        let (old, new) = (find(&way[0], 1).unwrap(), find(&way[WAY], 300).unwrap());
        assert_eq!(old.y, new.y);
        assert!(way[WAY].iter().all(|row| row.key.1 > 200));
        let both = way
            .iter()
            .filter(|rows| find(rows, 1).is_some() && find(rows, 300).is_some())
            .count();
        assert!(both < 8, "their texts hardly mix: {both}");
        let gone = way.iter().rev().find_map(|rows| find(rows, 1)).unwrap();
        assert!(gone.y > old.y && gone.shown < 0.2, "{gone:?}");
        let came = way.iter().find_map(|rows| find(rows, 300)).unwrap();
        assert!(came.y > new.y && came.y < new.y + DRIFT && came.shown < 0.2);
        // Never more than two windows of rows.
        assert!(way.iter().all(|rows| rows.len() < 40));
    }
}

#[test]
fn found_rows_close_up_and_go_back() {
    for route in lists() {
        let mut window = Window::new(route, 300);
        let all = window.rows();
        window.app.filter = "fifth".into();
        let way = window.way();
        assert_eq!(way[WAY][1].key.1, 10);
        // 5 was in view and stays; 1 leaves where it was.
        assert!(way.iter().all(|rows| find(rows, 5).unwrap().shown == 1.0));
        let gone = way.iter().rev().find_map(|rows| find(rows, 1)).unwrap();
        assert_eq!(gone.y, find(&all, 1).unwrap().y);
        window.app.filter.clear();
        window.way();
        assert_eq!(window.rows(), all);
        // Nothing found: they leave all the same, and come back.
        window.app.filter = "no such track".into();
        let way = window.way();
        assert!(way[4].len() == all.len() && way[4][0].shown < 1.0);
        assert!(way[WAY].is_empty());
        window.app.filter.clear();
        let way = window.way();
        assert!(
            way.iter()
                .any(|rows| find(rows, 1).is_some_and(|row| row.shown < 0.5))
        );
        assert_eq!(window.rows(), all);
    }
}

#[test]
fn a_change_midway_turns_the_rows_from_where_they_are() {
    for route in lists() {
        let mut window = Window::new(route, 300);
        let all = window.rows();
        for frames in [2, 6, 12] {
            window.app.filter = "fifth".into();
            for _ in 0..frames {
                window.frame(Vec::new());
            }
            let midway = window.rows();
            assert_ne!(by_key(&midway), by_key(&all));
            window.app.filter.clear();
            let way = window.way();
            assert_eq!(by_key(&way[1]), by_key(&midway));
            assert_eq!(window.rows(), all);
        }
    }
}

#[test]
fn only_a_sort_or_a_search_of_the_same_list_moves_rows() {
    let mut window = Window::new(MusicPage::Library, 6);
    window.sort_by_title();
    window.settle();
    let stands = |window: &Window, count: usize| {
        let rows = window.rows();
        assert_eq!(rows.len(), count);
        assert!(!window.app.row_moves.motion.moving());
        for pair in rows.windows(2) {
            assert!((pair[1].y - pair[0].y - STRIDE).abs() < 0.01);
        }
    };
    // More tracks come from VK into the sorted list.
    let mut more = tracks(9);
    window.app.library.tracks.extend(more.drain(6..));
    window.app.track_view_cache.invalidate();
    window.frame(Vec::new());
    stands(&window, 9);
    // Another page is not this one sorted another way.
    window
        .app
        .navigate_music(&window.ctx, MusicPage::LocalFiles);
    window.frame(Vec::new());
    window.frame(Vec::new());
    stands(&window, 6);
}

#[test]
fn rows_scroll_with_the_list_while_they_move() {
    let mut window = Window::new(MusicPage::Library, 300);
    window.app.filter = "band".into();
    for _ in 0..4 {
        window.frame(Vec::new());
    }
    let wheel = egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        delta: egui::vec2(0.0, -30.0),
        phase: egui::TouchPhase::Move,
        modifiers: egui::Modifiers::NONE,
    };
    let before = find(&window.rows(), 9).unwrap().y;
    window.frame(vec![
        egui::Event::PointerMoved(egui::pos2(700.0, 600.0)),
        wheel,
    ]);
    window.settle();
    let rows = window.rows();
    // 9 stands one row higher without 5, and as far up as was scrolled.
    let top = rows.iter().find(|row| row.key.1 == 2).unwrap().y;
    assert_eq!(find(&rows, 9).unwrap().y - top, 6.0 * STRIDE);
    assert!(before - find(&rows, 9).unwrap().y > 30.0);
}

#[test]
fn the_shuffle_line_fades_under_the_rows_that_take_its_place() {
    let mut window = Window::new(MusicPage::Library, 30);
    // My music itself has a button for it instead.
    window.app.recent = tracks(30);
    window.app.navigate_music(&window.ctx, MusicPage::Recent);
    window.settle();
    let output = window.frame(Vec::new());
    let line = account_ui_text_rect(&output, "Shuffle").expect("the line");
    window.app.filter = "fifth".into();
    let mut seen = Vec::new();
    for _ in 0..WAY {
        let output = window.frame(Vec::new());
        seen.push(account_ui_text_rect(&output, "Shuffle"));
    }
    assert_eq!(seen[0], Some(line));
    let frames = seen.iter().flatten().count();
    assert!((5..20).contains(&frames), "{frames}");
    assert!(seen.iter().flatten().all(|place| *place == line));
}

#[test]
fn a_row_can_be_played_before_it_stands() {
    let mut window = Window::new(MusicPage::LocalFiles, 300);
    window.app.double_click_to_play = false;
    window.sort_by_title();
    for _ in 0..20 {
        window.frame(Vec::new());
    }
    let row = window
        .rows()
        .into_iter()
        .find(|row| row.key.1 == 298)
        .unwrap();
    assert!(row.shown > 0.0 && row.shown < 1.0);
    let pos = egui::pos2(700.0, row.y + 27.0);
    let button = |pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    window.frame(vec![egui::Event::PointerMoved(pos), button(true)]);
    window.frame(vec![button(false)]);
    assert_eq!(window.app.selected.map(|key| key.1), Some(298));
}
