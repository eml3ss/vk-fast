//! The "Configure VK Mix" dialog. It shows VK's own categories and options;
//! the application loads them and applies the chosen ones to the mix.
use crate::ui::dialog::Fading;
use crate::ui::flow::Motion;
use eframe::egui::{
    self, Color32, FontId, RichText, Sense, Stroke, StrokeKind,
    emath::{GuiRounding, easing},
};

use crate::ui::spinner::Spinner;
use crate::{
    covers::mix_icons::{MixIcon, MixIconCache},
    i18n::Language,
    ui::icons::{self, Icon},
    ui::theme,
    vk::api::MixSettings,
};

pub struct View<'a> {
    pub language: Language,
    pub settings: Option<&'a MixSettings>,
    pub icons: &'a MixIconCache,
    pub loading: bool,
    pub error: Option<&'a str>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Output {
    None,
    Close,
    Apply,
}

const MODAL_WIDTH: f32 = 460.0;
const OPTION_HEIGHT: f32 = 36.0;
const MOOD_TILE_BOX: f32 = 82.0;
pub(crate) const MOOD_ICON_SIZE: f32 = 54.0;
const MOOD_TILE_RADIUS: f32 = 14.0;
const MOOD_LABEL_GAP: f32 = 6.0;
const MOOD_LABEL_HEIGHT: f32 = 18.0;
const MOOD_TILE_HEIGHT: f32 = MOOD_TILE_BOX + MOOD_LABEL_GAP + MOOD_LABEL_HEIGHT;
const MOOD_TILE_GAP: f32 = 10.0;
const MOOD_TILE_PITCH: f32 = MOOD_TILE_BOX + MOOD_TILE_GAP;
const MOOD_PEEK_WIDTH: f32 = 40.0;
const MODAL_OVERFLOW_WIDTH: f32 = 5.0 * MOOD_TILE_PITCH + MOOD_PEEK_WIDTH;
const MOOD_TILE_MAX_JUSTIFY_GAP: f32 = 24.0;
const MOOD_SELECT_SECS: f32 = 0.22;
/// How long an option takes to appear once the settings are there, how far
/// below its place it starts, and how much later the next one in its row and
/// the first one of the next row do.
const APPEAR_SECS: f32 = 0.25;
const APPEAR_RISE: f32 = 8.0;
const APPEAR_NEXT: f32 = 0.03;
const APPEAR_NEXT_ROW: f32 = 0.05;
/// How long the line that said it was loading takes to go.
const LOADING_GONE_SECS: f32 = 0.12;
const ICON_SECS: f32 = 0.25;
/// Between the title and what is under it.
const BELOW_TITLE: f32 = 8.0;

/// The dialog between the line that says it is loading and the settings,
/// which are larger. It grows from its middle, and they appear in it.
#[derive(Clone, Default)]
struct Growth {
    /// From the line (0) to the settings (1).
    motion: Motion<bool>,
    /// When the settings came into the open dialog.
    came: Option<f64>,
    now: f64,
    /// How tall what is under the title is in either state.
    loading: f32,
    loaded: f32,
    /// What was drawn last under the title.
    size: egui::Vec2,
}

impl Growth {
    fn id() -> egui::Id {
        egui::Id::new("vk-mix-settings-growth")
    }

    /// `widths` of the dialog while it loads and with the settings. Also
    /// returns how far to move the dialog: egui centres it by the size it had
    /// in the frame before.
    fn begin(ctx: &egui::Context, loaded: bool, widths: (f32, f32)) -> (Self, egui::Vec2) {
        let mut growth = ctx
            .data(|data| data.get_temp::<Self>(Self::id()))
            .unwrap_or_default();
        let open = growth.motion.on_screen(ctx);
        if !open {
            growth = Self::default();
        }
        growth.now = ctx.input(|input| input.time);
        if !loaded {
            growth.came = None;
        } else if open && !growth.motion.goal {
            growth.came = Some(growth.now);
        }
        let at = growth
            .motion
            .advance(ctx, loaded, f32::from(u8::from(loaded)));
        let before = growth.size;
        growth.size = egui::vec2(
            egui::lerp(widths.0..=widths.1, at),
            egui::lerp(growth.loading..=growth.loaded, at),
        );
        if growth.motion.moving() {
            growth.size = growth.size.round_to_pixels(ctx.pixels_per_point());
        }
        let shift = if open {
            (before - growth.size) * 0.5
        } else {
            egui::Vec2::ZERO
        };
        (growth, shift)
    }

    /// Takes the room for what was drawn under the title, `height` tall.
    fn end(mut self, ui: &mut egui::Ui, loading: bool, height: f32) {
        if loading {
            self.loading = height;
        } else {
            self.loaded = height;
        }
        if !self.motion.moving() {
            self.size.y = height;
        }
        ui.allocate_exact_size(self.size, Sense::hover());
        ui.data_mut(|data| data.insert_temp(Self::id(), self));
    }

