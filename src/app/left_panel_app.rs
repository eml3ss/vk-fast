//! The left sidebar: full, or folded to its icons by dragging its edge past
//! the minimum width or double-clicking it.
//!
//! Folding and unfolding it slides, and the page beside it makes room frame
//! by frame, as beside the right panel. Turned back mid-way, it heads there
//! from where it is.
use super::*;
use crate::ui::flow::{self, Motion};
use crate::ui::unfold::Unfold;
use eframe::egui::emath::GuiRounding as _;

#[cfg(test)]
mod tests;

#[derive(Default)]
pub(super) struct State {
    /// The panel's width; its goal is whether the panel is unfolded.
    width: Motion<bool>,
    /// From folded (0) to unfolded (1).
    share: Motion<bool>,
    /// The width it unfolds to, or had before it folded.
    full: f32,
    /// The width of the window's part it shares with the page and the right
    /// panel.
    window: f32,
    /// How its contents are laid out this frame.
    pub unfold: Unfold,
}

impl State {
    /// While the sidebar slides: the room beside the folded and the full one,
    /// and how far it is from the first to the second.
    pub(super) fn rooms(&self) -> Option<(f32, f32, f32)> {
        let whole = self.full - LEFT_PANEL_COLLAPSED_WIDTH;
        (self.width.moving() && whole > 0.0).then(|| {
            (
                self.window - LEFT_PANEL_COLLAPSED_WIDTH,
                self.window - self.full,
                ((self.width.at - LEFT_PANEL_COLLAPSED_WIDTH) / whole).clamp(0.0, 1.0),
            )
        })
    }
}

impl MusicApp {
    pub(super) fn left_panel(&mut self, ui: &mut egui::Ui) {
        let room = ui.available_rect_before_wrap();
        let widest = widest(room.width());
        self.update_left_sidebar_collapse(ui);
        let open = !self.left_sidebar_collapsed;
        let state = &mut self.left_motion;
        state.window = room.width();
        let turned = state.width.on_screen(ui.ctx()) && state.width.goal != open;
        if open
            && (turned || state.width.moving())
            && let Some(pointer) = ui
                .ctx()
                .read_response(egui::Id::new(LEFT_PANEL_ID).with("__resize"))
                .filter(|edge| edge.dragged())
                .and_then(|edge| edge.interact_pointer_pos())
        {
            // Unfolded by its edge, it opens to the pointer that holds it.
            self.panel_widths[0] = (pointer.x - room.left()).clamp(LEFT_PANEL_WIDTHS.0, widest);
        }
        let full = self.panel_widths[0].clamp(LEFT_PANEL_WIDTHS.0, widest);
        let goal = if open {
            state.full = full;
            full
        } else {
            LEFT_PANEL_COLLAPSED_WIDTH
        };
        let width = state.width.advance(ui.ctx(), open, goal);
        let share = state
            .share
            .advance(ui.ctx(), open, if open { 1.0 } else { 0.0 });
        let moving = state.width.moving();
        state.unfold = Unfold::new(share, state.full, room.left());
        // Its edge stays the same widget all the way: it may be held.
        let (width, range) = if moving {
            let width = width.round_to_pixels(ui.pixels_per_point());
            (width, width..=width)
        } else if open {
            (width, LEFT_PANEL_WIDTHS.0..=widest)
        } else {
            (width, width..=width)
        };
        Self::seed_panel_width(ui.ctx(), LEFT_PANEL_ID, width);
        let margin = self.left_motion.unfold.margin();
        let panel = egui::Panel::left(LEFT_PANEL_ID)
            .resizable(true)
            .default_size(width)
            .size_range(range)
            // Panels as dark as the page are set apart by a line.
            .show_separator_line(theme::panel_line().is_some())
            .frame(
                Frame::new()
                    .fill(theme::panel())
                    .inner_margin(egui::Margin {
                        left: 0,
                        right: 0,
                        top: 18
                            + if self.system_titlebar {
                                0
                            } else {
                                titlebar::native_buttons_inset(ui.ctx()) as i8
                            },
                        bottom: if self.settings_open { 18 } else { 9 },
                    }),
            )
            .show(ui, |ui| {
                let inside = ui.available_rect_before_wrap();
                // Not the frame's margin: that one moves in whole points.
                let mut contents = ui.new_child(
                    egui::UiBuilder::new()
                        .id_salt("left-sidebar-contents")
                        .max_rect(inside.shrink2(egui::vec2(margin, 0.0))),
                );
                if self.settings_open {
                    self.settings_sidebar(&mut contents);
                } else {
                    self.sidebar(&mut contents);
                }
                ui.expand_to_include_rect(inside);
            });
        let shown = panel.response.rect.width();
        if moving || !open {
            return;
        }
        self.left_motion.width.at = shown;
        self.left_motion.full = shown;
        self.remember_panel_width(ui.ctx(), 0, LEFT_PANEL_ID, shown);
        // At the expanded minimum, the panel can still be dragged further
        // left into its icon-only mode, so keep the bidirectional cursor.
        if shown <= LEFT_PANEL_WIDTHS.0 + 0.5
            && ui
                .ctx()
                .read_response(egui::Id::new(LEFT_PANEL_ID).with("__resize"))
                .is_some_and(|response| response.hovered() || response.dragged())
        {
            ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
        }
    }

