use super::*;

impl MusicApp {
    pub(super) fn save_ui_scale_now(&mut self) {
        // The user's own scale, also while the monitor's is in effect.
        self.ui_scale_save_failed =
            !cfg!(test) && preferences::save_ui_scale(self.ui_scale).is_err();
    }

    pub(super) fn set_auto_ui_scale(&mut self, ctx: &egui::Context, enabled: bool) {
        self.save_auto_ui_scale(enabled);
        if !enabled && self.ui_scale_applied != self.ui_scale {
            // Back to the user's own scale.
            self.ui_scale_applied = self.ui_scale;
            self.set_zoom(ctx, self.ui_scale);
        }
    }

    fn save_auto_ui_scale(&mut self, enabled: bool) {
        self.auto_ui_scale = enabled;
        self.auto_ui_scale_save_failed =
            !cfg!(test) && preferences::save_auto_ui_scale(enabled).is_err();
    }

    /// While the scale follows the monitor, the one its resolution calls
    /// for; looked at again when the window moves to another monitor.
    pub(super) fn follow_monitor_scale(&mut self, ctx: &egui::Context) {
        if !self.auto_ui_scale || system_scales_monitors() {
            return;
        }
        // egui reports the monitor in points of the zoom in effect when it
        // looked; a zoom just set is not in those points yet.
        if self
            .ui_scale_set_frame
            .is_some_and(|frame| ctx.cumulative_frame_nr() <= frame + 2)
        {
            return;
        }
        let (monitor, native) = ctx.input(|input| {
            (
                input.viewport().monitor_size,
                input.viewport().native_pixels_per_point,
            )
        });
        let (Some(monitor), Some(native)) = (monitor, native) else {
            return;
        };
        let short_side = monitor.x.min(monitor.y) * ctx.pixels_per_point();
        if !short_side.is_finite() || short_side < 240.0 {
            return;
        }
        let percent = monitor_scale(short_side, native);
        if percent != self.ui_scale_applied {
            self.ui_scale_applied = percent;
            self.set_zoom(ctx, percent);
        }
    }

    /// Put `percent` into effect and save it shortly (or at exit).
    pub(super) fn apply_ui_scale(&mut self, ctx: &egui::Context, percent: u16) {
        let percent = percent.clamp(
            *preferences::UI_SCALE_RANGE.start(),
            *preferences::UI_SCALE_RANGE.end(),
        );
        self.ui_scale = percent;
        if percent != self.ui_scale_applied {
            self.ui_scale_applied = percent;
            self.set_zoom(ctx, percent);
            self.ui_scale_save_at = Some(Instant::now() + Duration::from_millis(600));
        }
    }

    pub(super) fn set_zoom(&mut self, ctx: &egui::Context, percent: u16) {
        ctx.set_zoom_factor(f32::from(percent) / 100.0);
        self.ui_scale_set_frame = Some(ctx.cumulative_frame_nr());
    }

    /// egui's own zoom keys (Ctrl + plus, minus or 0) change the scale like
    /// Settings do, kept within the same range and saved the same way.
    pub(super) fn follow_keyboard_zoom(&mut self, ctx: &egui::Context) {
        if self.ui_scale_set_frame == Some(ctx.cumulative_frame_nr()) {
            return;
        }
        let zoom = ctx.zoom_factor();
        if (zoom * 100.0 - f32::from(self.ui_scale_applied)).abs() < 0.5 {
            return;
        }
        let percent = (zoom * 100.0).round().clamp(0.0, f32::from(u16::MAX)) as u16;
        let clamped = percent.clamp(
            *preferences::UI_SCALE_RANGE.start(),
            *preferences::UI_SCALE_RANGE.end(),
        );
        // A scale picked by hand takes over from the monitor's; it is in
        // effect already, so the user's former one is not put back first.
        if self.auto_ui_scale {
            self.save_auto_ui_scale(false);
        }
        // The applied value is the old one here, so the change is saved.
        self.apply_ui_scale(ctx, clamped);
        if clamped != percent {
            self.set_zoom(ctx, clamped);
        }
    }

    pub(super) fn save_accent_now(&mut self) {
        self.theme_save_failed = !cfg!(test) && preferences::save_accent(self.accent).is_err();
    }

    /// Make `theme` the app's theme, with its own accent, and remember it.
    pub(super) fn choose_theme(&mut self, ctx: &egui::Context, theme: theme::Theme) {
        self.theme = theme;
        self.theme_missing = None;
        // Another theme comes with its own accent (blue for the built-in
        // ones); only the current theme's accent is kept, across restarts,
        // until the theme changes.
        if self.accent != crate::ui::palette::THEME_ACCENT {
            self.accent = crate::ui::palette::THEME_ACCENT;
            self.save_accent_now();
        }
        theme::apply(ctx, self.theme, self.accent);
        let failed = !cfg!(test) && preferences::save_theme(self.theme).is_err();
        self.theme_save_failed |= failed;
    }

