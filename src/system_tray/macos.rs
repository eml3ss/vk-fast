//! macOS has no tray: the Dock icon stands in for it. A click on it shows
//! the window again and its menu controls playback; "Quit" is the Dock's own.
use super::{Command, Error, Relay, labels};
use crate::i18n::Language;

const TOGGLE_PLAYBACK: isize = 1;
const NEXT: isize = 2;
const PREVIOUS: isize = 3;

pub(super) struct Backend;

impl Backend {
    pub(super) fn new(relay: Relay, language: Language) -> Result<Self, Error> {
        let installed = eframe::set_dock_handler(move |event| {
            let command = match event {
                eframe::DockEvent::Reopen => Command::Show,
                eframe::DockEvent::Item(TOGGLE_PLAYBACK) => Command::TogglePlayback,
                eframe::DockEvent::Item(NEXT) => Command::Next,
                eframe::DockEvent::Item(PREVIOUS) => Command::Previous,
                eframe::DockEvent::Item(_) => return,
            };
            relay.emit(command);
        });
        if !installed {
            return Err(Error("The Dock menu is unavailable".into()));
        }
        set_menu(language, false);
        Ok(Self)
    }

    pub(super) fn available(&self) -> bool {
        true
    }

    pub(super) fn set_state(&mut self, language: Language, playing: bool) {
        set_menu(language, playing);
    }
}

impl Drop for Backend {
    fn drop(&mut self) {
        eframe::clear_dock_handler();
    }
}

fn set_menu(language: Language, playing: bool) {
    let labels = labels(language, playing);
    eframe::set_dock_menu(&[
        (labels.playback, TOGGLE_PLAYBACK),
        (labels.next, NEXT),
        (labels.previous, PREVIOUS),
    ]);
}
