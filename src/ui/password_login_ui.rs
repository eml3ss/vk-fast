//! Compact modal dialog for VK login + password sign-in (with 2FA support).
//! Matches `qr_login_ui`'s visual style and keeps authentication off the UI thread.
use crate::ui::dialog::{self, Fading};
use eframe::egui::{self, Align, Align2, Color32, FontId, Rect, RichText, Sense, Stroke, Vec2};

use crate::ui::spinner::Spinner;
use crate::{
    i18n::Language,
    ui::icons::{self, Icon},
    ui::theme,
    vk::password_auth::{Stage, ValidationMethod, normalize_code},
};

const TEXT: Color32 = Color32::from_rgb(230, 235, 244);
const BORDER: Color32 = Color32::from_rgb(44, 53, 67);
const SOFT_BLUE: Color32 = Color32::from_rgb(149, 185, 236);
/// The title row, a field's or button's height, a label's, and the gap
/// between stacked buttons.
const HEADER: f32 = 32.0;
const FIELD: f32 = 44.0;
const LABEL: f32 = 18.0;
const GAP: f32 = 10.0;
/// A quiet text link's row.
const LINK: f32 = 28.0;

pub struct View<'a> {
    pub language: Language,
    pub login: &'a mut String,
    pub password: &'a mut String,
    pub show_password: &'a mut bool,
    pub code: &'a mut String,
    pub stage: Option<Stage>,
    pub pending: bool,
    pub code_method: Option<ValidationMethod>,
    pub code_mask: Option<&'a str>,
    pub can_request_sms: bool,
    pub sms_notice: Option<&'a str>,
    pub error: Option<&'a str>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Action {
    Cancel,
    SubmitCredentials,
    SubmitCode,
    RequestSms,
    UseQr,
}

fn label(ui: &mut egui::Ui, rect: Rect, text: &str, size: f32, color: Color32, centered: bool) {
    if !centered {
        let galley =
            ui.painter()
                .layout(text.into(), FontId::proportional(size), color, rect.width());
        let position = egui::pos2(
            rect.left(),
            rect.top() + (rect.height() - galley.size().y).max(0.0) * 0.5,
        );
        ui.painter()
            .with_clip_rect(rect.intersect(ui.clip_rect()))
            .galley(position, galley, color);
        return;
    }
    ui.put(
        rect,
        egui::Label::new(RichText::new(text).size(size).color(color))
            .halign(Align::Center)
            .wrap()
            .selectable(false),
    );
}

fn button(
    ui: &mut egui::Ui,
    rect: Rect,
    text: &str,
    primary: bool,
    enabled: bool,
) -> egui::Response {
    let text = RichText::new(text).size(14.0).family(theme::semibold());
    let button = if primary && enabled {
        egui::Button::new(theme::on_primary_text(text)).fill(theme::primary())
    } else if primary {
        // Not ready yet: a plain grey button with muted text, rather than
        // the accent made see-through (it read as a dirty pink).
        egui::Button::new(text.color(theme::muted()))
            .fill(theme::tone(Color32::from_rgb(31, 38, 48)))
            .sense(Sense::hover())
    } else {
        egui::Button::new(text)
            .fill(theme::tone(Color32::from_rgb(31, 38, 48)))
            .stroke(Stroke::new(1.0, theme::tone(BORDER)))
    };
    let response = ui.put(rect, button.corner_radius(10));
    if enabled {
        response.on_hover_cursor(egui::CursorIcon::PointingHand)
    } else {
        response
    }
}

fn field_frame(has_error: bool, right: i8) -> egui::Frame {
    egui::Frame::new()
        .fill(theme::background())
        .inner_margin(egui::Margin {
            left: 14,
            right,
            top: 8,
            bottom: 8,
        })
        .corner_radius(10)
        .stroke(Stroke::new(
            1.0,
            if has_error {
                Color32::from_rgb(170, 91, 92)
            } else {
                theme::tone(BORDER)
            },
        ))
}