    /// How much of the option `index` of a `row` is there.
    fn appeared(&self, ctx: &egui::Context, row: usize, index: usize) -> f32 {
        let Some(came) = self.came else {
            return 1.0;
        };
        let wait = row as f32 * APPEAR_NEXT_ROW + index as f32 * APPEAR_NEXT;
        let share = ((self.now - came) as f32 - wait) / APPEAR_SECS;
        if share < 1.0 {
            ctx.request_repaint();
        }
        easing::cubic_out(share.clamp(0.0, 1.0))
    }

    /// How much of the line that says it is loading is still there.
    fn loading_line(&self) -> f32 {
        self.came.map_or(0.0, |came| {
            (1.0 - (self.now - came) as f32 / LOADING_GONE_SECS).clamp(0.0, 1.0)
        })
    }
}

/// A button that lights up when it can be used.
fn lit_button(ui: &mut egui::Ui, enabled: bool, button: egui::Button<'_>) -> egui::Response {
    ui.scope(|ui| {
        let on = ui
            .ctx()
            .animate_bool_with_time(ui.id().with("lit"), enabled, ICON_SECS);
        let off = std::mem::replace(&mut ui.visuals_mut().disabled_alpha, 1.0);
        ui.multiply_opacity(egui::lerp(off..=1.0, on));
        ui.add_enabled(enabled, button)
    })
    .inner
}

