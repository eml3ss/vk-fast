//! Pages have no Refresh button: one read from VK a while ago is read again
//! when it is opened, behind what it shows. Ctrl + R and F5 do it at once, and
//! a page that could not be read has "Retry" under its error.
use super::*;

#[cfg(test)]
mod tests;

/// How old a page may be when it is opened.
const STALE: Duration = Duration::from_secs(10 * 60);
/// As many pages as history keeps.
const PAGES: usize = 128;

pub(super) struct PageAge {
    /// Home and My music are read at startup, before anyone opens them.
    started: Instant,
    /// When the pages opened since were read again.
    read: Vec<(MusicPage, Instant)>,
    #[cfg(test)]
    ahead: Duration,
}

impl Default for PageAge {
    fn default() -> Self {
        Self {
            started: Instant::now(),
            read: Vec::new(),
            #[cfg(test)]
            ahead: Duration::ZERO,
        }
    }
}

impl PageAge {
    /// Whether `page` is to be read again as it is opened: it is old, or
    /// `failed` the last time.
    fn due(&mut self, page: &MusicPage, failed: bool) -> bool {
        let now = Instant::now();
        #[cfg(test)]
        let now = now + self.ahead;
        let known = self.read.iter().position(|(own, _)| own == page);
        let read = known.map_or(self.started, |index| self.read[index].1);
        if !failed && now.saturating_duration_since(read) < STALE {
            return false;
        }
        if let Some(index) = known {
            self.read.remove(index);
        } else if self.read.len() == PAGES {
            self.read.remove(0);
        }
        self.read.push((page.clone(), now));
        true
    }
}

impl MusicApp {
    /// Reads the page just opened again if it is old.
    pub(super) fn freshen_page(&mut self, ctx: &egui::Context) {
        if self.settings_open || self.demo || self.session.is_none() {
            return;
        }
        let failed = match &self.page {
            MusicPage::Home => self.home_error.is_some(),
            MusicPage::Library => self.audio_error.is_some(),
            MusicPage::Recent => self.recents.error.is_some(),
            MusicPage::Explore(_)
            | MusicPage::Artist(_)
            | MusicPage::Album(_)
            | MusicPage::Playlist(_)
            | MusicPage::Owner(_) => false,
            _ => return,
        };
        if !self.page_age.due(&self.page, failed) {
            return;
        }
        let shown = self
            .page
            .data_key()
            .and_then(|key| self.details.get(&key))
            .is_some_and(|page| !page.unfinished());
        self.reload_page(ctx);
        self.detail_quiet = shown && self.detail_request.is_some();
    }

    /// The error of a page that could not be read, and "Retry" under it.
    pub(super) fn page_error(&mut self, ui: &mut egui::Ui, text: String) {
        let retry = theme::inset_heading(ui, |ui| {
            ui.add(egui::Label::new(RichText::new(text).color(theme::error())).wrap());
            ui.add_space(6.0);
            ui.button(self.language.text("Повторить", "Retry"))
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .clicked()
        });
        ui.add_space(12.0);
        if retry {
            self.reload_page(ui.ctx());
        }
    }
}
