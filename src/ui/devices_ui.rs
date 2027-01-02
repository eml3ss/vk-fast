//! The list of the user's other devices over the player: what each plays, its
//! controls, and the code two devices are paired by. It only shows; the
//! application does what it returns (`app::remote_app`).
use crate::{
    audio::play_order::RepeatMode,
    covers::cover_art::CoverCache,
    i18n::Language,
    ui::{
        icons::{self, Icon},
        seek_bar, speaker, spinner, theme,
    },
};
use eframe::egui::{self, Align, FontId, Layout, Rect, RichText, Sense, Vec2, pos2, vec2};
use std::time::{Duration, Instant};
use vk_fast_core::remote::{Command, Kind, Now, Pairing, Peer, Track};

pub const WIDTH: f32 = 300.0;
const COVER: f32 = 44.0;
/// Between one device and the next, with a line in the middle.
const BETWEEN: f32 = 14.0;
/// How often a dragged volume is told.
const VOLUME_PAUSE: Duration = Duration::from_millis(60);
/// How long a device may take to say that it did what was asked, before what
/// it says is shown again.
const ANSWER: Duration = Duration::from_secs(1);

#[derive(Debug)]
pub enum Action {
    /// The music plays there from now on; none is this computer.
    Choose(Option<String>),
    Pair(String),
    Confirm(String),
    Refuse(String),
    Send(String, Command),
}

/// What of this computer the list shows.
pub struct Here {
    /// The device the music plays on, when it is not this one.
    pub chosen: Option<String>,
    pub playing: bool,
    pub track: bool,
}

/// What the user set and the device has not answered yet: without it a knob
/// would jump back for a moment.
#[derive(Default)]
pub struct Held {
    /// Where the knob of a device's track is dragged to.
    dragged: Option<(String, f64)>,
    sought: Option<(String, f64, Instant)>,
    volume: Option<Volume>,
}

struct Volume {
    id: String,
    value: f32,
    sent: Option<f32>,
    at: Instant,
}

pub fn kind_icon(kind: Kind) -> Icon {
    match kind {
        Kind::Phone => Icon::Phone,
        Kind::Computer | Kind::Other => Icon::Computer,
    }
}

pub fn show(
    ui: &mut egui::Ui,
    covers: &mut CoverCache,
    language: Language,
    here: &Here,
    peers: &[Peer],
    searching: bool,
    held: &mut Held,
) -> Option<Action> {
    let t = |ru, en| language.text(ru, en);
    ui.set_width(WIDTH);
    ui.spacing_mut().item_spacing = vec2(8.0, 0.0);
    let font = FontId::new(16.0, theme::semibold());
    let heading = ui.add(
        egui::Label::new(RichText::new(t("Устройства", "Devices")).font(font.clone()))
            .selectable(false),
    );
    spinner::beside_title(
        ui,
        heading.rect.right_center() + vec2(8.0, 0.0),
        font,
        spinner::late(ui, "devices", searching),
    );
    ui.add_space(10.0);
    if peers.is_empty() {
        muted(
            ui,
            t(
                "Откройте VK Fast на другом устройстве в этой же сети и включите там управление по локальной сети.",
                "Open VK Fast on another device of this network and turn on local network control there.",
            ),
        );
        return None;
    }
    let mut action = None;
    let choice = peers.iter().any(|peer| peer.paired);
    if choice {
        let own = here.chosen.is_none();
        let state = if !own || !here.track {
            t("Ничего не играет", "Nothing is playing")
        } else if here.playing {
            t("Играет", "Playing")
        } else {
            t("На паузе", "Paused")
        };
        let row = Row {
            icon: Icon::Computer,
            name: t("Этот компьютер", "This computer"),
            state,
            playing: own && here.playing,
            chosen: own,
            choice: !own,
        };
        if ui.push_id("here", |ui| row.show(ui, language, 0.0)).inner {
            action = Some(Action::Choose(None));
        }
    }
    for (index, peer) in peers.iter().enumerate() {
        if choice || index > 0 {
            let (line, _) = ui.allocate_exact_size(vec2(WIDTH, BETWEEN * 2.0), Sense::hover());
            let stroke = ui.visuals().widgets.noninteractive.bg_stroke;
            ui.painter().hline(line.x_range(), line.center().y, stroke);
        }
        ui.push_id(&peer.id, |ui| {
            let chosen = here.chosen.as_ref() == Some(&peer.id);
            action = device(ui, covers, language, peer, chosen, held).or(action.take());
        });
    }
    action
}

