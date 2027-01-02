use super::*;
use crate::platform::file_manager;

/// Under a setting whose new value did not reach the disk.
pub(super) fn setting_not_saved(ui: &mut egui::Ui, language: Language) {
    ui.colored_label(
        theme::error(),
        language.text(
            "Не удалось сохранить настройку.",
            "Could not save the setting.",
        ),
    );
}

impl MusicApp {
    /// "Page at start": which page the window opens on next time.
    fn start_page_setting(&mut self, ui: &mut egui::Ui) {
        let language = self.language;
        let name = |page| match page {
            preferences::StartPage::Home => language.text("Главная", "Home"),
            preferences::StartPage::Library => language.text("Моя музыка", "My music"),
        };
        ui.label(language.text("Страница при запуске", "Page at start"));
        let previous = self.start_page;
        egui::ComboBox::from_id_salt("settings-start-page")
            .width(200.0)
            .selected_text(name(self.start_page))
            .show_ui(ui, |ui| {
                for page in preferences::StartPage::ALL {
                    ui.selectable_value(&mut self.start_page, page, name(page));
                }
            });
        if self.start_page != previous {
            crate::diagnostics::event("settings", &format!("start page={:?}", self.start_page));
            self.start_page_save_failed =
                !cfg!(test) && preferences::save_start_page(self.start_page).is_err();
        }
        if self.start_page_save_failed {
            setting_not_saved(ui, language);
        }
    }

    /// "VK Mix card style": which of its looks the page has.
    fn mix_style_setting(&mut self, ui: &mut egui::Ui) {
        use preferences::MixStyle;
        let language = self.language;
        let name = |style| match style {
            MixStyle::Gradient => language.text("Градиент", "Gradient"),
            MixStyle::Strip => language.text("Строка", "Strip"),
            MixStyle::Card => language.text("Карточка в ряду", "Card in the row"),
            MixStyle::Fan => language.text("Веер обложек", "Fan of covers"),
        };
        ui.label(language.text("Стиль карточки VK Микса", "VK Mix card style"));
        let previous = self.mix_style;
        egui::ComboBox::from_id_salt("settings-mix-style")
            .width(200.0)
            // All of them at once, with nothing to scroll.
            .height(300.0)
            .selected_text(name(self.mix_style))
            .show_ui(ui, |ui| {
                for style in MixStyle::ALL {
                    ui.selectable_value(&mut self.mix_style, style, name(style));
                }
            });
        if self.mix_style != previous {
            crate::diagnostics::event("settings", &format!("mix style={:?}", self.mix_style));
            self.mix_style_save_failed =
                !cfg!(test) && preferences::save_mix_style(self.mix_style).is_err();
        }
        if self.mix_style_save_failed {
            setting_not_saved(ui, language);
        }
    }

    pub(super) fn settings_sidebar(&mut self, ui: &mut egui::Ui) {
        let language = self.language;
        let unfold = self.left_motion.unfold;
        if Self::navigation_button(
            ui,
            Icon::ArrowLeft,
            language.text("К музыке", "Back to music"),
            false,
            36.0,
            None,
            unfold,
        )
        .clicked()
        {
            self.go_back(ui.ctx());
        }
        ui.add_space(8.0);
        let (divider, _) =
            ui.allocate_exact_size(egui::vec2(ui.available_width(), 1.0), Sense::hover());
        ui.painter().line_segment(
            [
                egui::pos2(divider.left() + 6.0, divider.center().y),
                egui::pos2(divider.right() - 6.0, divider.center().y),
            ],
            egui::Stroke::new(1.0, theme::tone(Color32::from_rgb(57, 65, 77))),
        );
        ui.add_space(8.0);
        let group = egui::Id::new(SETTINGS_PILL);
        crate::ui::nav_pill::begin(ui, group);
        // Chosen after every section is drawn, as in the sidebar: the pill
        // then moves up as well as down.
        let mut chosen = None;
        let shown = if self.theme_editor.is_some() {
            Some(SettingsSection::Appearance)
        } else {
            (self.settings_query.trim().is_empty()).then_some(self.settings_section)
        };
        for section in SettingsSection::ALL {
            ui.push_id(section as u8, |ui| {
                if Self::navigation_button(
                    ui,
                    section.icon(),
                    section.title(language),
                    shown == Some(section),
                    36.0,
                    Some(SETTINGS_PILL),
                    unfold,
                )
                .clicked()
                {
                    chosen = Some(section);
                }
            });
        }
        if let Some(section) = chosen {
            self.show_settings_section(ui.ctx(), section, String::new());
        }
        crate::ui::nav_pill::finish(ui, group, theme::active());
    }

    /// The heading of the settings and of the pages that open from them.
    pub(super) fn settings_heading(ui: &mut egui::Ui, title: &str) {
        ui.allocate_ui_with_layout(
            egui::vec2(ui.available_width(), 36.0),
            Layout::left_to_right(Align::Center),
            |ui| {
                theme::inset_heading(ui, |ui| {
                    let width = ui
                        .painter()
                        .layout_no_wrap(
                            title.into(),
                            egui::FontId::new(26.0, theme::semibold()),
                            ui.visuals().text_color(),
                        )
                        .size()
                        .x;
                    ui.add_sized(
                        egui::vec2(width.min(ui.available_width()), 36.0),
                        egui::Label::new(RichText::new(title).size(26.0).family(theme::semibold()))
                            .truncate()
                            .selectable(false),
                    )
                });
            },
        );
    }

    pub(super) fn settings_content(&mut self, ui: &mut egui::Ui) {
        if self.theme_editor.is_some() {
            self.theme_editor_content(ui);
            return;
        }
        let language = self.language;
        Self::settings_heading(ui, language.text("Настройки", "Settings"));
        ui.add_space(10.0);
        let field_spacing = ui.spacing().item_spacing.y;
        ui.spacing_mut().item_spacing.y = 0.0;
        ui.set_max_width(ui.available_width().min(640.0));
        settings_search::input(ui, &mut self.settings_query, language);
        // The list, and its scrollbar, start as far under the search field
        // as they end above the window's bottom.
        ui.add_space(SETTINGS_EDGE);
        let query = SettingsQuery::new(&self.settings_query);
        let searching = !query.is_empty();
        let scroll_key = self.settings_query.trim().to_lowercase();
        let mut area = egui::ScrollArea::vertical()
            .id_salt(("settings-content", scroll_key))
            .auto_shrink([false, false]);
        if !searching
            && let Some(offset) = self.settings_scroll.offset(ui.ctx(), self.settings_section)
        {
            area = area.vertical_scroll_offset(offset);
        }
        let mut tops = [0.0; SettingsSection::ALL.len()];
        let output = theme::scroll_area(ui, area, |ui| {
            ui.set_max_width(ui.available_width().min(640.0));
            let page_top = ui.max_rect().top();
            let mut found = false;
            for section in SettingsSection::ALL {
                if searching && !Self::settings_section_matches(section, &query) {
                    continue;
                }
                // The list's own gap from the field is enough above the
                // first heading.
                if found {
                    ui.add_space(18.0);
                }
                found = true;
                tops[section as usize] = ui.cursor().top() - page_top;
                let title = section.title(language);
                let color = ui.visuals().text_color();
                let galley = ui.painter().layout_no_wrap(
                    title.into(),
                    egui::FontId::new(20.0, theme::semibold()),
                    color,
                );
                let ink = galley.mesh_bounds;
                let (rect, response) = ui.allocate_exact_size(
                    egui::vec2(ui.available_width(), ink.height().max(1.0)),
                    Sense::hover(),
                );
                ui.painter().galley(
                    rect.min + egui::vec2(8.0, 0.0) - ink.min.to_vec2(),
                    galley,
                    color,
                );
                response.widget_info(|| {
                    egui::WidgetInfo::labeled(egui::WidgetType::Label, true, title)
                });
                ui.add_space(18.0);
                ui.push_id(("settings-section", section as u8), |ui| {
                    Frame::new()
                        .fill(theme::surface())
                        .corner_radius(12)
                        .inner_margin(20)
                        .show(ui, |ui| {
                            ui.spacing_mut().item_spacing.y = field_spacing;
                            ui.set_min_width(ui.available_width());
                            self.settings_fields(ui, section, &query);
                        });
                });
            }
            if !found {
                ui.add_space(18.0);
                theme::inset_heading(ui, |ui| {
                    ui.label(
                        RichText::new(language.text("Настройки не найдены.", "No settings found."))
                            .color(theme::muted()),
                    );
                });
            }
        });
        if !searching {
            self.settings_section =
                self.settings_scroll
                    .drawn(ui.ctx(), self.settings_section, tops, &output);
        }
    }