/// `selection` holds one (category, option) pair per category, in the
/// settings' category order.
pub fn show(ctx: &egui::Context, view: View<'_>, selection: &mut Vec<(String, String)>) -> Output {
    let t = |ru, en| view.language.text(ru, en);
    let content_width = ctx.content_rect().width();
    let width = modal_width(content_width, view.settings);
    let widths = (modal_width(content_width, None), width);
    let (growth, shift) = Growth::begin(ctx, !view.loading, widths);
    let mut output = Output::None;
    let id = egui::Id::new("vk-mix-settings");
    let modal = egui::Modal::new(id)
        .area(egui::Modal::default_area(id).anchor(egui::Align2::CENTER_CENTER, shift))
        .frame(
            egui::Frame::popup(&ctx.global_style())
                .fill(theme::surface())
                .inner_margin(24)
                .corner_radius(20)
                .stroke(Stroke::new(1.0, theme::tone(Color32::from_rgb(44, 53, 67)))),
        )
        .backdrop_color(Color32::from_black_alpha(180))
        .show_fading(ctx, |ui| {
            ui.set_width(growth.size.x);
            let title = view
                .settings
                .map(|settings| settings.title.as_str())
                .filter(|title| !title.is_empty())
                .unwrap_or(t("Настроить VK Микс", "Configure VK Mix"));
            ui.horizontal(|ui| {
                ui.add(
                    egui::Label::new(
                        RichText::new(title)
                            .size(20.0)
                            .family(theme::semibold())
                            .color(theme::tone(Color32::from_rgb(230, 235, 244))),
                    )
                    .truncate()
                    .selectable(false),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let (rect, response) =
                        ui.allocate_exact_size(egui::vec2(28.0, 28.0), Sense::click());
                    if response.hovered() || response.has_focus() {
                        ui.painter().rect_filled(rect, 8.0, theme::selected());
                    }
                    icons::paint(ui.painter(), rect.shrink(7.0), Icon::Close, theme::muted());
                    let label = t("Закрыть", "Close");
                    response.widget_info(|| {
                        egui::WidgetInfo::labeled(egui::WidgetType::Button, true, label)
                    });
                    if response
                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                        .on_hover_text(label)
                        .clicked()
                    {
                        output = Output::Close;
                    }
                });
            });
            // What is under the title is laid out at its full size: the edge of
            // the growing dialog uncovers it.
            let place = ui.available_rect_before_wrap().min;
            let mut window = ui.clip_rect();
            if growth.motion.moving() {
                let edge = egui::Rect::from_min_size(place, growth.size);
                window = window.intersect(edge.expand2(egui::vec2(2.0, 0.0)));
            }
            let under_title = |ui: &mut egui::Ui, id: &str, top: f32| {
                let place = place + egui::vec2(0.0, top);
                let room = egui::vec2(width, ui.ctx().content_rect().height());
                let mut child = ui.new_child(
                    egui::UiBuilder::new()
                        .id_salt(id)
                        .max_rect(egui::Rect::from_min_size(place, room))
                        .layout(egui::Layout::top_down(egui::Align::Min)),
                );
                child.set_clip_rect(window);
                child
            };
            let line = if view.loading {
                1.0
            } else {
                growth.loading_line()
            };
            let mut height = 0.0;
            if line > 0.0 {
                let mut ui = under_title(ui, "loading", BELOW_TITLE);
                ui.multiply_opacity(line);
                ui.horizontal(|ui| {
                    ui.add(Spinner::new());
                    ui.label(t("Загружаем настройки VK…", "Loading VK settings…"));
                });
                height = BELOW_TITLE + ui.min_rect().height();
            }
            if !view.loading {
                let mut loaded = under_title(ui, "loaded", 0.0);
                let ui = &mut loaded;
                if let Some(subtitle) = view
                    .settings
                    .map(|settings| settings.subtitle.as_str())
                    .filter(|subtitle| !subtitle.is_empty())
                {
                    ui.scope(|ui| {
                        ui.multiply_opacity(growth.appeared(ui.ctx(), 0, 0));
                        ui.label(RichText::new(subtitle).color(theme::muted()));
                    });
                }
                ui.add_space(BELOW_TITLE);
                match (view.settings, view.loading) {
                    (_, true) => {}
                    (Some(settings), false) if !settings.categories.is_empty() => {
                        for (row, category) in settings.categories.iter().enumerate() {
                            ui.add_space(10.0);
                            ui.scope(|ui| {
                                ui.multiply_opacity(growth.appeared(ui.ctx(), row, 0));
                                ui.label(
                                    RichText::new(category.title.to_uppercase())
                                        .small()
                                        .family(theme::semibold())
                                        .color(theme::muted()),
                                );
                            });
                            ui.add_space(6.0);
                            let chosen = selection
                                .iter()
                                .find(|(id, _)| *id == category.id)
                                .map(|(_, option)| option.clone());
                            let pictured = category.pictured
                                && category
                                    .options
                                    .iter()
                                    .any(|option| option.icon_url.is_some());
                            let widths: Vec<f32> = category
                                .options
                                .iter()
                                .map(|option| {
                                    if pictured {
                                        mood_option_width(ui, &option.title)
                                    } else {
                                        option_width(ui, &option.title)
                                    }
                                })
                                .collect();
                            let gap = if pictured {
                                mood_row_gap(&widths, ui.available_width())
                            } else {
                                8.0
                            };
                            let mut spans = Vec::with_capacity(widths.len());
                            let mut x = 0.0;
                            for width in widths {
                                spans.push((x, width));
                                x += width + gap;
                            }
                            let row_height = if pictured {
                                MOOD_TILE_HEIGHT
                            } else {
                                OPTION_HEIGHT
                            };
                            let arrow_y = if pictured {
                                MOOD_TILE_BOX * 0.5
                            } else {
                                OPTION_HEIGHT * 0.5
                            };
                            let mut clicked = None;
                            crate::ui::carousel::carousel_with_arrow_y(
                                ui,
                                &format!("vk-mix-settings-{}", category.id),
                                &spans,
                                row_height,
                                arrow_y,
                                view.language,
                                |ui, index| {
                                    let there = growth.appeared(ui.ctx(), row, index);
                                    let below = ((1.0 - there) * APPEAR_RISE)
                                        .round_to_pixels(ui.ctx().pixels_per_point());
                                    if there < 1.0 {
                                        ui.multiply_opacity(there);
                                        // The row does not cut off what is still
                                        // below its place, only the dialog does.
                                        let clip = ui.clip_rect();
                                        ui.set_clip_rect(clip.with_max_y(
                                            (clip.bottom() + below).min(window.bottom()),
                                        ));
                                        ui.add_space(below);
                                    }
                                    let option = &category.options[index];
                                    let selected = chosen.as_deref() == Some(option.id.as_str());
                                    let response = if pictured {
                                        let icon = option
                                            .icon_url
                                            .as_deref()
                                            .and_then(|url| view.icons.get(url));
                                        mood_tile(
                                            ui,
                                            &option.id,
                                            &option.title,
                                            icon,
                                            selected,
                                            spans[index].1,
                                        )
                                    } else {
                                        option_chip(ui, &option.title, selected)
                                    };
                                    if response.clicked() {
                                        clicked = Some(option.id.clone());
                                    }
                                },
                            );
                            if let Some(option) = clicked {
                                // One option per category; picking it again clears it.
                                let position =
                                    selection.iter().position(|(id, _)| *id == category.id);
                                match position {
                                    Some(index) if selection[index].1 == option => {
                                        selection.remove(index);
                                    }
                                    Some(index) => selection[index].1 = option,
                                    None => selection.push((category.id.clone(), option)),
                                }
                                let order = |id: &str| {
                                    settings
                                        .categories
                                        .iter()
                                        .position(|category| category.id == id)
                                };
                                selection.sort_by_key(|(id, _)| order(id));
                            }
                        }
                    }
                    _ => {
                        ui.multiply_opacity(growth.appeared(ui.ctx(), 0, 0));
                        ui.label(
                            RichText::new(view.error.unwrap_or(t(
                                "VK не предложил настроек для этого микса.",
                                "VK offered no settings for this mix.",
                            )))
                            .color(if view.error.is_some() {
                                theme::error()
                            } else {
                                theme::muted()
                            }),
                        );
                    }
                }
                height = ui.min_rect().height();
            }
            growth.end(ui, view.loading, height);
            ui.add_space(20.0);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                let ready =
                    !view.loading && view.settings.is_some_and(|s| !s.categories.is_empty());
                let apply = egui::Button::new(theme::on_primary_text(t("Применить", "Apply")))
                    .fill(theme::primary())
                    .corner_radius(10)
                    .min_size(egui::vec2(120.0, 36.0));
                if lit_button(ui, ready, apply)
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .clicked()
                {
                    output = Output::Apply;
                }
                let reset = egui::Button::new(t("Сбросить", "Reset"))
                    .frame(false)
                    .min_size(egui::vec2(90.0, 36.0));
                if lit_button(ui, ready && !selection.is_empty(), reset)
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .clicked()
                {
                    selection.clear();
                }
            });
        });
    if modal.should_close() && output == Output::None {
        output = Output::Close;
    }
    output
}

