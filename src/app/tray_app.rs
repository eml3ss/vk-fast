//! The native window may be hidden only while a working tray can restore it.
use super::*;
use crate::platform::system_tray::{Command, SystemTray};

#[derive(Default)]
pub(super) struct State {
    service: Option<SystemTray>,
    attempted: bool,
    failed: bool,
    /// Further tries made, and when the last one was.
    retries: u8,
    tried_at: Option<Instant>,
    /// The compositor could not bring the window to the front.
    focus_failed: Arc<AtomicBool>,
    hidden: bool,
    native_hidden: bool,
    quitting: bool,
    wayland: bool,
    /// The window closes for the tray instead of hiding: nothing of it stays
    /// in memory. Linux only: on Windows the media keys and the tray icon
    /// belong to the window, on macOS the Dock does.
    parks: bool,
    /// The hidden window's memory was given back.
    released: bool,
    /// The window was active, shown and not minimized, on the last frame.
    active: bool,
    /// When it last stopped being active.
    deactivated_at: Option<Instant>,
}

/// A tray click takes focus from the window on the press (the taskbar
/// becomes active) and arrives on the release: a window active this
/// recently was the one in front when the click began.
const TRAY_CLICK_FOCUS_GRACE: Duration = Duration::from_millis(1_000);

/// An application that starts with the system may be there before the panel.
const TRAY_RETRY: Duration = Duration::from_secs(30);
const TRAY_RETRIES: u8 = 10;

impl State {
    pub(super) fn detach(&mut self) {
        self.service = None;
    }
    /// Whether to look for a tray now: at first, and a few more times if
    /// there was none.
    fn due(&mut self, now: Instant) -> bool {
        if self.attempted {
            let over = self.service.as_ref().is_none_or(SystemTray::over);
            let rested = self
                .tried_at
                .is_some_and(|at| now.saturating_duration_since(at) >= TRAY_RETRY);
            if !over || !rested || self.retries >= TRAY_RETRIES {
                return false;
            }
            self.retries += 1;
        } else {
            self.retries = 0;
        }
        self.attempted = true;
        self.tried_at = Some(now);
        true
    }
    pub(super) fn unavailable(&self) -> bool {
        self.failed
            || (self.attempted
                && self
                    .service
                    .as_ref()
                    .is_none_or(|service| !service.available() && !service.connecting()))
    }
}

impl MusicApp {
    pub(super) fn set_tray_enabled(&mut self, ctx: &egui::Context, enabled: bool) {
        self.minimize_to_tray = enabled;
        self.tray_save_failed = !save_tray_preference(enabled);
        self.tray.attempted = false;
        self.tray.failed = false;
        if !enabled {
            if self.tray.hidden {
                self.show_application(ctx);
            }
            self.tray.detach();
        }
        ctx.request_repaint();
    }

    pub(super) fn request_quit(&mut self, ctx: &egui::Context) {
        self.tray.quitting = true;
        self.tray.native_hidden = false;
        self.window_reopen = false;
        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
    }

    pub(super) fn show_application(&mut self, ctx: &egui::Context) {
        // The token of the application that launched a second VK Fast, if any.
        let token = self
            .instance_activation
            .as_ref()
            .and_then(crate::platform::single_instance::Activation::take_token);
        #[cfg(target_os = "linux")]
        let give_token = |token: Option<String>| {
            if let Some(token) = token {
                eframe::set_wayland_activation_token(token);
            }
        };
        #[cfg(not(target_os = "linux"))]
        let give_token = |_: Option<String>| {};
        if self.tray.native_hidden {
            give_token(token);
            self.tray.native_hidden = false;
            self.tray.hidden = false;
            self.window_reopen = true;
            crate::diagnostics::event("tray", "restore: recreate_closed_surface");
            ctx.request_repaint();
            return;
        }
        if self.tray.wayland
            && !self.tray.hidden
            && !self.tray.quitting
            && !ctx.input(|input| input.focused)
            && let Some(compositor) = crate::platform::window_focus::compositor()
        {
            // niri, Hyprland and sway focus the existing window in place;
            // re-creating it below would make the tiling layout place it again.
            let pid = std::process::id();
            let failed = self.tray.focus_failed.clone();
            let repaint = self.repaint_target.with_context(ctx);
            let _ = thread::Builder::new()
                .name("vk-window-focus".into())
                .spawn(move || {
                    if !crate::platform::window_focus::focus(compositor, pid) {
                        crate::diagnostics::event("window", "compositor_focus: failed");
                        failed.store(true, Ordering::Release);
                        repaint.request_repaint();
                    }
                });
            return;
        }
        let recreate = self.tray.wayland
            && (self.tray.hidden || !ctx.input(|input| input.focused))
            && !self.tray.quitting;
        self.tray.hidden = false;
        if recreate {
            // Wayland has no generic unminimize/focus operation in winit.
            // Reuse the resident-window handoff: audio and account state stay
            // alive while a fresh, visible native surface replaces this one.
            // A launcher's token makes KDE, GNOME and others focus it.
            give_token(token);
            self.window_reopen = true;
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            return;
        }
        ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
        ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
        ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
        if self.tray.wayland {
            ctx.send_viewport_cmd(egui::ViewportCommand::RequestUserAttention(
                egui::UserAttentionType::Critical,
            ));
        }
    }

