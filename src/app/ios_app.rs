//! iOS layout of the app: the native tab bar (Home, Search, My music), the
//! window kept out of the status bar and the Dynamic Island (safe area), no
//! left panel, and My music's Playlists tile, which opens the account's
//! playlists, albums and artists as a page of their own (`Collections`).
use super::*;

/// The Playlists tile on My music.
const TILE_HEIGHT: f32 = 76.0;
const TILE_COVER: f32 = 56.0;

impl MusicApp {
    /// Draws the app inside the safe area: below the status bar and the
    /// Dynamic Island and, turned sideways, clear of the notch. The bottom
    /// stays full: the tab bar there is the system's own.
    pub(super) fn render_in_safe_area(&mut self, ui: &mut egui::Ui) {
        let full = ui.max_rect();
        let safe = crate::ui::ios_tabs::safe_area();
        ui.painter().rect_filled(full, 0.0, theme::background());
        let rect = egui::Rect::from_min_max(
            full.min + egui::vec2(f32::from(safe.left), f32::from(safe.top)),
            egui::pos2(full.right() - f32::from(safe.right), full.bottom()),
        );
        ui.scope_builder(egui::UiBuilder::new().max_rect(rect), |ui| self.render(ui));
    }

    /// Home, Search and My music in the native tab bar; a tapped tab opens
    /// its page as the left panel's items do elsewhere.
    pub(super) fn sync_ios_tabs(&mut self, ctx: &egui::Context, frame: &eframe::Frame) {
        use crate::ui::ios_tabs::Tab;
        let selected = match self.page {
            // Settings are no tab; a tab closes them.
            _ if self.settings_open => None,
            MusicPage::Search(_) => Some(Tab::Search),
            MusicPage::Library | MusicPage::Collections => Some(Tab::Library),
            MusicPage::Playlist(_)
            | MusicPage::Album(_)
            | MusicPage::Artist(_)
            | MusicPage::LocalFiles => None,
            _ => Some(Tab::Home),
        };
        let hidden = self.lyrics.fullscreen || super::ios_now_playing::shown(ctx);
        match crate::ui::ios_tabs::sync(ctx, frame, self.language, selected, hidden) {
            Some(Tab::Home) => self.open_home(ctx),
            Some(Tab::Search) => self.open_search(ctx, None),
            Some(Tab::Library) => self.navigate_music(ctx, MusicPage::Library),
            None => {}
        }
    }

    /// A tile at the top of My music: «Плейлисты», how many, and the first
    /// one's cover; it opens the Playlists page.
    pub(super) fn playlists_tile(&mut self, ui: &mut egui::Ui) {
        let language = self.language;
        let items = self
            .local
            .sidebar
            .as_ref()
            .map_or(&self.playlist_items, |(_, items)| items);
        let count = items.len();
        let cover = items
            .iter()
            .find_map(|item| item.reference.cover_url.clone());
        ui.add_space(8.0);
        let (rect, response) = ui.allocate_exact_size(
            egui::vec2(ui.available_width(), TILE_HEIGHT),
            Sense::click(),
        );
        let response = response.on_hover_cursor(egui::CursorIcon::PointingHand);
        let fill = if response.is_pointer_button_down_on() {
            theme::selected()
        } else {
            theme::surface()
        };
        ui.painter().rect_filled(rect, 14.0, fill);
        let title = language.text("Плейлисты", "Playlists");
        let text_left = rect.left() + 18.0;
        ui.painter().text(
            egui::pos2(text_left, rect.center().y - 2.0),
            egui::Align2::LEFT_BOTTOM,
            title,
            egui::FontId::new(18.0, theme::semibold()),
            ui.visuals().text_color(),
        );
        if count > 0 {
            ui.painter().text(
                egui::pos2(text_left, rect.center().y + 2.0),
                egui::Align2::LEFT_TOP,
                count.to_string(),
                egui::FontId::proportional(14.0),
                theme::muted(),
            );
        }
        let art = egui::Rect::from_center_size(
            egui::pos2(rect.right() - 12.0 - TILE_COVER / 2.0, rect.center().y),
            egui::vec2(TILE_COVER, TILE_COVER),
        );
        let mut image = ui.new_child(
            egui::UiBuilder::new()
                .id(response.id.with("cover"))
                .max_rect(art)
                .layout(Layout::left_to_right(Align::Center)),
        );
        image.set_clip_rect(ui.clip_rect().intersect(art));
        self.covers
            .show_rounded(&mut image, cover.as_deref(), TILE_COVER, 8);
        response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, title));
        ui.add_space(12.0);
        if response.clicked() {
            self.navigate_music(ui.ctx(), MusicPage::Collections);
        }
    }
}