fn option_width(ui: &egui::Ui, title: &str) -> f32 {
    let width = ui
        .painter()
        .layout_no_wrap(title.to_owned(), FontId::proportional(14.0), Color32::WHITE)
        .size()
        .x;
    (width + 28.0).max(84.0)
}

fn mood_option_width(ui: &egui::Ui, title: &str) -> f32 {
    let width = ui
        .painter()
        .layout_no_wrap(
            title.to_owned(),
            FontId::new(13.0, theme::semibold()),
            Color32::WHITE,
        )
        .size()
        .x;
    (width + 6.0).max(MOOD_TILE_BOX)
}

fn has_overflowing_moods(settings: Option<&MixSettings>, base_width: f32) -> bool {
    let Some(settings) = settings else {
        return false;
    };
    settings.categories.iter().any(|category| {
        let pictured = category.pictured
            && category
                .options
                .iter()
                .any(|option| option.icon_url.is_some());
        if !pictured || category.options.len() < 2 {
            return false;
        }
        let min_content = category.options.len() as f32 * MOOD_TILE_BOX
            + (category.options.len() - 1) as f32 * MOOD_TILE_GAP;
        min_content > base_width + 0.5
    })
}

/// Modal inner width. Uses `MODAL_WIDTH` when all mood cards fit; when a
/// pictured mood row overflows, snaps to whole cards plus `MOOD_PEEK_WIDTH`
/// so a visible piece of the next card always peeks in at the edge.
fn modal_width(content_width: f32, settings: Option<&MixSettings>) -> f32 {
    let available = (content_width - 80.0).max(300.0);
    let base = available.min(MODAL_WIDTH);
    if !has_overflowing_moods(settings, base) {
        return base;
    }
    let capped = available.min(MODAL_OVERFLOW_WIDTH);
    let full_tiles = ((capped - MOOD_PEEK_WIDTH) / MOOD_TILE_PITCH)
        .floor()
        .max(1.0);
    let snapped = full_tiles * MOOD_TILE_PITCH + MOOD_PEEK_WIDTH;
    snapped.clamp(300.0, capped)
}

/// Spread pictured mood tiles flush across the modal width when they fit
/// naturally, so left and right modal margins match symmetrically.
fn mood_row_gap(widths: &[f32], available: f32) -> f32 {
    if widths.len() < 2 {
        return MOOD_TILE_GAP;
    }
    let sum: f32 = widths.iter().sum();
    let justified = (available - sum) / (widths.len() - 1) as f32;
    if (MOOD_TILE_GAP..=MOOD_TILE_MAX_JUSTIFY_GAP).contains(&justified) {
        justified
    } else {
        MOOD_TILE_GAP
    }
}

