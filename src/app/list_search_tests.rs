//! The search over the tracks of an open album, playlist or the local files.
use super::*;
use crate::app::tests::{
    account_ui_click, account_ui_frame, account_ui_shapes, account_ui_text_rect, page,
    search_test_app,
};
use crate::vk::api::AlbumPage;

const SIZE: egui::Vec2 = egui::vec2(1100.0, 1400.0);
const HINT: &str = "Search tracks";

struct Window {
    ctx: egui::Context,
    app: MusicApp,
    tick: u32,
}

fn tracks(count: i64) -> Vec<Track> {
    (1..=count)
        .map(|id| {
            let mut track = page(1, &[id]).items.remove(0);
            track.title = format!("Song {id:03}");
            track.artist = if id == 7 { "Seventh" } else { "Band" }.into();
            track.artists.clear();
            track
        })
        .collect()
}

fn reference(id: i64) -> AlbumRef {
    AlbumRef {
        owner_id: -99,
        id,
        title: format!("Collection {id}"),
        access_key: None,
        cover_url: None,
    }
}

impl Window {
    /// The app with two playlists, an album and local files of `count` tracks.
    fn new(count: i64) -> Self {
        let ctx = egui::Context::default();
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
        let data = |id| AlbumPage {
            unfinished: false,
            next_track: None,
            kind: Default::default(),
            album: reference(id),
            artists: Vec::new(),
            year: None,
            description: None,
            creator: None,
            tracks: tracks(count),
            total_tracks: None,
            stats: Default::default(),
        };
        for (route, data) in [
            (
                MusicPage::Playlist(reference(1)),
                DetailPage::Playlist(data(1)),
            ),
            (
                MusicPage::Playlist(reference(2)),
                DetailPage::Playlist(data(2)),
            ),
            (MusicPage::Album(reference(3)), DetailPage::Album(data(3))),
        ] {
            app.details
                .insert(route.detail_key().unwrap(), Arc::new(data));
        }
        Self { ctx, app, tick: 0 }
    }

    fn open(&mut self, page: MusicPage) -> egui::FullOutput {
        self.app.navigate_music(&self.ctx, page);
        self.settle()
    }

    fn frame(&mut self, events: Vec<egui::Event>) -> egui::FullOutput {
        account_ui_frame(&self.ctx, &mut self.app, SIZE, &mut self.tick, events)
    }

    /// Long enough for the field to stand in its place.
    fn settle(&mut self) -> egui::FullOutput {
        for _ in 0..6 {
            self.frame(Vec::new());
        }
        self.frame(Vec::new())
    }

    fn click(&mut self, at: egui::Pos2) -> egui::FullOutput {
        account_ui_click(&self.ctx, &mut self.app, SIZE, &mut self.tick, at)
    }

    fn press(&mut self, key: egui::Key, modifiers: egui::Modifiers) -> egui::FullOutput {
        let event = |pressed| egui::Event::Key {
            key,
            physical_key: Some(key),
            pressed,
            repeat: false,
            modifiers,
        };
        self.frame(vec![event(true), event(false)])
    }

    fn find(&mut self) -> egui::FullOutput {
        self.press(egui::Key::F, egui::Modifiers::CTRL);
        self.settle()
    }

    fn type_in(&mut self, text: &str) -> egui::FullOutput {
        self.frame(vec![egui::Event::Text(text.into())]);
        self.settle()
    }

    fn button(&self) -> egui::Pos2 {
        self.widget("search-field")
    }

    /// The middle of a part of the search in the last frame.
    fn widget(&self, salt: &str) -> egui::Pos2 {
        self.ctx.viewport(|viewport| {
            viewport
                .prev_pass
                .widgets
                .layers()
                .flat_map(|(_, widgets)| widgets.iter())
                .find(|widget| widget.id == widget.parent_id.with(salt))
                .unwrap_or_else(|| panic!("no {salt}"))
                .rect
                .center()
        })
    }
}

/// The titles on screen from top to bottom.
fn shown(output: &egui::FullOutput) -> Vec<String> {
    let mut rows: Vec<_> = account_ui_shapes(output)
        .into_iter()
        .filter_map(|shape| match shape {
            egui::Shape::Text(text) if text.galley.text().starts_with("Song ") => {
                Some((text.pos.y, text.galley.text().to_owned()))
            }
            _ => None,
        })
        .collect();
    rows.sort_by(|a, b| a.0.total_cmp(&b.0));
    rows.into_iter().map(|row| row.1).collect()
}

