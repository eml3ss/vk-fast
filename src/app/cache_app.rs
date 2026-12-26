use super::*;

impl MusicApp {
    /// The choice of how long an unplayed track stays in the audio cache.
    pub(super) fn cache_age_setting(&mut self, ui: &mut egui::Ui) {
        let language = self.language;
        let name = |days: u16| match days {
            0 => language.text("Никогда", "Never").to_owned(),
            days => match language {
                Language::Russian => format!("{days} дней"),
                Language::English => format!("{days} days"),
            },
        };
        ui.label(language.text(
            "Удалять треки, которые не слушали",
            "Remove tracks not played",
        ));
        let previous = self.cache_max_age_days;
        ui.add_enabled_ui(self.audio_cache.is_some(), |ui| {
            egui::ComboBox::from_id_salt("settings-cache-age")
                .width(200.0)
                // Every choice at once, without a scrollbar.
                .height(300.0)
                .selected_text(name(self.cache_max_age_days))
                .show_ui(ui, |ui| {
                    for days in preferences::CACHE_AGE_CHOICES {
                        ui.selectable_value(&mut self.cache_max_age_days, days, name(days));
                    }
                });
        });
        if self.cache_max_age_days != previous {
            crate::diagnostics::event(
                "settings",
                &format!("cache age days={}", self.cache_max_age_days),
            );
            self.cache_save_failed =
                preferences::save_cache_max_age_days(self.cache_max_age_days).is_err();
            // The new age applies at once; info is refreshed with it.
            self.cache_swept_at = None;
            self.sweep_audio_cache(ui.ctx());
        }
    }

    /// Remove the cached tracks left unplayed past the chosen age: at start,
    /// then twice a day while the app runs (in the tray, too), off the UI
    /// thread.
    pub(super) fn sweep_audio_cache(&mut self, ctx: &egui::Context) {
        const EVERY: Duration = Duration::from_secs(12 * 3600);
        const STARTUP_AGAIN: Duration = Duration::from_secs(10 * 60);
        let Some(cache) = &self.audio_cache else {
            return;
        };
        if self.cache_pending.is_some() {
            return;
        }
        if cache.needs_startup() {
            // One that failed (a damaged folder, a full disk) waits, too.
            if self
                .cache_swept_at
                .is_some_and(|at| at.elapsed() < STARTUP_AGAIN)
            {
                return;
            }
            self.cache_swept_at = Some(Instant::now());
            self.start_cache_job(ctx, CacheAction::Startup(self.cache_max_age_days));
            return;
        }
        if self.cache_max_age_days == 0
            || self.cache_swept_at.is_some_and(|at| at.elapsed() < EVERY)
        {
            return;
        }
        self.cache_swept_at = Some(Instant::now());
        self.start_cache_job(ctx, CacheAction::Sweep(self.cache_max_age_days));
    }

    pub(super) fn start_cache_job(&mut self, ctx: &egui::Context, action: CacheAction) {
        if self.cache_pending.is_some() {
            return;
        }
        let Some(cache) = self.audio_cache.clone() else {
            self.cache_error = true;
            return;
        };
        let (sender, receiver) = mpsc::sync_channel(1);
        let ctx = self.repaint_target.with_context(ctx);
        self.workers.retain(|worker| !worker.is_finished());
        match thread::Builder::new()
            .name("vk-audio-cache".into())
            .spawn(move || {
                let result = match action {
                    CacheAction::Info => Ok(cache.stats()),
                    CacheAction::Apply(limit) => cache.set_limit(limit).map(|()| cache.stats()),
                    CacheAction::Clear => cache.clear().map(|()| cache.stats()),
                    CacheAction::Startup(days) => {
                        let max_age =
                            (days > 0).then(|| Duration::from_secs(u64::from(days) * 86_400));
                        cache.maintain_startup(max_age).map(|(removed, stats)| {
                            if days > 0 {
                                crate::diagnostics::event(
                                    "cache",
                                    &format!("unused tracks removed count={removed} days={days}"),
                                );
                            }
                            stats
                        })
                    }
                    CacheAction::Sweep(days) => cache
                        .remove_unused_for(Duration::from_secs(u64::from(days) * 86_400))
                        .map(|removed| {
                            crate::diagnostics::event(
                                "cache",
                                &format!("unused tracks removed count={removed} days={days}"),
                            );
                            cache.stats()
                        }),
                }
                .map_err(|_| ());
                let _ = sender.send(result);
                ctx.request_repaint();
            }) {
            Ok(worker) => {
                self.workers.push(worker);
                self.cache_pending = Some(receiver);
                #[cfg(test)]
                {
                    self.cache_jobs += 1;
                }
            }
            Err(_) => self.cache_error = true,
        }
    }