fn mood_tile(
    ui: &mut egui::Ui,
    option_id: &str,
    title: &str,
    icon: Option<&MixIcon>,
    selected: bool,
    width: f32,
) -> egui::Response {
    let (rect, response) =
        ui.allocate_exact_size(egui::vec2(width, MOOD_TILE_HEIGHT), Sense::click());
    let hovered = response.hovered() || response.has_focus();
    let box_rect = egui::Rect::from_min_size(
        egui::pos2(rect.center().x - MOOD_TILE_BOX * 0.5, rect.top()),
        egui::vec2(MOOD_TILE_BOX, MOOD_TILE_BOX),
    );
    let select_t = ui.ctx().animate_bool_with_time(
        ui.id().with(("vk-mix-mood-select", option_id)),
        selected,
        MOOD_SELECT_SECS,
    );
    let base_fill = if hovered {
        theme::tone(Color32::from_rgb(45, 53, 65))
    } else {
        theme::tone(Color32::from_rgb(35, 41, 50))
    };
    let active_fill = if hovered {
        theme::accent_tone(Color32::from_rgb(72, 132, 216))
    } else {
        theme::accent()
    };
    // Each picture comes by itself, often after its tile.
    let icon_t = ui.ctx().animate_bool_with_time(
        ui.id().with(("vk-mix-mood-icon", option_id)),
        icon.is_some(),
        ICON_SECS,
    );
    if select_t <= 0.001 {
        ui.painter()
            .rect_filled(box_rect, MOOD_TILE_RADIUS, base_fill);
    } else if let Some(stops) = icon.and_then(|icon| icon.gradient) {
        let blended = stops.map(|stop| {
            let stop = blend_color(active_fill, stop, icon_t);
            blend_color(base_fill, stop, select_t)
        });
        theme::vertical_gradient_stops(ui.painter(), box_rect, MOOD_TILE_RADIUS, &blended);
        if hovered {
            ui.painter().rect_filled(
                box_rect,
                MOOD_TILE_RADIUS,
                Color32::from_white_alpha((20.0 * select_t).round() as u8),
            );
        }
    } else {
        ui.painter().rect_filled(
            box_rect,
            MOOD_TILE_RADIUS,
            blend_color(base_fill, active_fill, select_t),
        );
    }
    if response.has_focus() {
        ui.painter().rect_stroke(
            box_rect,
            MOOD_TILE_RADIUS,
            Stroke::new(2.0, theme::accent()),
            StrokeKind::Inside,
        );
    }
    if let Some(icon) = icon {
        let pulse = (std::f32::consts::PI * select_t).sin();
        let scale = (1.0 - 0.12 * pulse) * egui::lerp(0.85..=1.0, icon_t);
        let tint = Color32::WHITE.gamma_multiply(icon_t);
        let angle = (icon.tilt_deg * pulse).to_radians();
        let tex_size = icon.texture.size_vec2();
        let fit = (MOOD_ICON_SIZE * scale) / tex_size.x.max(tex_size.y).max(1.0);
        let mut icon_rect = egui::Rect::from_center_size(box_rect.center(), tex_size * fit);
        if (scale - 1.0).abs() < 1e-4 && angle.abs() <= 1e-4 {
            let ppp = ui.ctx().pixels_per_point();
            if ppp.is_finite() && ppp > 0.0 {
                let size = tex_size / ppp;
                // When the texture was rasterized for this scale, land it on exact
                // physical pixels so resting icons sample 1:1 with zero blur.
                if (size.x.max(size.y) - MOOD_ICON_SIZE).abs() <= 1.0 {
                    let min = egui::pos2(
                        ((box_rect.center().x - size.x * 0.5) * ppp).round() / ppp,
                        ((box_rect.center().y - size.y * 0.5) * ppp).round() / ppp,
                    );
                    icon_rect = egui::Rect::from_min_size(min, size);
                }
            }
        }
        if angle.abs() > 1e-4 {
            paint_rotated_icon(ui.painter(), &icon.texture, icon_rect, angle, tint);
        } else {
            egui::Image::from_texture(&icon.texture)
                .show_loading_spinner(false)
                .tint(tint)
                .paint_at(ui, icon_rect);
        }
    }
    let label_color = if selected || hovered {
        ui.visuals().text_color()
    } else {
        theme::muted()
    };
    let font = if selected {
        FontId::new(13.0, theme::semibold())
    } else {
        FontId::proportional(13.0)
    };
    let galley = ui
        .painter()
        .layout_no_wrap(title.to_owned(), font, label_color);
    let label_center_y = box_rect.bottom() + MOOD_LABEL_GAP + MOOD_LABEL_HEIGHT * 0.5;
    ui.painter().galley(
        egui::pos2(
            rect.center().x - galley.size().x * 0.5,
            label_center_y - galley.size().y * 0.5,
        ),
        galley,
        Color32::WHITE,
    );
    response.widget_info(|| {
        egui::WidgetInfo::selected(egui::WidgetType::Checkbox, true, selected, title)
    });
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

fn blend_color(from: Color32, to: Color32, t: f32) -> Color32 {
    let t = t.clamp(0.0, 1.0);
    let [r0, g0, b0, a0] = from.to_srgba_unmultiplied();
    let [r1, g1, b1, a1] = to.to_srgba_unmultiplied();
    let mix = |a: u8, b: u8| egui::lerp(f32::from(a)..=f32::from(b), t).round() as u8;
    Color32::from_rgba_unmultiplied(mix(r0, r1), mix(g0, g1), mix(b0, b1), mix(a0, a1))
}

fn paint_rotated_icon(
    painter: &egui::Painter,
    texture: &egui::TextureHandle,
    rect: egui::Rect,
    angle: f32,
    tint: Color32,
) {
    let center = rect.center();
    let half = rect.size() * 0.5;
    let (sin, cos) = angle.sin_cos();
    let rotate = |dx: f32, dy: f32| {
        egui::pos2(
            center.x + dx * cos - dy * sin,
            center.y + dx * sin + dy * cos,
        )
    };
    let mut mesh = egui::Mesh::with_texture(texture.id());
    let corners = [
        ((-half.x, -half.y), egui::pos2(0.0, 0.0)),
        ((half.x, -half.y), egui::pos2(1.0, 0.0)),
        ((half.x, half.y), egui::pos2(1.0, 1.0)),
        ((-half.x, half.y), egui::pos2(0.0, 1.0)),
    ];
    for ((dx, dy), uv) in corners {
        mesh.vertices.push(egui::epaint::Vertex {
            pos: rotate(dx, dy),
            uv,
            color: tint,
        });
    }
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(0, 2, 3);
    painter.add(egui::Shape::mesh(mesh));
}

fn option_chip(ui: &mut egui::Ui, title: &str, selected: bool) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(
        egui::vec2(option_width(ui, title), OPTION_HEIGHT),
        Sense::click(),
    );
    let hovered = response.hovered() || response.has_focus();
    let fill = match (selected, hovered) {
        (true, false) => theme::accent(),
        (true, true) => theme::accent_tone(Color32::from_rgb(72, 132, 216)),
        (false, false) => theme::tone(Color32::from_rgb(35, 41, 50)),
        (false, true) => theme::tone(Color32::from_rgb(45, 53, 65)),
    };
    ui.painter().rect_filled(rect, 8.0, fill);
    let galley = ui.painter().layout_no_wrap(
        title.to_owned(),
        FontId::proportional(14.0),
        if selected {
            Color32::WHITE
        } else {
            ui.visuals().text_color()
        },
    );
    ui.painter()
        .galley(rect.center() - galley.size() * 0.5, galley, Color32::WHITE);
    response.widget_info(|| {
        egui::WidgetInfo::selected(egui::WidgetType::Checkbox, true, selected, title)
    });
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vk::api::{MixCategory, MixOption};

    #[test]
    fn pictured_mood_tiles_render_with_seeded_icons_and_toggle_selection() {
        let ctx = egui::Context::default();
        theme::install(&ctx);
        let mut icons = MixIconCache::new();
        let url = "https://images.example.test/happy.json";
        icons.seed_for_test(
            &ctx,
            url,
            egui::ColorImage::filled([16, 16], Color32::from_rgb(255, 200, 60)),
            Some([
                Color32::from_rgb(244, 136, 31),
                Color32::from_rgb(250, 176, 93),
                Color32::from_rgb(254, 224, 170),
            ]),
            5.0,
        );
        let settings = MixSettings {
            mix_id: "common".into(),
            title: "Configure VK Mix".into(),
            subtitle: String::new(),
            categories: vec![
                MixCategory {
                    id: "vibes".into(),
                    title: "Mood".into(),
                    pictured: true,
                    options: vec![
                        MixOption {
                            id: "happy".into(),
                            title: "Happy".into(),
                            selected: false,
                            icon_url: Some(url.into()),
                        },
                        MixOption {
                            id: "sad".into(),
                            title: "Sad".into(),
                            selected: false,
                            icon_url: Some("https://images.example.test/sad.json".into()),
                        },
                    ],
                },
                MixCategory {
                    id: "langs".into(),
                    title: "Language".into(),
                    pictured: false,
                    options: vec![MixOption {
                        id: "ru".into(),
                        title: "Russian".into(),
                        selected: false,
                        icon_url: None,
                    }],
                },
            ],
        };
        let mut selection = Vec::new();
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(800.0, 600.0),
            )),
            ..Default::default()
        };
        let mut outcome = Output::None;
        let mut first = ctx.run_ui(input.clone(), |ui| {
            outcome = show(
                ui.ctx(),
                View {
                    language: Language::English,
                    settings: Some(&settings),
                    icons: &icons,
                    loading: false,
                    error: None,
                },
                &mut selection,
            );
        });
        first.textures_delta.clear();
        assert_eq!(outcome, Output::None);
        // Selected state renders cleanly with the gradient stops too.
        selection.push(("vibes".into(), "happy".into()));
        let mut second = ctx.run_ui(input, |ui| {
            outcome = show(
                ui.ctx(),
                View {
                    language: Language::English,
                    settings: Some(&settings),
                    icons: &icons,
                    loading: false,
                    error: None,
                },
                &mut selection,
            );
        });
        second.textures_delta.clear();
        assert_eq!(outcome, Output::None);
        drop(icons);
        ctx.tex_manager().write().take_delta().clear();
    }

    /// A dialog that VK's answer comes into.
    struct Opened {
        ctx: egui::Context,
        icons: MixIconCache,
        settings: MixSettings,
        selection: Vec<(String, String)>,
        time: f64,
    }

    impl Drop for Opened {
        fn drop(&mut self) {
            self.icons = MixIconCache::new();
            self.ctx.tex_manager().write().take_delta().clear();
        }
    }

    const FRAME: f64 = 1.0 / 120.0;
    const SCREEN: egui::Vec2 = egui::vec2(1000.0, 800.0);

    impl Opened {
        fn new() -> Self {
            let ctx = egui::Context::default();
            theme::install(&ctx);
            let category = |id: &str, pictured, names: &[&str]| MixCategory {
                id: id.into(),
                title: id.into(),
                pictured,
                options: names
                    .iter()
                    .map(|name| MixOption {
                        id: (*name).into(),
                        title: (*name).into(),
                        selected: false,
                        icon_url: pictured
                            .then(|| format!("https://images.example.test/{name}.json")),
                    })
                    .collect(),
            };
            let moods = ["One", "Two", "Three", "Four", "Five", "Six"];
            Self {
                ctx,
                icons: MixIconCache::new(),
                settings: MixSettings {
                    mix_id: "common".into(),
                    title: String::new(),
                    subtitle: String::new(),
                    categories: vec![
                        category("mood", true, &moods),
                        category("known", false, &["Known", "Unknown"]),
                        category("language", false, &["Local", "Foreign"]),
                    ],
                },
                selection: vec![("mood".into(), "Four".into())],
                time: 1.0,
            }
        }

        fn frame(&mut self, loading: bool) -> Vec<egui::Shape> {
            fn flatten(shape: egui::Shape, into: &mut Vec<egui::Shape>) {
                match shape {
                    egui::Shape::Vec(shapes) => {
                        for shape in shapes {
                            flatten(shape, into);
                        }
                    }
                    shape => into.push(shape),
                }
            }
            self.time += FRAME;
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, SCREEN)),
                time: Some(self.time),
                ..Default::default()
            };
            let mut output = self.ctx.run_ui(input, |ui| {
                let view = View {
                    language: Language::English,
                    settings: (!loading).then_some(&self.settings),
                    icons: &self.icons,
                    loading,
                    error: None,
                };
                show(ui.ctx(), view, &mut self.selection);
            });
            output.textures_delta.clear();
            let mut shapes = Vec::new();
            for clipped in output.shapes {
                flatten(clipped.shape, &mut shapes);
            }
            shapes
        }

        fn frames(&mut self, loading: bool, count: usize) -> Vec<Vec<egui::Shape>> {
            (0..count).map(|_| self.frame(loading)).collect()
        }
    }

    /// The dialog itself: the largest rounded rectangle.
    fn dialog(shapes: &[egui::Shape]) -> egui::Rect {
        shapes
            .iter()
            .filter_map(|shape| match shape {
                egui::Shape::Rect(rect)
                    if rect.corner_radius.nw == 20 && rect.blur_width == 0.0 =>
                {
                    Some(rect.rect)
                }
                _ => None,
            })
            .max_by(|a, b| a.area().total_cmp(&b.area()))
            .expect("the dialog")
    }

    /// Where a text is and how strongly it shows.
    fn text(shapes: &[egui::Shape], wanted: &str) -> Option<(egui::Pos2, f32)> {
        shapes.iter().find_map(|shape| match shape {
            egui::Shape::Text(text) if text.galley.text() == wanted => {
                let color = text.galley.rows[0].row.visuals.mesh.vertices[0].color;
                Some((text.pos, f32::from(color.a()) / 255.0))
            }
            _ => None,
        })
    }

    #[test]
    fn the_dialog_grows_from_its_middle_when_the_settings_come() {
        let mut opened = Opened::new();
        let waiting = opened.frames(true, 60).pop().unwrap();
        let small = dialog(&waiting);
        assert!(text(&waiting, "Loading VK settings…").is_some());
        let frames = opened.frames(false, 60);
        // The frame they came in still looks like the ones before it.
        assert_eq!(dialog(&frames[0]), small);
        assert!(text(&frames[0], "One").is_none_or(|one| one.1 == 0.0));
        let mut before = small;
        for shapes in &frames {
            let now = dialog(shapes);
            assert!(
                (now.center() - before.center()).abs().max_elem() <= 1.0
                    && (now.center() - SCREEN.to_pos2() * 0.5).abs().max_elem() <= 1.0,
                "{now:?} after {before:?}"
            );
            assert!(now.expand(0.6).contains_rect(before), "it only grows");
            assert!(now.height() - before.height() < 40.0, "in small steps");
            before = now;
        }
        assert!(before.height() > small.height() + 150.0);
        // It ends up as if the settings had been there from the start.
        let mut ready = Opened::new();
        let ready = ready.frames(false, 30).pop().unwrap();
        let last = frames.last().unwrap();
        assert_eq!(dialog(last), dialog(&ready));
        for label in ["MOOD", "One", "Six", "KNOWN", "Foreign", "Apply", "Reset"] {
            assert!(text(last, label).is_some(), "{label}");
            assert_eq!(text(last, label), text(&ready, label), "{label}");
        }
        assert!(text(last, "Loading VK settings…").is_none());
    }

    #[test]
    fn options_appear_one_after_another_and_rise_to_their_places() {
        let mut opened = Opened::new();
        opened.frames(true, 60);
        let frames = opened.frames(false, 70);
        let half = |label: &str| {
            frames
                .iter()
                .position(|shapes| text(shapes, label).is_some_and(|text| text.1 > 0.4))
                .unwrap_or_else(|| panic!("{label}"))
        };
        assert!(half("One") < half("Two") && half("Two") < half("Five"));
        assert!(half("One") < half("Known") && half("Known") < half("Local"));
        assert!(half("Five") < 40, "all are there soon");
        for label in ["One", "Foreign"] {
            let top = |shapes: &Vec<egui::Shape>| dialog(shapes).top();
            let path: Vec<(f32, f32)> = frames
                .iter()
                .filter_map(|shapes| {
                    let (pos, shown) = text(shapes, label)?;
                    Some((pos.y - top(shapes), shown))
                })
                .collect();
            let last = path[path.len() - 1];
            assert!(path[0].0 > last.0 + 2.0, "{label} comes from below");
            for pair in path.windows(2) {
                assert!(pair[1].0 <= pair[0].0 + 0.6 && pair[1].1 >= pair[0].1 - 0.01);
            }
        }
        // Closed and opened again: it loads and appears anew.
        let input = egui::RawInput {
            time: Some(opened.time + FRAME),
            ..Default::default()
        };
        opened.ctx.run_ui(input, |_| {}).textures_delta.clear();
        opened.time += FRAME;
        let again = opened.frames(true, 2).pop().unwrap();
        assert!(text(&again, "One").is_none());
        opened.frames(false, 1);
        let shapes = opened.frame(false);
        assert!(text(&shapes, "One").is_none_or(|one| one.1 < 0.5));
    }

    #[test]
    fn a_picture_that_comes_after_its_tile_fades_in() {
        let mut opened = Opened::new();
        opened.frames(false, 30);
        opened.icons.seed_for_test(
            &opened.ctx,
            "https://images.example.test/Four.json",
            egui::ColorImage::filled([16, 16], Color32::WHITE),
            Some([Color32::RED; 3]),
            5.0,
        );
        let id = opened
            .icons
            .get("https://images.example.test/Four.json")
            .unwrap()
            .texture
            .id();
        let strength: Vec<u8> = opened
            .frames(false, 40)
            .iter()
            .map(|shapes| {
                shapes
                    .iter()
                    .find_map(|shape| match shape {
                        egui::Shape::Rect(rect) if rect.fill_texture_id() == id => {
                            Some(rect.fill.a())
                        }
                        egui::Shape::Mesh(mesh) if mesh.texture_id == id => {
                            Some(mesh.vertices[0].color.a())
                        }
                        _ => None,
                    })
                    .unwrap_or(0)
            })
            .collect();
        assert!(strength[0] < 40, "{strength:?}");
        assert!(strength.windows(2).all(|pair| pair[0] <= pair[1]));
        assert_eq!(strength[39], 255);
    }

    #[test]
    fn mood_row_gap_justifies_five_tiles_flush_with_modal_edges() {
        let widths = [MOOD_TILE_BOX; 5];
        let gap = mood_row_gap(&widths, MODAL_WIDTH);
        let total = widths.iter().sum::<f32>() + gap * 4.0;
        assert!((total - MODAL_WIDTH).abs() < 1e-4);
        assert_eq!(mood_row_gap(&widths, 360.0), MOOD_TILE_GAP);
        assert_eq!(
            mood_row_gap(&[MOOD_TILE_BOX; 2], MODAL_WIDTH),
            MOOD_TILE_GAP
        );
    }

    #[test]
    fn modal_width_leaves_next_mood_card_peeking_when_overflowing() {
        let make = |count: usize| MixSettings {
            mix_id: "common".into(),
            title: "Configure VK Mix".into(),
            subtitle: String::new(),
            categories: vec![MixCategory {
                id: "vibes".into(),
                title: "Mood".into(),
                pictured: true,
                options: (0..count)
                    .map(|index| MixOption {
                        id: format!("m{index}"),
                        title: format!("Mood {index}"),
                        selected: false,
                        icon_url: Some(format!("https://images.example.test/m{index}.json")),
                    })
                    .collect(),
            }],
        };
        let five = make(5);
        let six = make(6);
        assert_eq!(modal_width(1000.0, None), MODAL_WIDTH);
        assert_eq!(modal_width(1000.0, Some(&five)), MODAL_WIDTH);
        // Six moods widen the modal to 5 full cards + 40 pt peek of the 6th.
        let wide = modal_width(1000.0, Some(&six));
        assert_eq!(wide, MODAL_OVERFLOW_WIDTH);
        let sixth_left = 5.0 * MOOD_TILE_PITCH;
        assert_eq!(wide - sixth_left, MOOD_PEEK_WIDTH);
        // Narrower windows snap to fewer full cards plus the same peek.
        let narrow = modal_width(533.0, Some(&six));
        assert_eq!(narrow, 4.0 * MOOD_TILE_PITCH + MOOD_PEEK_WIDTH);
        assert_eq!(narrow - 4.0 * MOOD_TILE_PITCH, MOOD_PEEK_WIDTH);
        // Five moods also keep a peek when the window is narrower than all five.
        let narrow_five = modal_width(448.0, Some(&five));
        assert_eq!(narrow_five, 3.0 * MOOD_TILE_PITCH + MOOD_PEEK_WIDTH);
    }
}
