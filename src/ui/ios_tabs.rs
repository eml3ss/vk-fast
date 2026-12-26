//! iOS: Home, Search and My music live in UIKit's own tab bar at the bottom
//! of the screen (Liquid Glass on iOS 26) instead of the left panel. The bar
//! is drawn by the system over the egui view (`eframe::show_tab_bar`); this
//! module feeds it each frame and keeps, on the UI thread, the tab the user
//! tapped, how much of the window's bottom the bar covers and the window's
//! safe area.

use std::cell::Cell;

use eframe::egui;
use raw_window_handle::HasWindowHandle as _;

use crate::i18n::Language;

/// The tabs, in the bar's order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tab {
    Home,
    Search,
    Library,
}

const TABS: [Tab; 3] = [Tab::Home, Tab::Search, Tab::Library];

thread_local! {
    static TAPPED: Cell<Option<usize>> = const { Cell::new(None) };
    static COVERED: Cell<f32> = const { Cell::new(0.0) };
    static SAFE_AREA: Cell<egui::Margin> = const { Cell::new(egui::Margin::ZERO) };
    static WINDOW: Cell<Option<raw_window_handle::RawWindowHandle>> = const { Cell::new(None) };
}

/// The window's handle as of this frame, for native views shown outside
/// the frame's own calls (an action sheet).
pub fn window() -> Option<raw_window_handle::RawWindowHandle> {
    WINDOW.get()
}

/// Updates the native bar and returns the tab tapped since the last frame.
pub fn sync(
    ctx: &egui::Context,
    frame: &eframe::Frame,
    language: Language,
    selected: Option<Tab>,
    hidden: bool,
) -> Option<Tab> {
    let Ok(handle) = frame.window_handle() else {
        return None;
    };
    let items = [
        eframe::TabItem {
            title: language.text("Главная", "Home"),
            symbol: "house.fill",
        },
        eframe::TabItem {
            title: language.text("Поиск", "Search"),
            symbol: "magnifyingglass",
        },
        eframe::TabItem {
            title: language.text("Моя музыка", "My music"),
            symbol: "heart.fill",
        },
    ];
    WINDOW.set(Some(handle.as_raw()));
    let accent = crate::ui::theme::accent();
    let waker = ctx.clone();
    let covered = eframe::show_tab_bar(
        &handle.as_raw(),
        eframe::TabBar {
            items: &items,
            selected: selected.and_then(|tab| TABS.iter().position(|&each| each == tab)),
            hidden,
            tint: [accent.r(), accent.g(), accent.b()],
            dark: !crate::ui::theme::is_light(),
        },
        move |index| {
            TAPPED.set(Some(index));
            waker.request_repaint();
        },
    );
    COVERED.set(covered / ctx.zoom_factor());
    if let Some([top, left, bottom, right]) = eframe::safe_area_insets(&handle.as_raw()) {
        let points = |inset: f32| (inset / ctx.zoom_factor()).ceil().clamp(0.0, 127.0) as i8;
        SAFE_AREA.set(egui::Margin {
            left: points(left),
            right: points(right),
            top: points(top),
            bottom: points(bottom),
        });
    }
    TAPPED.take().and_then(|index| TABS.get(index).copied())
}

/// The height the bar (and the mini player over it) takes from the bottom
/// of the window, in egui points: the room lists leave at their end.
pub fn covered() -> f32 {
    COVERED.get()
}

/// The mini player's own, taller cover over the bar's (`ios_player`).
pub fn set_covered(points: f32) {
    COVERED.set(points);
}

/// The window's safe area insets in egui points (status bar, Dynamic Island,
/// home indicator, a sideways notch), from the window's own view.
pub fn safe_area() -> egui::Margin {
    SAFE_AREA.get()
}