fn muted(ui: &mut egui::Ui, text: &str) {
    ui.add(
        egui::Label::new(RichText::new(text).small().color(theme::muted()))
            .wrap()
            .selectable(false),
    );
}

fn state_text(language: Language, peer: &Peer) -> &'static str {
    let t = |ru, en| language.text(ru, en);
    match &peer.now {
        _ if !peer.paired => t("Не связано с этим", "Not paired with this one"),
        _ if !peer.online => t("Не в сети", "Offline"),
        Some(now) if now.track.is_some() && now.playing => t("Играет", "Playing"),
        Some(now) if now.track.is_some() => t("На паузе", "Paused"),
        _ => t("Ничего не играет", "Nothing is playing"),
    }
}

/// A device's line: its sign, its name, what it does, and a tick when the
/// music plays there.
struct Row<'a> {
    icon: Icon,
    name: &'a str,
    state: &'a str,
    playing: bool,
    chosen: bool,
    /// The music can be moved there.
    choice: bool,
}

impl Row<'_> {
    /// Leaves `room` at its end. Returns whether it was chosen.
    fn show(&self, ui: &mut egui::Ui, language: Language, room: f32) -> bool {
        let width = (ui.available_width() - room).max(1.0);
        let sense = if self.choice {
            Sense::click()
        } else {
            Sense::hover()
        };
        let (rect, mut response) = ui.allocate_exact_size(vec2(width, 36.0), sense);
        if self.choice {
            let label = self.name;
            response
                .widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, label));
            if response.hovered() || response.has_focus() {
                ui.painter().rect_filled(
                    rect.expand2(vec2(6.0, 5.0)),
                    10.0,
                    ui.visuals().widgets.hovered.weak_bg_fill,
                );
            }
            response = response
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .on_hover_text(language.text("Играть на этом устройстве", "Play on this device"));
        }
        let sign = Rect::from_min_size(rect.min, Vec2::splat(36.0));
        ui.painter()
            .circle_filled(sign.center(), 18.0, theme::selected());
        let color = if self.playing || self.chosen {
            theme::accent()
        } else {
            theme::strong()
        };
        let place = Rect::from_center_size(sign.center(), Vec2::splat(20.0));
        icons::paint(ui.painter(), place, self.icon, color);
        let mut names = rect.with_min_x((sign.right() + 8.0).min(rect.right()));
        if self.chosen {
            let center = pos2(rect.right() - 10.0, rect.center().y);
            let tick = Rect::from_center_size(center, Vec2::splat(20.0));
            icons::paint(ui.painter(), tick, Icon::Check, theme::accent());
            names.max.x = (tick.left() - 8.0).max(names.min.x);
        }
        two_lines(ui, names, self.name, self.state);
        response.clicked()
    }
}