fn pages() -> [MusicPage; 3] {
    [
        MusicPage::Playlist(reference(1)),
        MusicPage::Album(reference(3)),
        MusicPage::LocalFiles,
    ]
}

#[test]
fn the_magnifier_opens_a_field_that_finds_tracks_and_moves_nothing() {
    for route in pages() {
        let mut window = Window::new(12);
        let output = window.open(route);
        let heading = account_ui_text_rect(&output, "Tracks").expect("the heading");
        let first = account_ui_text_rect(&output, "Song 001").expect("the first track");
        assert_eq!(shown(&output).len(), 12);
        assert!(account_ui_text_rect(&output, HINT).is_none(), "closed");

        let button = window.button();
        assert!(
            (button.y - heading.center().y).abs() < 4.0,
            "in the heading's row: {button:?} {heading:?}"
        );
        window.click(button);
        let output = window.settle();
        let hint = account_ui_text_rect(&output, HINT).expect("the open field");
        assert!(hint.right() < button.x && hint.left() > heading.right() + 16.0);
        assert!(window.ctx.text_edit_focused(), "ready to type");
        assert_eq!(
            account_ui_text_rect(&output, "Song 001"),
            Some(first),
            "nothing moved"
        );

        // By title, by artist, in any case; each keeps its number.
        let output = window.type_in("song 01");
        assert_eq!(shown(&output), ["Song 010", "Song 011", "Song 012"]);
        let number = account_ui_text_rect(&output, "11").expect("its number in the list");
        let title = account_ui_text_rect(&output, "Song 011").unwrap();
        assert!(number.right() < title.left() && number.y_range().intersects(title.y_range()));
        assert_eq!(account_ui_text_rect(&output, "Tracks"), Some(heading));
        window.app.filter = "SEVENTH".into();
        assert_eq!(shown(&window.settle()), ["Song 007"]);
        window.app.filter = "nothing like it".into();
        let output = window.settle();
        assert!(shown(&output).is_empty());
        assert!(account_ui_text_rect(&output, "No matching tracks.").is_some());

        // The cross and Escape end the search and bring the list back.
        for escape in [false, true] {
            window.find();
            window.app.filter = "song 01".into();
            assert_eq!(shown(&window.settle()).len(), 3);
            if escape {
                window.press(egui::Key::Escape, egui::Modifiers::NONE);
            } else {
                let cross = window.widget("search-field-clear");
                window.click(cross);
            }
            let output = window.settle();
            assert!(window.app.filter.is_empty() && !window.app.list_search.is_open());
            assert_eq!(shown(&output).len(), 12);
            assert!(account_ui_text_rect(&output, HINT).is_none());
            assert_eq!(window.button(), button, "the button is back");
        }
    }
}

#[test]
fn the_hint_does_not_jump_when_the_field_closes() {
    let mut window = Window::new(12);
    window.open(MusicPage::LocalFiles);
    let output = window.find();
    let open = account_ui_text_rect(&output, HINT).expect("the open field");
    // The frame of the change does not move yet.
    let output = window.press(egui::Key::Escape, egui::Modifiers::NONE);
    let closing = account_ui_text_rect(&output, HINT).expect("on its way out");
    assert!(
        (open.min - closing.min).length() < 0.6,
        "{open:?} {closing:?}"
    );
    // Opened again half-way, it goes on from where it is.
    let output = window.frame(Vec::new());
    let half = account_ui_text_rect(&output, HINT).unwrap().left();
    assert!(half > open.left() + 10.0);
    window.press(egui::Key::F, egui::Modifiers::CTRL);
    let output = window.frame(Vec::new());
    let turned = account_ui_text_rect(&output, HINT).unwrap().left();
    assert!(turned > open.left() + 10.0, "it did not jump open");
    let output = window.settle();
    assert_eq!(account_ui_text_rect(&output, HINT), Some(open));
}