    /// Measure artwork and history, or clear artwork, off the UI thread.
    /// Runs when Settings open and after a change, never on a timer.
    pub(super) fn start_storage_job(&mut self, ctx: &egui::Context, action: StorageAction) {
        if self.storage_pending.is_some() {
            return;
        }
        let disk = self.covers.disk();
        let owner = self.session.as_ref().map(|session| session.profile.id);
        let (sender, receiver) = mpsc::sync_channel(1);
        let ctx = self.repaint_target.with_context(ctx);
        self.workers.retain(|worker| !worker.is_finished());
        match thread::Builder::new()
            .name("vk-storage".into())
            .spawn(move || {
                if action == StorageAction::ClearCovers {
                    let _ = disk.clear();
                }
                let history_path = owner.and_then(|owner| recent_cache::state_path(owner).ok());
                let info = StorageInfo {
                    covers: disk.usage().ok(),
                    covers_path: disk.root().map(std::path::Path::to_owned),
                    audio_path: if cfg!(test) {
                        None
                    } else {
                        crate::audio::audio_cache::root_path().ok()
                    },
                    history: history_path
                        .as_ref()
                        .filter(|_| !cfg!(test))
                        .map(|path| std::fs::metadata(path).map_or(0, |metadata| metadata.len())),
                    history_path,
                };
                let _ = sender.send(info);
                ctx.request_repaint();
            }) {
            Ok(worker) => {
                self.workers.push(worker);
                self.storage_pending = Some(receiver);
            }
            Err(_) => self.storage = StorageInfo::default(),
        }
    }

