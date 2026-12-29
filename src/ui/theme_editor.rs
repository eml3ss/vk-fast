//! The theme editor behind «Создать тему»: a name and every colour of a theme,
//! each on a plate that opens the colour picker. While it is open the whole
//! window is drawn in the theme being made (`palette::set_draft`), so every
//! change shows at once everywhere; nothing is written until «Сохранить».

use crate::ui::dialog::Fading;
use eframe::egui::{self, Align, Color32, Layout, RichText, Sense, Stroke};

use crate::{i18n::Language, ui::flow, ui::icons::Icon, ui::palette::Palette, ui::theme};

/// One colour row: the plate, its name and room for the reset button.
const ITEM: egui::Vec2 = egui::vec2(260.0, 30.0);
const PLATE: egui::Vec2 = egui::vec2(42.0, 28.0);
const GAP: f32 = 12.0;
const SAVE: egui::Vec2 = egui::vec2(120.0, 34.0);
const CANCEL: egui::Vec2 = egui::vec2(104.0, 34.0);

pub struct Editor {
    /// The id of the user's own theme being changed; none for a new one.
    pub editing: Option<String>,
    pub name: String,
    pub palette: Palette,
    focus_name: bool,
    /// The name and colours as the editor opened with them.
    opened: (String, Palette),
}

impl Editor {
    /// A new theme that starts as `base`, the look the window has now.
    pub fn new(base: Palette) -> Self {
        let palette = base.as_theme();
        Self {
            editing: None,
            name: String::new(),
            palette,
            focus_name: true,
            opened: (String::new(), palette),
        }
    }

    /// The user's theme `id`, named `name` and drawn in `palette`.
    pub fn edit(id: &str, name: &str, palette: &Palette) -> Self {
        let palette = palette.as_theme();
        Self {
            editing: Some(id.to_owned()),
            name: name.to_owned(),
            palette,
            focus_name: false,
            opened: (name.to_owned(), palette),
        }
    }

    /// The heading of its page.
    pub fn title(&self, language: Language) -> &'static str {
        if self.editing.is_some() {
            language.text("Изменение темы", "Edit theme")
        } else {
            language.text("Новая тема", "New theme")
        }
    }

    pub fn valid(&self) -> bool {
        crate::ui::themes::valid_name(&self.name)
    }

    /// Something was changed since the editor opened: leaving without
    /// saving loses it. A colour picked and then set back is no change.
    pub fn changed(&self) -> bool {
        self.name.trim() != self.opened.0.trim() || self.palette != self.opened.1
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Cancel,
    Save,
}

#[derive(Default)]
pub struct Outcome {
    /// A colour or the light switch changed: the draft is drawn anew.
    pub changed: bool,
    pub action: Option<Action>,
}

/// Every colour a theme names, in the editor's groups.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Field {
    Background,
    Panel,
    Surface,
    Inputs,
    PanelLine,
    Text,
    Strong,
    Muted,
    Link,
    Error,
    Warning,
    Accent,
    Primary,
    OnPrimary,
    Selected,
    Active,
    OnActive,
    Control,
    ControlStroke,
    ControlHovered,
    ControlHoveredStroke,
    ScrollHandle,
    ScrollHovered,
    ScrollActive,
}