    /// The interface scale: a slider in steps of 5 %, put into effect when
    /// it settles (a drag would rescale the slider under the pointer), and a
    /// button back to 100 %.
    fn ui_scale_settings(&mut self, ui: &mut egui::Ui) {
        let language = self.language;
        let t = |ru, en| language.text(ru, en);
        let auto = self.auto_ui_scale && !system_scales_monitors();
        if auto {
            ui.label(format!(
                "{}: {} % ({})",
                t("Масштаб интерфейса", "Interface scale"),
                self.ui_scale_applied,
                t("по монитору", "by monitor"),
            ));
        } else {
            ui.label(format!(
                "{}: {} %",
                t("Масштаб интерфейса", "Interface scale"),
                self.ui_scale
            ));
        }
        let mut scale = self.ui_scale;
        let mut apply = None;
        ui.add_enabled_ui(!auto, |ui| {
            ui.horizontal(|ui| {
                let slider = theme::slider(ui, &mut scale, preferences::UI_SCALE_RANGE, 5.0);
                if slider.drag_stopped() || (slider.changed() && !slider.dragged()) {
                    apply = Some(scale);
                }
                if scale != preferences::DEFAULT_UI_SCALE
                    && ui
                        .button(t("Сбросить", "Reset"))
                        .on_hover_text("100 %")
                        .clicked()
                {
                    apply = Some(preferences::DEFAULT_UI_SCALE);
                }
            })
        });
        self.ui_scale = scale;
        if let Some(percent) = apply {
            self.apply_ui_scale(ui.ctx(), percent);
        }
        ui.label(
            RichText::new(t(
                "Размер текста и всех элементов окна. Также Ctrl + плюс и Ctrl + минус, Ctrl + 0 — 100 %.",
                "The size of text and everything in the window. Also Ctrl + plus and Ctrl + minus; Ctrl + 0 is 100 %.",
            ))
            .small()
            .color(theme::muted()),
        );
        // On Wayland the compositor scales each monitor itself; scaling by
        // its resolution on top would enlarge everything twice.
        if !system_scales_monitors() {
            ui.add_space(10.0);
            let mut enabled = self.auto_ui_scale;
            if theme::switch(
                ui,
                &mut enabled,
                t(
                    "Автомасштаб под разрешение монитора",
                    "Scale to the monitor's resolution",
                ),
            )
            .changed()
            {
                self.set_auto_ui_scale(ui.ctx(), enabled);
            }
            ui.label(
                RichText::new(t(
                    "Масштаб по разрешению экрана: 1080p — 100 %, 1440p — 135 %, 4K — 200 %. Масштаб системы учитывается, меньше него не бывает. Ctrl + плюс или минус выключает автомасштаб.",
                    "A scale for the screen's resolution: 1080p 100 %, 1440p 135 %, 4K 200 %. The system's own scale counts, and it never goes below it. Ctrl + plus or minus turns it off.",
                ))
                .small()
                .color(theme::muted()),
            );
        }
        if self.ui_scale_save_failed || self.auto_ui_scale_save_failed {
            setting_not_saved(ui, language);
        }
    }

    /// The crossfade switch and, while it is on, its length.
    /// Settings → Animations: each newer animation on or off, and how long
    /// it takes (0.1 to 2 s).
    fn animation_settings(&mut self, ui: &mut egui::Ui) {
        use crate::ui::animations::{self, Kind, MAX_MS, MIN_MS};
        let language = self.language;
        let t = |ru, en| language.text(ru, en);
        let mut settings = animations::current();
        let mut save = false;
        for (index, kind) in Kind::ALL.into_iter().enumerate() {
            if index > 0 {
                ui.add_space(16.0);
            }
            // Each row under its own id: the length that shows under a
            // switch turned on must not shift the ids of the switches below,
            // or they take each other's animation and seem to flick off.
            ui.push_id(kind.key(), |ui| {
                let mut setting = settings.get(kind);
                if theme::switch(ui, &mut setting.on, kind.label(language)).changed() {
                    save = true;
                }
                ui.label(
                    RichText::new(kind.hint(language))
                        .small()
                        .color(theme::muted()),
                );
                if kind.timed() && setting.on {
                    ui.add_space(10.0);
                    let mut seconds = f32::from(setting.ms) / 1000.0;
                    let format = |seconds: f32| {
                        let shown = format!("{seconds:.2} {}", t("с", "s"));
                        if language == Language::Russian {
                            shown.replace('.', ",")
                        } else {
                            shown
                        }
                    };
                    ui.label(format!(
                        "{}: {}",
                        t("Длительность", "Length"),
                        format(seconds)
                    ));
                    let (slider, reset) = ui
                        .push_id(kind.key(), |ui| {
                            ui.horizontal(|ui| {
                                let slider = theme::slider(
                                    ui,
                                    &mut seconds,
                                    f32::from(MIN_MS) / 1000.0..=f32::from(MAX_MS) / 1000.0,
                                    // Fine enough for every default (0.25 s) to
                                    // stand as it is.
                                    0.01,
                                );
                                // Back to its own length, shown on hover.
                                let reset = setting.ms != kind.default_ms()
                                    && ui
                                        .button(t("Сбросить", "Reset"))
                                        .on_hover_text(format(kind.default_seconds()))
                                        .clicked();
                                (slider, reset)
                            })
                            .inner
                        })
                        .inner;
                    if slider.changed() {
                        setting.ms = (seconds * 1000.0).round() as u16;
                    }
                    if reset {
                        setting.ms = kind.default_ms();
                        save = true;
                    }
                    // Saved once the slider settles, not on every step of a drag.
                    if slider.drag_stopped() || (slider.changed() && !slider.dragged()) {
                        save = true;
                    }
                }
                settings.set(kind, setting);
            });
        }
        animations::apply(settings);
        if save {
            self.animations_save_failed =
                !cfg!(test) && preferences::save_animations(settings).is_err();
        }
        if self.animations_save_failed {
            setting_not_saved(ui, language);
        }
    }