    pub(super) fn open_theme_editor(&mut self, ctx: &egui::Context, editing: Option<theme::Theme>) {
        let editor = match editing {
            Some(theme) => crate::ui::theme_editor::Editor::edit(
                theme.code(),
                theme.title(self.language),
                theme.palette(),
            ),
            // A new theme starts as the window looks now, accent included.
            None => crate::ui::theme_editor::Editor::new(crate::ui::palette::current()),
        };
        crate::diagnostics::event(
            "appearance",
            if editing.is_some() {
                "theme editor opened for a custom theme"
            } else {
                "theme editor opened for a new theme"
            },
        );
        theme::preview(ctx, Some(editor.palette));
        self.theme_editor = Some(editor);
    }

    /// The theme editor in place of the settings, which wait behind it
    /// scrolled as they were left.
    pub(super) fn theme_editor_content(&mut self, ui: &mut egui::Ui) {
        let language = self.language;
        let ctx = ui.ctx().clone();
        // The settings stay open: coming back to them is no new opening.
        self.follow_theme_files(&ctx);
        let Some(editor) = &mut self.theme_editor else {
            return;
        };
        Self::settings_heading(ui, editor.title(language));
        ui.add_space(10.0);
        let outcome = crate::ui::theme_editor::show(ui, editor, language);
        if outcome.changed {
            theme::preview(&ctx, Some(editor.palette));
        }
        match outcome.action {
            Some(crate::ui::theme_editor::Action::Save) => self.close_theme_editor(&ctx, true),
            Some(crate::ui::theme_editor::Action::Cancel) => self.leave_theme_editor(&ctx),
            None => {}
        }
        if self.theme_exit.is_some()
            && let Some(editor) = &self.theme_editor
            && let Some(leave) = crate::ui::theme_editor::confirm_leave(&ctx, editor, language)
        {
            let exit = self.theme_exit.take();
            if leave && let Some(exit) = exit {
                self.close_theme_editor(&ctx, false);
                match exit {
                    ThemeExit::Settings => {}
                    ThemeExit::Section(section, query) => {
                        self.show_settings_section(&ctx, section, query);
                    }
                    ThemeExit::Back => self.go_back(&ctx),
                    ThemeExit::Forward => self.go_forward(&ctx),
                    ThemeExit::To(location) => self.navigate(&ctx, *location),
                }
            }
        }
    }

    /// Going to `exit` leaves the theme editor, if it is open. True when it
    /// has changes to lose: the way there waits for the answer.
    pub(super) fn theme_editor_holds(&mut self, ctx: &egui::Context, exit: ThemeExit) -> bool {
        match &self.theme_editor {
            Some(editor) if editor.changed() => {
                self.theme_exit = Some(exit);
                ctx.request_repaint();
                true
            }
            Some(_) => {
                self.close_theme_editor(ctx, false);
                false
            }
            None => false,
        }
    }

    /// Scroll the settings to `section`, or search them for `query`.
    pub(super) fn show_settings_section(
        &mut self,
        ctx: &egui::Context,
        section: SettingsSection,
        query: String,
    ) {
        if self.theme_editor_holds(ctx, ThemeExit::Section(section, query.clone())) {
            return;
        }
        self.settings_section = section;
        self.settings_query = query;
        self.settings_scroll.go(ctx);
    }

    /// Read the themes folder again whenever the settings are opened: a
    /// fallback for folders the system cannot watch.
    pub(super) fn follow_theme_files(&mut self, ctx: &egui::Context) {
        let frame = ctx.cumulative_frame_nr();
        let opened = self
            .appearance_frame
            .is_none_or(|last| last.saturating_add(1) < frame);
        self.appearance_frame = Some(frame);
        if opened && self.theme_reload.is_none() {
            self.reload_themes(ctx);
        }
    }