/// A field's colour: always set, or one the app picks itself when unset.
pub enum Slot<'a> {
    Set(&'a mut Color32),
    Auto(&'a mut Option<Color32>, Color32),
}

const GROUPS: [(&str, &str, &[Field]); 5] = [
    (
        "Фон",
        "Background",
        &[
            Field::Background,
            Field::Panel,
            Field::Surface,
            Field::Inputs,
            Field::PanelLine,
        ],
    ),
    (
        "Текст",
        "Text",
        &[
            Field::Text,
            Field::Strong,
            Field::Muted,
            Field::Link,
            Field::Error,
            Field::Warning,
        ],
    ),
    (
        "Акцент",
        "Accent",
        &[
            Field::Accent,
            Field::Primary,
            Field::OnPrimary,
            Field::Selected,
            Field::Active,
            Field::OnActive,
        ],
    ),
    (
        "Кнопки",
        "Buttons",
        &[
            Field::Control,
            Field::ControlStroke,
            Field::ControlHovered,
            Field::ControlHoveredStroke,
        ],
    ),
    (
        "Полоса прокрутки",
        "Scroll bar",
        &[
            Field::ScrollHandle,
            Field::ScrollHovered,
            Field::ScrollActive,
        ],
    ),
];

impl Field {
    pub fn title(self, language: Language) -> &'static str {
        let (ru, en) = match self {
            Self::Background => ("Страница", "Page"),
            Self::Panel => ("Панели и плеер", "Panels and player"),
            Self::Surface => ("Карточки и меню", "Cards and menus"),
            Self::Inputs => ("Поля ввода", "Text fields"),
            Self::PanelLine => ("Линия у панелей", "Panel border"),
            Self::Text => ("Основной текст", "Main text"),
            Self::Strong => ("Яркий текст", "Bright text"),
            Self::Muted => ("Второстепенный", "Secondary text"),
            Self::Link => ("Ссылки", "Links"),
            Self::Error => ("Ошибки", "Errors"),
            Self::Warning => ("Предупреждения", "Warnings"),
            Self::Accent => ("Акцент", "Accent"),
            Self::Primary => ("Залитые кнопки", "Filled buttons"),
            Self::OnPrimary => ("Текст на залитых кнопках", "Text on filled buttons"),
            Self::Selected => ("Выделение", "Selection"),
            Self::Active => ("Выбранный пункт", "Chosen item"),
            Self::OnActive => ("Текст пункта", "Its text"),
            Self::Control => ("Кнопки", "Buttons"),
            Self::ControlStroke => ("Обводка", "Outline"),
            Self::ControlHovered => ("При наведении", "When hovered"),
            Self::ControlHoveredStroke => ("Обводка при наведении", "Hovered outline"),
            Self::ScrollHandle => ("Ползунок", "Handle"),
            Self::ScrollHovered => ("При наведении", "When hovered"),
            Self::ScrollActive => ("При перетаскивании", "When dragged"),
        };
        language.text(ru, en)
    }

    pub fn slot(self, palette: &mut Palette) -> Slot<'_> {
        // What the app draws where a theme leaves a colour out.
        let on_primary = palette.readable_on(palette.primary, Color32::WHITE);
        let (selected, text, control_stroke) =
            (palette.selected, palette.text, palette.control_stroke);
        match self {
            Self::Background => Slot::Set(&mut palette.background),
            Self::Panel => Slot::Set(&mut palette.panel),
            Self::Surface => Slot::Set(&mut palette.surface),
            Self::Inputs => Slot::Set(&mut palette.field),
            Self::PanelLine => Slot::Auto(&mut palette.panel_line, control_stroke),
            Self::Text => Slot::Set(&mut palette.text),
            Self::Strong => Slot::Set(&mut palette.strong),
            Self::Muted => Slot::Set(&mut palette.muted),
            Self::Link => Slot::Set(&mut palette.link),
            Self::Error => Slot::Set(&mut palette.error),
            Self::Warning => Slot::Set(&mut palette.warning),
            Self::Accent => Slot::Set(&mut palette.accent),
            Self::Primary => Slot::Set(&mut palette.primary),
            Self::OnPrimary => Slot::Auto(&mut palette.on_primary, on_primary),
            Self::Selected => Slot::Set(&mut palette.selected),
            Self::Active => Slot::Auto(&mut palette.active, selected),
            Self::OnActive => Slot::Auto(&mut palette.on_active, text),
            Self::Control => Slot::Set(&mut palette.control),
            Self::ControlStroke => Slot::Set(&mut palette.control_stroke),
            Self::ControlHovered => Slot::Set(&mut palette.control_hovered),
            Self::ControlHoveredStroke => Slot::Set(&mut palette.control_hovered_stroke),
            Self::ScrollHandle => Slot::Set(&mut palette.scroll_handle),
            Self::ScrollHovered => Slot::Set(&mut palette.scroll_hovered),
            Self::ScrollActive => Slot::Set(&mut palette.scroll_active),
        }
    }
}

/// A plate as the sections of the settings have.
fn card(ui: &mut egui::Ui, contents: impl FnOnce(&mut egui::Ui)) {
    egui::Frame::new()
        .fill(theme::surface())
        .corner_radius(12)
        .inner_margin(20)
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            contents(ui);
        });
}

