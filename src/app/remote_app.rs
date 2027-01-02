//! Control over the local network (`vk_fast_core::remote`): the user's other
//! devices do here what the system's media keys do, and are told the same.
use super::*;
use crate::platform::system_media::{Command as MediaCommand, Snapshot, Status};
use crate::ui::devices_ui::{self, Action, Held, Here};
use std::io;
use vk_fast_core::remote::{Command, Kind, Now, Pairing, Peer, Remote, Track as RemoteTrack};

#[cfg(test)]
pub(super) mod tests;

/// How often the open list moves on in a track that plays elsewhere.
const LIST_WAKE: Duration = Duration::from_millis(250);

#[derive(Default)]
pub(super) struct State {
    enabled: bool,
    save_failed: bool,
    pub(super) service: Option<Remote>,
    /// It reads its file and opens its port away from the window's thread.
    starting: Option<Receiver<io::Result<Remote>>>,
    failed: bool,
    open: bool,
    held: Held,
    /// The device whose code the list was opened for.
    asked: Option<String>,
    /// The device the music plays on, when it is not this computer.
    pub(super) elsewhere: Option<elsewhere::Elsewhere>,
}

impl State {
    pub(super) fn new(enabled: bool) -> Self {
        Self {
            enabled,
            ..Self::default()
        }
    }

    pub(super) fn enabled(&self) -> bool {
        self.enabled
    }

    pub(super) fn detach(&mut self) {
        self.starting = None;
        self.service = None;
    }
}

fn popup_id() -> egui::Id {
    egui::Id::new("devices-popup")
}

/// Shows the list of devices, or hides it.
pub(super) fn open_list(ctx: &egui::Context) {
    egui::Popup::toggle_id(ctx, popup_id());
}

/// The computer's own name, as its owner gave it.
fn own_name() -> String {
    let name = gethostname::gethostname().to_string_lossy().into_owned();
    let name = name.strip_suffix(".local").unwrap_or(&name).trim();
    if name.is_empty() || name == "localhost" {
        "VK Fast".to_owned()
    } else {
        name.to_owned()
    }
}

fn start(wake: RepaintTarget) -> Receiver<io::Result<Remote>> {
    let (sender, receiver) = mpsc::sync_channel(1);
    let _ = thread::Builder::new()
        .name("vk-remote-start".into())
        .spawn(move || {
            let waking = wake.clone();
            let started = crate::storage::app_paths::state_dir().and_then(|folder| {
                let file = folder.join("devices.json");
                Remote::start(&own_name(), Kind::Computer, &file, move || {
                    waking.request_repaint();
                })
            });
            // Not wanted any more: dropped here.
            let _ = sender.send(started);
            wake.request_repaint();
        });
    receiver
}

/// What another device is told of the track here, `key` of VK's. A cover from
/// this computer's own files is not for it.
fn told(snapshot: Snapshot, key: Option<(i64, i64)>) -> Now {
    Now {
        track: snapshot.track.map(|track| RemoteTrack {
            id: track.id,
            key,
            title: track.title,
            artist: track.artist,
            cover_url: track.cover_url.filter(|url| url.starts_with("https://")),
            duration: track
                .duration
                .map_or(0, |duration| duration.as_secs() as u32),
        }),
        playing: snapshot.status == Status::Playing,
        position: snapshot.position.as_secs_f64(),
        volume: Some(snapshot.volume as f32),
        shuffle: snapshot.shuffle,
        repeat: snapshot.repeat,
    }
}

/// The media command that does the same; the others are about the queue.
fn asked_for(command: Command) -> Option<MediaCommand> {
    Some(match command {
        Command::Play => MediaCommand::Play,
        Command::Pause => MediaCommand::Pause,
        Command::Next => MediaCommand::Next,
        Command::Previous => MediaCommand::Previous,
        Command::Seek { track, position } => MediaCommand::SetPosition {
            position: Duration::try_from_secs_f64(position).unwrap_or_default(),
            track_id: Some(track),
        },
        Command::Volume(volume) => MediaCommand::SetVolume(f64::from(volume)),
        Command::Shuffle(on) => MediaCommand::SetShuffle(on),
        Command::Repeat(repeat) => MediaCommand::SetRepeat(repeat),
        Command::Start(_) | Command::Upcoming(_) | Command::Tell | Command::Told(_) => {
            return None;
        }
    })
}

