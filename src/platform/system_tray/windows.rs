use super::windows_input::{ActivationGate, LeftClick, dark_menu, menu_command};
use super::*;
use std::sync::{
    Mutex, Once,
    atomic::{AtomicU64, Ordering},
};
use tray_icon::{
    Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent, TrayIconId,
    menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem},
};

static ROUTE: Mutex<Option<Route>> = Mutex::new(None);
static HANDLERS: Once = Once::new();
static GENERATION: AtomicU64 = AtomicU64::new(1);

fn sync_menu_theme() {
    use winreg::{RegKey, enums::HKEY_CURRENT_USER};
    let personal = RegKey::predef(HKEY_CURRENT_USER)
        .open_subkey("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize")
        .ok();
    let apps = personal
        .as_ref()
        .and_then(|key| key.get_value("AppsUseLightTheme").ok());
    let system = personal
        .as_ref()
        .and_then(|key| key.get_value("SystemUsesLightTheme").ok());
    eframe::set_windows_context_menu_theme(dark_menu(apps, system));
}

#[derive(Clone)]
struct Route {
    id: String,
    relay: Relay,
    activation: ActivationGate,
}

fn register_handlers() {
    HANDLERS.call_once(|| {
        TrayIconEvent::set_event_handler(Some(|event: TrayIconEvent| {
            if matches!(
                &event,
                TrayIconEvent::Click {
                    button: MouseButton::Right,
                    button_state: MouseButtonState::Up,
                    ..
                }
            ) {
                let ours = ROUTE.lock().ok().is_some_and(|route| {
                    route
                        .as_ref()
                        .is_some_and(|route| route.id == event.id().as_ref())
                });
                if ours {
                    sync_menu_theme();
                }
                return;
            }
            let input = match &event {
                TrayIconEvent::Click {
                    button: MouseButton::Left,
                    button_state: MouseButtonState::Up,
                    ..
                } => LeftClick::Release,
                TrayIconEvent::Click {
                    button: MouseButton::Left,
                    button_state: MouseButtonState::Down,
                    ..
                } => LeftClick::Press,
                TrayIconEvent::DoubleClick {
                    button: MouseButton::Left,
                    ..
                } => LeftClick::DoublePress,
                _ => return,
            };
            let relay = ROUTE.lock().ok().and_then(|mut route| {
                route
                    .as_mut()
                    .filter(|route| route.id == event.id().as_ref())
                    .and_then(|route| route.activation.input(input).then(|| route.relay.clone()))
            });
            if let Some(relay) = relay {
                crate::diagnostics::event("tray.windows", "left_button_released_toggle_window");
                relay.emit(Command::ToggleWindow);
            }
        }));
        MenuEvent::set_event_handler(Some(|event: MenuEvent| {
            let delivery = ROUTE.lock().ok().and_then(|route| {
                route.as_ref().and_then(|route| {
                    let command = menu_command(&route.id, event.id().as_ref())?;
                    Some((route.relay.clone(), command))
                })
            });
            if let Some((relay, command)) = delivery {
                crate::diagnostics::event(
                    "tray.windows",
                    match command {
                        Command::Show => "menu_show",
                        Command::ToggleWindow => "menu_toggle_window",
                        Command::TogglePlayback => "menu_toggle_playback",
                        Command::Next => "menu_next",
                        Command::Previous => "menu_previous",
                        Command::Quit => "menu_quit",
                        Command::Unavailable => "menu_unavailable",
                    },
                );
                relay.emit(command);
            }
        }));
    });
}

pub(super) struct Backend {
    _icon: TrayIcon,
    id: String,
    show: MenuItem,
    playback: MenuItem,
    previous: MenuItem,
    next: MenuItem,
    quit: MenuItem,
}

impl Backend {
    pub(super) fn new(relay: Relay, language: Language) -> Result<Self, Error> {
        register_handlers();
        sync_menu_theme();
        let id = format!(
            "vk-fast-tray-{}",
            GENERATION.fetch_add(1, Ordering::Relaxed)
        );
        let labels = labels(language, false);
        let show = MenuItem::with_id(format!("{id}.show"), labels.show, true, None);
        let playback = MenuItem::with_id(format!("{id}.play"), labels.playback, true, None);
        let previous = MenuItem::with_id(format!("{id}.previous"), labels.previous, true, None);
        let next = MenuItem::with_id(format!("{id}.next"), labels.next, true, None);
        let quit = MenuItem::with_id(format!("{id}.quit"), labels.quit, true, None);
        let menu = Menu::new();
        menu.append_items(&[
            &show,
            &previous,
            &playback,
            &next,
            &PredefinedMenuItem::separator(),
            &quit,
        ])
        .map_err(|error| Error(error.to_string()))?;
        // Drawn at the notification area's own size: a larger image is
        // shrunk by the shell and ends up smaller than other tray icons.
        let image = crate::ui::app_icon::tray_icon(eframe::windows_small_icon_size().unwrap_or(32));
        let icon = Icon::from_rgba(image.rgba.clone(), image.width, image.height)
            .map_err(|error| Error(error.to_string()))?;
        let icon = TrayIconBuilder::new()
            .with_id(TrayIconId::new(&id))
            .with_icon(icon)
            .with_tooltip("VK Fast")
            .with_menu(Box::new(menu))
            .with_menu_on_left_click(false)
            .build()
            .map_err(|error| Error(error.to_string()))?;
        if let Ok(mut route) = ROUTE.lock() {
            *route = Some(Route {
                id: id.clone(),
                relay,
                activation: ActivationGate::default(),
            });
        }
        Ok(Self {
            _icon: icon,
            id,
            show,
            playback,
            previous,
            next,
            quit,
        })
    }

    pub(super) fn available(&self) -> bool {
        true
    }

    pub(super) fn set_state(&mut self, language: Language, playing: bool) {
        let labels = labels(language, playing);
        self.show.set_text(labels.show);
        self.playback.set_text(labels.playback);
        self.previous.set_text(labels.previous);
        self.next.set_text(labels.next);
        self.quit.set_text(labels.quit);
    }
}

impl Drop for Backend {
    fn drop(&mut self) {
        if let Ok(mut route) = ROUTE.lock()
            && route.as_ref().is_some_and(|route| route.id == self.id)
        {
            *route = None;
        }
    }
}