fn clear_undoer(ctx: &egui::Context, id: egui::Id) {
    if let Some(mut state) = egui::TextEdit::load_state(ctx, id) {
        state.clear_undoer();
        egui::TextEdit::store_state(ctx, id, state);
    }
}

fn code_prompt(language: Language, method: ValidationMethod, mask: Option<&str>) -> String {
    let base = match method {
        ValidationMethod::App => language.text(
            "Введите код из приложения-аутентификатора.",
            "Enter the code from your authenticator app.",
        ),
        ValidationMethod::Sms => {
            language.text("Введите код из SMS от VK.", "Enter the SMS code from VK.")
        }
        ValidationMethod::Call => language.text(
            "Введите код из звонка от VK.",
            "Enter the code from VK's call.",
        ),
        ValidationMethod::Push => language.text(
            "Введите код из уведомления в приложении VK.",
            "Enter the code from the VK notification.",
        ),
        ValidationMethod::Email => language.text(
            "Введите код из письма от VK.",
            "Enter the code from VK's email.",
        ),
    };
    match mask {
        Some(mask)
            if !mask.is_empty()
                && matches!(method, ValidationMethod::Sms | ValidationMethod::Call) =>
        {
            format!("{base} ({mask})")
        }
        _ => base.into(),
    }
}

/// Rows stacked down the dialog, each as wide as it.
struct Column {
    left: f32,
    width: f32,
    y: f32,
}

impl Column {
    /// The next row, `height` tall, with `gap` below it.
    fn next(&mut self, height: f32, gap: f32) -> Rect {
        let rect = Rect::from_min_size(
            egui::pos2(self.left, self.y),
            egui::vec2(self.width, height),
        );
        self.y += height + gap;
        rect
    }
}

