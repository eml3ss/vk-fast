//! iOS: the app's vertical lists (`theme::scroll_*`) scroll as iOS lists
//! do. Each is noted as it is drawn; at the end of the frame the lists on
//! top in their place go to `eframe::scroll_lists`, which keeps a
//! `UIScrollView` under each with its pan on the window: a swipe drags,
//! glides and bounces natively, and the system draws the indicators (and
//! lets them be grabbed). At the start of the next frame (`pull`) the
//! scroll iOS has comes into the list's egui state, so the frame draws it
//! there. While a list moves, eframe's display link draws every frame of
//! the screen, up to 120 Hz. egui's own drag and bars are off there
//! (`theme`).

use std::cell::RefCell;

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
    /// The lists handed to the system last, to find them by their id there.
    static HANDED: RefCell<Vec<egui::Id>> = const { RefCell::new(Vec::new()) };
}

/// First thing in a frame: the lists the user scrolled since the last one
/// are drawn where iOS has them now.
pub fn pull(ctx: &egui::Context) {
    let moves = eframe::take_scroll_moves();
    if moves.is_empty() {
        return;
    }
    let zoom = ctx.zoom_factor();
    HANDED.with_borrow(|handed| {
        for (id, offset) in moves {
            let Some(id) = handed.iter().copied().find(|each| each.value() == id) else {
                continue;
            };
            if let Some(mut state) = egui::scroll_area::State::load(ctx, id) {
                state.offset.y = offset[1] as f32 / zoom;
                state.store(ctx, id);
            }
        }
    });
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

/// Hands this frame's lists to the system, once the whole frame is drawn,
/// and takes back the scroll of those the user moved. The page's own list
/// (the largest on the page) refreshes when pulled down past its top, if
/// `refresh` is `Some(reloading)`; returns whether the user just pulled it.
pub fn sync(ctx: &egui::Context, page_covered: bool, refresh: Option<bool>) -> bool {
    let noted = NOTED.take();
    let Some(window) = crate::ui::ios_tabs::window() else {
        return false;
    };
    let page_list = noted
        .iter()
        .filter(|list| list.layer == egui::LayerId::background() && !page_covered)
        .max_by(|a, b| a.visible.area().total_cmp(&b.visible.area()))
        .map(|list| list.id);
    // Only a row lifted by holding (or a track carried to a playlist) keeps
    // swipes: egui marks a widget that senses drags alone as dragged the
    // moment it is pressed, which would block every swipe.
    eframe::set_scroll_gestures(
        !crate::ui::touch_drag::row_lifted(ctx) && crate::ui::track_drag::carried(ctx).is_none(),
    );
    let zoom = f64::from(ctx.zoom_factor());
    let points = |value: f32| f64::from(value) * zoom;
    let mut ids = Vec::new();
    let mut lists = Vec::new();
    for list in noted {
        // The page's lists under the full player are not scrolled from here.
        if page_covered && list.layer == egui::LayerId::background() {
            continue;
        }
        // A list cut by its parent keeps the part in view; its contents
        // shrink by as much, so it still scrolls to both ends.
        let cut = list.inner.size() - list.visible.size();
        ids.push(list.id);
        lists.push(eframe::ScrollList {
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
            refresh: refresh.filter(|_| Some(list.id) == page_list),
        });
    }
    let update = eframe::scroll_lists(&window, &lists, !crate::ui::theme::is_light());
    // Full-rate frames (120 Hz on ProMotion) while anything animates: a
    // list moving or egui asking for the next frame at once.
    eframe::set_fast_frames(&window, update.moving || ctx.requested_repaint_last_pass());
    HANDED.set(ids.clone());
    for (id, offset) in update.moved {
        let Some(id) = ids.iter().copied().find(|each| each.value() == id) else {
            continue;
        };
        if let Some(mut state) = egui::scroll_area::State::load(ctx, id) {
            state.offset.y = (offset[1] / zoom) as f32;
            state.store(ctx, id);
        }
        ctx.request_repaint();
    }
    if update.moving {
        ctx.request_repaint();
    }
    !update.refresh.is_empty()
}
