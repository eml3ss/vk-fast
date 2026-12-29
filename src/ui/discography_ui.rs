//! An artist's whole discography on one page: the releases are laid out like
//! album pages, one after another. This module chooses and orders them and
//! draws the tabs that filter them; the application draws each release with
//! the album page's header and track rows.
use eframe::egui::{self, Align, FontId, Layout, Sense, Stroke};

use crate::{
    i18n::Language,
    ui::theme,
    vk::artist_releases::{Kind, Release},
};

/// Which releases the page lists.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Filter {
    #[default]
    All,
    Albums,
    Singles,
}

impl Filter {
    const ALL: [Self; 3] = [Self::All, Self::Albums, Self::Singles];

    fn label(self, language: Language) -> &'static str {
        match self {
            Self::All => language.text("Все", "All"),
            Self::Albums => language.text("Альбомы", "Albums"),
            Self::Singles => language.text("Синглы и EP", "Singles & EPs"),
        }
    }

    /// The same split as the artist page's tabs: a release VK does not
    /// classify counts as an album.
    pub fn keeps(self, release: &Release) -> bool {
        match self {
            Self::All => true,
            Self::Albums => matches!(release.kind, Kind::Album | Kind::Unknown),
            Self::Singles => matches!(release.kind, Kind::Single | Kind::Ep),
        }
    }
}

/// The releases shown by release date, newest first unless `oldest_first`.
/// VK lists albums and singles apart, each newest first, and gives only the
/// year: inside one year its order stays (turned over for oldest first).
pub fn arrange(releases: &[Release], filter: Filter, oldest_first: bool) -> Vec<&Release> {
    let mut shown: Vec<&Release> = releases
        .iter()
        .filter(|release| filter.keeps(release))
        .collect();
    if oldest_first {
        shown.reverse();
        // Releases without a year stay at the end either way.
        shown.sort_by_key(|release| release.year.unwrap_or(u32::MAX));
    } else {
        shown.sort_by_key(|release| std::cmp::Reverse(release.year.unwrap_or(0)));
    }
    shown
}

/// The kind above a release's title, as an album page's "ALBUM".
pub fn kicker(kind: Kind, language: Language) -> String {
    kind.label(language).to_uppercase()
}

/// The tabs under the heading, like the artist page's discography tabs, and
/// the release date order on the right, like a track list's sorted column.
/// Returns true when either changed.
pub fn tabs(
    ui: &mut egui::Ui,
    language: Language,
    filter: &mut Filter,
    oldest_first: &mut bool,
) -> bool {
    let before = (*filter, *oldest_first);
    ui.horizontal(|ui| {
        let tabs = Filter::ALL.map(|item| (item, item.label(language)));
        crate::ui::tabs::items(ui, "discography", filter, &tabs);
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            // Clear of the list's scrollbar below, with a little room.
            ui.add_space(ui.spacing().scroll.allocated_width() + 4.0);
            if release_date(ui, language, *oldest_first) {
                *oldest_first = !*oldest_first;
            }
        });
    });
    (*filter, *oldest_first) != before
}

/// "Release date" with a triangle for its direction. Returns true when clicked.
fn release_date(ui: &mut egui::Ui, language: Language, oldest_first: bool) -> bool {
    let label = language.text("Дата выпуска", "Release date");
    let galley =
        ui.painter()
            .layout_no_wrap(label.into(), FontId::proportional(14.0), theme::muted());
    let (rect, response) =
        ui.allocate_exact_size(egui::vec2(galley.size().x + 14.0, 28.0), Sense::click());
    let color = if response.hovered() || response.has_focus() {
        ui.visuals().text_color()
    } else {
        theme::muted()
    };
    ui.painter().galley_with_override_text_color(
        egui::pos2(rect.left(), rect.center().y - galley.size().y * 0.5),
        galley,
        color,
    );
    let center = egui::pos2(rect.right() - 4.0, rect.center().y);
    let points = if oldest_first {
        vec![
            center + egui::vec2(-3.5, 2.0),
            center + egui::vec2(3.5, 2.0),
            center + egui::vec2(0.0, -2.5),
        ]
    } else {
        vec![
            center + egui::vec2(-3.5, -2.0),
            center + egui::vec2(3.5, -2.0),
            center + egui::vec2(0.0, 2.5),
        ]
    };
    ui.painter()
        .add(egui::Shape::convex_polygon(points, color, Stroke::NONE));
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), label)
    });
    response
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(if oldest_first {
            language.text("Сначала старые", "Oldest first")
        } else {
            language.text("Сначала новые", "Newest first")
        })
        .clicked()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::AlbumRef;

    fn release(id: i64, kind: Kind, year: Option<u32>) -> Release {
        Release {
            album: AlbumRef {
                id,
                owner_id: -1,
                title: format!("Release {id}"),
                access_key: None,
                cover_url: None,
            },
            kind,
            year,
            artists: None,
        }
    }

    #[test]
    fn releases_are_filtered_and_ordered_by_release_date_either_way() {
        let all = [
            release(1, Kind::Album, Some(2024)),
            release(2, Kind::Album, Some(2020)),
            release(3, Kind::Single, Some(2026)),
            release(4, Kind::Ep, Some(2024)),
            release(5, Kind::Unknown, None),
        ];
        let ids = |shown: Vec<&Release>| shown.iter().map(|r| r.album.id).collect::<Vec<_>>();
        assert_eq!(ids(arrange(&all, Filter::All, false)), [3, 1, 4, 2, 5]);
        assert_eq!(ids(arrange(&all, Filter::All, true)), [2, 4, 1, 3, 5]);
        assert_eq!(ids(arrange(&all, Filter::Albums, false)), [1, 2, 5]);
        assert_eq!(ids(arrange(&all, Filter::Singles, false)), [3, 4]);
    }

    #[test]
    fn the_kicker_names_the_kind_like_an_album_page() {
        assert_eq!(kicker(Kind::Album, Language::Russian), "АЛЬБОМ");
        assert_eq!(kicker(Kind::Single, Language::Russian), "СИНГЛ");
        assert_eq!(kicker(Kind::Ep, Language::English), "EP");
    }
}