impl MusicApp {
    pub(super) fn poll_remote(&mut self, ctx: &egui::Context) {
        let state = &mut self.remote;
        if !state.enabled || self.demo {
            return;
        }
        if state.service.is_none() && state.starting.is_none() && !state.failed && !cfg!(test) {
            state.starting = Some(start(self.repaint_target.with_context(ctx)));
        }
        if let Some(starting) = &state.starting {
            match starting.try_recv() {
                Ok(Ok(service)) => {
                    state.service = Some(service);
                    state.starting = None;
                }
                Err(TryRecvError::Empty) => {}
                Ok(Err(_)) | Err(TryRecvError::Disconnected) => {
                    crate::diagnostics::event("remote", "not started");
                    state.failed = true;
                    state.starting = None;
                }
            }
        }
        let Some(service) = &state.service else {
            return;
        };
        let commands = service.take_commands();
        // Somebody asks to be paired: the code shows by itself, once.
        let asking = service.peers().into_iter().find_map(|peer| {
            matches!(peer.pairing, Some(Pairing::Code { theirs: true, .. })).then_some(peer.id)
        });
        if asking != state.asked {
            if asking.is_some() {
                egui::Popup::open_id(ctx, popup_id());
            }
            state.asked = asking;
        }
        for asked in commands {
            self.take_command(ctx, &asked.from, asked.command);
        }
        self.poll_elsewhere(ctx);
    }

    fn take_command(&mut self, ctx: &egui::Context, from: &str, command: Command) {
        match command {
            Command::Start(list) => self.take_start(ctx, list),
            Command::Told(list) => self.take_told(from, list),
            // Nothing plays here. Passed on, a command could go round between
            // two devices that chose each other.
            _ if self.plays_elsewhere() => {}
            Command::Upcoming(tracks) => self.take_upcoming(tracks),
            Command::Tell => {
                if let Some(list) = self.told_list()
                    && let Some(service) = &self.remote.service
                {
                    service.send(from, Command::Told(list));
                }
            }
            command => {
                if let Some(command) = asked_for(command) {
                    self.handle_system_media_command(ctx, command);
                }
            }
        }
    }

    pub(super) fn publish_remote(&mut self) {
        if let Some(service) = &self.remote.service
            && service.linked()
        {
            let mut snapshot = self.system_media_snapshot();
            if self.plays_elsewhere() || self.playing.is_none() {
                // It is that device's to tell, or only a chosen row.
                snapshot.track = None;
                snapshot.status = Status::Stopped;
                snapshot.volume = f64::from(self.player.snapshot().volume);
            }
            let key = self
                .playing
                .as_ref()
                .map(Track::key)
                .filter(|key| !crate::audio::local_music::is_local_key(*key));
            service.publish(told(snapshot, key));
        }
    }

    pub(super) fn set_remote_enabled(&mut self, enabled: bool) {
        let ctx = self.ui_context.clone();
        self.come_back(&ctx, false);
        self.remote.detach();
        self.remote = State::new(enabled);
        self.remote.save_failed = !cfg!(test) && preferences::save_local_remote(enabled).is_err();
    }

