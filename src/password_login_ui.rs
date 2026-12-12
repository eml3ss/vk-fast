//! Compact modal dialog for VK login + password sign-in (with 2FA support).
//! Matches `qr_login_ui`'s visual style and keeps authentication off the UI thread.
use eframe::egui::{self, Align, Align2, Color32, FontId, Rect, RichText, Sense, Stroke, Vec2};

use crate::{
    i18n::Language,
    icons::{self, Icon},
    password_auth::{Stage, ValidationMethod, normalize_code},
    theme,
};

const TEXT: Color32 = Color32::from_rgb(230, 235, 244);
const BORDER: Color32 = Color32::from_rgb(44, 53, 67);
const SOFT_BLUE: Color32 = Color32::from_rgb(149, 185, 236);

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
    ui.add_enabled_ui(enabled, |ui| {
        ui.put(
            rect,
            egui::Button::new({
                let text = RichText::new(text).size(14.0).family(theme::semibold());
                if primary {
                    theme::on_primary_text(text)
                } else {
                    text
                }
            })
            .fill(if primary {
                theme::primary()
            } else {
                theme::tone(Color32::from_rgb(31, 38, 48))
            })
            .stroke(if primary {
                Stroke::NONE
            } else {
                Stroke::new(1.0, theme::tone(BORDER))
            })
            .corner_radius(10),
        )
    })
    .inner
}

fn cancel_button(ui: &mut egui::Ui, rect: Rect, language: Language) -> egui::Response {
    ui.put(
        rect,
        egui::Button::new(
            RichText::new(language.text("Отмена", "Cancel"))
                .size(14.0)
                .color(theme::muted()),
        )
        .frame(false)
        .corner_radius(10),
    )
}

fn field_frame(has_error: bool) -> egui::Frame {
    egui::Frame::new()
        .fill(theme::background())
        .inner_margin(egui::Margin::symmetric(12, 8))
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
        Some(mask) if !mask.is_empty() => format!("{base} ({mask})"),
        _ => base.into(),
    }
}