/// The page under its heading: the name with the buttons, then the colours.
pub fn show(ui: &mut egui::Ui, editor: &mut Editor, language: Language) -> Outcome {
    let t = |ru, en| language.text(ru, en);
    let mut outcome = Outcome::default();
    let width = ui.available_width().min(640.0);
    ui.set_max_width(width);
    // The name and the buttons stay in sight above the colours.
    card(ui, |ui| {
        ui.label(t("Название", "Name"));
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = egui::vec2(10.0, 8.0);
            let buttons = SAVE.x + CANCEL.x + 20.0;
            let room = ui.available_width();
            // Beside the field, or under it where the page is narrow.
            let field = if room >= buttons + 160.0 {
                room - buttons
            } else {
                room
            };
            let field = ui.add_sized(
                egui::vec2(field.min(320.0), 34.0),
                egui::TextEdit::singleline(&mut editor.name)
                    .id_salt("theme-editor-name")
                    .hint_text(t("Моя тема", "My theme"))
                    .char_limit(80)
                    .margin(egui::vec2(10.0, 8.0))
                    .vertical_align(Align::Center),
            );
            if std::mem::take(&mut editor.focus_name) {
                field.request_focus();
            }
            let save = ui
                .add_enabled_ui(editor.valid(), |ui| {
                    ui.add_sized(
                        SAVE,
                        egui::Button::new(theme::on_primary_text(t("Сохранить", "Save")))
                            .fill(theme::primary())
                            .corner_radius(8),
                    )
                })
                .inner;
            let enter = editor.valid()
                && field.lost_focus()
                && ui.input(|input| input.key_pressed(egui::Key::Enter));
            if save.clicked() || enter {
                outcome.action = Some(Action::Save);
            }
            if ui
                .add_sized(
                    CANCEL,
                    egui::Button::new(t("Отмена", "Cancel")).corner_radius(8),
                )
                .clicked()
            {
                outcome.action = Some(Action::Cancel);
            }
        });
        ui.label(
            RichText::new(t(
                "Цвета сразу видны во всём окне. Тема сохранится, когда вы нажмёте «Сохранить».",
                "Colours show at once across the whole window. The theme is kept once you press Save.",
            ))
            .small()
            .color(theme::muted()),
        );
    });
    ui.add_space(10.0);
    let area = egui::ScrollArea::vertical()
        .id_salt("theme-editor-colours")
        .auto_shrink([false, false]);
    theme::scroll_area(ui, area, |ui| {
        ui.set_max_width(ui.available_width().min(640.0));
        card(ui, |ui| {
            for (index, (ru, en, fields)) in GROUPS.into_iter().enumerate() {
                if index > 0 {
                    ui.add_space(10.0);
                }
                ui.label(RichText::new(t(ru, en)).family(theme::semibold()));
                if color_grid(ui, &mut editor.palette, fields, language) {
                    outcome.changed = true;
                }
            }
        });
    });
    if outcome.changed {
        // A page brighter than its text is a light theme: shades with no
        // colour of their own and shadows follow.
        editor.palette.light = editor.palette.looks_light();
    }
    outcome
}

/// «Удалить тему?» for the user's theme `title`: `Some(true)` deletes it,
/// `Some(false)` keeps it.
pub fn confirm_delete(ctx: &egui::Context, title: &str, language: Language) -> Option<bool> {
    confirm(
        ctx,
        Question {
            id: "delete-theme-dialog",
            heading: language.text("Удалить тему?", "Delete theme?"),
            subject: Some(title),
            text: language.text(
                "Файл темы удалится из папки тем, вернуть его будет нельзя.",
                "Its file is removed from the themes folder for good.",
            ),
            confirm: language.text("Удалить", "Delete"),
            keep: language.text("Отмена", "Cancel"),
        },
    )
}

/// «Выйти без сохранения?» when leaving an edited theme: `Some(true)`
/// leaves it, `Some(false)` stays in the editor.
pub fn confirm_leave(ctx: &egui::Context, editor: &Editor, language: Language) -> Option<bool> {
    let name = editor.name.trim();
    confirm(
        ctx,
        Question {
            id: "leave-theme-editor-dialog",
            heading: language.text("Выйти без сохранения?", "Leave without saving?"),
            subject: (!name.is_empty()).then_some(name),
            text: language.text(
                "Изменения темы не сохранятся.",
                "Your changes to the theme will be lost.",
            ),
            confirm: language.text("Выйти", "Leave"),
            keep: language.text("Остаться", "Stay"),
        },
    )
}

struct Question<'a> {
    id: &'static str,
    heading: &'a str,
    subject: Option<&'a str>,
    text: &'a str,
    confirm: &'a str,
    keep: &'a str,
}