fn device(
    ui: &mut egui::Ui,
    covers: &mut CoverCache,
    language: Language,
    peer: &Peer,
    chosen: bool,
    held: &mut Held,
) -> Option<Action> {
    let t = |ru, en| language.text(ru, en);
    let mut action = None;
    let pairable = peer.online && !peer.paired;
    ui.horizontal(|ui| {
        let label = t("Связать", "Pair");
        let button = if pairable && peer.pairing.is_none() {
            button_width(ui, label)
        } else {
            0.0
        };
        let row = Row {
            icon: kind_icon(peer.kind),
            name: if peer.name.is_empty() {
                t("Устройство", "Device")
            } else {
                &peer.name
            },
            state: state_text(language, peer),
            playing: peer.now.as_ref().is_some_and(|now| now.playing),
            chosen,
            choice: peer.paired && peer.online && !chosen,
        };
        let room = if button > 0.0 { button + 8.0 } else { 0.0 };
        if row.show(ui, language, room) {
            action = Some(Action::Choose(Some(peer.id.clone())));
        }
        if button > 0.0
            && ui
                .add_sized([button, 32.0], egui::Button::new(label))
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .clicked()
        {
            action = Some(Action::Pair(peer.id.clone()));
        }
    });
    if let Some(pairing) = &peer.pairing {
        ui.add_space(10.0);
        action = pair(ui, language, peer, pairing).or(action);
    // The player itself controls the chosen one.
    } else if let Some(now) = peer
        .now
        .as_ref()
        .filter(|_| peer.paired && peer.online && !chosen)
        && let Some(track) = &now.track
    {
        ui.add_space(10.0);
        action = controls(ui, covers, language, &peer.id, now, track, held).or(action);
    }
    action
}

fn button_width(ui: &egui::Ui, label: &str) -> f32 {
    let font = egui::TextStyle::Button.resolve(ui.style());
    let text = ui
        .painter()
        .layout_no_wrap(label.to_owned(), font, theme::strong());
    text.size().x.ceil() + 24.0
}

/// A name and what is said of it, in the middle of `rect`.
fn two_lines(ui: &egui::Ui, rect: Rect, title: &str, under: &str) {
    let small = egui::TextStyle::Small.resolve(ui.style());
    let lay = |text: &str, font: FontId, color| {
        let mut job = egui::text::LayoutJob::simple_singleline(text.to_owned(), font, color);
        job.wrap = egui::text::TextWrapping::truncate_at_width(rect.width());
        ui.painter().layout_job(job)
    };
    let title = lay(
        title,
        FontId::new(14.0, theme::semibold()),
        ui.visuals().text_color(),
    );
    let under = lay(under, small, theme::muted());
    let height = title.size().y + 1.0 + under.size().y;
    let top = rect.center().y - height * 0.5;
    let bottom = top + height - under.size().y;
    ui.painter()
        .galley(pos2(rect.left(), top), title, theme::strong());
    ui.painter()
        .galley(pos2(rect.left(), bottom), under, theme::muted());
}

fn pair(ui: &mut egui::Ui, language: Language, peer: &Peer, pairing: &Pairing) -> Option<Action> {
    let t = |ru, en| language.text(ru, en);
    let Pairing::Code {
        code, confirmed, ..
    } = pairing
    else {
        muted(ui, t("Связываем…", "Pairing…"));
        return None;
    };
    let shown = match code.split_at_checked(3) {
        Some((first, last)) => format!("{first} {last}"),
        None => code.clone(),
    };
    ui.vertical_centered(|ui| {
        ui.add(
            egui::Label::new(
                RichText::new(shown)
                    .size(28.0)
                    .family(theme::semibold())
                    .color(theme::strong()),
            )
            .selectable(false),
        );
    });
    ui.add_space(6.0);
    muted(
        ui,
        if *confirmed {
            t(
                "Теперь подтвердите код на другом устройстве.",
                "Now confirm the code on the other device.",
            )
        } else {
            t(
                "На другом устройстве должен быть этот же код. Связанные устройства видят, что играет, и управляют друг другом.",
                "The other device must show the same code. Paired devices see what is playing and control each other.",
            )
        },
    );
    ui.add_space(10.0);
    let mut action = None;
    ui.horizontal(|ui| {
        let width = if *confirmed {
            WIDTH
        } else {
            (WIDTH - ui.spacing().item_spacing.x) * 0.5
        };
        if !*confirmed {
            let same = egui::Button::new(theme::on_primary_text(t("Совпадает", "It matches")))
                .fill(theme::primary());
            if ui
                .add_sized([width, 34.0], same)
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .clicked()
            {
                action = Some(Action::Confirm(peer.id.clone()));
            }
        }
        if ui
            .add_sized([width, 34.0], egui::Button::new(t("Отмена", "Cancel")))
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .clicked()
        {
            action = Some(Action::Refuse(peer.id.clone()));
        }
    });
    action
}