    fn crossfade_settings(&mut self, ui: &mut egui::Ui) {
        let language = self.language;
        let t = |ru, en| language.text(ru, en);
        let mut save = false;
        if theme::switch(
            ui,
            &mut self.crossfade,
            t("Плавный переход между треками", "Crossfade between tracks"),
        )
        .changed()
        {
            save = true;
        }
        ui.label(
            RichText::new(t(
                "Когда трек заканчивается сам, следующий начинает играть заранее и плавно сменяет его. Следующий трек начинает загружаться только в этот момент.",
                "When a track ends by itself, the next one starts early and gradually takes over. The next track only starts loading at that moment.",
            ))
            .small()
            .color(theme::muted()),
        );
        if self.crossfade {
            ui.add_space(10.0);
            ui.label(format!(
                "{}: {} {}",
                t("Длительность перехода", "Crossfade length"),
                self.crossfade_seconds,
                t("с", "s"),
            ));
            let slider = theme::slider(
                ui,
                &mut self.crossfade_seconds,
                1..=preferences::MAX_CROSSFADE_SECONDS,
                1.0,
            );
            // Saved once the slider settles, not on every step of a drag.
            if slider.drag_stopped() || (slider.changed() && !slider.dragged()) {
                save = true;
            }
        }
        if save {
            self.crossfade_save_failed = !cfg!(test)
                && preferences::save_crossfade(self.crossfade, self.crossfade_seconds).is_err();
        }
        if self.crossfade_save_failed {
            setting_not_saved(ui, language);
        }
    }

    /// Applies a changed equalizer at once and saves it shortly after, so a
    /// drag writes the file once.
    fn equalizer_changed(
        &mut self,
        ctx: &egui::Context,
        outcome: crate::ui::equalizer_ui::Outcome,
    ) {
        if outcome.sound {
            self.player
                .set_equalizer(self.equalizer.enabled, &self.equalizer.gains);
        }
        if outcome.save {
            let deadline = Instant::now() + Duration::from_millis(600);
            self.equalizer_save_at = Some(deadline);
            ctx.request_repaint_after(Duration::from_millis(600));
        }
    }

    pub(super) fn save_equalizer_now(&mut self) {
        let preset = self.equalizer.builtin().map_or(
            if self.equalizer.custom().is_some() {
                "custom"
            } else {
                "manual"
            },
            crate::audio::equalizer::Builtin::id,
        );
        // Preset names are the user's text and never reach the log.
        crate::diagnostics::event(
            "equalizer",
            &format!(
                "saved enabled={} preset={preset} presets={}",
                self.equalizer.enabled,
                self.equalizer.presets.len()
            ),
        );
        #[cfg(not(test))]
        {
            self.equalizer_save_failed = preferences::save_equalizer(&self.equalizer).is_err();
        }
        // UI tests never write the user's equalizer.
        #[cfg(test)]
        let _ = preferences::save_equalizer;
    }

    /// The switch that shows the playing track in the VK page's status.
    fn broadcast_settings(&mut self, ui: &mut egui::Ui) {
        let language = self.language;
        let t = |ru, en| language.text(ru, en);
        let label = t(
            "Транслировать аудиозаписи на мою страницу",
            "Show what I listen to on my page",
        );
        if theme::switch(ui, &mut self.broadcast, label).changed() {
            self.broadcast_pending = None;
            self.broadcast_save_failed =
                !cfg!(test) && preferences::save_broadcast(self.broadcast).is_err();
            let key = self
                .broadcast
                .then(|| self.playing.as_ref().map(Track::key))
                .flatten();
            // On: show the playing track now. Off: clear the status.
            if !self.broadcast || key.is_some() {
                self.send_broadcast(key);
            }
        }
        ui.label(
            RichText::new(t(
                "Играющий трек показывается в статусе вашей страницы VK.",
                "The playing track is shown in your VK page status.",
            ))
            .small()
            .color(theme::muted()),
        );
        if self.broadcast_save_failed {
            setting_not_saved(ui, language);
        }
    }

    /// The switch that tells VK what is listened to.
    fn share_listening_settings(&mut self, ui: &mut egui::Ui) {
        let language = self.language;
        let t = |ru, en| language.text(ru, en);
        let label = t(
            "Учитывать прослушивания в рекомендациях VK",
            "Use my listening for VK recommendations",
        );
        if theme::switch(ui, &mut self.share_listening, label).changed() {
            self.share_listening_save_failed =
                !cfg!(test) && preferences::save_share_listening(self.share_listening).is_err();
        }
        ui.label(
            RichText::new(t(
                "VK узнаёт, какие треки вы слушаете и пропускаете. Локальная музыка не учитывается.",
                "VK is told which tracks you play and skip. Local music does not count.",
            ))
            .small()
            .color(theme::muted()),
        );
        if self.share_listening_save_failed {
            setting_not_saved(ui, language);
        }
    }

    fn settings_section_matches(section: SettingsSection, query: &SettingsQuery) -> bool {
        let fields: &[Setting] = match section {
            SettingsSection::General => &[
                Setting::Language,
                Setting::StartPage,
                Setting::MinimizeToTray,
                Setting::LinkHandler,
                Setting::DiscordRpc,
                Setting::LocalRemote,
                Setting::Broadcast,
                Setting::ShareListening,
                Setting::Logging,
                Setting::DownloadFolder,
                Setting::LocalMusic,
            ],
            SettingsSection::Appearance => &[Setting::Theme, Setting::Accent],
            SettingsSection::Interface => &[
                Setting::UiScale,
                Setting::MixStyle,
                Setting::SystemTitlebar,
                Setting::CompactSeek,
                Setting::DoubleClickPlay,
                Setting::SearchLists,
                Setting::MiddleAutoscroll,
                Setting::ExplicitBadge,
                Setting::Bitrate,
                Setting::DeezerCovers,
                Setting::CoverFullscreen,
                Setting::FullscreenInWindow,
                Setting::HidePlayerInFullscreen,
                Setting::TrackButtons,
            ],
            SettingsSection::Playback => &[
                Setting::Quality,
                Setting::Normalization,
                Setting::VolumeKeys,
                Setting::MixAfterQueue,
                Setting::Crossfade,
                Setting::Lyrics,
            ],
            SettingsSection::Animations => &[Setting::Animations, Setting::AnimatedBackdrop],
            SettingsSection::Equalizer => &[Setting::Equalizer],
            SettingsSection::Cache => &[
                Setting::CacheLimit,
                Setting::CacheClear,
                Setting::CacheStatus,
            ],
            SettingsSection::About => &[
                Setting::About,
                #[cfg(any(windows, target_os = "macos", test))]
                Setting::Updates,
            ],
        };
        fields.iter().any(|field| query.matches(*field))
    }

    pub(super) fn apply_language(&mut self) {
        if !cfg!(test) {
            self.language_save_failed = preferences::save_language(self.language).is_err();
        }
        crate::vk::tokens::set_language(self.language);
        self.home_requested = false;
        self.home_request = None;
        self.catalog_request = None;
        self.explore = explore_app::State::default();
        self.mix_settings.close();
        self.search.popular_requested = false;
        self.search.popular_request = None;
        self.search.popular_error = None;
        self.search.cache.clear();
        self.search.fetched = None;
        self.details.clear();
        self.leave_detail_request();
    }