#[test]
fn a_search_belongs_to_its_page_and_is_there_again_on_going_back() {
    let mut window = Window::new(12);
    window.open(MusicPage::Playlist(reference(1)));
    window.find();
    window.type_in("song 01");
    let output = window.open(MusicPage::Playlist(reference(2)));
    assert_eq!(shown(&output).len(), 12, "another playlist shows all");
    assert!(!window.app.list_search.is_open());
    let ctx = window.ctx.clone();
    window.app.go_back(&ctx);
    let output = window.settle();
    assert!(window.app.list_search.is_open());
    assert_eq!(shown(&output).len(), 3);
    // An empty field left for another page is not kept open.
    window.app.filter.clear();
    window.open(MusicPage::Playlist(reference(2)));
    window.app.go_back(&ctx);
    window.settle();
    assert!(!window.app.list_search.is_open());
}

#[test]
fn an_empty_field_closes_when_left_and_a_search_stays() {
    let mut window = Window::new(12);
    window.open(MusicPage::LocalFiles);
    let output = window.find();
    let aside = account_ui_text_rect(&output, "Tracks").unwrap().center();
    window.click(aside);
    window.settle();
    assert!(!window.app.list_search.is_open());
    window.find();
    window.type_in("song 01");
    window.click(aside);
    let output = window.settle();
    assert!(window.app.list_search.is_open() && shown(&output).len() == 3);
    // Escape closes it without the focus too, but an open menu goes first.
    let row = account_ui_text_rect(&output, "Song 011").unwrap().center();
    let menu = |pressed| egui::Event::PointerButton {
        pos: row,
        button: egui::PointerButton::Secondary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    window.frame(vec![egui::Event::PointerMoved(row), menu(true)]);
    window.frame(vec![menu(false)]);
    window.settle();
    assert!(egui::Popup::is_any_open(&window.ctx), "the track's menu");
    window.press(egui::Key::Escape, egui::Modifiers::NONE);
    window.settle();
    assert!(!egui::Popup::is_any_open(&window.ctx));
    assert!(window.app.list_search.is_open(), "only the menu closed");
    window.press(egui::Key::Escape, egui::Modifiers::NONE);
    window.settle();
    assert!(!window.app.list_search.is_open());
}

#[test]
fn a_scrolled_page_stays_where_it_is_while_the_list_gets_short() {
    let mut window = Window::new(200);
    window.open(MusicPage::Playlist(reference(1)));
    let wheel = |points: f32| {
        vec![
            egui::Event::PointerMoved(egui::pos2(700.0, 600.0)),
            egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: egui::vec2(0.0, -points),
                phase: egui::TouchPhase::Move,
                modifiers: egui::Modifiers::NONE,
            },
        ]
    };
    window.frame(wheel(100.0));
    let output = window.settle();
    let heading = account_ui_text_rect(&output, "Tracks").expect("still in view");
    window.find();
    let output = window.type_in("song 011");
    assert_eq!(shown(&output), ["Song 011"]);
    assert_eq!(account_ui_text_rect(&output, "Tracks"), Some(heading));
    // It does not grow under the wheel either.
    window.frame(wheel(400.0));
    let output = window.settle();
    assert_eq!(account_ui_text_rect(&output, "Tracks"), Some(heading));

    // Far down the list, Ctrl+F brings the field into view.
    window.press(egui::Key::Escape, egui::Modifiers::NONE);
    window.settle();
    window.frame(wheel(3000.0));
    assert!(account_ui_text_rect(&window.settle(), "Tracks").is_none());
    window.find();
    let output = window.settle();
    assert!(account_ui_text_rect(&output, HINT).is_some());
    assert!(window.ctx.text_edit_focused());
}

#[test]
fn a_found_track_plays_with_the_whole_playlist_after_it() {
    let mut window = Window::new(12);
    window.app.demo = false;
    window.open(MusicPage::Playlist(reference(1)));
    window.app.filter = "song 01".into();
    window.settle();
    window.app.prepare_view_queue();
    assert_eq!(window.app.playback_keys().len(), 12);
}

#[test]
fn ctrl_f_types_in_the_search_field_of_my_music() {
    let mut window = Window::new(12);
    window.open(MusicPage::Library);
    assert!(!window.ctx.text_edit_focused());
    window.find();
    assert!(window.ctx.text_edit_focused());
    assert_eq!(shown(&window.type_in("song 01")).len(), 3);
    // Asked for where there is no such field, it opens nothing later.
    let mut window = Window::new(12);
    window.open(MusicPage::Home);
    window.find();
    window.open(MusicPage::LocalFiles);
    assert!(!window.app.list_search.is_open() && !window.ctx.text_edit_focused());
}