fn controls(
    ui: &mut egui::Ui,
    covers: &mut CoverCache,
    language: Language,
    id: &str,
    now: &Now,
    track: &Track,
    held: &mut Held,
) -> Option<Action> {
    let t = |ru, en| language.text(ru, en);
    let mut command = None;
    ui.horizontal(|ui| {
        covers.show(ui, track.cover_url.as_deref(), COVER);
        let (names, _) =
            ui.allocate_exact_size(vec2(ui.available_width().max(1.0), COVER), Sense::hover());
        two_lines(ui, names, &track.title, &track.artist);
    });
    ui.add_space(8.0);
    if track.duration > 0
        && let Some(position) = position_row(ui, language, id, now, track, held)
    {
        command = Some(Command::Seek {
            track: track.id.clone(),
            position,
        });
    }
    ui.add_space(4.0);
    let (row, _) = ui.allocate_exact_size(vec2(WIDTH, 38.0), Sense::hover());
    // Five buttons and the gaps between them.
    let buttons = Rect::from_center_size(row.center(), vec2(38.0 * 5.0 + 8.0 * 4.0, 38.0));
    ui.scope_builder(
        egui::UiBuilder::new()
            .id_salt("transport")
            .max_rect(buttons)
            .layout(Layout::left_to_right(Align::Center)),
        |ui| {
            let shuffle = t("Перемешивание", "Shuffle");
            if icons::toggle_button_sized(ui, Icon::Shuffle, shuffle, true, now.shuffle, 38.0)
                .clicked()
            {
                command = Some(Command::Shuffle(!now.shuffle));
            }
            let previous = t("Предыдущий трек", "Previous track");
            if icons::compact_button(ui, Icon::Previous, previous, true, false).clicked() {
                command = Some(Command::Previous);
            }
            let (icon, label, ask) = if now.playing {
                (Icon::Pause, t("Пауза", "Pause"), Command::Pause)
            } else {
                (Icon::Play, t("Воспроизвести", "Play"), Command::Play)
            };
            if icons::compact_button(ui, icon, label, true, true).clicked() {
                command = Some(ask);
            }
            let next = t("Следующий трек", "Next track");
            if icons::compact_button(ui, Icon::Next, next, true, false).clicked() {
                command = Some(Command::Next);
            }
            let (icon, following) = match now.repeat {
                RepeatMode::Off => (Icon::Loop, RepeatMode::All),
                RepeatMode::All => (Icon::Loop, RepeatMode::One),
                RepeatMode::One => (Icon::LoopOne, RepeatMode::Off),
            };
            let on = now.repeat != RepeatMode::Off;
            if icons::toggle_button_sized(ui, icon, t("Повтор", "Loop"), true, on, 38.0).clicked()
            {
                command = Some(Command::Repeat(following));
            }
        },
    );
    if let Some(volume) = now.volume {
        ui.add_space(4.0);
        if let Some(volume) = volume_row(ui, language, id, volume, held) {
            command = Some(Command::Volume(volume));
        }
    }
    command.map(|command| Action::Send(id.to_owned(), command))
}