    /// While the sidebar slides, tells the page how wide it is beside the
    /// folded and the full one. Call it when only the page's room is left in
    /// `ui`.
    pub(super) fn slide_page_beside_left_panel(&self, ui: &egui::Ui) {
        if let Some((folded, full, _)) = self.left_motion.rooms() {
            // The right panel gives way in a narrow window.
            let page = |room: f32| room - self.right_panel_width(room);
            let now = ui.available_width();
            flow::page_between(ui.ctx(), page(folded), now, page(full));
        }
    }

    /// Flip the left sidebar between its full layout and the icon-only rail
    /// when the user drags its edge past the minimum width (or double-clicks
    /// the edge). Hysteresis avoids flickering mid-drag, and collapsing keeps
    /// the pre-drag expanded width so re-expanding restores it.
    fn update_left_sidebar_collapse(&mut self, ui: &egui::Ui) {
        let resize_id = egui::Id::new(LEFT_PANEL_ID).with("__resize");
        let Some(response) = ui.ctx().read_response(resize_id) else {
            self.left_sidebar_drag = None;
            return;
        };
        if response.double_clicked() {
            self.left_sidebar_collapsed = !self.left_sidebar_collapsed;
            self.left_sidebar_drag = None;
            return;
        }
        if response.dragged() || response.drag_stopped() {
            let (started_collapsed, pre_drag_width) = *self
                .left_sidebar_drag
                .get_or_insert((self.left_sidebar_collapsed, self.panel_widths[0]));
            if let Some(pointer) = response.interact_pointer_pos() {
                let raw_width = pointer.x - ui.available_rect_before_wrap().left();
                if self.left_sidebar_collapsed {
                    let threshold = if started_collapsed {
                        LEFT_PANEL_EXPAND_THRESHOLD
                    } else {
                        LEFT_PANEL_REEXPAND_THRESHOLD
                    };
                    if raw_width > threshold {
                        self.left_sidebar_collapsed = false;
                    }
                } else {
                    let threshold = if started_collapsed {
                        LEFT_PANEL_RECOLLAPSE_THRESHOLD
                    } else {
                        LEFT_PANEL_COLLAPSE_THRESHOLD
                    };
                    if raw_width < threshold {
                        self.left_sidebar_collapsed = true;
                        self.panel_widths[0] = pre_drag_width;
                    }
                }
            }
        }
        if !response.dragged() {
            self.left_sidebar_drag = None;
        }
    }
}

/// The widest the full sidebar may be in a window of this width.
fn widest(window: f32) -> f32 {
    (window * 0.4).clamp(LEFT_PANEL_WIDTHS.0, LEFT_PANEL_WIDTHS.1)
}