    pub(super) fn handle_tray_command(&mut self, ctx: &egui::Context, command: Command) {
        if self.tray.quitting {
            return;
        }
        match command {
            Command::ToggleWindow
                if !self.tray.hidden && !self.window_reopen && self.window_in_front(ctx) =>
            {
                self.hide_native_window(ctx);
                crate::diagnostics::event("tray", "click: hide_native_window");
            }
            Command::Show | Command::ToggleWindow => self.show_application(ctx),
            Command::TogglePlayback => self
                .handle_system_media_command(ctx, crate::platform::system_media::Command::Toggle),
            Command::Next => {
                self.handle_system_media_command(ctx, crate::platform::system_media::Command::Next)
            }
            Command::Previous => self
                .handle_system_media_command(ctx, crate::platform::system_media::Command::Previous),
            Command::Quit => self.request_quit(ctx),
            Command::Unavailable => {
                self.tray.failed = true;
                if self.tray.hidden {
                    self.show_application(ctx);
                }
            }
        }
    }

    /// Notes when the window stops being the active, shown one.
    fn track_window_activity(&mut self, ctx: &egui::Context) {
        let active = ctx.input(|input| {
            let window = input.viewport();
            window.focused == Some(true) && window.minimized != Some(true)
        });
        if self.tray.active && !active {
            self.tray.deactivated_at = Some(Instant::now());
        }
        self.tray.active = active;
    }

    /// The window is in front for a tray click: active now, or until the
    /// click itself took the focus away a moment ago.
    fn window_in_front(&self, ctx: &egui::Context) -> bool {
        let (focused, minimized) = ctx.input(|input| {
            let window = input.viewport();
            (window.focused == Some(true), window.minimized == Some(true))
        });
        !minimized
            && (focused
                || self
                    .tray
                    .deactivated_at
                    .is_some_and(|at| at.elapsed() < TRAY_CLICK_FOCUS_GRACE))
    }

    fn hide_native_window(&mut self, ctx: &egui::Context) {
        self.tray.hidden = true;
        self.tray.released = false;
        ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
        // Once more when it is hidden, for `release_hidden_window`: with the
        // music paused nothing else wakes the app.
        ctx.request_repaint();
    }

    /// A window that stays, hidden, gives back what it needs only to be drawn:
    /// covers, glyphs, the last frame. Covers come from the disk again when
    /// it is shown.
    pub(super) fn release_hidden_window(
        &mut self,
        ctx: &egui::Context,
        frame: Option<&eframe::Frame>,
    ) {
        if !self.in_tray() || self.tray.native_hidden || self.tray.released {
            return;
        }
        let Some(frame) = frame else { return };
        self.tray.released = true;
        self.covers.rebind_context(ctx);
        self.mix_icons.rebind_context(ctx);
        frame.release_hidden_ui();
        crate::diagnostics::event("tray", "hidden: memory released");
    }

