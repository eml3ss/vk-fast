//! iOS: scroll indicators are the system's own. Each list the app scrolls
//! (`theme::scroll_*`) is noted here as it is drawn; at the end of the frame
//! the lists on top in their place go to `eframe::scroll_indicators`, which
//! mirrors each in a `UIScrollView` that only shows its indicators, while
//! egui's own bars stay hidden (`theme::ios_scroll_style`).

use std::cell::RefCell;
use std::collections::HashMap;

use eframe::egui;

struct Noted {
    id: egui::Id,
    layer: egui::LayerId,
    visible: egui::Rect,
    inner: egui::Rect,
    content: egui::Vec2,
    offset: egui::Vec2,
}

thread_local! {
    static NOTED: RefCell<Vec<Noted>> = const { RefCell::new(Vec::new()) };
    /// Each list's scroll in the last frame, to tell when it moves.
    static LAST: RefCell<HashMap<egui::Id, egui::Vec2>> = RefCell::default();
}

/// Notes a list drawn this frame.
pub fn note<R>(ui: &egui::Ui, output: &egui::scroll_area::ScrollAreaOutput<R>) {
    let visible = output.inner_rect.intersect(ui.clip_rect());
    if visible.width() < 1.0 || visible.height() < 1.0 {
        return;
    }
    NOTED.with_borrow_mut(|noted| {
        noted.push(Noted {
            id: output.id,
            layer: ui.layer_id(),
            visible,
            inner: output.inner_rect,
            content: output.content_size,
            offset: output.state.offset,
        });
    });
}

/// Hands this frame's lists to the system, once the whole frame is drawn.
pub fn sync(ctx: &egui::Context) {
    let noted = NOTED.take();
    let Some(window) = crate::ios_tabs::window() else {
        return;
    };
    let zoom = f64::from(ctx.zoom_factor());
    let mut lists = Vec::new();
    LAST.with_borrow_mut(|last| {
        let mut seen = HashMap::new();
        for list in noted {
            // Under the full player or a popup: no indicators of its own.
            if ctx.layer_id_at(list.visible.center()) != Some(list.layer) {
                continue;
            }
            let moved = last
                .get(&list.id)
                .is_some_and(|before| (*before - list.offset).length() > 0.5);
            seen.insert(list.id, list.offset);
            // A list cut by its parent keeps the part in view; its contents
            // shrink by as much, so the indicator still reaches its ends.
            let cut = list.inner.size() - list.visible.size();
            let points = |value: f32| f64::from(value) * zoom;
            lists.push(eframe::ScrollIndicator {
                id: list.id.value(),
                frame: [
                    points(list.visible.left()),
                    points(list.visible.top()),
                    points(list.visible.width()),
                    points(list.visible.height()),
                ],
                content: [
                    points((list.content.x - cut.x).max(list.visible.width())),
                    points((list.content.y - cut.y).max(list.visible.height())),
                ],
                offset: [points(list.offset.x), points(list.offset.y)],
                moved,
            });
        }
        *last = seen;
    });
    eframe::scroll_indicators(&window, &lists, !crate::theme::is_light());
}
