//! Native tray ownership. Callbacks only send commands and wake the resident
//! application; hiding and exiting remain explicit application decisions.
use std::{
    fmt,
    sync::{
        Arc,
        atomic::{AtomicU8, Ordering},
        mpsc::{self, Receiver, SyncSender},
    },
};

use crate::{i18n::Language, ui::repaint_target::RepaintTarget};

#[cfg(any(target_os = "windows", test))]
mod windows_input;

#[cfg(target_os = "linux")]
#[path = "system_tray/linux.rs"]
mod platform;
#[cfg(target_os = "windows")]
#[path = "system_tray/windows.rs"]
mod platform;
#[cfg(target_os = "macos")]
#[path = "system_tray/macos.rs"]
mod platform;

// The Dock sends neither a window toggle nor a quit (its "Quit" is AppKit's).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(any(target_os = "macos", target_os = "ios"), allow(dead_code))]
pub enum Command {
    Show,
    ToggleWindow,
    TogglePlayback,
    Previous,
    Next,
    Quit,
    Unavailable,
}

#[derive(Debug)]
pub struct Error(String);
impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for Error {}

const URGENT_SHOW: u8 = 1;
const URGENT_QUIT: u8 = 2;
const URGENT_UNAVAILABLE: u8 = 4;
const URGENT_TOGGLE_WINDOW: u8 = 8;

// iOS has no tray: nothing relays tray commands there.
#[derive(Clone)]
#[cfg_attr(target_os = "ios", allow(dead_code))]
struct Relay {
    sender: SyncSender<Command>,
    urgent: Arc<AtomicU8>,
    repaint: RepaintTarget,
}

impl Relay {
    #[cfg_attr(target_os = "ios", allow(dead_code))]
    fn emit(&self, command: Command) {
        match command {
            // Exit and restoring access must never be lost behind a burst of
            // media-button events in the bounded ordinary command channel.
            Command::Show => {
                self.urgent.fetch_or(URGENT_SHOW, Ordering::Release);
            }
            Command::ToggleWindow => {
                self.urgent
                    .fetch_or(URGENT_TOGGLE_WINDOW, Ordering::Release);
            }
            Command::Quit => {
                self.urgent.fetch_or(URGENT_QUIT, Ordering::Release);
            }
            Command::Unavailable => {
                self.urgent.fetch_or(URGENT_UNAVAILABLE, Ordering::Release);
            }
            _ => {
                let _ = self.sender.try_send(command);
            }
        }
        self.repaint.request_repaint();
    }
}

#[cfg_attr(any(target_os = "macos", target_os = "ios"), allow(dead_code))]
struct Labels {
    show: &'static str,
    playback: &'static str,
    previous: &'static str,
    next: &'static str,
    quit: &'static str,
}

#[cfg_attr(target_os = "ios", allow(dead_code))]
fn labels(language: Language, playing: bool) -> Labels {
    Labels {
        show: language.text("Открыть VK Fast", "Open VK Fast"),
        playback: if playing {
            language.text("Пауза", "Pause")
        } else {
            language.text("Воспроизвести", "Play")
        },
        previous: language.text("Предыдущий трек", "Previous track"),
        next: language.text("Следующий трек", "Next track"),
        quit: language.text("Выйти", "Exit"),
    }
}

pub struct SystemTray {
    backend: platform::Backend,
    receiver: Receiver<Command>,
    urgent: Arc<AtomicU8>,
    language: Language,
    playing: bool,
}

impl SystemTray {
    /// Windows must create/drop this on the Win32 event-loop thread. Linux's
    /// StatusNotifier service owns a separate worker and needs no GTK loop.
    /// macOS needs the main thread too (the Dock menu is AppKit's).
    pub fn new(repaint: RepaintTarget, language: Language) -> Result<Self, Error> {
        let (sender, receiver) = mpsc::sync_channel(128);
        let urgent = Arc::new(AtomicU8::new(0));
        let relay = Relay {
            sender,
            urgent: urgent.clone(),
            repaint,
        };
        Ok(Self {
            backend: platform::Backend::new(relay, language)?,
            receiver,
            urgent,
            language,
            playing: false,
        })
    }

    /// A Linux host must have accepted registration. An unavailable tray is
    /// never a reason to make the main window unreachable.
    pub fn available(&self) -> bool {
        self.backend.available()
    }

    /// Gave up: only a new one can find a panel that started later.
    pub fn over(&self) -> bool {
        #[cfg(target_os = "linux")]
        {
            self.backend.over()
        }
        #[cfg(not(target_os = "linux"))]
        {
            false
        }
    }

    /// Still being registered: neither there nor missing.
    pub fn connecting(&self) -> bool {
        #[cfg(target_os = "linux")]
        {
            self.backend.connecting()
        }
        #[cfg(not(target_os = "linux"))]
        {
            false
        }
    }

    pub fn drain_commands(&mut self) -> Vec<Command> {
        drain_commands(&self.receiver, &self.urgent)
    }

    pub fn set_state(&mut self, language: Language, playing: bool) {
        if self.language == language && self.playing == playing {
            return;
        }
        self.language = language;
        self.playing = playing;
        self.backend.set_state(language, playing);
    }
}

fn drain_commands(receiver: &Receiver<Command>, urgent: &AtomicU8) -> Vec<Command> {
    let urgent = urgent.swap(0, Ordering::AcqRel);
    let mut commands: Vec<_> = receiver.try_iter().collect();
    if urgent & URGENT_QUIT != 0 {
        return vec![Command::Quit];
    }
    if urgent & URGENT_UNAVAILABLE != 0 {
        commands.insert(0, Command::Unavailable);
    } else if urgent & URGENT_SHOW != 0 {
        commands.insert(0, Command::Show);
    } else if urgent & URGENT_TOGGLE_WINDOW != 0 {
        commands.insert(0, Command::ToggleWindow);
    }
    commands
}

#[cfg(not(any(target_os = "linux", target_os = "windows", target_os = "macos")))]
mod platform {
    use super::*;
    pub(super) struct Backend;
    impl Backend {
        pub(super) fn new(_: Relay, _: Language) -> Result<Self, Error> {
            Err(Error("System tray is unavailable on this platform".into()))
        }
        pub(super) fn available(&self) -> bool {
            false
        }
        pub(super) fn set_state(&mut self, _: Language, _: bool) {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn window_commands_survive_media_backlog_and_explicit_actions_override_toggling() {
        let (sender, receiver) = mpsc::sync_channel(1);
        let urgent = Arc::new(AtomicU8::new(0));
        let relay = Relay {
            sender,
            urgent: urgent.clone(),
            repaint: RepaintTarget::default(),
        };
        relay.emit(Command::Next);
        relay.emit(Command::TogglePlayback);
        relay.emit(Command::ToggleWindow);
        assert_eq!(
            drain_commands(&receiver, &urgent),
            [Command::ToggleWindow, Command::Next]
        );
        for command in [Command::Show, Command::Unavailable, Command::Quit] {
            relay.emit(Command::ToggleWindow);
            relay.emit(command);
            assert_eq!(drain_commands(&receiver, &urgent), [command]);
        }
    }

    #[test]
    fn tray_labels_follow_language_and_actual_playback_state() {
        assert_eq!(labels(Language::English, true).playback, "Pause");
        assert_eq!(labels(Language::English, false).playback, "Play");
        assert_eq!(labels(Language::Russian, true).quit, "Выйти");
        assert_eq!(labels(Language::English, false).show, "Open VK Fast");
    }
}
