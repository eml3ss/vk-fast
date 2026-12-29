use super::*;
use crate::ui::spinner::Spinner;

impl MusicApp {
    /// Read the system link handler, or turn it on or off first. Runs when
    /// Settings open and on the switch, off the UI thread.
    pub(super) fn start_link_handler_job(&mut self, ctx: &egui::Context, enable: Option<bool>) {
        // Tests never read or change the system's link handlers.
        if cfg!(test) || self.link_handler_pending.is_some() {
            return;
        }
        let (sender, receiver) = mpsc::sync_channel(1);
        let ctx = self.repaint_target.with_context(ctx);
        self.workers.retain(|worker| !worker.is_finished());
        match thread::Builder::new()
            .name("vk-link-handler".into())
            .spawn(move || {
                let result = enable.map(|enable| {
                    if enable {
                        crate::platform::link_router::enable()
                    } else {
                        crate::platform::link_router::disable()
                    }
                });
                let _ = sender.send((result, crate::platform::link_router::status()));
                ctx.request_repaint();
            }) {
            Ok(worker) => {
                self.workers.push(worker);
                self.link_handler_pending = Some(receiver);
            }
            Err(_) => {
                self.link_handler_error = Some(crate::platform::link_router::RouterError::System)
            }
        }
    }

    pub(super) fn poll_link_handler(&mut self) {
        let Some(receiver) = &self.link_handler_pending else {
            return;
        };
        match receiver.try_recv() {
            Ok((result, status)) => {
                self.link_handler_pending = None;
                if let Some(result) = result {
                    self.link_handler_error = result.err();
                }
                self.link_handler = Some(status);
            }
            Err(mpsc::TryRecvError::Empty) => {}
            Err(mpsc::TryRecvError::Disconnected) => {
                self.link_handler_pending = None;
                self.link_handler_error = Some(crate::platform::link_router::RouterError::System);
            }
        }
    }

    /// Take links sent by later launches and open the newest one as soon as
    /// the music session can load it.
    pub(super) fn poll_links(&mut self, ctx: &egui::Context) {
        if let Some(activation) = &self.instance_activation {
            for link in activation.take_links() {
                if let Some(target) = crate::platform::link_router::parse(&link) {
                    self.pending_link = Some(target);
                }
            }
        }
        if self.demo
            || !self
                .session
                .as_ref()
                .is_some_and(|session| session.music.is_some())
        {
            return;
        }
        let Some(target) = self.pending_link.take() else {
            return;
        };
        if let crate::platform::link_router::Target::Track(track) = target {
            self.play_linked_track(ctx, track);
            return;
        }
        // The page opens in the main window.
        self.set_mini_player(ctx, false);
        if self.lyrics.fullscreen {
            self.set_lyrics_fullscreen(ctx, false);
        }
        self.navigate_music(ctx, link_page(target));
    }

    /// A track link plays the track itself, as its own one-track queue.
    pub(super) fn play_linked_track(
        &mut self,
        ctx: &egui::Context,
        link: crate::platform::link_router::TrackLink,
    ) {
        if let Some(request) = self.link_track.take() {
            request.canceled.store(true, Ordering::Release);
        }
        let Some(session) = &self.session else { return };
        let Some(client) = session.music.clone() else {
            return;
        };
        let owner = session.profile.id;
        let canceled = Arc::new(AtomicBool::new(false));
        let worker_cancel = canceled.clone();
        let (sender, receiver) = mpsc::sync_channel(1);
        let ctx = self.repaint_target.with_context(ctx);
        self.workers.retain(|worker| !worker.is_finished());
        match thread::Builder::new()
            .name("vk-link-track".into())
            .spawn(move || {
                let result = client.linked_track(
                    owner,
                    link.key,
                    link.access_key.as_deref(),
                    &worker_cancel,
                );
                let _ = sender.send(result);
                ctx.request_repaint();
            }) {
            Ok(worker) => {
                self.workers.push(worker);
                self.link_track = Some(LinkTrackRequest { canceled, receiver });
            }
            Err(_) => self.track_menu_error = Some(ApiError::Network),
        }
    }

    pub(super) fn poll_link_track(&mut self, ctx: &egui::Context) {
        let Some(request) = &self.link_track else {
            return;
        };
        let result = match request.receiver.try_recv() {
            Ok(result) => result,
            Err(mpsc::TryRecvError::Empty) => return,
            Err(mpsc::TryRecvError::Disconnected) => Err(ApiError::Network),
        };
        self.link_track = None;
        match result {
            Ok(track) => {
                let origin = format!("link:{}_{}", track.owner_id, track.id);
                self.leave_mix();
                self.start_queue_from(ctx, vec![track], origin);
            }
            Err(ApiError::Canceled) => {}
            Err(error) => self.track_menu_error = Some(error),
        }
    }

    pub(super) fn link_handler_settings(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        use crate::platform::link_router::RouterError;
        let language = self.language;
        let t = |ru, en| language.text(ru, en);
        let busy = self.link_handler_pending.is_some();
        let status = self.link_handler.clone();
        let mut enabled = status.as_ref().is_some_and(|status| status.enabled);
        ui.horizontal(|ui| {
            let changed = ui
                .add_enabled_ui(status.is_some() && !busy, |ui| {
                    theme::switch(
                        ui,
                        &mut enabled,
                        t(
                            "Открывать ссылки VK Музыки в VK Fast",
                            "Open VK Music links in VK Fast",
                        ),
                    )
                    .changed()
                })
                .inner;
            if changed {
                self.link_handler_error = None;
                self.start_link_handler_job(ctx, Some(enabled));
            }
            if busy {
                ui.add(Spinner::new().size(14.0));
            }
        });
        let browser = status
            .as_ref()
            .and_then(|status| status.browser.clone())
            .map_or_else(
                || t("в браузере", "in your browser").to_owned(),
                |browser| format!("{} {browser}", t("в", "in")),
            );
        ui.label(
            RichText::new(format!(
                "{} {browser}.",
                t(
                    "Треки, альбомы, плейлисты и исполнители по ссылкам из других приложений откроются здесь, остальные ссылки —",
                    "Tracks, albums, playlists and artists linked from other apps open here; other links open",
                )
            ))
            .small()
            .color(theme::muted()),
        );
        if status
            .as_ref()
            .is_some_and(|status| status.enabled && !status.active)
        {
            ui.label(
                RichText::new(t(
                    "Осталось выбрать VK Fast для ссылок HTTP и HTTPS в параметрах Windows.",
                    "Now choose VK Fast for HTTP and HTTPS links in Windows Settings.",
                ))
                .small()
                .color(theme::muted()),
            );
            if ui
                .button(t("Открыть параметры Windows", "Open Windows Settings"))
                .clicked()
            {
                crate::platform::file_manager::in_background(|| {
                    let _ = open::that("ms-settings:defaultapps?registeredAppUser=VK%20Fast");
                });
            }
        }
        if let Some(error) = &self.link_handler_error {
            ui.colored_label(
                theme::error(),
                match error {
                    RouterError::NoBrowser => t(
                        "Не найден браузер по умолчанию, которому VK Fast передавал бы остальные ссылки.",
                        "No default browser was found to receive the other links.",
                    ),
                    RouterError::UnsupportedPath => t(
                        "Путь к VK Fast содержит символы, которые нельзя записать в настройки системы.",
                        "The path to VK Fast contains characters the system settings cannot store.",
                    ),
                    RouterError::System => t(
                        "Не удалось изменить обработчик ссылок в системе.",
                        "Could not change the system's link handler.",
                    ),
                },
            );
        }
    }
}
