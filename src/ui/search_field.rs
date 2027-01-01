//! A magnifier that widens into a search field over the row it stands in, and
//! back when the search is closed: over the tracks of an open album or
//! playlist, and in the library's header. It takes no room of its own there,
//! so nothing under it moves; beside the title of My music the other buttons
//! give way to it.
use crate::i18n::Language;
use crate::ui::flow::Motion;
use crate::ui::icons::{self, Icon};
use crate::ui::theme;
use eframe::egui::{self, Align, Color32, Layout, Rect, Sense};

const HEIGHT: f32 = 32.0;
/// The widest it gets over a list of tracks.
const WIDTH: f32 = 280.0;
/// The least room between the heading's text and the field.
const GAP: f32 = 16.0;
const CLEAR: f32 = 24.0;
/// The narrowest it gets beside the title of My music: a long title is cut
/// short instead.
const LEAST: f32 = 150.0;

#[derive(Default)]
pub struct SearchField {
    /// The list it stands over.
    list: String,
    open: bool,
    /// From the button (0) to the field (1).
    width: Motion<bool>,
    /// The frame Ctrl+F was pressed in.
    asked: Option<u64>,
    /// The field is to be typed in from this frame on.
    focus: bool,
    /// It was typed in last frame.
    focused: bool,
}

/// Where it stands and how it looks.
pub struct Place {
    pub label: &'static str,
    /// The magnifier alone.
    pub button: Rect,
    pub icon: f32,
    pub radius: f32,
    /// Its icon, left alone.
    pub rest: Color32,
    /// Behind the hovered button, and its icon.
    pub hovered: (Color32, Color32),
    /// Around the hovered button.
    pub outline: egui::Stroke,
    /// What it widens into, and how far from its ends the middle of the
    /// magnifier, the text and the middle of the cross are.
    pub field: Rect,
    pub insets: (f32, f32, f32),
    pub fill: Color32,
}

impl Place {
    /// At the end of the `heading` over a list of tracks as wide as `page`,
    /// the button over the middle of the `clock` of the columns below.
    pub fn over_tracks(language: Language, page: Rect, heading: Rect, clock: f32) -> Self {
        let middle = heading.center().y;
        let button = Rect::from_center_size(egui::pos2(clock, middle), egui::Vec2::splat(HEIGHT));
        let left = (page.right() - WIDTH)
            .max(heading.right() + GAP)
            .min(button.left());
        Self {
            label: language.text("Поиск по трекам", "Search tracks"),
            button,
            icon: 18.0,
            radius: 8.0,
            rest: theme::muted(),
            hovered: (theme::surface(), theme::strong()),
            outline: egui::Stroke::NONE,
            field: Rect::from_x_y_ranges(left..=page.right(), button.y_range()),
            insets: (20.0, 36.0, 18.0),
            fill: theme::surface(),
        }
    }

    /// At the end of My music's title, a button like the others there
    /// (`icons::title_button`).
    /// It opens to the left, no further than `left`, and they give way.
    pub fn beside_title(ui: &egui::Ui, language: Language, button: Rect, left: f32) -> Self {
        let widgets = &ui.visuals().widgets;
        let right = button.right();
        let left = (right - WIDTH)
            .max(left.min(right - LEAST))
            .min(button.left());
        Self {
            label: language.text("Поиск по трекам", "Search tracks"),
            button,
            icon: 20.0,
            radius: 8.0,
            rest: widgets.inactive.fg_stroke.color,
            hovered: (widgets.hovered.bg_fill, widgets.hovered.fg_stroke.color),
            outline: widgets.hovered.bg_stroke,
            field: Rect::from_x_y_ranges(
                left..=right,
                egui::Rangef::point(button.center().y).expand(HEIGHT * 0.5),
            ),
            insets: (20.0, 36.0, 18.0),
            fill: theme::surface(),
        }
    }

    /// Over the whole `row` of the library's header, from a `button` like the
    /// others there.
    pub fn over_header(language: Language, row: Rect, button: Rect) -> Self {
        Self {
            label: language.text("Поиск в библиотеке", "Search in library"),
            button,
            icon: 16.0,
            radius: 6.0,
            rest: theme::muted(),
            hovered: (theme::selected(), theme::muted()),
            outline: egui::Stroke::NONE,
            field: Rect::from_x_y_ranges(
                row.x_range(),
                egui::Rangef::point(button.center().y).expand(HEIGHT * 0.5),
            ),
            // The Russian hint just fits into the narrowest sidebar.
            insets: (16.0, 30.0, 16.0),
            fill: theme::tone(Color32::from_rgb(37, 42, 50)),
        }
    }
}

impl SearchField {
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

    /// Whether it was typed in when the last frame ended: egui takes the focus
    /// away before anything else sees Escape.
    pub fn was_focused(&self) -> bool {
        self.open && self.focused
    }