    fn settings_fields(
        &mut self,
        ui: &mut egui::Ui,
        section: SettingsSection,
        query: &SettingsQuery,
    ) {
        let language = self.language;
        let t = |ru, en| language.text(ru, en);
        let ctx = ui.ctx().clone();
        match section {
            SettingsSection::General => {
                if query.matches(Setting::Language) {
                    ui.label(t("Язык интерфейса", "Interface language"));
                    let previous = self.language;
                    egui::ComboBox::from_id_salt("settings-language")
                        .width(200.0)
                        .selected_text(match self.language {
                            Language::Russian => "Русский",
                            Language::English => "English",
                        })
                        .show_ui(ui, |ui| {
                            ui.selectable_value(&mut self.language, Language::Russian, "Русский");
                            ui.selectable_value(&mut self.language, Language::English, "English");
                        });
                    if self.language != previous {
                        self.apply_language();
                    }
                    if self.language_save_failed {
                        ui.colored_label(
                            theme::error(),
                            t("Не удалось сохранить язык.", "Could not save the language."),
                        );
                    }
                    if query.matches(Setting::StartPage)
                        || query.matches(Setting::MinimizeToTray)
                        || query.matches(Setting::LinkHandler)
                        || query.matches(Setting::DiscordRpc)
                        || query.matches(Setting::LocalRemote)
                        || query.matches(Setting::Broadcast)
                        || query.matches(Setting::ShareListening)
                        || query.matches(Setting::Logging)
                        || query.matches(Setting::DownloadFolder)
                        || query.matches(Setting::LocalMusic)
                    {
                        ui.add_space(16.0);
                    }
                }
                if query.matches(Setting::StartPage) {
                    self.start_page_setting(ui);
                    if query.matches(Setting::MinimizeToTray)
                        || query.matches(Setting::LinkHandler)
                        || query.matches(Setting::DiscordRpc)
                        || query.matches(Setting::LocalRemote)
                        || query.matches(Setting::Broadcast)
                        || query.matches(Setting::ShareListening)
                        || query.matches(Setting::Logging)
                        || query.matches(Setting::DownloadFolder)
                        || query.matches(Setting::LocalMusic)
                    {
                        ui.add_space(16.0);
                    }
                }
                if query.matches(Setting::MinimizeToTray) {
                    let mut enabled = self.minimize_to_tray;
                    if theme::switch(
                        ui,
                        &mut enabled,
                        t(
                            "Сворачивать в системный трей при закрытии",
                            "Minimize to system tray when closing",
                        ),
                    )
                    .changed()
                    {
                        self.set_tray_enabled(&ctx, enabled);
                    }
                    ui.label(RichText::new(t("Музыка продолжит играть. Открыть окно или выйти можно через значок в трее.", "Music keeps playing. Use the tray icon to show the window or exit.")).small().color(theme::muted()));
                    if self.minimize_to_tray && self.tray.unavailable() {
                        ui.label(
                            RichText::new(t(
                                "Системный трей недоступен — закрытие завершит работу приложения.",
                                "System tray is unavailable; closing will exit the application.",
                            ))
                            .small()
                            .color(theme::muted()),
                        );
                    }
                    if self.tray_save_failed {
                        ui.colored_label(
                            theme::error(),
                            t(
                                "Не удалось сохранить настройку трея.",
                                "Could not save the tray preference.",
                            ),
                        );
                    }
                    if query.matches(Setting::LinkHandler)
                        || query.matches(Setting::DiscordRpc)
                        || query.matches(Setting::LocalRemote)
                        || query.matches(Setting::Broadcast)
                        || query.matches(Setting::ShareListening)
                        || query.matches(Setting::Logging)
                        || query.matches(Setting::DownloadFolder)
                        || query.matches(Setting::LocalMusic)
                    {
                        ui.add_space(16.0);
                    }
                }
                if query.matches(Setting::LinkHandler) {
                    self.link_handler_settings(ui, &ctx);
                    if query.matches(Setting::DiscordRpc)
                        || query.matches(Setting::LocalRemote)
                        || query.matches(Setting::Broadcast)
                        || query.matches(Setting::ShareListening)
                        || query.matches(Setting::Logging)
                        || query.matches(Setting::DownloadFolder)
                        || query.matches(Setting::LocalMusic)
                    {
                        ui.add_space(16.0);
                    }
                }
                if query.matches(Setting::DiscordRpc) {
                    let mut enabled = self.discord_rpc_enabled;
                    if theme::switch(ui, &mut enabled, "Discord Rich Presence").changed() {
                        self.set_discord_rpc_enabled(enabled);
                    }
                    ui.label(
                        RichText::new(t(
                            "Показывать текущий трек в Discord.",
                            "Show the current track in Discord.",
                        ))
                        .small()
                        .color(theme::muted()),
                    );
                    if self.discord_rpc_save_failed {
                        ui.colored_label(
                            theme::error(),
                            t(
                                "Не удалось сохранить настройку Discord.",
                                "Could not save the Discord preference.",
                            ),
                        );
                    }
                    if query.matches(Setting::LocalRemote)
                        || query.matches(Setting::Broadcast)
                        || query.matches(Setting::ShareListening)
                        || query.matches(Setting::Logging)
                        || query.matches(Setting::DownloadFolder)
                        || query.matches(Setting::LocalMusic)
                    {
                        ui.add_space(16.0);
                    }
                }
                if query.matches(Setting::LocalRemote) {
                    self.remote_settings(ui);
                    if query.matches(Setting::Broadcast)
                        || query.matches(Setting::ShareListening)
                        || query.matches(Setting::Logging)
                        || query.matches(Setting::DownloadFolder)
                        || query.matches(Setting::LocalMusic)
                    {
                        ui.add_space(16.0);
                    }
                }
                if query.matches(Setting::Broadcast) {
                    self.broadcast_settings(ui);
                    if query.matches(Setting::ShareListening)
                        || query.matches(Setting::Logging)
                        || query.matches(Setting::DownloadFolder)
                        || query.matches(Setting::LocalMusic)
                    {
                        ui.add_space(16.0);
                    }
                }
                if query.matches(Setting::ShareListening) {
                    self.share_listening_settings(ui);
                    if query.matches(Setting::Logging)
                        || query.matches(Setting::DownloadFolder)
                        || query.matches(Setting::LocalMusic)
                    {
                        ui.add_space(16.0);
                    }
                }
                if query.matches(Setting::Logging) {
                    if theme::switch(
                        ui,
                        &mut self.logging_enabled,
                        t("Включить логи", "Enable logging"),
                    )
                    .changed()
                    {
                        self.logging_runtime_failed = !configure_logging(self.logging_enabled);
                        self.logging_save_failed = !save_logging_preference(self.logging_enabled);
                    }
                    ui.label(
                        RichText::new(t(
                            "Диагностика ошибок воспроизведения и работы приложения.",
                            "Diagnostics for playback and application issues.",
                        ))
                        .small()
                        .color(theme::muted()),
                    );
                    if ui
                        .add_enabled(
                            self.logging_enabled && !self.logging_runtime_failed,
                            egui::Button::new(t("Открыть папку логов", "Open logs folder")),
                        )
                        .clicked()
                        && let Ok(file) = crate::diagnostics::file_path()
                        && let Some(folder) = file.parent()
                    {
                        let folder = folder.to_path_buf();
                        file_manager::in_background(move || {
                            let _ = file_manager::open(&folder);
                        });
                    }
                    if self.logging_runtime_failed || self.logging_save_failed {
                        ui.colored_label(
                            theme::error(),
                            t(
                                "Не удалось включить логи или сохранить настройку.",
                                "Could not enable logging or save the preference.",
                            ),
                        );
                    }
                    if query.matches(Setting::DownloadFolder) || query.matches(Setting::LocalMusic)
                    {
                        ui.add_space(16.0);
                    }
                }
                if query.matches(Setting::DownloadFolder) {
                    self.download_folder_settings(ui, &ctx);
                    if query.matches(Setting::LocalMusic) {
                        ui.add_space(16.0);
                    }
                }
                if query.matches(Setting::LocalMusic) {
                    self.local_music_settings(ui, &ctx);
                }
            }
            SettingsSection::Appearance => {
                self.follow_theme_files(&ctx);
                if query.matches(Setting::Theme) {
                    ui.label(t("Тема оформления", "Theme"));
                    ui.add_space(4.0);
                    let mut chosen = self.theme;
                    match crate::ui::appearance_ui::theme_cards(
                        ui,
                        &mut chosen,
                        self.accent,
                        language,
                    ) {
                        Some(crate::ui::appearance_ui::CardAction::Picked) => {
                            // The new theme spreads from the card clicked.
                            if self.theme_reveal_enabled && chosen != self.theme {
                                let center = ctx
                                    .input(|input| input.pointer.interact_pos())
                                    .unwrap_or_else(|| ctx.viewport_rect().center());
                                self.theme_reveal.start(&ctx, chosen, center);
                            } else {
                                self.choose_theme(&ctx, chosen);
                            }
                        }
                        Some(crate::ui::appearance_ui::CardAction::Create) => {
                            self.open_theme_editor(&ctx, None);
                        }
                        Some(crate::ui::appearance_ui::CardAction::Edit(theme)) => {
                            self.open_theme_editor(&ctx, Some(theme));
                        }
                        Some(crate::ui::appearance_ui::CardAction::Delete(theme)) => {
                            self.theme_delete = Some(theme);
                        }
                        None => {}
                    }
                    if let Some(deleted) = self.theme_delete
                        && let Some(delete) = crate::ui::theme_editor::confirm_delete(
                            &ctx,
                            deleted.title(language),
                            language,
                        )
                    {
                        self.theme_delete = None;
                        if delete {
                            self.delete_theme(&ctx, deleted);
                        }
                    }
                    ui.add_space(4.0);
                    ui.label(
                        RichText::new(t(
                            "Чёрная тема выключает пиксели фона на OLED-экранах. Полноэкранный текст остаётся тёмным в любой теме.",
                            "The black theme switches background pixels off on OLED screens. Fullscreen lyrics stay dark in every theme.",
                        ))
                        .small()
                        .color(theme::muted()),
                    );
                    if self.theme_save_failed || self.theme_file_failed.load(Ordering::Relaxed) {
                        ui.colored_label(
                            theme::error(),
                            t("Не удалось сохранить тему.", "Could not save the theme."),
                        );
                    }
                    if query.matches(Setting::Accent) {
                        ui.add_space(16.0);
                    }
                }
                if query.matches(Setting::Accent) {
                    ui.label(t("Цвет акцента", "Accent colour"));
                    ui.add_space(4.0);
                    let outcome = crate::ui::appearance_ui::accent_picker(
                        ui,
                        &mut self.accent,
                        self.theme.palette().own_accent(),
                        language,
                    );
                    if outcome.changed {
                        theme::apply(ui.ctx(), self.theme, self.accent);
                        // A drag in the picker writes the file once, after it.
                        let deadline = Instant::now() + Duration::from_millis(600);
                        self.accent_save_at = Some(deadline);
                        ui.ctx().request_repaint_after(Duration::from_millis(600));
                    } else if outcome.dragging && self.accent_save_at.is_some() {
                        self.accent_save_at = Some(Instant::now() + Duration::from_millis(600));
                    }
                    ui.add_space(4.0);
                    ui.label(
                        RichText::new(t(
                            "Цвет кнопок, ссылок, выделения и играющего трека. Слишком тёмные и светлые цвета приводятся к читаемой яркости.",
                            "The colour of buttons, links, highlights and the playing track. Very dark and light colours are brought to a readable brightness.",
                        ))
                        .small()
                        .color(theme::muted()),
                    );
                    if self.theme_save_failed && !query.matches(Setting::Theme) {
                        ui.colored_label(
                            theme::error(),
                            t("Не удалось сохранить тему.", "Could not save the theme."),
                        );
                    }
                }
                if query.matches(Setting::Theme) {
                    ui.add_space(16.0);
                    let open = ui.add_enabled(
                        crate::storage::app_paths::config_dir().is_ok(),
                        egui::Button::new(t("Открыть папку с темами", "Open themes folder")),
                    );
                    if open.clicked()
                        && let Ok(config) = crate::storage::app_paths::config_dir()
                    {
                        let folder = config.join("themes");
                        // The path itself never reaches the log.
                        file_manager::in_background(move || {
                            let opened = std::fs::create_dir_all(&folder).is_ok()
                                && file_manager::open(&folder).is_ok();
                            crate::diagnostics::event(
                                "appearance",
                                if opened {
                                    "themes folder opened"
                                } else {
                                    "themes folder not opened"
                                },
                            );
                        });
                    }
                }
            }
            SettingsSection::Interface => {
                if query.matches(Setting::UiScale) {
                    self.ui_scale_settings(ui);
                    if query.matches(Setting::MixStyle)
                        || query.matches(Setting::SystemTitlebar)
                        || query.matches(Setting::CompactSeek)
                        || query.matches(Setting::DoubleClickPlay)
                        || query.matches(Setting::SearchLists)
                        || query.matches(Setting::MiddleAutoscroll)
                        || query.matches(Setting::ExplicitBadge)
                        || query.matches(Setting::Bitrate)
                        || query.matches(Setting::DeezerCovers)
                        || query.matches(Setting::CoverFullscreen)
                        || query.matches(Setting::FullscreenInWindow)
                        || query.matches(Setting::HidePlayerInFullscreen)
                        || query.matches(Setting::TrackButtons)
                    {
                        ui.add_space(16.0);
                    }
                }
                if query.matches(Setting::MixStyle) {
                    self.mix_style_setting(ui);
                    if query.matches(Setting::SystemTitlebar)
                        || query.matches(Setting::CompactSeek)
                        || query.matches(Setting::DoubleClickPlay)
                        || query.matches(Setting::SearchLists)
                        || query.matches(Setting::MiddleAutoscroll)
                        || query.matches(Setting::ExplicitBadge)
                        || query.matches(Setting::Bitrate)
                        || query.matches(Setting::DeezerCovers)
                        || query.matches(Setting::CoverFullscreen)
                        || query.matches(Setting::FullscreenInWindow)
                        || query.matches(Setting::HidePlayerInFullscreen)
                        || query.matches(Setting::TrackButtons)
                    {
                        ui.add_space(16.0);
                    }
                }
                if query.matches(Setting::SystemTitlebar) {
                    let label = t("Системный заголовок окна", "System title bar");
                    if theme::switch(ui, &mut self.system_titlebar, label).changed() {
                        self.titlebar_save_failed = !save_titlebar_choice(self.system_titlebar);
                        self.window_reopen = true;
                        ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
                    }
                    ui.label(
                        RichText::new(t(
                            "Использует стандартную рамку и кнопки окна вашей операционной системы.",
                            "Uses your operating system's standard window frame and controls.",
                        ))
                        .small()
                        .color(theme::muted()),
                    );
                    if self.titlebar_save_failed {
                        ui.colored_label(
                            theme::error(),
                            t(
                                "Не удалось сохранить оформление окна.",
                                "Could not save the window decoration preference.",
                            ),
                        );
                    }
                    if query.matches(Setting::CompactSeek)
                        || query.matches(Setting::DoubleClickPlay)
                        || query.matches(Setting::SearchLists)
                        || query.matches(Setting::MiddleAutoscroll)
                        || query.matches(Setting::ExplicitBadge)
                        || query.matches(Setting::Bitrate)
                        || query.matches(Setting::DeezerCovers)
                        || query.matches(Setting::CoverFullscreen)
                        || query.matches(Setting::FullscreenInWindow)
                        || query.matches(Setting::HidePlayerInFullscreen)
                        || query.matches(Setting::TrackButtons)
                    {
                        ui.add_space(16.0);
                    }
                }
                if query.matches(Setting::CompactSeek) {
                    let label = t(
                        "Полоса воспроизведения на всю ширину",
                        "Full-width playback bar",
                    );
                    let mut full_width = !self.compact_seek_bar;
                    if theme::switch(ui, &mut full_width, label).changed() {
                        self.compact_seek_bar = !full_width;
                        self.seek_layout_save_failed = !save_seek_layout(self.compact_seek_bar);
                    }
                    ui.label(
                        RichText::new(t(
                            "Растягивает полосу воспроизведения на всю ширину плеера.",
                            "Stretches the playback bar across the full width of the player.",
                        ))
                        .small()
                        .color(theme::muted()),
                    );
                    if self.seek_layout_save_failed {
                        ui.colored_label(
                            theme::error(),
                            t(
                                "Не удалось сохранить вид полоски.",
                                "Could not save the seek bar layout.",
                            ),
                        );
                    }
                    if query.matches(Setting::DoubleClickPlay)
                        || query.matches(Setting::SearchLists)
                        || query.matches(Setting::MiddleAutoscroll)
                        || query.matches(Setting::ExplicitBadge)
                        || query.matches(Setting::Bitrate)
                        || query.matches(Setting::DeezerCovers)
                        || query.matches(Setting::CoverFullscreen)
                        || query.matches(Setting::FullscreenInWindow)
                        || query.matches(Setting::HidePlayerInFullscreen)
                        || query.matches(Setting::TrackButtons)
                    {
                        ui.add_space(16.0);
                    }
                }
                if query.matches(Setting::DoubleClickPlay) {
                    let label = t("Запускать трек одним кликом", "Play track on single click");
                    let mut single_click = !self.double_click_to_play;
                    if theme::switch(ui, &mut single_click, label).changed() {
                        self.double_click_to_play = !single_click;
                        self.click_behavior_save_failed =
                            !save_click_behavior(self.double_click_to_play);
                    }
                    ui.label(
                        RichText::new(t(
                            "Запускает воспроизведение сразу при нажатии на строку трека.",
                            "Starts playback immediately when clicking a track row.",
                        ))
                        .small()
                        .color(theme::muted()),
                    );
                    if self.click_behavior_save_failed {
                        ui.colored_label(
                            theme::error(),
                            t(
                                "Не удалось сохранить способ запуска треков.",
                                "Could not save the track click preference.",
                            ),
                        );
                    }
                    if query.matches(Setting::SearchLists) {
                        ui.add_space(16.0);
                    }
                }
                if query.matches(Setting::SearchLists) {
                    let (mut history, mut popular) = (self.search_history, self.popular_searches);
                    let history_changed =
                        theme::switch(ui, &mut history, t("История поиска", "Search history"))
                            .changed();
                    ui.label(
                        RichText::new(t(
                            "Недавние запросы над популярными. Выключение удаляет сохранённую историю.",
                            "Recent searches above the popular ones. Turning it off deletes the saved history.",
                        ))
                        .small()
                        .color(theme::muted()),
                    );
                    ui.add_space(8.0);
                    let popular_changed = theme::switch(
                        ui,
                        &mut popular,
                        t("Популярные запросы", "Popular searches"),
                    )
                    .changed();
                    ui.label(
                        RichText::new(t(
                            "Что сейчас ищут в VK — на пустой странице поиска, под недавними запросами.",
                            "What people search for on VK now, on the empty search page under recent searches.",
                        ))
                        .small()
                        .color(theme::muted()),
                    );
                    if history_changed || popular_changed {
                        self.set_search_lists(history, popular);
                    }
                    if self.search_lists_save_failed {
                        ui.colored_label(
                            theme::error(),
                            t(
                                "Не удалось сохранить настройку поиска.",
                                "Could not save the search preference.",
                            ),
                        );
                    }
                    if query.matches(Setting::MiddleAutoscroll)
                        || query.matches(Setting::ExplicitBadge)
                        || query.matches(Setting::Bitrate)
                        || query.matches(Setting::DeezerCovers)
                        || query.matches(Setting::CoverFullscreen)
                        || query.matches(Setting::FullscreenInWindow)
                        || query.matches(Setting::HidePlayerInFullscreen)
                        || query.matches(Setting::TrackButtons)
                    {
                        ui.add_space(16.0);
                    }
                }
                if query.matches(Setting::MiddleAutoscroll) {
                    let label = t(
                        "Автопрокрутка по щелчку колёсиком",
                        "Autoscroll on middle click",
                    );
                    if theme::switch(ui, &mut self.middle_autoscroll, label).changed() {
                        self.middle_autoscroll_save_failed = !cfg!(test)
                            && preferences::save_middle_autoscroll(self.middle_autoscroll).is_err();
                    }
                    ui.label(
                        RichText::new(t(
                            "Щёлкните колёсиком на странице и ведите мышь вверх или вниз. Любой щелчок останавливает прокрутку.",
                            "Middle-click a page and move the mouse up or down. Any click stops scrolling.",
                        ))
                        .small()
                        .color(theme::muted()),
                    );
                    if self.middle_autoscroll_save_failed {
                        setting_not_saved(ui, language);
                    }
                    if query.matches(Setting::ExplicitBadge)
                        || query.matches(Setting::Bitrate)
                        || query.matches(Setting::DeezerCovers)
                    {
                        ui.add_space(16.0);
                    }
                }
                if query.matches(Setting::ExplicitBadge) {
                    let label = t("Значок Explicit у треков", "Explicit badge on tracks");
                    if theme::switch(ui, &mut self.explicit_badge, label).changed() {
                        self.explicit_badge_save_failed = !cfg!(test)
                            && preferences::save_explicit_badge(self.explicit_badge).is_err();
                    }
                    ui.label(
                        RichText::new(t(
                            "Буква E в квадрате рядом с названием трека, который VK отметил как содержащий ненормативную лексику.",
                            "A boxed E next to the title of tracks VK marks as explicit.",
                        ))
                        .small()
                        .color(theme::muted()),
                    );
                    if self.explicit_badge_save_failed {
                        setting_not_saved(ui, language);
                    }
                    if query.matches(Setting::Bitrate)
                        || query.matches(Setting::DeezerCovers)
                        || query.matches(Setting::CoverFullscreen)
                        || query.matches(Setting::FullscreenInWindow)
                        || query.matches(Setting::HidePlayerInFullscreen)
                        || query.matches(Setting::TrackButtons)
                    {
                        ui.add_space(16.0);
                    }
                }
                if query.matches(Setting::Bitrate) {
                    let label = t("Показывать качество трека", "Show track quality");
                    if theme::switch(ui, &mut self.show_bitrate, label).changed() {
                        self.show_bitrate_save_failed = !cfg!(test)
                            && preferences::save_show_bitrate(self.show_bitrate).is_err();
                    }
                    ui.label(
                        RichText::new(t(
                            "Формат и битрейт играющего трека рядом с его названием в плеере, подробности — при наведении.",
                            "The playing track's format and bitrate next to its title in the player; hover over it for details.",
                        ))
                        .small()
                        .color(theme::muted()),
                    );
                    if self.show_bitrate_save_failed {
                        setting_not_saved(ui, language);
                    }
                    if query.matches(Setting::DeezerCovers) || query.matches(Setting::TrackButtons)
                    {
                        ui.add_space(16.0);
                    }
                }
                if query.matches(Setting::DeezerCovers) {
                    let label = t(
                        "Искать обложки, которых нет в VK",
                        "Find covers VK does not have",
                    );
                    if theme::switch(ui, &mut self.deezer_covers, label).changed() {
                        self.deezer_covers_save_failed = !cfg!(test)
                            && preferences::save_deezer_covers(self.deezer_covers).is_err();
                    }
                    ui.label(
                        RichText::new(t(
                            "Если у трека в VK нет обложки, она ищется в Deezer, iTunes, SoundCloud и NetEase по названию и исполнителю.",
                            "When VK has no cover for a track, it is looked up on Deezer, iTunes, SoundCloud and NetEase by title and artist.",
                        ))
                        .small()
                        .color(theme::muted()),
                    );
                    if self.deezer_covers_save_failed {
                        setting_not_saved(ui, language);
                    }
                    if query.matches(Setting::CoverFullscreen)
                        || query.matches(Setting::FullscreenInWindow)
                        || query.matches(Setting::HidePlayerInFullscreen)
                        || query.matches(Setting::TrackButtons)
                    {
                        ui.add_space(16.0);
                    }
                }
                if query.matches(Setting::CoverFullscreen) {
                    let label = t(
                        "Полноэкранный режим при клике на обложку",
                        "Open fullscreen from the cover",
                    );
                    if theme::switch(ui, &mut self.cover_opens_fullscreen, label).changed() {
                        self.cover_opens_fullscreen_save_failed = !cfg!(test)
                            && preferences::save_cover_opens_fullscreen(
                                self.cover_opens_fullscreen,
                            )
                            .is_err();
                    }
                    ui.label(
                        RichText::new(t(
                            "Клик по обложке трека в плеере открывает текст на весь экран вместо альбома, повторный — возвращает обратно.",
                            "Clicking the track's cover in the player opens fullscreen lyrics instead of the album; clicking it again goes back.",
                        ))
                        .small()
                        .color(theme::muted()),
                    );
                    if self.cover_opens_fullscreen_save_failed {
                        setting_not_saved(ui, language);
                    }
                    if query.matches(Setting::FullscreenInWindow)
                        || query.matches(Setting::HidePlayerInFullscreen)
                        || query.matches(Setting::TrackButtons)
                    {
                        ui.add_space(16.0);
                    }
                }
                if query.matches(Setting::FullscreenInWindow) {
                    let label = t(
                        "Полноэкранный текст в пределах окна",
                        "Fullscreen lyrics within the window",
                    );
                    if theme::switch(ui, &mut self.fullscreen_in_window, label).changed() {
                        self.fullscreen_in_window_save_failed = !cfg!(test)
                            && preferences::save_fullscreen_in_window(self.fullscreen_in_window)
                                .is_err();
                    }
                    ui.label(
                        RichText::new(t(
                            "Текст занимает окно приложения, а само окно не разворачивается на весь экран.",
                            "The lyrics fill the app's window; the window itself doesn't expand to the whole screen.",
                        ))
                        .small()
                        .color(theme::muted()),
                    );
                    if self.fullscreen_in_window_save_failed {
                        setting_not_saved(ui, language);
                    }
                    if query.matches(Setting::HidePlayerInFullscreen)
                        || query.matches(Setting::TrackButtons)
                    {
                        ui.add_space(16.0);
                    }
                }
                if query.matches(Setting::HidePlayerInFullscreen) {
                    let label = t(
                        "Скрывать плеер в полноэкранном режиме",
                        "Hide the player in fullscreen lyrics",
                    );
                    if theme::switch(ui, &mut self.hide_player_in_fullscreen, label).changed() {
                        self.hide_player_in_fullscreen_save_failed = !cfg!(test)
                            && preferences::save_hide_player_in_fullscreen(
                                self.hide_player_in_fullscreen,
                            )
                            .is_err();
                    }
                    ui.label(
                        RichText::new(t(
                            "Панель плеера скрыта под полноэкранным текстом и появляется при наведении на нижний край экрана. Управлять воспроизведением также можно клавишами и медиакнопками.",
                            "The player bar stays hidden under fullscreen lyrics and slides up when you hover the bottom edge. Playback still follows the keyboard and the media keys.",
                        ))
                        .small()
                        .color(theme::muted()),
                    );
                    if self.hide_player_in_fullscreen_save_failed {
                        setting_not_saved(ui, language);
                    }
                    if query.matches(Setting::TrackButtons) {
                        ui.add_space(16.0);
                    }
                }
                if query.matches(Setting::TrackButtons) {
                    self.track_buttons_settings(ui);
                }
            }
            SettingsSection::Playback => {
                // A gap above every setting shown after another one.
                let mut shown = false;
                if query.matches(Setting::Quality) {
                    shown = true;
                    self.quality_setting(ui);
                }
                if query.matches(Setting::Normalization) {
                    if shown {
                        ui.add_space(16.0);
                    }
                    shown = true;
                    let label = t("Нормализация громкости", "Volume normalization");
                    if theme::switch(ui, &mut self.loudness_normalization, label).changed() {
                        self.player.set_normalization(self.loudness_normalization);
                        self.loudness_normalization_save_failed = !cfg!(test)
                            && preferences::save_loudness_normalization(
                                self.loudness_normalization,
                            )
                            .is_err();
                    }
                    ui.label(
                        RichText::new(t(
                            "Все треки звучат примерно одинаково громко.",
                            "Every track plays at about the same loudness.",
                        ))
                        .small()
                        .color(theme::muted()),
                    );
                    if self.loudness_normalization_save_failed {
                        setting_not_saved(ui, language);
                    }
                }
                if query.matches(Setting::VolumeKeys) {
                    if shown {
                        ui.add_space(16.0);
                    }
                    shown = true;
                    let support = crate::platform::volume_keys::support();
                    let available = support == crate::platform::volume_keys::Support::Available;
                    let label = t(
                        "Изменение громкости с помощью Ctrl + мультимедийных клавиш",
                        "Adjust the volume with Ctrl + media keys",
                    );
                    let mut enabled = self.volume_keys_enabled && available;
                    if ui
                        .add_enabled_ui(available, |ui| theme::switch(ui, &mut enabled, label))
                        .inner
                        .changed()
                    {
                        self.volume_keys_enabled = enabled;
                        self.volume_keys_save_failed =
                            !cfg!(test) && preferences::save_volume_keys(enabled).is_err();
                    }
                    let hint = match support {
                        crate::platform::volume_keys::Support::Available => t(
                            "Зажатие Ctrl при использовании мультимедийных клавиш будет менять громкость треков в VK Fast.",
                            "Holding down Ctrl while using media keys will change the volume of tracks in VK Fast.",
                        ),
                        // Hidden in a Wayland session, which takes no keys.
                        crate::platform::volume_keys::Support::Wayland
                        | crate::platform::volume_keys::Support::Unsupported => {
                            t("Недоступно в этой системе.", "Unavailable on this system.")
                        }
                    };
                    ui.label(RichText::new(hint).small().color(theme::muted()));
                    if self.volume_keys_save_failed {
                        setting_not_saved(ui, language);
                    } else if let Some(error) = self.volume_keys.error().filter(|_| enabled) {
                        ui.colored_label(
                            theme::error(),
                            match error {
                                crate::platform::volume_keys::Error::Taken => t(
                                    "Эти сочетания уже заняты другой программой.",
                                    "Another program already uses these combinations.",
                                ),
                                crate::platform::volume_keys::Error::Failed => t(
                                    "Не удалось занять клавиши громкости.",
                                    "Could not take the volume keys.",
                                ),
                            },
                        );
                    }
                }
                if query.matches(Setting::MixAfterQueue) {
                    if shown {
                        ui.add_space(16.0);
                    }
                    shown = true;
                    let label = t(
                        "Включать микс, когда очередь закончится",
                        "Start a mix when the queue ends",
                    );
                    if theme::switch(ui, &mut self.mix_after_queue, label).changed() {
                        self.mix_after_queue_save_failed = !cfg!(test)
                            && preferences::save_mix_after_queue(self.mix_after_queue).is_err();
                    }
                    ui.label(
                        RichText::new(t(
                            "Музыка продолжится миксом, похожим на последний трек.",
                            "Music continues with a mix based on the last track.",
                        ))
                        .small()
                        .color(theme::muted()),
                    );
                    if self.mix_after_queue_save_failed {
                        setting_not_saved(ui, language);
                    }
                }
                if query.matches(Setting::Crossfade) {
                    if shown {
                        ui.add_space(16.0);
                    }
                    shown = true;
                    self.crossfade_settings(ui);
                }
                if query.matches(Setting::Lyrics) {
                    if shown {
                        ui.add_space(18.0);
                    }
                    self.lyrics_settings(ui);
                }
            }
            SettingsSection::Cache => {
                if query.matches(Setting::CacheStatus) {
                    ui.label(t("Загруженное аудио сохраняется на диске для перемотки и повторного воспроизведения.",
                        "Loaded audio is kept on disk for seeking and playing again."));
                    ui.add_space(16.0);
                }
                if query.matches(Setting::CacheLimit) {
                    ui.label(t("Лимит аудиокэша", "Audio cache limit"));
                    let mut gb = self.cache_limit_mb as f32 / 1024.0;
                    ui.horizontal(|ui| {
                        let response = ui
                            .add_enabled_ui(self.audio_cache.is_some(), |ui| {
                                theme::slider(
                                    ui,
                                    &mut gb,
                                    0.0..=preferences::MAX_CACHE_MB as f32 / 1024.0,
                                    0.25,
                                )
                            })
                            .inner;
                        ui.label(format!("{gb:.2} {}", t("ГБ", "GB")));
                        if response.changed() {
                            self.cache_limit_mb = (gb * 1024.0).round() as u32;
                            self.cache_save_at = Some(Instant::now() + Duration::from_millis(500));
                        }
                    });
                    ui.label(RichText::new(if self.cache_limit_mb==0 { t("Кэш выключен","Cache is off") }
                        else { t("При достижении лимита старые записи удаляются автоматически.","Older entries are removed automatically when the limit is reached.") }).small().color(theme::muted()));
                    ui.add_space(16.0);
                    self.cache_age_setting(ui);
                    if query.matches(Setting::CacheStatus) || query.matches(Setting::CacheClear) {
                        ui.add_space(16.0);
                    }
                }
                if query.matches(Setting::CacheStatus) || query.matches(Setting::CacheClear) {
                    self.storage_panel(ui, &ctx);
                    ui.add_space(8.0);
                }
                if self.audio_cache.is_none() || self.cache_error || self.cache_save_failed {
                    ui.colored_label(
                        theme::error(),
                        t(
                            "Не удалось обновить кэш или сохранить настройки.",
                            "Could not update the cache or save settings.",
                        ),
                    );
                }
            }
            SettingsSection::Animations => {
                if query.matches(Setting::Animations) {
                    self.animation_settings(ui);
                }
                if query.matches(Setting::AnimatedBackdrop) {
                    if query.matches(Setting::Animations) {
                        ui.add_space(16.0);
                    }
                    let label = t(
                        "Анимированный фон в полноэкранном режиме",
                        "Animated fullscreen background",
                    );
                    if theme::switch(ui, &mut self.animated_backdrop, label).changed() {
                        self.animated_backdrop_save_failed = !cfg!(test)
                            && preferences::save_animated_backdrop(self.animated_backdrop).is_err();
                    }
                    ui.label(
                        RichText::new(t(
                            "Размытая обложка трека медленно переливается за текстом. Выключено — спокойный градиент в её цвете.",
                            "The track's blurred cover slowly drifts behind the lyrics. Off: a still gradient in its colour.",
                        ))
                        .small()
                        .color(theme::muted()),
                    );
                    if self.animated_backdrop_save_failed {
                        setting_not_saved(ui, language);
                    }
                }
            }
            SettingsSection::Equalizer => {
                if query.matches(Setting::Equalizer) {
                    let outcome = crate::ui::equalizer_ui::show(
                        ui,
                        language,
                        &mut self.equalizer,
                        &mut self.equalizer_ui,
                    );
                    self.equalizer_changed(&ctx, outcome);
                    if self.equalizer_save_failed {
                        ui.colored_label(
                            theme::error(),
                            t(
                                "Не удалось сохранить эквалайзер.",
                                "Could not save the equalizer.",
                            ),
                        );
                    }
                }
            }
            SettingsSection::About => {
                if query.matches(Setting::About) {
                    ui.horizontal(|ui| {
                        crate::ui::mascot::logo(ui, 56.0);
                        ui.add_space(6.0);
                        let about = t("Музыкальный плеер для VK", "Music player for VK");
                        crate::ui::app_icon::wordmark(ui, 56.0, about);
                    });
                    ui.add_space(12.0);
                    ui.label(
                        RichText::new(format!(
                            "{} {}",
                            t("Версия", "Version"),
                            env!("CARGO_PKG_VERSION")
                        ))
                        .color(theme::muted()),
                    );
                    licenses(ui, language);
                }
                #[cfg(any(windows, target_os = "macos", test))]
                if query.matches(Setting::Updates) {
                    self.updater.settings(ui, language, &self.repaint_target);
                }
            }
        }
    }
}

/// The app's own license and, beside it, a link to those of what it is built
/// from: their texts stay in the repository.
fn licenses(ui: &mut egui::Ui, language: Language) {
    const URL: &str = "https://github.com/eml3ss/vk-fast/blob/main/docs/licensing.md";
    let label = language.text("Лицензии компонентов", "Third-party licenses");
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        let quiet = |text: &str| RichText::new(text).small().color(theme::muted());
        ui.label(quiet("GPL-3.0-only"));
        ui.label(quiet("·"));
        let link = egui::Label::new(RichText::new(label).small().color(theme::accent()))
            .sense(Sense::click())
            .selectable(false);
        let response = ui.add(link);
        response.widget_info(|| {
            egui::WidgetInfo::labeled(egui::WidgetType::Link, ui.is_enabled(), label)
        });
        if response.hovered() || response.has_focus() {
            let line = egui::Stroke::new(1.0, theme::accent());
            let under = response.rect.bottom();
            ui.painter().hline(response.rect.x_range(), under, line);
        }
        let clicked = response
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .on_hover_text(language.text("Открыть на GitHub", "Open on GitHub"))
            .clicked();
        if clicked {
            crate::platform::file_manager::in_background(|| {
                let _ = open::that(URL);
            });
        }
    });
}