    /// The player's button with the list of devices over it.
    pub(super) fn devices_button(&mut self, ui: &mut egui::Ui) {
        let language = self.language;
        let peers = self.peers();
        let playing = peers
            .iter()
            .any(|peer| peer.now.as_ref().is_some_and(|now| now.playing));
        let here = Here {
            chosen: self.remote.elsewhere.as_ref().map(|there| there.id.clone()),
            playing: self.shows_pause(),
            track: self.playing.is_some(),
        };
        let response = icons::toggle_button_sized(
            ui,
            Icon::Devices,
            language.text("Устройства", "Devices"),
            true,
            // Lit while another device is chosen, whatever the others play.
            self.plays_elsewhere(),
            32.0,
        );
        release_pointer_focus(&response);
        let (covers, held) = (&mut self.covers, &mut self.remote.held);
        let searching = self
            .remote
            .service
            .as_ref()
            .map_or(self.remote.starting.is_some(), Remote::searching);
        let failed = self.remote.failed;
        let shown = egui::Popup::from_toggle_button_response(&response)
            .id(popup_id())
            .align(egui::RectAlign::TOP_END)
            .gap(14.0)
            .layout(Layout::top_down(Align::Min))
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .frame(
                Frame::popup(ui.style())
                    .fill(theme::surface())
                    .inner_margin(16)
                    .corner_radius(12),
            )
            .show(|ui| {
                if failed {
                    not_started(ui, language);
                    return None;
                }
                // More devices than the window has room for.
                let height = (ui.ctx().content_rect().height() - 180.0).max(200.0);
                // The list grows as something begins to play: without this it
                // would keep the height it opened with.
                ui.set_max_height(height);
                theme::scroll_area(
                    ui,
                    egui::ScrollArea::vertical()
                        .id_salt("devices")
                        .max_height(height),
                    |ui| devices_ui::show(ui, covers, language, &here, &peers, searching, held),
                )
                .inner
            });
        let open = shown.is_some();
        if open && playing {
            ui.ctx().request_repaint_after(LIST_WAKE);
        }
        if open
            && !std::mem::replace(&mut self.remote.open, open)
            && let Some(service) = &self.remote.service
        {
            service.search();
        }
        self.remote.open = open;
        if let Some(action) = shown.and_then(|shown| shown.inner) {
            let ctx = ui.ctx().clone();
            self.handle_device_action(&ctx, action);
        }
    }

    pub(super) fn peers(&self) -> Vec<Peer> {
        self.remote
            .service
            .as_ref()
            .map_or_else(Vec::new, Remote::peers)
    }

    fn handle_device_action(&mut self, ctx: &egui::Context, action: Action) {
        if let Action::Choose(id) = action {
            self.choose_device(ctx, id);
            return;
        }
        let Some(service) = &self.remote.service else {
            return;
        };
        match action {
            Action::Pair(id) => service.pair(&id),
            Action::Confirm(id) => service.confirm(&id),
            Action::Refuse(id) => service.refuse(&id),
            Action::Send(id, command) => service.send(&id, command),
            Action::Choose(_) => {}
        }
    }

    /// The switch, and the paired devices under it.
    pub(super) fn remote_settings(&mut self, ui: &mut egui::Ui) {
        let language = self.language;
        let t = |ru, en| language.text(ru, en);
        let mut enabled = self.remote.enabled;
        let label = t(
            "Управление по локальной сети",
            "Control over the local network",
        );
        if theme::switch(ui, &mut enabled, label).changed() {
            self.set_remote_enabled(enabled);
        }
        ui.label(
            RichText::new(t(
                "VK Fast на компьютере и на телефоне найдут друг друга в одной сети и смогут управлять воспроизведением. В плеере появится кнопка «Устройства».",
                "VK Fast on a computer and on a phone find each other in the same network and can control playback. A \"Devices\" button appears in the player.",
            ))
            .small()
            .color(theme::muted()),
        );
        if self.remote.save_failed {
            settings_app::setting_not_saved(ui, language);
        }
        if self.remote.failed {
            not_started(ui, language);
        }
        let mut forgotten = None;
        for peer in self.peers().iter().filter(|peer| peer.paired) {
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                let (icon, _) = ui.allocate_exact_size(egui::Vec2::splat(20.0), Sense::hover());
                let kind = devices_ui::kind_icon(peer.kind);
                icons::paint(ui.painter(), icon, kind, theme::muted());
                ui.label(&peer.name);
                if ui
                    .button(t("Отвязать", "Unpair"))
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .clicked()
                {
                    forgotten = Some(peer.id.clone());
                }
            });
        }
        if let Some(id) = forgotten
            && let Some(service) = &self.remote.service
        {
            service.forget(&id);
        }
    }
}

fn not_started(ui: &mut egui::Ui, language: Language) {
    ui.colored_label(
        theme::error(),
        language.text(
            "Не удалось открыть доступ в локальной сети.",
            "Could not open to the local network.",
        ),
    );
}