/// A question in a dialog: `Some(true)` for its confirm button, `Some(false)`
/// for its keep button, Escape or a click beside it.
fn confirm(ctx: &egui::Context, question: Question<'_>) -> Option<bool> {
    let width = (ctx.content_rect().width() - 80.0).clamp(216.0, 400.0);
    let mut answer = None;
    let modal = egui::Modal::new(egui::Id::new(question.id))
        .frame(
            egui::Frame::popup(&ctx.global_style())
                .fill(theme::surface())
                .inner_margin(20)
                .corner_radius(14)
                .stroke(Stroke::new(1.0, theme::tone(Color32::from_rgb(44, 51, 62)))),
        )
        .backdrop_color(Color32::from_black_alpha(150))
        .show_fading(ctx, |ui| {
            ui.set_width(width);
            ui.spacing_mut().item_spacing.y = 12.0;
            ui.style_mut().interaction.selectable_labels = false;
            ui.label(
                RichText::new(question.heading)
                    .size(22.0)
                    .family(theme::semibold()),
            );
            if let Some(subject) = question.subject {
                ui.add(
                    egui::Label::new(RichText::new(subject).family(theme::semibold()))
                        .wrap()
                        .selectable(false),
                );
            }
            ui.add(
                egui::Label::new(RichText::new(question.text).color(theme::muted()))
                    .wrap()
                    .selectable(false),
            );
            ui.add_space(4.0);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui
                    .add_sized(
                        egui::vec2(104.0, 34.0),
                        egui::Button::new(theme::on_primary_text(question.confirm))
                            .fill(theme::primary())
                            .corner_radius(8),
                    )
                    .clicked()
                {
                    answer = Some(true);
                }
                if ui
                    .add_sized(
                        egui::vec2(104.0, 34.0),
                        egui::Button::new(question.keep).corner_radius(8),
                    )
                    .clicked()
                {
                    answer = Some(false);
                }
            });
        });
    if answer.is_none() && modal.should_close() {
        answer = Some(false);
    }
    answer
}

/// `fields` as rows of plates, as many to a row as fit in the width.
fn color_grid(
    ui: &mut egui::Ui,
    palette: &mut Palette,
    fields: &[Field],
    language: Language,
) -> bool {
    let mut changed = false;
    let per_row = (((ui.available_width() + GAP) / (ITEM.x + GAP)).floor() as usize).max(1);
    let columns = flow::wrap(ui, "theme-colours", per_row);
    let gap = egui::vec2(GAP, 6.0);
    flow::grid(
        ui,
        columns,
        fields.len(),
        |_, _| ITEM,
        gap,
        |ui, index| {
            ui.allocate_ui_with_layout(ITEM, Layout::left_to_right(Align::Center), |ui| {
                ui.set_min_size(ITEM);
                ui.push_id(("theme-colour", fields[index] as u8), |ui| {
                    changed |= color_row(ui, palette, fields[index], language);
                });
            });
        },
    );
    changed
}