pub fn show(ctx: &egui::Context, view: View<'_>) -> Option<Action> {
    let t = |ru, en| view.language.text(ru, en);
    let mut action = None;
    let width = (ctx.content_rect().width() - 80.0).clamp(340.0, 440.0);
    let height = (ctx.content_rect().height() - 96.0).clamp(360.0, 420.0);
    let modal = egui::Modal::new(egui::Id::new("vk-fast-password-login"))
        .frame(
            egui::Frame::popup(&ctx.global_style())
                .fill(theme::surface())
                .stroke(Stroke::new(1.0, theme::tone(BORDER)))
                .corner_radius(20)
                .inner_margin(24),
        )
        .backdrop_color(Color32::from_black_alpha(180))
        .show(ctx, |ui| {
            ui.spacing_mut().item_spacing = egui::vec2(8.0, 8.0);
            ui.spacing_mut().interact_size.y = 28.0;
            ui.style_mut().interaction.selectable_labels = false;
            let (canvas, _) = ui.allocate_exact_size(egui::vec2(width, height), Sense::hover());

            let header = Rect::from_min_size(canvas.min, egui::vec2(width, 32.0));
            ui.painter().text(
                header.center(),
                Align2::CENTER_CENTER,
                t("Вход по паролю", "Sign in with password"),
                FontId::new(22.0, theme::semibold()),
                TEXT,
            );
            let close = Rect::from_center_size(
                header.right_center() - egui::vec2(14.0, 0.0),
                Vec2::splat(28.0),
            );
            let close_resp = ui.put(close, egui::Button::new("").frame(false).corner_radius(8));
            icons::paint(ui.painter(), close.shrink(7.0), Icon::Close, theme::muted());
            if close_resp.on_hover_text(t("Закрыть", "Close")).clicked() {
                action = Some(Action::Cancel);
            }

            let body = Rect::from_min_max(canvas.min + egui::vec2(0.0, 52.0), canvas.max);
            let center_x = body.center().x;
            let field_w = (width - 16.0).min(360.0);

            let awaiting_code = view.pending && view.stage == Some(Stage::AwaitingCode);
            let working = view.pending && !awaiting_code;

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
                let center = body.center();
                ui.put(
                    Rect::from_center_size(center - egui::vec2(0.0, 36.0), Vec2::splat(28.0)),
                    egui::Spinner::new()
                        .size(28.0)
                        .color(theme::accent_light(SOFT_BLUE)),
                );
                let title = if view.stage == Some(Stage::Finishing) {
                    t("Вход подтверждён", "Sign-in approved")
                } else {
                    t("Выполняем вход…", "Signing in…")
                };
                let subtitle = if view.stage == Some(Stage::Finishing) {
                    t("Подключаем вашу музыку…", "Connecting your music…")
                } else {
                    t("Проверяем данные в VK…", "Checking credentials with VK…")
                };
                label(
                    ui,
                    Rect::from_center_size(center + egui::vec2(0.0, 10.0), egui::vec2(width, 26.0)),
                    title,
                    18.0,
                    TEXT,
                    true,
                );
                label(
                    ui,
                    Rect::from_center_size(center + egui::vec2(0.0, 40.0), egui::vec2(width, 22.0)),
                    subtitle,
                    13.0,
                    theme::muted(),
                    true,
                );
                let cancel = cancel_button(
                    ui,
                    Rect::from_center_size(
                        egui::pos2(center_x, body.bottom() - 16.0),
                        egui::vec2(216.0, 28.0),
                    ),
                    view.language,
                );
                if cancel.clicked() {
                    action = Some(Action::Cancel);
                }
            } else if awaiting_code {
                let top = body.top();
                label(
                    ui,
                    Rect::from_center_size(
                        egui::pos2(center_x, top + 20.0),
                        egui::vec2(width, 26.0),
                    ),
                    t("Подтверждение входа", "Two-factor verification"),
                    18.0,
                    TEXT,
                    true,
                );
                let prompt = code_prompt(
                    view.language,
                    view.code_method.unwrap_or(ValidationMethod::App),
                    view.code_mask,
                );
                label(
                    ui,
                    Rect::from_center_size(
                        egui::pos2(center_x, top + 58.0),
                        egui::vec2(width - 24.0, 40.0),
                    ),
                    &prompt,
                    13.0,
                    theme::muted(),
                    true,
                );
                let code_w = 220.0;
                let code_rect = Rect::from_center_size(
                    egui::pos2(center_x, top + 114.0),
                    egui::vec2(code_w, 48.0),
                );
                let code_field = ui.put(
                    code_rect,
                    egui::TextEdit::singleline(view.code)
                        .id_salt("password-2fa-code")
                        .font(FontId::monospace(24.0))
                        .horizontal_align(Align::Center)
                        .vertical_align(Align::Center)
                        .hint_text("000000")
                        .char_limit(16)
                        .frame(field_frame(view.error.is_some())),
                );
                if code_field.changed() {
                    view.code.retain(|ch| ch.is_ascii_digit());
                    view.code.truncate(8);
                }
                if !was_code {
                    code_field.request_focus();
                }
                clear_undoer(ctx, code_field.id);

                if let Some(error) = view.error {
                    let rect = Rect::from_center_size(
                        egui::pos2(center_x, top + 154.0),
                        egui::vec2(width, 20.0),
                    );
                    ui.put(
                        rect,
                        egui::Label::new(RichText::new(error).size(12.0).color(theme::error()))
                            .halign(Align::Center)
                            .truncate(),
                    )
                    .on_hover_text(error);
                } else if let Some(notice) = view.sms_notice {
                    label(
                        ui,
                        Rect::from_center_size(
                            egui::pos2(center_x, top + 154.0),
                            egui::vec2(width, 20.0),
                        ),
                        notice,
                        12.0,
                        theme::accent_light(SOFT_BLUE),
                        true,
                    );
                }

                let valid_code = normalize_code(view.code).is_some();
                let confirm_rect = Rect::from_center_size(
                    egui::pos2(center_x, top + 194.0),
                    egui::vec2(code_w, 40.0),
                );
                let confirm = button(
                    ui,
                    confirm_rect,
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

                if view.can_request_sms {
                    let sms_rect = Rect::from_center_size(
                        egui::pos2(center_x, top + 244.0),
                        egui::vec2(code_w, 34.0),
                    );
                    if button(
                        ui,
                        sms_rect,
                        t("Отправить SMS", "Send SMS code"),
                        false,
                        true,
                    )
                    .clicked()
                    {
                        action = Some(Action::RequestSms);
                    }
                }

                let cancel = cancel_button(
                    ui,
                    Rect::from_center_size(
                        egui::pos2(center_x, body.bottom() - 16.0),
                        egui::vec2(code_w, 28.0),
                    ),
                    view.language,
                );
                if cancel.clicked() {
                    action = Some(Action::Cancel);
                }
            } else {
                let top = body.top();
                let left = center_x - field_w * 0.5;
                label(
                    ui,
                    Rect::from_min_size(egui::pos2(left, top + 4.0), egui::vec2(field_w, 20.0)),
                    t("Телефон или почта", "Phone or email"),
                    13.0,
                    theme::muted(),
                    false,
                );
                let login_rect =
                    Rect::from_min_size(egui::pos2(left, top + 26.0), egui::vec2(field_w, 40.0));
                let login_field = ui.put(
                    login_rect,
                    egui::TextEdit::singleline(view.login)
                        .id_salt("password-login-input")
                        .font(FontId::proportional(15.0))
                        .vertical_align(Align::Center)
                        .hint_text(t("+79991234567 или email", "+79991234567 or email"))
                        .char_limit(128)
                        .frame(field_frame(view.error.is_some())),
                );
                if !was_cred {
                    login_field.request_focus();
                }

                label(
                    ui,
                    Rect::from_min_size(egui::pos2(left, top + 80.0), egui::vec2(field_w, 20.0)),
                    t("Пароль", "Password"),
                    13.0,
                    theme::muted(),
                    false,
                );
                let toggle_w = 72.0;
                let pass_rect = Rect::from_min_size(
                    egui::pos2(left, top + 102.0),
                    egui::vec2(field_w - toggle_w - 8.0, 40.0),
                );
                let pass_field = ui.put(
                    pass_rect,
                    egui::TextEdit::singleline(view.password)
                        .id_salt("password-secret-input")
                        .password(!*view.show_password)
                        .font(FontId::proportional(15.0))
                        .vertical_align(Align::Center)
                        .hint_text(t("Пароль от VK", "VK password"))
                        .char_limit(256)
                        .frame(field_frame(view.error.is_some())),
                );
                clear_undoer(ctx, pass_field.id);

                let toggle_rect = Rect::from_min_size(
                    egui::pos2(pass_rect.right() + 8.0, top + 102.0),
                    egui::vec2(toggle_w, 40.0),
                );
                let toggle_label = if *view.show_password {
                    t("Скрыть", "Hide")
                } else {
                    t("Показ.", "Show")
                };
                if button(ui, toggle_rect, toggle_label, false, true).clicked() {
                    *view.show_password = !*view.show_password;
                }

                if let Some(error) = view.error {
                    let err_rect = Rect::from_min_size(
                        egui::pos2(left, top + 150.0),
                        egui::vec2(field_w, 36.0),
                    );
                    ui.put(
                        err_rect,
                        egui::Label::new(RichText::new(error).size(12.5).color(theme::error()))
                            .halign(Align::Center)
                            .wrap(),
                    );
                }

                let ready = !view.login.trim().is_empty() && !view.password.is_empty();
                let submit_rect =
                    Rect::from_min_size(egui::pos2(left, top + 196.0), egui::vec2(field_w, 40.0));
                let submit = button(ui, submit_rect, t("Войти", "Sign in"), true, ready);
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

                let qr_rect =
                    Rect::from_min_size(egui::pos2(left, top + 246.0), egui::vec2(field_w, 36.0));
                if button(
                    ui,
                    qr_rect,
                    t("Войти по QR-коду", "Sign in with QR code"),
                    false,
                    true,
                )
                .clicked()
                {
                    action = Some(Action::UseQr);
                }

                let cancel = cancel_button(
                    ui,
                    Rect::from_center_size(
                        egui::pos2(center_x, body.bottom() - 16.0),
                        egui::vec2(field_w, 28.0),
                    ),
                    view.language,
                );
                if cancel.clicked() {
                    action = Some(Action::Cancel);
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
}
