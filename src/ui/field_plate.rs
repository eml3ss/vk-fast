//! The plate a search field stands on: all of it, with its edges and the
//! magnifier, is the field, as far as the pointer is concerned.
use eframe::egui::{
    self, Color32, Pos2, Response, Sense,
    text::{CCursor, CCursorRange},
    text_edit::TextEditState,
};

pub struct Plate {
    /// Where it was pressed this frame, past the text's own place.
    pressed: Option<Pos2>,
}

/// Draws the plate and `contents` on it, which hand their text field to
/// [`Plate::hand_over`].
pub fn show<R>(
    ui: &mut egui::Ui,
    fill: Color32,
    contents: impl FnOnce(&mut egui::Ui, &Plate) -> R,
) -> egui::InnerResponse<R> {
    // It takes drags as well: over the header they would move the window.
    // The Tab key goes past it, to the text.
    let sense = Sense::CLICK | Sense::DRAG;
    ui.scope_builder(egui::UiBuilder::new().sense(sense), |ui| {
        let own = ui.response();
        if own.hovered() {
            // Whatever is on it may set its own.
            ui.set_cursor_icon(egui::CursorIcon::Text);
        }
        // A quick click may go down and up within one frame.
        let pressed = own.clicked()
            || own.is_pointer_button_down_on() && ui.input(|input| input.pointer.primary_pressed());
        let plate = Plate {
            pressed: pressed.then(|| own.interact_pointer_pos()).flatten(),
        };
        egui::Frame::new()
            .fill(fill)
            .corner_radius(8)
            .inner_margin(egui::Margin::symmetric(PADDING_X, 7))
            .show(ui, |ui| contents(ui, &plate))
            .inner
    })
}

pub const PADDING_X: i8 = 12;

impl Plate {
    /// Goes on to type in `edit`, whose text is `text`, if the plate was
    /// pressed: before the text left of it, after it right of it. Returns
    /// whether it was.
    pub fn hand_over(&self, edit: &Response, text: &str) -> bool {
        let Some(at) = self.pressed else {
            return false;
        };
        let index = if at.x < edit.rect.left() {
            0
        } else {
            text.chars().count()
        };
        let mut state = TextEditState::load(&edit.ctx, edit.id).unwrap_or_default();
        let cursor = CCursorRange::one(CCursor::new(index));
        state.cursor.set_char_range(Some(cursor));
        state.store(&edit.ctx, edit.id);
        // The press took the focus away if the field had it.
        edit.request_focus();
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_press_anywhere_on_the_plate_types_in_the_field() {
        let ctx = egui::Context::default();
        let mut text = "abc".to_owned();
        let mut time = 0.0;
        let mut run = |events: Vec<egui::Event>| {
            time += 0.1;
            let mut seen = None;
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        Pos2::ZERO,
                        egui::vec2(400.0, 200.0),
                    )),
                    time: Some(time),
                    events,
                    ..Default::default()
                },
                |ui| {
                    // What the window is dragged by, under it.
                    let all = ui.max_rect();
                    let behind = ui.interact(all, ui.id().with("bar"), Sense::click_and_drag());
                    let shown = show(ui, Color32::BLACK, |ui, plate| {
                        ui.horizontal(|ui| {
                            ui.add_space(26.0);
                            let edit = ui.add(
                                egui::TextEdit::singleline(&mut text)
                                    .frame(egui::Frame::NONE)
                                    .desired_width(200.0),
                            );
                            plate.hand_over(&edit, &text);
                            edit
                        })
                        .inner
                    });
                    let edit = shown.inner;
                    let cursor = TextEditState::load(ui.ctx(), edit.id)
                        .and_then(|state| state.cursor.char_range())
                        .map(|range| range.primary.index);
                    seen = Some((
                        shown.response.rect,
                        edit.has_focus(),
                        cursor,
                        behind.is_pointer_button_down_on() || behind.dragged(),
                    ));
                },
            );
            output.textures_delta.clear();
            seen.unwrap()
        };
        let button = |pos, pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        run(Vec::new());
        let (plate, focused, ..) = run(Vec::new());
        assert!(!focused);
        for (at, cursor) in [
            (plate.left_center() + egui::vec2(3.0, 0.0), 0),
            (plate.center_top() + egui::vec2(60.0, 2.0), 3),
            (plate.center_bottom() + egui::vec2(60.0, -2.0), 3),
            (plate.right_center() - egui::vec2(3.0, 0.0), 3),
        ] {
            run(vec![egui::Event::PointerMoved(at)]);
            let (_, focused, index, behind) = run(vec![button(at, true)]);
            assert!(focused && !behind, "{at:?}");
            assert_eq!(index.map(|index| index.0), Some(cursor), "{at:?}");
            // Pulled along, it still does not move the window.
            let away = at + egui::vec2(0.0, 40.0);
            let (_, _, _, behind) = run(vec![egui::Event::PointerMoved(away)]);
            assert!(!behind);
            let (_, focused, ..) = run(vec![button(away, false)]);
            assert!(focused, "{at:?}");
        }
    }
}