fn color_row(ui: &mut egui::Ui, palette: &mut Palette, field: Field, language: Language) -> bool {
    let mut changed = false;
    let title = field.title(language);
    ui.spacing_mut().item_spacing.x = 8.0;
    let (rect, response) = ui.allocate_exact_size(PLATE, Sense::click());
    let response = response.on_hover_cursor(egui::CursorIcon::PointingHand);
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::ColorButton, true, title));
    let popup = ui.id().with("picker");
    let open = egui::Popup::is_id_open(ui.ctx(), popup);
    let (shown, set) = match field.slot(palette) {
        Slot::Set(color) => (*color, true),
        Slot::Auto(color, auto) => (color.unwrap_or(auto), color.is_some()),
    };
    if ui.is_rect_visible(rect) {
        let hovered = response.hovered() || open;
        let plate = rect.shrink(if hovered { 1.0 } else { 2.0 });
        let radius = plate.height() * 0.5;
        // The outline keeps a plate as dark as the page in sight.
        let outline = if hovered {
            theme::muted()
        } else {
            theme::tone(Color32::from_rgb(69, 87, 112))
        };
        if set {
            crate::ui::appearance_ui::outlined(ui.painter(), plate, radius, shown, outline);
        } else {
            // An unset colour is the app's to pick: an empty plate saying so.
            let text = ui.painter().layout_no_wrap(
                language.text("авто", "auto").to_owned(),
                egui::FontId::proportional(11.0),
                theme::muted(),
            );
            ui.painter().galley(
                plate.center() - text.size() * 0.5,
                text,
                Color32::PLACEHOLDER,
            );
            ui.painter().rect_stroke(
                plate,
                radius,
                Stroke::new(1.0, outline),
                egui::StrokeKind::Inside,
            );
        }
    }
    egui::Popup::menu(&response)
        .id(popup)
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .show(|ui| {
            let mut picked = shown;
            if crate::ui::appearance_ui::color_picker(ui, &mut picked) {
                match field.slot(palette) {
                    Slot::Set(color) => *color = picked,
                    Slot::Auto(color, _) => *color = Some(picked),
                }
                changed = true;
            }
        });
    let auto = matches!(field.slot(palette), Slot::Auto(..));
    let label = ui.add(
        egui::Label::new(RichText::new(title).color(if set {
            ui.visuals().text_color()
        } else {
            theme::muted()
        }))
        .truncate()
        .selectable(false),
    );
    if auto && !set {
        label.on_hover_text(language.text(
            "Подбирается сам. Выберите цвет, чтобы задать свой.",
            "Picked by the app. Choose a colour to set your own.",
        ));
    } else if auto {
        let reset = language.text("Подбирать самому", "Let the app pick");
        let (rect, response) = ui.allocate_exact_size(egui::vec2(20.0, 20.0), Sense::click());
        let response = response
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .on_hover_text(reset);
        response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, reset));
        let color = if response.hovered() {
            theme::strong()
        } else {
            theme::muted()
        };
        crate::ui::icons::paint(ui.painter(), rect.shrink(4.0), Icon::Close, color);
        if response.clicked() {
            if let Slot::Auto(color, _) = field.slot(palette) {
                *color = None;
            }
            changed = true;
        }
    }
    changed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_real_change_counts_as_one() {
        let dark = *crate::ui::themes::original_dark();
        let mut editor = Editor::edit("dusk", "Dusk", &dark);
        assert!(!editor.changed());
        editor.name = " Dusk ".into();
        assert!(!editor.changed(), "spaces around the name are not kept");
        editor.name = "Dawn".into();
        assert!(editor.changed());
        editor.name = "Dusk".into();
        let page = editor.palette.background;
        editor.palette.background = Color32::from_rgb(1, 2, 3);
        assert!(editor.changed());
        editor.palette.background = page;
        assert!(!editor.changed(), "a colour set back is no change");
        let mut new = Editor::new(dark);
        assert!(!new.changed());
        new.name = "Dawn".into();
        assert!(new.changed());
    }

    #[test]
    fn deleting_a_theme_waits_for_an_answer_and_escape_keeps_it() {
        let ctx = egui::Context::default();
        theme::install(&ctx);
        let mut tick = 0;
        let mut frame = |events: Vec<egui::Event>| {
            tick += 1;
            let mut answer = None;
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(800.0, 600.0),
                    )),
                    time: Some(f64::from(tick) * 0.1),
                    events,
                    ..Default::default()
                },
                |ui| answer = confirm_delete(ui.ctx(), "Dusk", Language::English),
            );
            output.textures_delta.clear();
            (answer, output)
        };
        let text = |output: &egui::FullOutput, label: &str| {
            output
                .shapes
                .iter()
                .find_map(|shape| match &shape.shape {
                    egui::Shape::Text(text) if text.galley.text() == label => {
                        Some(text.visual_bounding_rect())
                    }
                    _ => None,
                })
                .unwrap_or_else(|| panic!("{label} is shown"))
        };
        let click = |at: egui::Pos2, pressed| {
            vec![
                egui::Event::PointerMoved(at),
                egui::Event::PointerButton {
                    pos: at,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                },
            ]
        };
        frame(Vec::new());
        let (answer, output) = frame(Vec::new());
        assert_eq!(answer, None);
        text(&output, "Delete theme?");
        text(&output, "Dusk");
        let delete = text(&output, "Delete").center();
        let cancel = text(&output, "Cancel").center();
        frame(click(delete, true));
        assert_eq!(frame(click(delete, false)).0, Some(true));
        frame(click(cancel, true));
        assert_eq!(frame(click(cancel, false)).0, Some(false));
        let escape = egui::Event::Key {
            key: egui::Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        };
        assert_eq!(frame(vec![escape]).0, Some(false));
    }

    #[test]
    fn every_field_is_in_exactly_one_group_and_auto_fields_start_from_the_apps_choice() {
        let fields: Vec<Field> = GROUPS
            .iter()
            .flat_map(|(_, _, fields)| fields.iter().copied())
            .collect();
        assert_eq!(fields.len(), 24);
        for (index, field) in fields.iter().enumerate() {
            assert!(!fields[index + 1..].contains(field), "{field:?} twice");
        }
        let mut palette = *crate::ui::themes::original_dark();
        let (selected, text) = (palette.selected, palette.text);
        assert!(matches!(
            Field::Active.slot(&mut palette),
            Slot::Auto(None, color) if color == selected
        ));
        assert!(matches!(
            Field::OnActive.slot(&mut palette),
            Slot::Auto(None, color) if color == text
        ));
        assert!(matches!(
            Field::OnPrimary.slot(&mut palette),
            Slot::Auto(None, Color32::WHITE)
        ));
    }
}