pub fn show(ctx: &egui::Context, view: View<'_>) -> Option<Action> {
    let t = |ru, en| view.language.text(ru, en);
    let mut action = None;
    let width = (ctx.content_rect().width() - 80.0).clamp(340.0, 400.0);
    let modal = egui::Modal::new(egui::Id::new("vk-fast-password-login"))
        .frame(
            egui::Frame::popup(&ctx.global_style())
                .fill(theme::surface())
                .stroke(Stroke::new(1.0, theme::tone(BORDER)))
                .corner_radius(20)
                .inner_margin(24),
        )
        .backdrop_color(Color32::from_black_alpha(180))
        .show_fading(ctx, |ui| {
            ui.spacing_mut().item_spacing = egui::vec2(8.0, 8.0);
            ui.spacing_mut().interact_size.y = 28.0;
            ui.style_mut().interaction.selectable_labels = false;

            let awaiting_code = view.pending && view.stage == Some(Stage::AwaitingCode);
            let working = view.pending && !awaiting_code;
            // Every field, button and line spans the dialog's width; the
            // dialog is as tall as its step needs, with no gaps to fill.
            let wrapped = |text: &str, size: f32, color: Color32| {
                ui.painter()
                    .layout(text.to_owned(), FontId::proportional(size), color, width)
            };
            let error = view.error.map(|error| wrapped(error, 12.5, theme::error()));
            let prompt = awaiting_code.then(|| {
                wrapped(
                    &code_prompt(
                        view.language,
                        view.code_method.unwrap_or(ValidationMethod::App),
                        view.code_mask,
                    ),
                    13.0,
                    theme::muted(),
                )
            });
            let notice = (awaiting_code && error.is_none())
                .then_some(view.sms_notice)
                .flatten()
                .map(|notice| wrapped(notice, 12.5, theme::accent_light(SOFT_BLUE)));
            let below_field = error
                .as_ref()
                .or(notice.as_ref())
                .map_or(0.0, |galley| 10.0 + galley.size().y);
            let body_height = if working {
                96.0
            } else if awaiting_code {
                prompt.as_ref().map_or(0.0, |galley| galley.size().y)
                    + 18.0
                    + FIELD
                    + below_field
                    + 24.0
                    + FIELD
                    + if view.can_request_sms {
                        GAP + FIELD
                    } else {
                        0.0
                    }
            } else {
                2.0 * (LABEL + 6.0 + FIELD) + 16.0 + below_field + 24.0 + FIELD + 16.0 + LINK
            };
            let (canvas, _) = ui.allocate_exact_size(
                egui::vec2(width, HEADER + 24.0 + body_height),
                Sense::hover(),
            );

            let header = Rect::from_min_size(canvas.min, egui::vec2(width, HEADER));
            ui.painter().text(
                header.center(),
                Align2::CENTER_CENTER,
                if awaiting_code {
                    t("Подтверждение входа", "Two-factor verification")
                } else {
                    t("Вход", "Sign in")
                },
                FontId::new(22.0, theme::semibold()),
                theme::tone(TEXT),
            );
            let close = Rect::from_center_size(
                header.right_center() - egui::vec2(14.0, 0.0),
                Vec2::splat(28.0),
            );
            if icons::close_button(ui, close, t("Закрыть", "Close")) {
                action = Some(Action::Cancel);
            }

            let mut column = Column {
                left: canvas.left(),
                width,
                y: header.bottom() + 24.0,
            };
            let text_at = |ui: &mut egui::Ui, rect: Rect, galley: std::sync::Arc<egui::Galley>| {
                ui.painter().galley(rect.min, galley, Color32::PLACEHOLDER);
            };

            let code_focus_id = ui.make_persistent_id("password-2fa-step-visible");
            let was_code = ctx
                .data(|data| data.get_temp::<bool>(code_focus_id))
                .unwrap_or(false);
            ctx.data_mut(|data| data.insert_temp(code_focus_id, awaiting_code));

            let cred_focus_id = ui.make_persistent_id("password-cred-step-visible");
            let was_cred = ctx
                .data(|data| data.get_temp::<bool>(cred_focus_id))
                .unwrap_or(false);
            let cred_visible = !awaiting_code && !working;
            ctx.data_mut(|data| data.insert_temp(cred_focus_id, cred_visible));

            if working {
                let spinner = column.next(28.0, 16.0);
                ui.put(
                    Rect::from_center_size(spinner.center(), Vec2::splat(28.0)),
                    Spinner::new()
                        .size(22.0)
                        .color(theme::accent_light(SOFT_BLUE)),
                );
                let finishing = view.stage == Some(Stage::Finishing);
                label(
                    ui,
                    column.next(26.0, 6.0),
                    if finishing {
                        t("Вход подтверждён", "Sign-in approved")
                    } else {
                        t("Выполняем вход…", "Signing in…")
                    },
                    18.0,
                    theme::tone(TEXT),
                    true,
                );
                label(
                    ui,
                    column.next(20.0, 0.0),
                    if finishing {
                        t("Подключаем вашу музыку…", "Connecting your music…")
                    } else {
                        t("Проверяем данные в VK…", "Checking credentials with VK…")
                    },
                    13.0,
                    theme::muted(),
                    true,
                );
            } else if awaiting_code {
                if let Some(prompt) = prompt {
                    let rect = column.next(prompt.size().y, 18.0);
                    text_at(ui, rect, prompt);
                }
                let message = error.or(notice);
                let code_field = ui.put(
                    column.next(FIELD, if message.is_some() { 10.0 } else { 24.0 }),
                    egui::TextEdit::singleline(view.code)
                        .id_salt("password-2fa-code")
                        .font(FontId::monospace(22.0))
                        .horizontal_align(Align::Center)
                        .vertical_align(Align::Center)
                        .hint_text("000000")
                        .char_limit(16)
                        .frame(field_frame(view.error.is_some(), 14)),
                );
                if code_field.changed() {
                    view.code.retain(|ch| ch.is_ascii_digit());
                    view.code.truncate(8);
                }
                if !was_code {
                    code_field.request_focus();
                }
                clear_undoer(ctx, code_field.id);
                dialog::keep_private(ui, code_field.rect);
                if let Some(galley) = message {
                    let rect = column.next(galley.size().y, 24.0);
                    text_at(ui, rect, galley);
                }

                let valid_code = normalize_code(view.code).is_some();
                let confirm = button(
                    ui,
                    column.next(FIELD, GAP),
                    t("Подтвердить", "Confirm"),
                    true,
                    valid_code,
                );
                if confirm.clicked()
                    || (valid_code
                        && (code_field.has_focus() || code_field.lost_focus())
                        && ui.input(|input| input.key_pressed(egui::Key::Enter)))
                {
                    action = Some(Action::SubmitCode);
                }
                if view.can_request_sms
                    && button(
                        ui,
                        column.next(FIELD, 0.0),
                        t("Отправить SMS", "Send SMS code"),
                        false,
                        true,
                    )
                    .clicked()
                {
                    action = Some(Action::RequestSms);
                }
            } else {
                label(
                    ui,
                    column.next(LABEL, 6.0),
                    t("Телефон или почта", "Phone or email"),
                    13.0,
                    theme::muted(),
                    false,
                );
                let login_field = ui.put(
                    column.next(FIELD, 16.0),
                    egui::TextEdit::singleline(view.login)
                        .id_salt("password-login-input")
                        .font(FontId::proportional(15.0))
                        .vertical_align(Align::Center)
                        .char_limit(128)
                        .frame(field_frame(view.error.is_some(), 14)),
                );
                if !was_cred {
                    login_field.request_focus();
                }
                dialog::keep_private(ui, login_field.rect);

                label(
                    ui,
                    column.next(LABEL, 6.0),
                    t("Пароль", "Password"),
                    13.0,
                    theme::muted(),
                    false,
                );
                // The eye that shows or hides the password sits inside the
                // field, at its right; the text stops short of it.
                let pass_rect = column.next(FIELD, if error.is_some() { 10.0 } else { 24.0 });
                let pass_field = ui.put(
                    pass_rect,
                    egui::TextEdit::singleline(view.password)
                        .id_salt("password-secret-input")
                        .password(!*view.show_password)
                        .font(FontId::proportional(15.0))
                        .vertical_align(Align::Center)
                        .char_limit(256)
                        .frame(field_frame(view.error.is_some(), 44)),
                );
                clear_undoer(ctx, pass_field.id);
                let eye = Rect::from_center_size(
                    pass_rect.right_center() - egui::vec2(24.0, 0.0),
                    Vec2::splat(32.0),
                );
                dialog::keep_private(ui, pass_rect.with_max_x(eye.left()));
                let eye_resp = ui.interact(eye, ui.id().with("password-eye"), Sense::click());
                if eye_resp.hovered() {
                    ui.painter()
                        .rect_filled(eye, 8.0, ui.visuals().widgets.hovered.weak_bg_fill);
                }
                icons::paint(
                    ui.painter(),
                    eye.shrink(7.0),
                    if *view.show_password {
                        Icon::EyeOff
                    } else {
                        Icon::Eye
                    },
                    if eye_resp.hovered() {
                        theme::strong()
                    } else {
                        theme::muted()
                    },
                );
                if eye_resp
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .on_hover_text(if *view.show_password {
                        t("Скрыть пароль", "Hide password")
                    } else {
                        t("Показать пароль", "Show password")
                    })
                    .clicked()
                {
                    *view.show_password = !*view.show_password;
                }
                if let Some(galley) = error {
                    let rect = column.next(galley.size().y, 24.0);
                    text_at(ui, rect, galley);
                }

                let ready = !view.login.trim().is_empty() && !view.password.is_empty();
                let submit = button(
                    ui,
                    column.next(FIELD, 16.0),
                    t("Войти", "Sign in"),
                    true,
                    ready,
                );
                if submit.clicked()
                    || (ready
                        && (login_field.has_focus()
                            || login_field.lost_focus()
                            || pass_field.has_focus()
                            || pass_field.lost_focus())
                        && ui.input(|input| input.key_pressed(egui::Key::Enter)))
                {
                    action = Some(Action::SubmitCredentials);
                }
                // The other way in is a quiet link under the button, as the
                // QR dialog offers this one.
                if ui
                    .put(
                        column.next(LINK, 0.0),
                        egui::Button::new(
                            RichText::new(t("Войти по QR-коду", "Sign in with QR code"))
                                .size(13.0)
                                .color(theme::accent_light(SOFT_BLUE)),
                        )
                        .frame(false)
                        .corner_radius(8),
                    )
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .clicked()
                {
                    action = Some(Action::UseQr);
                }
            }
        });

    if modal.is_top_modal
        && ctx.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
    {
        action = Some(Action::Cancel);
    }
    action
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn submits_credentials_on_enter_and_closes_on_escape() {
        let ctx = egui::Context::default();
        theme::install(&ctx);
        let mut login = "+79990001122".to_owned();
        let mut password = "secret".to_owned();
        let mut show_password = false;
        let mut code = String::new();
        let mut time = 0.0;

        let mut run = |stage: Option<Stage>, pending: bool, events: Vec<egui::Event>| {
            time += 0.2;
            let mut action = None;
            let mut out = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(800.0, 540.0),
                    )),
                    time: Some(time),
                    focused: true,
                    events,
                    ..Default::default()
                },
                |_| {
                    action = show(
                        &ctx,
                        View {
                            language: Language::Russian,
                            login: &mut login,
                            password: &mut password,
                            show_password: &mut show_password,
                            code: &mut code,
                            stage,
                            pending,
                            code_method: Some(ValidationMethod::App),
                            code_mask: Some("+7 *** 22"),
                            can_request_sms: true,
                            sms_notice: None,
                            error: None,
                        },
                    );
                },
            );
            out.textures_delta.clear();
            (action, code.clone())
        };

        assert_eq!(run(None, false, Vec::new()).0, None);
        let enter = egui::Event::Key {
            key: egui::Key::Enter,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        };
        assert_eq!(
            run(None, false, vec![enter.clone()]).0,
            Some(Action::SubmitCredentials)
        );

        // Transition to 2FA code step and paste a 6-digit code
        assert_eq!(run(Some(Stage::AwaitingCode), true, Vec::new()).0, None);
        let (pasted_action, pasted_code) = run(
            Some(Stage::AwaitingCode),
            true,
            vec![egui::Event::Paste("65 43 21".into())],
        );
        assert_eq!(pasted_action, None);
        assert_eq!(pasted_code, "654321");
        assert_eq!(
            run(Some(Stage::AwaitingCode), true, vec![enter]).0,
            Some(Action::SubmitCode)
        );

        let escape = egui::Event::Key {
            key: egui::Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        };
        assert_eq!(
            run(Some(Stage::AwaitingCode), true, vec![escape]).0,
            Some(Action::Cancel)
        );
    }

    #[test]
    fn code_prompt_shows_phone_only_for_sms_and_call() {
        let mask = Some("+373 *** * ** 55");
        for method in [
            ValidationMethod::App,
            ValidationMethod::Push,
            ValidationMethod::Email,
        ] {
            assert!(!code_prompt(Language::Russian, method, mask).contains("+373"));
            assert!(!code_prompt(Language::English, method, mask).contains("+373"));
        }
        for method in [ValidationMethod::Sms, ValidationMethod::Call] {
            assert!(code_prompt(Language::Russian, method, mask).contains("+373 *** * ** 55"));
            assert!(code_prompt(Language::English, method, mask).contains("+373 *** * ** 55"));
        }
    }
}