    fn intercept_tray_close(&mut self, ctx: &egui::Context, available: bool) {
        if self.minimize_to_tray
            && available
            && !self.tray.quitting
            && !self.window_reopen
            && ctx.input(|input| input.viewport().close_requested())
        {
            if self.tray.parks {
                self.tray.hidden = true;
                self.tray.native_hidden = true;
                crate::diagnostics::event("tray", "close: park_resident_app");
                return;
            }
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            // A hidden fullscreen window would leave its empty Space behind.
            if cfg!(target_os = "macos")
                && ctx.input(|input| input.viewport().fullscreen == Some(true))
            {
                ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(false));
            }
            self.hide_native_window(ctx);
            crate::diagnostics::event("tray", "close: hide_native_window");
        }
    }

    pub(super) fn poll_system_tray(&mut self, ctx: &egui::Context, frame: Option<&eframe::Frame>) {
        #[cfg(target_os = "linux")]
        {
            use raw_window_handle::{HasWindowHandle, RawWindowHandle};
            if let Some(frame) = frame {
                self.tray.wayland = frame
                    .window_handle()
                    .ok()
                    .is_some_and(|handle| matches!(handle.as_raw(), RawWindowHandle::Wayland(_)));
                self.tray.parks = true;
            }
        }
        #[cfg(not(target_os = "linux"))]
        let _ = frame;
        if self.demo {
            return;
        }
        if self.minimize_to_tray && self.tray.due(Instant::now()) {
            match SystemTray::new(self.repaint_target.with_context(ctx), self.language) {
                Ok(service) => self.tray.service = Some(service),
                Err(error) => {
                    eprintln!("VK Fast system tray: {error}");
                    self.tray.failed = true;
                }
            }
        }
        // Before the commands: a click that just took the focus finds the
        // moment the window lost it.
        self.track_window_activity(ctx);
        let commands = self
            .tray
            .service
            .as_mut()
            .map(SystemTray::drain_commands)
            .unwrap_or_default();
        for command in commands {
            self.handle_tray_command(ctx, command);
        }
        if self.tray.focus_failed.swap(false, Ordering::AcqRel)
            && !self.tray.hidden
            && !self.tray.quitting
        {
            // A fresh window comes to the front where the command did not.
            self.window_reopen = true;
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        let available = self
            .tray
            .service
            .as_ref()
            .is_some_and(SystemTray::available);
        if available {
            self.tray.failed = false;
        } else if self
            .tray
            .service
            .as_ref()
            .is_some_and(SystemTray::connecting)
        {
            // Settings say so if it does not come.
            ctx.request_repaint_after(Duration::from_secs(1));
        }
        if self.tray.hidden && !available && !self.tray.quitting {
            self.show_application(ctx);
        }
        self.intercept_tray_close(ctx, available);
        let playing = matches!(
            self.playback_snapshot().state,
            PlaybackState::Playing | PlaybackState::Loading
        );
        if let Some(tray) = &mut self.tray.service {
            tray.set_state(self.language, playing);
        }
    }

    /// The window is hidden in the tray: nothing is drawn, so nothing is
    /// prepared for the eyes either.
    pub(super) fn in_tray(&self) -> bool {
        self.tray.hidden && !self.tray.quitting
    }

    pub(crate) fn tray_background_requested(&self) -> bool {
        self.tray.native_hidden && !self.tray.quitting
    }
    pub(crate) fn tray_quit_requested(&self) -> bool {
        self.tray.quitting
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::tests::{page, search_test_app};

    fn close(app: &mut MusicApp, available: bool) -> egui::LogicOutput {
        let ctx = egui::Context::default();
        let mut raw = egui::RawInput {
            focused: false,
            ..Default::default()
        };
        raw.viewports
            .get_mut(&egui::ViewportId::ROOT)
            .unwrap()
            .events
            .push(egui::ViewportEvent::Close);
        ctx.run_logic(&raw, |ctx| app.intercept_tray_close(ctx, available))
    }

    #[test]
    fn a_missing_tray_is_looked_for_again_a_few_times() {
        let mut state = State::default();
        let start = Instant::now();
        assert!(state.due(start));
        assert!(!state.due(start + Duration::from_secs(29)));
        let mut now = start;
        for _ in 0..TRAY_RETRIES {
            now += TRAY_RETRY;
            assert!(state.due(now));
            assert!(!state.due(now));
        }
        assert!(!state.due(now + TRAY_RETRY), "a desktop without a tray");
        // Switched off and on in settings.
        state.attempted = false;
        assert!(state.due(now) && state.due(now + TRAY_RETRY));
    }

    #[test]
    fn a_window_the_compositor_did_not_focus_is_opened_anew() {
        let ctx = egui::Context::default();
        let mut app = search_test_app(&ctx);
        app.demo = false;
        app.minimize_to_tray = false;
        app.tray.wayland = true;
        app.tray.focus_failed.store(true, Ordering::Release);
        let mut poll = || {
            ctx.run_logic(&egui::RawInput::default(), |ctx| {
                app.poll_system_tray(ctx, None)
            })
            .viewport_commands
            .remove(&egui::ViewportId::ROOT)
            .unwrap_or_default()
        };
        assert_eq!(poll(), [egui::ViewportCommand::Close]);
        assert!(poll().is_empty(), "once");
        assert!(app.window_reopen);
    }

    fn window_action(
        ctx: &egui::Context,
        app: &mut MusicApp,
        command: Command,
        focused: Option<bool>,
        minimized: bool,
    ) -> Vec<egui::ViewportCommand> {
        let mut raw = egui::RawInput {
            focused: focused.unwrap_or(false),
            ..Default::default()
        };
        let viewport = raw.viewports.get_mut(&egui::ViewportId::ROOT).unwrap();
        viewport.focused = focused;
        viewport.minimized = Some(minimized);
        ctx.run_logic(&raw, |ctx| app.handle_tray_command(ctx, command))
            .viewport_commands
            .remove(&egui::ViewportId::ROOT)
            .unwrap_or_default()
    }

    #[test]
    fn focused_tray_click_hides_and_the_next_click_restores_without_changing_playback() {
        use egui::ViewportCommand::{Focus, Minimized, Visible};

        let ctx = egui::Context::default();
        let mut app = search_test_app(&ctx);
        let track = page(1, &[1]).items.remove(0);
        app.playing = Some(track.clone());
        app.play_queue = Some(vec![track.clone()]);
        app.resume_position = Some(42.0);
        app.minimize_to_tray = true;

        assert_eq!(
            window_action(&ctx, &mut app, Command::ToggleWindow, Some(true), false),
            [Visible(false)]
        );
        assert!(app.tray.hidden && !app.tray.quitting);
        assert_eq!(
            window_action(&ctx, &mut app, Command::ToggleWindow, Some(false), false),
            [Visible(true), Minimized(false), Focus]
        );
        assert!(!app.tray.hidden && !app.window_reopen);
        assert_eq!(app.playing.as_ref().unwrap().key(), track.key());
        assert_eq!(app.play_queue.as_ref().unwrap().len(), 1);
        assert_eq!(app.resume_position, Some(42.0));
    }

    #[test]
    fn a_tray_click_that_took_the_focus_on_its_press_still_hides_the_window() {
        use egui::ViewportCommand::{Focus, Minimized, Visible};

        let ctx = egui::Context::default();
        let mut app = search_test_app(&ctx);
        app.minimize_to_tray = true;
        let frame = |ctx: &egui::Context, app: &mut MusicApp, focused: bool| {
            let mut raw = egui::RawInput {
                focused,
                ..Default::default()
            };
            let viewport = raw.viewports.get_mut(&egui::ViewportId::ROOT).unwrap();
            viewport.focused = Some(focused);
            viewport.minimized = Some(false);
            let _ = ctx.run_logic(&raw, |ctx| app.track_window_activity(ctx));
        };
        // In front, then the press on the tray icon makes the taskbar active.
        frame(&ctx, &mut app, true);
        frame(&ctx, &mut app, false);
        assert_eq!(
            window_action(&ctx, &mut app, Command::ToggleWindow, Some(false), false),
            [Visible(false)]
        );
        assert!(app.tray.hidden);
        // Shown again; then another program stays in front for a while.
        assert_eq!(
            window_action(&ctx, &mut app, Command::ToggleWindow, Some(false), false),
            [Visible(true), Minimized(false), Focus]
        );
        frame(&ctx, &mut app, true);
        frame(&ctx, &mut app, false);
        app.tray.deactivated_at =
            Some(Instant::now() - TRAY_CLICK_FOCUS_GRACE - Duration::from_millis(1));
        assert_eq!(
            window_action(&ctx, &mut app, Command::ToggleWindow, Some(false), false),
            [Visible(true), Minimized(false), Focus],
            "a window behind another program comes to the front"
        );
    }

    #[test]
    fn inactive_or_minimized_tray_click_and_explicit_open_all_show_the_window() {
        use egui::ViewportCommand::{Focus, Minimized, Visible};

        let ctx = egui::Context::default();
        let mut app = search_test_app(&ctx);
        for (command, focused, minimized) in [
            (Command::ToggleWindow, Some(false), false),
            (Command::ToggleWindow, Some(true), true),
            (Command::ToggleWindow, None, false),
            (Command::Show, Some(true), false),
        ] {
            assert_eq!(
                window_action(&ctx, &mut app, command, focused, minimized),
                [Visible(true), Minimized(false), Focus]
            );
            assert!(!app.tray.hidden);
        }
    }

    #[test]
    fn enabled_close_hides_without_touching_the_current_track_or_committed_time() {
        let ctx = egui::Context::default();
        let mut app = search_test_app(&ctx);
        let track = page(1, &[1]).items.remove(0);
        app.playing = Some(track.clone());
        app.play_queue = Some(vec![track]);
        app.resume_position = Some(42.0);
        app.minimize_to_tray = true;
        let output = close(&mut app, true);
        let commands = &output.viewport_commands[&egui::ViewportId::ROOT];
        assert!(commands.contains(&egui::ViewportCommand::CancelClose));
        assert!(commands.contains(&egui::ViewportCommand::Visible(false)));
        assert!(app.tray.hidden);
        assert_eq!(app.resume_position, Some(42.0));
        assert_eq!(app.play_queue.as_ref().unwrap().len(), 1);
    }

    #[test]
    fn wayland_restore_recreates_only_the_native_surface_and_retains_playback_state() {
        let ctx = egui::Context::default();
        let mut app = search_test_app(&ctx);
        app.tray.wayland = true;
        app.tray.hidden = true;
        let track = page(1, &[1]).items.remove(0);
        app.playing = Some(track.clone());
        app.play_queue = Some(vec![track.clone()]);
        app.resume_position = Some(42.0);
        let output = ctx.run_logic(&egui::RawInput::default(), |ctx| app.show_application(ctx));
        assert!(
            output.viewport_commands[&egui::ViewportId::ROOT]
                .contains(&egui::ViewportCommand::Close)
        );
        assert!(app.window_reopen && !app.tray.hidden);
        let replacement = egui::Context::default();
        app.prepare_reopened_window(&replacement);
        assert!(!app.window_reopen && !app.tray.hidden);
        assert_eq!(app.playing.as_ref().unwrap().key(), track.key());
        assert_eq!(app.play_queue.as_ref().unwrap().len(), 1);
        assert_eq!(app.resume_position, Some(42.0));
        assert_eq!(app.player.decoder_starts(), 0);
    }

    #[test]
    fn linux_tray_close_releases_the_surface_and_restore_does_not_close_twice() {
        let ctx = egui::Context::default();
        let mut app = search_test_app(&ctx);
        app.minimize_to_tray = true;
        app.tray.parks = true;
        app.resume_position = Some(42.0);
        let output = close(&mut app, true);
        assert!(app.tray_background_requested());
        assert!(app.tray.hidden);
        // Wayland cannot hide a winit surface with Visible(false). Let the
        // actual close finish so the shell can park the resident app instead.
        assert!(
            output
                .viewport_commands
                .get(&egui::ViewportId::ROOT)
                .is_none_or(
                    |commands| !commands.contains(&egui::ViewportCommand::CancelClose)
                        && !commands.contains(&egui::ViewportCommand::Visible(false))
                )
        );
        let output = ctx.run_logic(&egui::RawInput::default(), |ctx| {
            app.handle_tray_command(ctx, Command::Show);
        });
        assert!(!app.tray_background_requested());
        assert!(app.window_reopen && !app.tray.hidden);
        assert!(
            output
                .viewport_commands
                .get(&egui::ViewportId::ROOT)
                .is_none_or(|commands| !commands.contains(&egui::ViewportCommand::Close))
        );
        assert_eq!(app.resume_position, Some(42.0));
    }

    #[test]
    fn in_the_tray_the_closed_windows_context_goes_and_its_memory_stays() {
        let ctx = egui::Context::default();
        let mut app = search_test_app(&ctx);
        // Lives exactly as long as the window's context does.
        let alive = Arc::new(());
        let window = Arc::downgrade(&alive);
        ctx.set_request_repaint_callback(move |_| {
            let _ = &alive;
        });
        let remembered = egui::Id::new("remembered");
        ctx.data_mut(|data| data.insert_temp(remembered, 7_u8));
        app.tray.hidden = true;
        app.tray.native_hidden = true;
        ctx.tex_manager().write().take_delta().clear();
        drop(ctx);
        assert!(window.upgrade().is_some());
        let background = app.background_context();
        assert!(window.upgrade().is_none());
        assert_eq!(
            background.data(|data| data.get_temp(remembered)),
            Some(7_u8)
        );
        // A second launch or a click restores the window only once the
        // context has had a frame: this one has.
        assert!(background.cumulative_frame_nr() > 0);
        assert!(!background.input(|input| input.focused));
        let _ = background.run_logic(
            &egui::RawInput {
                focused: false,
                ..Default::default()
            },
            |ctx| {
                app.background_tick(ctx, None);
                app.handle_tray_command(ctx, Command::Show);
            },
        );
        assert!(app.window_reopen && !app.tray_background_requested());
        let window = egui::Context::default();
        app.prepare_reopened_window(&window);
        assert_eq!(window.data(|data| data.get_temp(remembered)), Some(7_u8));
        window.tex_manager().write().take_delta().clear();
    }

    #[test]
    fn a_hidden_window_gives_its_memory_back_once_each_time_it_hides() {
        let ctx = egui::Context::default();
        let mut app = search_test_app(&ctx);
        let frame = eframe::Frame::_new_kittest();
        let tick = |app: &mut MusicApp| {
            let _ = ctx.run_logic(&egui::RawInput::default(), |ctx| {
                app.release_hidden_window(ctx, Some(&frame));
            });
            app.tray.released
        };
        assert!(!tick(&mut app), "a shown window keeps everything");
        for _ in 0..2 {
            app.hide_native_window(&ctx);
            assert!(!app.tray.released);
            assert!(tick(&mut app));
            app.tray.hidden = false;
        }
        // Closed altogether, there is no window to take it from.
        app.hide_native_window(&ctx);
        app.tray.native_hidden = true;
        assert!(!tick(&mut app));
        ctx.tex_manager().write().take_delta().clear();
    }

    /// The shortest wait the app asks for while it plays at `position`.
    fn wait_while_playing(app: &mut MusicApp, position: f64) -> Duration {
        let ctx = egui::Context::default();
        let asked = Arc::new(std::sync::Mutex::new(Vec::new()));
        let waits = asked.clone();
        ctx.set_request_repaint_callback(move |info| waits.lock().unwrap().push(info.delay));
        let (player, commands) = Player::test_playing(200, position);
        app.player = player;
        for _ in 0..3 {
            asked.lock().unwrap().clear();
            let _ = ctx.run_logic(&egui::RawInput::default(), |ctx| {
                app.background_tick(ctx, None)
            });
        }
        drop(commands);
        asked.lock().unwrap().iter().min().copied().unwrap()
    }

    #[test]
    fn in_the_tray_music_wakes_the_app_only_for_what_happens_next() {
        let ctx = egui::Context::default();
        let mut app = search_test_app(&ctx);
        let mut track = page(1, &[8]).items.remove(0);
        track.duration = 200;
        app.playing = Some(track);
        app.crossfade = false;
        assert!(wait_while_playing(&mut app, 50.0) <= Duration::from_secs(1));
        app.tray.hidden = true;
        // egui takes a frame's time off every wait.
        let near = |wait: Duration, expected: f64| (wait.as_secs_f64() - expected).abs() < 0.03;
        let wait = wait_while_playing(&mut app, 50.0);
        assert!(near(wait, crate::app::UNSEEN_WAKE), "{wait:?}");
        // Ten seconds before the end the next track is prepared, in time.
        let wait = wait_while_playing(&mut app, 189.5);
        assert!(near(wait, 0.505), "{wait:?}");
        // The crossfade comes that much earlier, and so does its preload.
        app.crossfade = true;
        app.crossfade_seconds = 5;
        let wait = wait_while_playing(&mut app, 184.5);
        assert!(near(wait, 0.505), "{wait:?}");
    }

    #[test]
    fn a_space_pressed_before_the_tray_does_not_pause_again_in_the_restored_window() {
        let ctx = egui::Context::default();
        let mut app = search_test_app(&ctx);
        let presses = |ctx: &egui::Context, events: Vec<egui::Event>| {
            let mut presses = 0;
            let mut output = ctx.run_ui(
                egui::RawInput {
                    focused: true,
                    events,
                    ..Default::default()
                },
                |_| {
                    keybinds::take_space(ctx);
                    presses = keybinds::space_presses(ctx);
                },
            );
            output.textures_delta.clear();
            presses
        };
        for _ in 0..3 {
            assert_eq!(presses(&ctx, Vec::new()), 0);
        }
        let space = egui::Event::Key {
            key: egui::Key::Space,
            physical_key: Some(egui::Key::Space),
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        };
        assert_eq!(presses(&ctx, vec![space]), 1);
        // The replacement window counts its frames from zero again and so
        // comes to the number of the frame the key was pressed in.
        let restored = egui::Context::default();
        app.prepare_reopened_window(&restored);
        for frame in 0..10 {
            assert_eq!(presses(&restored, Vec::new()), 0, "frame {frame}");
        }
    }

    #[test]
    fn ctrl_q_exits_even_when_closing_goes_to_the_tray() {
        let ctx = egui::Context::default();
        let mut app = search_test_app(&ctx);
        app.minimize_to_tray = true;
        let mut output = ctx.run_ui(
            egui::RawInput {
                focused: true,
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1000.0, 700.0),
                )),
                events: vec![egui::Event::Key {
                    key: egui::Key::Q,
                    physical_key: Some(egui::Key::Q),
                    pressed: true,
                    repeat: false,
                    modifiers: egui::Modifiers::CTRL | egui::Modifiers::COMMAND,
                }],
                ..Default::default()
            },
            |ui| app.render(ui),
        );
        output.textures_delta.clear();
        assert!(
            output.viewport_output[&egui::ViewportId::ROOT]
                .commands
                .contains(&egui::ViewportCommand::Close)
        );
        // The close this asks for is neither canceled nor parked in the tray.
        assert!(app.tray_quit_requested());
        let output = close(&mut app, true);
        assert!(
            output
                .viewport_commands
                .get(&egui::ViewportId::ROOT)
                .is_none_or(|commands| !commands.contains(&egui::ViewportCommand::CancelClose))
        );
        assert!(!app.tray.hidden && !app.tray_background_requested());
    }

    #[test]
    fn disabled_unavailable_quit_and_window_recreation_never_cancel_a_close() {
        for (enabled, available, quit, reopen) in [
            (false, true, false, false),
            (true, false, false, false),
            (true, true, true, false),
            (true, true, false, true),
        ] {
            let ctx = egui::Context::default();
            let mut app = search_test_app(&ctx);
            app.minimize_to_tray = enabled;
            app.tray.quitting = quit;
            app.window_reopen = reopen;
            let output = close(&mut app, available);
            assert!(
                output
                    .viewport_commands
                    .get(&egui::ViewportId::ROOT)
                    .is_none_or(|commands| !commands.contains(&egui::ViewportCommand::CancelClose))
            );
            assert!(!app.tray.hidden);
        }
    }

    #[test]
    fn show_host_loss_disable_and_exit_have_distinct_safe_window_actions() {
        let ctx = egui::Context::default();
        let mut app = search_test_app(&ctx);
        app.tray.hidden = true;
        let _ = ctx.run_logic(&egui::RawInput::default(), |ctx| {
            app.handle_tray_command(ctx, Command::Unavailable)
        });
        assert!(!app.tray.hidden && app.tray.failed);
        app.tray.hidden = true;
        app.set_tray_enabled(&ctx, false);
        assert!(!app.tray.hidden && !app.minimize_to_tray);
        app.window_reopen = true;
        app.handle_tray_command(&ctx, Command::Quit);
        assert!(app.tray.quitting && !app.window_reopen);
        let output = close(&mut app, true);
        assert!(
            output
                .viewport_commands
                .get(&egui::ViewportId::ROOT)
                .is_none_or(|commands| !commands.contains(&egui::ViewportCommand::CancelClose))
        );
        app.handle_tray_command(&ctx, Command::Show);
        assert!(app.tray.quitting);
    }
}
