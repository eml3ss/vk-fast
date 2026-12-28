//! The search over the tracks of an open album or playlist: a magnifier at the
//! end of the "Tracks" heading, over the clock of the columns below. Pressed,
//! it widens to the left into a field, and back when the search is closed. It
//! takes no room of its own, so nothing under it moves.
use crate::i18n::Language;
use crate::ui::flow::Motion;
use crate::ui::icons::{self, Icon};
use crate::ui::theme;
use eframe::egui::{self, Align, Color32, Layout, Rect, Sense};

/// Height of the field, and both sides of the button it comes from.
const SIZE: f32 = 32.0;
const WIDTH: f32 = 280.0;
/// The least room between the heading's text and the field.
const GAP: f32 = 16.0;
const CLEAR: f32 = 24.0;

#[derive(Default)]
pub struct ListSearch {
    /// The list it stands over.
    list: String,
    open: bool,
    /// From the button (0) to the field (1).
    width: Motion<bool>,
    /// The frame Ctrl+F was pressed in.
    asked: Option<u64>,
}

/// Where it stands.
pub struct Place {
    /// The heading's text, left of it.
    pub heading: Rect,
    /// The middle of the clock below, over which the button stands.
    pub clock: f32,
}

impl ListSearch {
    /// Ctrl+F was pressed: for the search field drawn next, if there is one.
    pub fn ask(&mut self, ctx: &egui::Context) {
        self.asked = Some(ctx.cumulative_frame_nr());
    }

    /// Whether Ctrl+F was just pressed. It is answered once.
    pub fn take_asked(&mut self, ctx: &egui::Context) -> bool {
        self.asked
            .take()
            .is_some_and(|asked| ctx.cumulative_frame_nr() <= asked + 1)
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    /// Draws it over the list called `list` and changes `query`. `escape`:
    /// Escape was pressed, and nothing above the page wants it.
    pub fn show(
        &mut self,
        ui: &mut egui::Ui,
        language: Language,
        list: &str,
        place: Place,
        query: &mut String,
        escape: bool,
    ) {
        let ctx = ui.ctx().clone();
        if self.list != list {
            self.list = list.to_owned();
            self.width = Motion::default();
        }
        if !self.width.on_screen(&ctx) {
            // The page was just opened, perhaps going back to a search in it.
            self.open = !query.trim().is_empty();
        }
        let input_id = egui::Id::new(("list-search-input", list));
        let mut focus = false;
        if self.take_asked(&ctx) {
            self.open = true;
            focus = true;
        }
        if self.open && escape {
            self.close(&ctx, input_id, query);
        }
        let end = if self.open { 1.0 } else { 0.0 };
        let at = self.width.advance(&ctx, self.open, end);

        let page = ui.available_rect_before_wrap();
        let middle = place.heading.center().y;
        let button =
            Rect::from_center_size(egui::pos2(place.clock, middle), egui::vec2(SIZE, SIZE));
        let left = (page.right() - WIDTH)
            .max(place.heading.right() + GAP)
            .min(button.left());
        let rect = Rect::from_x_y_ranges(
            egui::lerp(button.left()..=left, at)..=egui::lerp(button.right()..=page.right(), at),
            button.y_range(),
        );
        let label = language.text("Поиск по трекам", "Search tracks");
        let response = ui.interact(rect, ui.id().with("list-search"), Sense::click());
        if self.open {
            // The field's own background: its text is to be typed there too.
            focus |= response.clicked();
        } else {
            response.widget_info(|| {
                egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), label)
            });
            if response.clicked() {
                self.open = true;
                focus = true;
                ctx.request_repaint();
            }
        }
        let hovered = ui.is_enabled() && (response.hovered() || response.has_focus());
        let filled = if hovered { 1.0 } else { at };
        if filled > 0.0 {
            let fill = theme::surface().gamma_multiply(filled);
            ui.painter().rect_filled(rect, 8.0, fill);
        }
        let icon = egui::pos2(rect.left() + egui::lerp(SIZE * 0.5..=20.0, at), middle);
        icons::paint(
            ui.painter(),
            Rect::from_center_size(icon, egui::Vec2::splat(egui::lerp(18.0..=16.0, at))),
            Icon::Search,
            if hovered && !self.open {
                theme::strong()
            } else {
                theme::muted()
            },
        );
        let response = if self.open {
            response.on_hover_cursor(egui::CursorIcon::Text)
        } else {
            response
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .on_hover_text(label)
        };

        // One child in either state: what is drawn below keeps its identity.
        let clear = Rect::from_center_size(
            egui::pos2(rect.right() - 18.0, middle),
            egui::Vec2::splat(CLEAR),
        );
        let text = Rect::from_x_y_ranges(
            icon.x + 16.0..=(clear.left() - 4.0).max(icon.x + 16.0),
            rect.y_range(),
        );
        let mut inside = ui.new_child(
            egui::UiBuilder::new()
                .id_salt("list-search-inside")
                .max_rect(text)
                .layout(Layout::left_to_right(Align::Center)),
        );
        if at <= 0.0 && !self.open {
            return;
        }
        inside.set_clip_rect(ui.clip_rect().intersect(text));
        inside.multiply_opacity(at);
        if !self.open {
            let hint = inside.visuals().weak_text_color();
            paint_hint(&inside, text, label, hint);
            paint_clear(ui, clear, theme::muted().gamma_multiply(at));
            return;
        }
        inside.spacing_mut().interact_size.y = 22.0;
        let input = inside.add(
            egui::TextEdit::singleline(query)
                .id(input_id)
                .char_limit(256)
                .frame(egui::Frame::NONE)
                .desired_width(text.width())
                .hint_text(label),
        );
        if focus {
            input.request_focus();
            // Ctrl+F far down the list brings the field into view.
            if !ui.clip_rect().contains_rect(rect) {
                ui.scroll_to_rect(rect.expand2(egui::vec2(0.0, GAP)), None);
            }
        }
        let cross = ui
            .interact(clear, ui.id().with("list-search-clear"), Sense::click())
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        let close = language.text("Закрыть поиск", "Close search");
        cross.widget_info(|| {
            egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), close)
        });
        let color = if cross.hovered() {
            theme::strong()
        } else {
            theme::muted()
        };
        paint_clear(ui, clear, color.gamma_multiply(at));
        // Left empty for something else, it is a button again.
        let left_empty =
            input.lost_focus() && !focus && query.trim().is_empty() && !response.contains_pointer();
        if cross.on_hover_text(close).clicked() || left_empty {
            self.close(&ctx, input_id, query);
        }
    }

    fn close(&mut self, ctx: &egui::Context, input: egui::Id, query: &mut String) {
        self.open = false;
        query.clear();
        ctx.memory_mut(|memory| memory.surrender_focus(input));
        ctx.request_repaint();
    }
}

/// The hint of a field that is closing, where the field itself had it.
fn paint_hint(ui: &egui::Ui, text: Rect, label: &str, color: Color32) {
    ui.painter().text(
        text.left_center(),
        egui::Align2::LEFT_CENTER,
        label,
        egui::TextStyle::Body.resolve(ui.style()),
        color,
    );
}

fn paint_clear(ui: &egui::Ui, rect: Rect, color: Color32) {
    icons::paint(ui.painter(), rect.shrink(4.0), Icon::Close, color);
}