/// The place in the track between its two times. Returns where to go.
fn position_row(
    ui: &mut egui::Ui,
    language: Language,
    id: &str,
    now: &Now,
    track: &Track,
    held: &mut Held,
) -> Option<f64> {
    let duration = f64::from(track.duration);
    let mut position = now.position;
    if let Some((of, sought, at)) = &held.sought
        && *of == track.id
    {
        let passed = at.elapsed();
        let here = sought
            + if now.playing {
                passed.as_secs_f64()
            } else {
                0.0
            };
        if passed < ANSWER && (here - position).abs() > 1.0 {
            position = here.min(duration);
            ui.ctx().request_repaint_after(Duration::from_millis(50));
        } else {
            held.sought = None;
        }
    }
    let (row, _) = ui.allocate_exact_size(vec2(WIDTH, seek_bar::CONTROL_HEIGHT), Sense::hover());
    let small = egui::TextStyle::Small.resolve(ui.style());
    let total = crate::app::time_label(duration);
    let slot = ui
        .painter()
        .layout_no_wrap(total.clone(), small.clone(), theme::muted())
        .size()
        .x
        .ceil()
        + 8.0;
    let bar = row.shrink2(vec2(slot, 0.0));
    let mut dragged = held
        .dragged
        .take_if(|(of, _)| of == id)
        .map(|(_, position)| position);
    let mut shown = dragged.unwrap_or(position);
    let response = ui
        .scope_builder(
            egui::UiBuilder::new()
                .id_salt(("position", id, &track.id))
                .max_rect(bar)
                .layout(Layout::left_to_right(Align::Center)),
            |ui| {
                seek_bar::show(
                    ui,
                    &mut shown,
                    seek_bar::Progress {
                        duration,
                        width: bar.width(),
                        label: language.text("Позиция воспроизведения", "Playback position"),
                        loading: false,
                        dimmed: false,
                    },
                )
            },
        )
        .inner;
    for (at, align, text) in [
        (
            row.left_center(),
            egui::Align2::LEFT_CENTER,
            crate::app::time_label(shown),
        ),
        (row.right_center(), egui::Align2::RIGHT_CENTER, total),
    ] {
        ui.painter()
            .text(at, align, text, small.clone(), theme::muted());
    }
    let target = crate::app::seek_commit(&mut dragged, shown, duration, &response);
    held.dragged = dragged
        .map(|position| (id.to_owned(), position))
        .or(held.dragged.take());
    if let Some(target) = target {
        held.sought = Some((track.id.clone(), target, Instant::now()));
    }
    target
}

/// The device's own volume. Returns what to set it to, a few times a second
/// while it is dragged.
fn volume_row(
    ui: &mut egui::Ui,
    language: Language,
    id: &str,
    volume: f32,
    held: &mut Held,
) -> Option<f32> {
    let label = language.text("Громкость", "Volume");
    let answered = |set: &Volume| set.sent == Some(set.value) && set.at.elapsed() >= ANSWER;
    if held
        .volume
        .as_ref()
        .is_some_and(|set| set.id == id && answered(set))
    {
        held.volume = None;
    }
    let own = held.volume.as_ref().filter(|set| set.id == id);
    let mut value = own.map_or(volume, |set| set.value);
    let (row, _) = ui.allocate_exact_size(vec2(WIDTH, 28.0), Sense::hover());
    let icon = Rect::from_center_size(row.left_center() + vec2(10.0, 0.0), Vec2::splat(20.0));
    icons::paint(
        ui.painter(),
        icon,
        speaker::icon(ui.ctx(), ui.id().with("speaker"), value),
        theme::muted(),
    );
    let bar = Rect::from_min_max(pos2(icon.right() + 8.0, row.top()), row.max);
    let response = ui
        .scope_builder(
            egui::UiBuilder::new()
                .id_salt(("volume", id))
                .max_rect(bar)
                .layout(Layout::left_to_right(Align::Center)),
            |ui| seek_bar::volume(ui, &mut value, bar.width(), label),
        )
        .inner;
    let now = Instant::now();
    if response.changed() {
        let before = held.volume.take().filter(|set| set.id == id);
        held.volume = Some(Volume {
            id: id.to_owned(),
            value,
            sent: before.as_ref().and_then(|set| set.sent),
            // When the last one was told.
            at: before.map_or(now.checked_sub(VOLUME_PAUSE).unwrap_or(now), |set| set.at),
        });
    }
    let set = held.volume.as_mut().filter(|set| set.id == id)?;
    if set.sent == Some(set.value) {
        ui.ctx().request_repaint_after(ANSWER);
        return None;
    }
    let passed = now.duration_since(set.at);
    if passed < VOLUME_PAUSE {
        ui.ctx().request_repaint_after(VOLUME_PAUSE - passed);
        return None;
    }
    (set.sent, set.at) = (Some(set.value), now);
    ui.ctx().request_repaint_after(ANSWER);
    Some(set.value)
}