    /// Moves it for this frame, over the list called `list`. `escape`: Escape
    /// was pressed, and nothing else wants it. Returns what it covers now, for
    /// what is drawn under it.
    pub fn step(
        &mut self,
        ctx: &egui::Context,
        list: &str,
        place: &Place,
        query: &mut String,
        escape: bool,
    ) -> Rect {
        if self.list != list {
            self.list = list.to_owned();
            self.width = Motion::default();
        }
        if !self.width.on_screen(ctx) {
            // The page was just opened, perhaps going back to a search in it.
            self.open = !query.trim().is_empty();
        }
        if self.take_asked(ctx) {
            self.open = true;
            self.focus = true;
        }
        if self.open && escape {
            self.close(ctx, query);
        }
        let end = if self.open { 1.0 } else { 0.0 };
        self.width.advance(ctx, self.open, end);
        self.covers(place)
    }

    fn covers(&self, place: &Place) -> Rect {
        place.button.lerp_towards(&place.field, self.width.at)
    }

    /// Draws it, after [`step`](Self::step) and what it covers, and changes
    /// `query`.
    pub fn show(
        &mut self,
        ui: &mut egui::Ui,
        language: Language,
        place: &Place,
        query: &mut String,
    ) {
        let ctx = ui.ctx().clone();
        let at = self.width.at;
        let rect = self.covers(place);
        let middle = rect.center().y;
        let (magnifier, letters, cross) = place.insets;
        let mut focus = std::mem::take(&mut self.focus);
        self.focused = false;
        let response = ui.interact(rect, ui.id().with("search-field"), Sense::click());
        if self.open {
            // The field's own background: its text is to be typed there too.
            focus |= response.clicked();
        } else {
            response.widget_info(|| {
                egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), place.label)
            });
            if response.clicked() {
                self.open = true;
                focus = true;
                ctx.request_repaint();
            }
        }
        let hovered = ui.is_enabled() && (response.hovered() || response.has_focus());
        let fill = if hovered {
            place.hovered.0.lerp_to_gamma(place.fill, at)
        } else {
            place.fill.gamma_multiply(at)
        };
        if fill != Color32::TRANSPARENT {
            let radius = egui::lerp(place.radius..=8.0, at);
            let mut outline = place.outline;
            outline.color = outline
                .color
                .gamma_multiply(if hovered { 1.0 - at } else { 0.0 });
            let inside = egui::StrokeKind::Inside;
            ui.painter().rect(rect, radius, fill, outline, inside);
        }
        let icon = egui::pos2(
            rect.left() + egui::lerp(place.button.width() * 0.5..=magnifier, at),
            middle,
        );
        icons::paint(
            ui.painter(),
            Rect::from_center_size(icon, egui::Vec2::splat(egui::lerp(place.icon..=16.0, at))),
            Icon::Search,
            if hovered && !self.open {
                place.hovered.1
            } else {
                place.rest.lerp_to_gamma(theme::muted(), at)
            },
        );
        let response = if self.open {
            response.on_hover_cursor(egui::CursorIcon::Text)
        } else {
            response
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .on_hover_text(place.label)
        };

        // One child in either state: what is drawn below keeps its identity.
        let clear = Rect::from_center_size(
            egui::pos2(rect.right() - cross, middle),
            egui::Vec2::splat(CLEAR),
        );
        let start = icon.x + letters - magnifier;
        let text = Rect::from_x_y_ranges(start..=(clear.left() - 4.0).max(start), rect.y_range());
        let mut inside = ui.new_child(
            egui::UiBuilder::new()
                .id_salt("search-field-inside")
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
            paint_hint(&inside, text, place.label, hint);
            paint_clear(ui, clear, theme::muted().gamma_multiply(at));
            return;
        }
        inside.spacing_mut().interact_size.y = 22.0;
        let input = inside.add(
            egui::TextEdit::singleline(query)
                .id(self.input_id())
                .char_limit(256)
                .frame(egui::Frame::NONE)
                .desired_width(text.width())
                .hint_text(place.label),
        );
        if focus {
            input.request_focus();
            // Ctrl+F far down the list brings the field into view.
            if !ui.clip_rect().contains_rect(rect) {
                ui.scroll_to_rect(rect.expand2(egui::vec2(0.0, GAP)), None);
            }
        }
        self.focused = focus || input.has_focus();
        let cross = ui
            .interact(clear, ui.id().with("search-field-clear"), Sense::click())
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
            self.close(&ctx, query);
        }
    }

    fn input_id(&self) -> egui::Id {
        egui::Id::new(("search-field-input", &self.list))
    }

    fn close(&mut self, ctx: &egui::Context, query: &mut String) {
        self.open = false;
        query.clear();
        let input = self.input_id();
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