    /// On every frame: read the themes again once changes to their files
    /// settle, and take a catalog read in the background.
    pub(super) fn poll_theme_files(&mut self, ctx: &egui::Context) {
        if self.theme_files_changed.swap(false, Ordering::Relaxed) {
            self.theme_files_due = Some(Instant::now() + THEME_FILES_SETTLE);
        }
        // «Удалить тему?» holds a theme by its place: the new catalog waits.
        if let Some(reload) = &self.theme_reload
            && self.theme_delete.is_none()
        {
            match reload.try_recv() {
                Ok(catalog) => {
                    self.theme_reload = None;
                    self.take_theme_catalog(ctx, catalog);
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => {}
                Err(std::sync::mpsc::TryRecvError::Disconnected) => self.theme_reload = None,
            }
        }
        if let Some(due) = self.theme_files_due {
            let now = Instant::now();
            if now < due {
                ctx.request_repaint_after(due - now);
            } else if self.theme_reload.is_none() {
                self.theme_files_due = None;
                self.reload_themes(ctx);
            }
        }
    }

    fn reload_themes(&mut self, ctx: &egui::Context) {
        // Tests never read the user's themes folder.
        #[cfg(test)]
        {
            let _ = ctx;
            self.theme_reloads += 1;
        }
        #[cfg(not(test))]
        {
            let (sender, receiver) = std::sync::mpsc::channel();
            let repaint = ctx.clone();
            crate::ui::themes::reload(move |catalog| {
                let _ = sender.send(catalog);
                repaint.request_repaint();
            });
            self.theme_reload = Some(receiver);
        }
    }

    /// Use the themes just read from disk, keeping the chosen theme (its
    /// colours as the file has them now), or the dark one while it is gone.
    #[cfg_attr(test, allow(dead_code))]
    fn take_theme_catalog(
        &mut self,
        ctx: &egui::Context,
        catalog: Vec<crate::ui::themes::Definition>,
    ) {
        let chosen = self.chosen_theme();
        crate::ui::themes::replace(catalog);
        crate::diagnostics::event(
            "appearance",
            &format!("themes reloaded count={}", crate::ui::themes::count()),
        );
        self.show_chosen_theme(chosen);
        theme::apply(ctx, self.theme, self.accent);
    }

    pub(super) fn chosen_theme(&self) -> String {
        self.theme_missing
            .clone()
            .unwrap_or_else(|| self.theme.code().to_owned())
    }

    /// A file being edited is broken for a while: the choice and its accent
    /// stay saved, and the theme returns with its file.
    pub(super) fn show_chosen_theme(&mut self, chosen: String) {
        let found = theme::Theme::from_code(&chosen);
        self.theme = found.unwrap_or_default();
        self.theme_missing = found.is_none().then_some(chosen);
    }

    /// Delete the user's `deleted` theme, its file in the background. The
    /// chosen theme stays, or the dark one takes the place of a deleted one.
    pub(super) fn delete_theme(&mut self, ctx: &egui::Context, deleted: theme::Theme) {
        if deleted.builtin() {
            return;
        }
        let id = deleted.code().to_owned();
        crate::diagnostics::event("appearance", "theme deleted");
        #[cfg(test)]
        {
            // Tests never delete theme files or change the shared catalog.
            let _ = ctx;
            self.deleted_theme = Some(id);
        }
        #[cfg(not(test))]
        {
            let current = self.theme.code().to_owned();
            let failed = Arc::clone(&self.theme_file_failed);
            let repaint = ctx.clone();
            crate::ui::themes::delete(&id, move |deleted| {
                failed.store(!deleted, Ordering::Relaxed);
                repaint.request_repaint();
            });
            crate::ui::themes::remove(&id);
            // Indexes after the deleted theme moved down by one.
            match theme::Theme::from_code(&current) {
                Some(kept) if current != id => {
                    self.theme = kept;
                    theme::apply(ctx, self.theme, self.accent);
                }
                _ => self.choose_theme(ctx, theme::Theme::default()),
            }
        }
    }

    /// Cancel or Back: return to the settings at once, or ask first when
    /// something was changed.
    pub(super) fn leave_theme_editor(&mut self, ctx: &egui::Context) {
        self.theme_editor_holds(ctx, ThemeExit::Settings);
    }

    pub(super) fn close_theme_editor(&mut self, ctx: &egui::Context, save: bool) {
        self.theme_exit = None;
        let Some(editor) = self.theme_editor.take() else {
            return;
        };
        theme::preview(ctx, None);
        if !save || !editor.valid() {
            crate::diagnostics::event("appearance", "theme editor cancelled");
            return;
        }
        let existing = editor
            .editing
            .as_deref()
            .and_then(theme::Theme::from_code)
            .filter(|theme| !theme.builtin());
        let definition = match existing {
            Some(theme) => {
                let mut definition = theme
                    .definition()
                    .clone()
                    .renamed(&editor.name, self.language);
                definition.palette = editor.palette.as_theme();
                definition
            }
            None => crate::ui::themes::Definition::new(
                crate::ui::themes::new_id(&editor.name),
                &editor.name,
                editor.palette,
            ),
        };
        crate::diagnostics::event(
            "appearance",
            if existing.is_some() {
                "theme edited"
            } else {
                "theme created"
            },
        );
        #[cfg(test)]
        {
            // Tests never write theme files or change the shared catalog.
            self.saved_theme = Some(definition);
        }
        #[cfg(not(test))]
        {
            let failed = Arc::clone(&self.theme_file_failed);
            let repaint = ctx.clone();
            crate::ui::themes::save(&definition, move |saved| {
                failed.store(!saved, Ordering::Relaxed);
                repaint.request_repaint();
            });
            let theme = theme::Theme::at(crate::ui::themes::upsert(definition));
            self.choose_theme(ctx, theme);
        }
    }
}
