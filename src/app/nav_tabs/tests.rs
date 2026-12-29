//! Searches inside the sidebar's tabs. Synthetic data only.
use super::*;
use crate::app::tests::{
    account_ui_click, account_ui_frame, account_ui_text_rect, search_test_app,
};

const SIZE: egui::Vec2 = egui::vec2(1240.0, 900.0);

fn app(ctx: &egui::Context) -> MusicApp {
    let mut app = search_test_app(ctx);
    app.library.exhausted = true;
    app.page = MusicPage::Library;
    app
}

fn searches(app: &MusicApp, query: &str) -> bool {
    app.page == MusicPage::Search(query.into())
}

#[test]
fn a_search_stays_in_its_tab_while_others_are_open() {
    let ctx = egui::Context::default();
    let mut app = app(&ctx);
    let mut frame = 0;
    let mut click = |app: &mut MusicApp, name: &str| {
        for _ in 0..6 {
            account_ui_frame(&ctx, app, SIZE, &mut frame, Vec::new());
        }
        let output = account_ui_frame(&ctx, app, SIZE, &mut frame, Vec::new());
        let at = account_ui_text_rect(&output, name).unwrap().center();
        account_ui_click(&ctx, app, SIZE, &mut frame, at);
    };
    app.submit_search(&ctx, "first");
    assert!(searches(&app, "first"));
    assert_eq!(app.open_tab(), Some(Tab::Library), "the tab stays marked");

    // Another tab has its own page, with nothing in the field.
    click(&mut app, "Home");
    assert!(app.page == MusicPage::Home && app.open_tab() == Some(Tab::Home));
    assert!(app.search.input.is_empty());
    app.submit_search(&ctx, "second");
    assert_eq!(app.open_tab(), Some(Tab::Home));

    // Each tab comes back with its own search.
    click(&mut app, "My music");
    assert!(searches(&app, "first") && app.open_tab() == Some(Tab::Library));
    assert_eq!(app.search.input, "first");
    click(&mut app, "Home");
    assert!(searches(&app, "second") && app.open_tab() == Some(Tab::Home));

    // A click on the open tab leads out of its search, to its own page.
    click(&mut app, "Home");
    assert!(app.page == MusicPage::Home);
    click(&mut app, "My music");
    assert!(searches(&app, "first"));
    click(&mut app, "Home");
    assert!(app.page == MusicPage::Home, "left for good");

    // Back goes through all of it, each search in its tab.
    app.go_back(&ctx);
    assert!(searches(&app, "first") && app.open_tab() == Some(Tab::Library));
}

#[test]
fn a_page_opened_from_a_search_leaves_it_in_the_tab() {
    let ctx = egui::Context::default();
    let mut app = app(&ctx);
    // One step a frame, and this test draws none.
    let back = |app: &mut MusicApp| {
        app.last_history_frame = None;
        app.go_back(&ctx);
    };
    app.submit_search(&ctx, "first");
    app.navigate_music(
        &ctx,
        MusicPage::Artist(ArtistRef {
            id: "canonical".into(),
            name: "Artist".into(),
        }),
    );
    assert_eq!(app.open_tab(), None);
    // A search from there is in the tab the artist was reached through.
    app.submit_search(&ctx, "second");
    assert!(app.open_tab() == Some(Tab::Library));
    app.show_tab(&ctx, Tab::Home);
    app.show_tab(&ctx, Tab::Library);
    assert!(searches(&app, "second"));
    // Back out of the search to the tab's own page forgets it.
    // Home, the second search, the artist and the first search.
    for _ in 0..4 {
        back(&mut app);
    }
    assert!(searches(&app, "first"));
    back(&mut app);
    assert!(app.page == MusicPage::Library);
    app.show_tab(&ctx, Tab::Home);
    app.show_tab(&ctx, Tab::Library);
    assert!(app.page == MusicPage::Library);
    // The same words in two tabs are two pages.
    app.submit_search(&ctx, "same");
    app.show_tab(&ctx, Tab::Home);
    app.submit_search(&ctx, "same");
    app.show_tab(&ctx, Tab::Library);
    assert!(searches(&app, "same") && app.open_tab() == Some(Tab::Library));
    app.reset();
    assert!(app.search_tabs.query(Tab::Library).is_none());
}