    /// Settings → Cache: what VK Fast keeps on this computer, where, and how
    /// to clear each part.
    pub(super) fn storage_panel(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let language = self.language;
        let t = |ru, en| language.text(ru, en);
        let size = |bytes: Option<u64>| {
            bytes.map_or_else(|| "—".to_owned(), |bytes| format_size(bytes, language))
        };
        let home = (!cfg!(windows))
            .then(|| std::env::var_os("HOME").map(std::path::PathBuf::from))
            .flatten()
            .filter(|home| home.is_absolute());
        let place = |path: &Option<std::path::PathBuf>| {
            path.as_ref().map_or_else(
                || "—".to_owned(),
                |path| match home.as_ref().and_then(|home| path.strip_prefix(home).ok()) {
                    // Paths inside the home folder read like the shell's ~/…
                    Some(relative) => format!("~/{}", relative.display()),
                    None => path.display().to_string(),
                },
            )
        };
        ui.add(
            egui::Label::new(
                RichText::new(t("Хранилище", "Storage"))
                    .size(18.0)
                    .family(theme::semibold()),
            )
            .selectable(false),
        );
        ui.add_space(8.0);
        let audio = self.cache_stats.as_ref().map_or_else(
            || "—".to_owned(),
            |stats| {
                format!(
                    "{} {} {}",
                    format_size(stats.used_bytes, language),
                    t("из", "of"),
                    format_size(stats.limit_bytes, language)
                )
            },
        );
        let rows = [
            (
                format!(
                    "{} · {}",
                    t("Обложки", "Artwork cache"),
                    size(self.storage.covers)
                ),
                format!(
                    "{} {}",
                    t("Хранятся в", "Stored in"),
                    place(&self.storage.covers_path)
                ),
                t("Очистить", "Clear"),
                self.storage_pending.is_none() && self.storage.covers_path.is_some(),
            ),
            (
                format!("{} · {audio}", t("Аудиокэш", "Audio cache")),
                format!(
                    "{} {}",
                    t("Хранится в", "Stored in"),
                    place(&self.storage.audio_path)
                ),
                t("Очистить", "Clear"),
                self.audio_cache.is_some() && self.cache_pending.is_none(),
            ),
            (
                format!(
                    "{} · {}",
                    t("История прослушиваний", "Play history"),
                    size(self.storage.history)
                ),
                format!(
                    "{} {}",
                    t("Хранится в", "Stored in"),
                    place(&self.storage.history_path)
                ),
                t("Очистить", "Clear"),
                self.session.is_some() && !self.recent.is_empty(),
            ),
        ];
        // The text column ends before the widest button, plus a gap, so long
        // paths wrap instead of running under the buttons.
        let font = egui::TextStyle::Button.resolve(ui.style());
        let button_column = rows
            .iter()
            .map(|(_, _, action, _)| {
                ui.painter()
                    .layout_no_wrap((*action).to_owned(), font.clone(), Color32::WHITE)
                    .size()
                    .x
                    + 54.0
            })
            .fold(0.0_f32, f32::max)
            + 16.0;
        let mut clicked = None;
        egui::Frame::new()
            .fill(theme::surface())
            .stroke(egui::Stroke::new(
                1.0,
                theme::tone(Color32::from_rgb(44, 53, 67)),
            ))
            .corner_radius(12)
            .inner_margin(egui::Margin::symmetric(18, 14))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = 2.0;
                for (index, (title, description, action, enabled)) in rows.iter().enumerate() {
                    ui.horizontal(|ui| {
                        ui.vertical(|ui| {
                            ui.set_width((ui.available_width() - button_column).max(120.0));
                            ui.label(RichText::new(title.as_str()).size(15.0));
                            ui.add(
                                egui::Label::new(
                                    RichText::new(description.as_str())
                                        .small()
                                        .color(theme::muted()),
                                )
                                .wrap(),
                            );
                        });
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            let widgets = &mut ui.style_mut().visuals.widgets;
                            widgets.inactive.bg_fill = theme::tone(Color32::from_rgb(35, 41, 50));
                            widgets.inactive.weak_bg_fill =
                                theme::tone(Color32::from_rgb(35, 41, 50));
                            widgets.hovered.bg_fill = theme::tone(Color32::from_rgb(45, 53, 65));
                            widgets.hovered.bg_stroke = egui::Stroke::NONE;
                            if icons::button(ui, Icon::Trash, action, *enabled).clicked() {
                                clicked = Some(index);
                            }
                        });
                    });
                    if index + 1 < rows.len() {
                        ui.add_space(10.0);
                    }
                }
            });
        match clicked {
            Some(0) => self.start_storage_job(ctx, StorageAction::ClearCovers),
            Some(1) => self.start_cache_job(ctx, CacheAction::Clear),
            Some(2) => self.clear_history(ctx),
            _ => {}
        }
    }

    fn clear_history(&mut self, ctx: &egui::Context) {
        self.recent.clear();
        self.save_recent(ctx);
        self.storage.history = Some(0);
    }

    pub(super) fn poll_cache(&mut self, ctx: &egui::Context) {
        if let Some(receiver) = &self.storage_pending {
            match receiver.try_recv() {
                Ok(info) => {
                    self.storage = info;
                    self.storage_pending = None;
                }
                Err(TryRecvError::Disconnected) => self.storage_pending = None,
                Err(TryRecvError::Empty) => {}
            }
        }
        if let Some(receiver) = &self.cache_pending {
            let result = match receiver.try_recv() {
                Ok(result) => Some(result),
                Err(TryRecvError::Empty) => None,
                Err(TryRecvError::Disconnected) => Some(Err(())),
            };
            if let Some(result) = result {
                self.cache_pending = None;
                match result {
                    Ok(stats) => {
                        self.cache_stats = Some(stats);
                        self.cache_error = false;
                    }
                    Err(()) => self.cache_error = true,
                }
            }
        }
        if let Some(deadline) = self.cache_save_at {
            if Instant::now() >= deadline && self.cache_pending.is_none() {
                self.cache_save_at = None;
                self.cache_save_failed =
                    preferences::save_cache_limit_mb(self.cache_limit_mb).is_err();
                self.start_cache_job(
                    ctx,
                    CacheAction::Apply(u64::from(self.cache_limit_mb) * 1024 * 1024),
                );
            } else {
                ctx.request_repaint_after(Duration::from_millis(100));
            }
        }
    }
}
