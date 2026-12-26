//! Sorting a track list from its column header: title, date added (only
//! where VK reports it) and duration. A third click returns VK's order.
use super::*;
use std::sync::Weak;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Column {
    #[default]
    Original,
    Title,
    Album,
    Added,
    Duration,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Sort {
    pub column: Column,
    pub descending: bool,
}

/// A sorted row order and what it was built from: list origin, sort,
/// view revision, list length and filter.
pub(super) type Cached = (String, Sort, u64, usize, String, Arc<[usize]>);

/// The whole list of a page that sorts it: a VK page or the local files.
#[derive(Clone, Copy)]
pub(super) enum PageList<'a> {
    Detail(&'a Arc<DetailPage>),
    Local(&'a Arc<[Track]>),
}

impl<'a> PageList<'a> {
    fn tracks(self) -> &'a [Track] {
        match self {
            Self::Detail(page) => page.tracks(),
            Self::Local(tracks) => tracks,
        }
    }
}

enum PageSource {
    Detail(Weak<DetailPage>),
    Local(Weak<[Track]>),
}

/// A sorted page's row order and the list it was made from.
///
/// The weak pointer is a stamp that cannot go stale: while it lives, its
/// address is not given to another list, and a change in place
/// (`Arc::make_mut`) moves a list with weak pointers to a new address. So
/// the same address means the same, unchanged tracks, whoever edits them.
pub(super) struct PageOrder {
    source: PageSource,
    sort: Sort,
    rows: Arc<[usize]>,
}

impl PageOrder {
    pub(super) fn new(list: PageList, sort: Sort) -> Self {
        let tracks = list.tracks();
        Self {
            source: match list {
                PageList::Detail(page) => PageSource::Detail(Arc::downgrade(page)),
                PageList::Local(tracks) => PageSource::Local(Arc::downgrade(tracks)),
            },
            sort,
            rows: order(tracks, 0..tracks.len(), sort).into(),
        }
    }

    /// The kept rows, if they are of this very list in this sort.
    pub(super) fn rows_of(&self, list: PageList, sort: Sort) -> Option<Arc<[usize]>> {
        let same = match (&self.source, list) {
            (PageSource::Detail(kept), PageList::Detail(page)) => {
                std::ptr::addr_eq(kept.as_ptr(), Arc::as_ptr(page))
            }
            (PageSource::Local(kept), PageList::Local(tracks)) => {
                std::ptr::addr_eq(kept.as_ptr(), Arc::as_ptr(tracks))
            }
            _ => false,
        };
        (same && self.sort == sort).then(|| self.rows.clone())
    }

    pub(super) fn rows(&self) -> Arc<[usize]> {
        self.rows.clone()
    }
}

/// Width of the date column in a track row: wide enough for its Russian
/// header and sort arrow to stay clear of the row buttons.
pub(super) const DATE_WIDTH: f32 = 138.0;
/// The middle of a row's duration, from the row's inner right edge.
const DURATION_CENTER: f32 = 36.0;
/// Narrowest title before the list drops a column.
const TITLE_MIN: f32 = 200.0;
const ALBUM_MIN: f32 = 140.0;
const GAP: f32 = 6.0;

/// The optional columns a list offers.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Extra {
    pub album: bool,
    pub date: bool,
}

/// Column widths of one row; header and rows share them.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Columns {
    pub title: f32,
    pub album: Option<f32>,
    pub date: Option<f32>,
}

/// Narrowest the date column can be dragged: a date still fits.
const DATE_MIN: f32 = 96.0;

pub(super) use crate::storage::preferences::TrackColumns;

thread_local! {
    static CHOSEN: std::cell::Cell<TrackColumns> = std::cell::Cell::new(TrackColumns::default());
}

/// The widths dragged in a column header, in effect on this (UI) thread.
pub(super) fn chosen() -> TrackColumns {
    CHOSEN.with(std::cell::Cell::get)
}

pub(super) fn choose(columns: TrackColumns) {
    CHOSEN.with(|chosen| chosen.set(columns));
}

impl Extra {
    /// Fits the columns into `rest`, the width for title, album and date.
    /// A narrow list drops the date first, then the album.
    pub(super) fn fit(self, rest: f32) -> Columns {
        self.fit_with(rest, chosen())
    }

    fn fit_with(self, rest: f32, chosen: TrackColumns) -> Columns {
        let date_wanted = chosen
            .date
            .map_or(DATE_WIDTH, |share| (share * rest).max(DATE_MIN));
        let date_least = date_wanted.min(DATE_WIDTH);
        let need = |album: bool, date: bool| {
            TITLE_MIN
                + if album { GAP + ALBUM_MIN } else { 0.0 }
                + if date { GAP + date_least } else { 0.0 }
        };
        let mut date = self.date;
        let mut album = self.album;
        if date && rest < need(album, true) {
            date = false;
        }
        if album && rest < need(true, date) {
            album = false;
        }
        let date = date.then(|| {
            let room = rest - TITLE_MIN - GAP - if album { GAP + ALBUM_MIN } else { 0.0 };
            date_wanted.min(room).max(DATE_MIN)
        });
        let flexible = (rest - date.map_or(0.0, |width| GAP + width)).max(0.0);
        if album {
            let pair = (flexible - GAP).max(0.0);
            // Like other players, the album takes a share of the title
            // unless its column was dragged.
            let wanted = chosen.album.map_or(pair * 0.4, |share| share * rest);
            let album = wanted.min((pair - TITLE_MIN).max(ALBUM_MIN)).max(ALBUM_MIN);
            Columns {
                title: (pair - album).max(0.0),
                album: Some(album),
                date,
            }
        } else {
            Columns {
                title: flexible,
                album: None,
                date,
            }
        }
    }
}

impl Sort {
    pub fn active(self) -> bool {
        self.column != Column::Original || self.descending
    }

    /// "#" clicked: the list from its end.
    pub fn reversed(self) -> bool {
        self.column == Column::Original && self.descending
    }

    /// Ascending, then descending, then VK's own order. Dates start with the
    /// newest, like other players.
    pub fn clicked(self, column: Column) -> Self {
        if column == Column::Original {
            // VK's order is already ascending: "#" toggles the reverse.
            return Self {
                column,
                descending: !self.reversed(),
            };
        }
        if self.column != column {
            return Self {
                column,
                descending: column == Column::Added,
            };
        }
        if self.descending == (column == Column::Added) {
            Self {
                column,
                descending: !self.descending,
            }
        } else {
            Self::default()
        }
    }
}

/// Source indices in display order. Ties keep VK's order.
pub(super) fn order(tracks: &[Track], rows: impl Iterator<Item = usize>, sort: Sort) -> Vec<usize> {
    let mut rows: Vec<usize> = rows.filter(|index| *index < tracks.len()).collect();
    if !sort.active() {
        return rows;
    }
    if sort.reversed() {
        rows.reverse();
        return rows;
    }
    let titles: HashMap<usize, String> = match sort.column {
        Column::Title => rows
            .iter()
            .map(|index| (*index, tracks[*index].display_title().to_lowercase()))
            .collect(),
        Column::Album => rows
            .iter()
            .map(|index| {
                (
                    *index,
                    tracks[*index]
                        .display_album_title()
                        .map(str::to_lowercase)
                        .unwrap_or_default(),
                )
            })
            .collect(),
        _ => HashMap::new(),
    };
    rows.sort_by(|a, b| {
        let ordering = match sort.column {
            Column::Original => std::cmp::Ordering::Equal,
            Column::Title => titles[a].cmp(&titles[b]),
            // Tracks without an album stay last in both directions.
            Column::Album => match (titles[a].is_empty(), titles[b].is_empty()) {
                (false, true) | (true, false) if sort.descending => {
                    titles[b].is_empty().cmp(&titles[a].is_empty())
                }
                (false, true) | (true, false) => titles[a].is_empty().cmp(&titles[b].is_empty()),
                _ => titles[a].cmp(&titles[b]),
            },
            Column::Added => tracks[*a].added.cmp(&tracks[*b].added),
            Column::Duration => tracks[*a].duration.cmp(&tracks[*b].duration),
        };
        if sort.descending {
            ordering.reverse()
        } else {
            ordering
        }
    });
    rows
}

/// "8 авг. 2022" / "Aug 8, 2022", in local time.
pub(super) fn date_label(timestamp: i64, language: Language) -> String {
    use chrono::{Datelike, TimeZone};
    let Some(date) = chrono::Local.timestamp_opt(timestamp, 0).single() else {
        return String::new();
    };
    const RU: [&str; 12] = [
        "янв.",
        "февр.",
        "мар.",
        "апр.",
        "мая",
        "июн.",
        "июл.",
        "авг.",
        "сент.",
        "окт.",
        "нояб.",
        "дек.",
    ];
    const EN: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let month = date.month0() as usize;
    match language {
        Language::Russian => format!("{} {} {}", date.day(), RU[month], date.year()),
        Language::English => format!("{} {}, {}", EN[month], date.day(), date.year()),
    }
}

/// The column header above a track list; returns the column clicked.
pub(super) fn header(
    ui: &mut egui::Ui,
    language: Language,
    sort: Sort,
    extra: Extra,
    index_width: f32,
    scrollbar: bool,
    // What the rows keep on the right for their buttons and duration.
    controls: f32,
) -> Option<Column> {
    // iOS lists have no columns: a title, its artists and "⋯".
    if cfg!(target_os = "ios") {
        return None;
    }
    columns_header(
        ui,
        language,
        Some(sort),
        extra,
        index_width,
        scrollbar,
        controls,
    )
}

/// The same header over a list that keeps its order (a release in an
/// artist's discography): the columns are labels, not sort buttons.
pub(super) fn plain_header(ui: &mut egui::Ui, language: Language, index_width: f32, controls: f32) {
    if cfg!(target_os = "ios") {
        return;
    }
    columns_header(
        ui,
        language,
        None,
        Extra::default(),
        index_width,
        false,
        controls,
    );
}

/// Height of the "Shuffle" row under a list's column header: thinner than a
/// track row (54) so it reads as a control, not as a track.
pub(super) const SHUFFLE_ROW_HEIGHT: f32 = 30.0;

/// How far the "Shuffle" highlight reaches above and below its row, into
/// the gaps around it, so it is as roomy as a track row's.
pub(super) const SHUFFLE_HOVER_REACH: f32 = 4.0;

/// Extra room under the "Shuffle" row: a track's cover sits inside its row,
/// so without it the gap under the highlight looked smaller than the one
/// between the column header and the highlight.
pub(super) const SHUFFLE_GAP_BELOW: f32 = 5.0;

/// Extra room above the row on pages without their own list scroll area,
/// where My music's list adds its spacing and the highlight's reach, so the
/// row stands as far under the column header everywhere.
const SHUFFLE_PAGE_GAP_ABOVE: f32 = 8.0;

/// "Shuffle" over a track list, laid out like a row: the icon where the
/// rows have their cover, the label where they have their title. Returns
/// whether it was clicked.
pub(super) fn shuffle_row(ui: &mut egui::Ui, language: Language, index_width: f32) -> bool {
    let (place, _) = ui.allocate_exact_size(
        egui::vec2(
            ui.available_width(),
            SHUFFLE_PAGE_GAP_ABOVE + SHUFFLE_ROW_HEIGHT + SHUFFLE_GAP_BELOW,
        ),
        Sense::hover(),
    );
    let rect = egui::Rect::from_min_size(
        place.min + egui::vec2(0.0, SHUFFLE_PAGE_GAP_ABOVE),
        egui::vec2(place.width(), SHUFFLE_ROW_HEIGHT),
    );
    shuffle_row_at(ui, rect, language, index_width)
}

/// The same row at a place given by the list (inside its scroll area).
pub(super) fn shuffle_row_at(
    ui: &mut egui::Ui,
    rect: egui::Rect,
    language: Language,
    index_width: f32,
) -> bool {
    let response = ui
        .interact(rect, ui.id().with("list-shuffle"), Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    let hovered = ui.is_enabled() && response.hovered();
    if hovered {
        ui.painter().rect_filled(
            rect.expand2(egui::vec2(0.0, SHUFFLE_HOVER_REACH)),
            5.0,
            theme::surface(),
        );
    }
    let inner = rect.shrink2(egui::vec2(4.0, 0.0));
    let cover_left = inner.left() + index_width + 6.0;
    // The icon over the middle of the rows' covers.
    icons::paint(
        ui.painter(),
        egui::Rect::from_center_size(
            egui::pos2(cover_left + 20.0, rect.center().y),
            egui::vec2(20.0, 20.0),
        ),
        Icon::Shuffle,
        theme::accent(),
    );
    let label = language.text("Перемешать", "Shuffle");
    ui.painter().text(
        egui::pos2(cover_left + 40.0 + 6.0, rect.center().y),
        egui::Align2::LEFT_CENTER,
        label,
        egui::FontId::new(14.0, theme::semibold()),
        if hovered {
            theme::strong()
        } else {
            ui.visuals().text_color()
        },
    );
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), label)
    });
    response.clicked()
}

fn columns_header(
    ui: &mut egui::Ui,
    language: Language,
    sort: Option<Sort>,
    extra: Extra,
    index_width: f32,
    scrollbar: bool,
    controls: f32,
) -> Option<Column> {
    let sortable = sort.is_some();
    let sort = sort.unwrap_or_default();
    let (full, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 30.0), Sense::hover());
    // Rows inside their own scroll area leave room for its bar on the right.
    let mut rect = full;
    if scrollbar {
        rect.max.x -= ui.spacing().scroll.allocated_width();
    }
    // The same insets as a track row: 4 px, then index, cover and title.
    let inner = rect.shrink2(egui::vec2(4.0, 0.0));
    let title_left = inner.left() + index_width + 6.0;
    let rest = inner.width() - index_width - 6.0 - 40.0 - 6.0 - controls;
    let columns = extra.fit(rest);
    let title_width = columns.title;
    let album_left = title_left + 40.0 + 6.0 + title_width + GAP;
    let date_left = album_left + columns.album.map_or(0.0, |width| width + GAP);
    let font = egui::FontId::proportional(11.5);
    let mut clicked = None;
    let mut cell = |ui: &mut egui::Ui,
                    column: Column,
                    area: egui::Rect,
                    label: Option<&str>,
                    align: egui::Align2,
                    tooltip: &str| {
        // A dragged-narrow column cuts its label instead of running on.
        let painter = ui.painter().with_clip_rect(ui.clip_rect().intersect(area));
        let response = if sortable {
            ui.interact(
                area,
                ui.id().with(("track-sort", column as u8)),
                Sense::click(),
            )
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .on_hover_text(tooltip)
        } else {
            ui.interact(
                area,
                ui.id().with(("track-sort", column as u8)),
                Sense::hover(),
            )
        };
        let selected = sort.column == column && sort.active();
        let color = if selected {
            theme::accent()
        } else if sortable && response.hovered() {
            ui.visuals().text_color()
        } else {
            theme::muted()
        };
        let anchor = match align {
            egui::Align2::RIGHT_CENTER => area.right_center(),
            egui::Align2::CENTER_CENTER => area.center(),
            _ => area.left_center(),
        };
        let end = if let Some(label) = label {
            let text = painter.text(anchor, align, label, font.clone(), color);
            if align == egui::Align2::RIGHT_CENTER {
                text.left() - 4.0
            } else {
                text.right() + 4.0
            }
        } else {
            // A row's duration follows its buttons and ends about 21 px
            // before the row's edge; the clock sits over its middle.
            let icon = egui::Rect::from_center_size(
                area.right_center() - egui::vec2(DURATION_CENTER, 0.0),
                egui::vec2(14.0, 14.0),
            );
            icons::paint(ui.painter(), icon, Icon::Clock, color);
            icon.left() - 3.0
        };
        if selected {
            // A small triangle beside the label shows the direction.
            let center = egui::pos2(
                if align == egui::Align2::RIGHT_CENTER {
                    end - 3.0
                } else {
                    end + 3.0
                },
                area.center().y,
            );
            let points = if sort.descending {
                vec![
                    center + egui::vec2(-3.5, -2.0),
                    center + egui::vec2(3.5, -2.0),
                    center + egui::vec2(0.0, 2.5),
                ]
            } else {
                vec![
                    center + egui::vec2(-3.5, 2.0),
                    center + egui::vec2(3.5, 2.0),
                    center + egui::vec2(0.0, -2.5),
                ]
            };
            painter.add(egui::Shape::convex_polygon(
                points,
                color,
                egui::Stroke::NONE,
            ));
        }
        if response.clicked() {
            clicked = Some(column);
        }
    };
    let t = |ru, en| language.text(ru, en);
    let mid = |left: f32, width: f32| {
        egui::Rect::from_min_size(
            egui::pos2(left, rect.top()),
            egui::vec2(width.max(1.0), 30.0),
        )
    };
    cell(
        ui,
        Column::Original,
        mid(inner.left(), index_width),
        Some("#"),
        egui::Align2::CENTER_CENTER,
        if sort.reversed() {
            t("С начала списка", "From the start")
        } else {
            t("С конца списка", "From the end")
        },
    );
    cell(
        ui,
        Column::Title,
        mid(title_left, 40.0 + 6.0 + title_width),
        Some(t("НАЗВАНИЕ", "TITLE")),
        egui::Align2::LEFT_CENTER,
        t("Сортировать по названию", "Sort by title"),
    );
    if let Some(width) = columns.album {
        cell(
            ui,
            Column::Album,
            mid(album_left, width),
            Some(t("АЛЬБОМ", "ALBUM")),
            egui::Align2::LEFT_CENTER,
            t("Сортировать по альбому", "Sort by album"),
        );
    }
    if let Some(width) = columns.date {
        cell(
            ui,
            Column::Added,
            mid(date_left, width),
            Some(t("ДАТА ДОБАВЛЕНИЯ", "DATE ADDED")),
            egui::Align2::LEFT_CENTER,
            t("Сортировать по дате добавления", "Sort by date added"),
        );
    }
    cell(
        ui,
        Column::Duration,
        mid(inner.right() - 80.0, 80.0),
        None,
        egui::Align2::RIGHT_CENTER,
        t("Сортировать по длительности", "Sort by duration"),
    );
    // The divider stands as far before a column's label as TITLE stands
    // after "#".
    let hash = ui
        .painter()
        .layout_no_wrap("#".into(), font.clone(), theme::muted())
        .size()
        .x;
    let divider_gap = title_left - (inner.left() + (index_width + hash) * 0.5);
    resize_handles(
        ui,
        rect,
        extra,
        rest,
        columns,
        (album_left, date_left),
        divider_gap,
    );
    ui.painter().hline(
        full.x_range(),
        rect.bottom() - 0.5,
        egui::Stroke::new(1.0, ui.visuals().widgets.noninteractive.bg_stroke.color),
    );
    ui.add_space(4.0);
    clicked
}

/// Handles on the borders between Title, Album and Date added: dragging one
/// moves only that border, a double click returns every column to its own
/// width. The choice is saved when the drag ends.
fn resize_handles(
    ui: &mut egui::Ui,
    rect: egui::Rect,
    extra: Extra,
    rest: f32,
    columns: Columns,
    // Where the album and date columns start.
    (album_left, date_left): (f32, f32),
    divider_gap: f32,
) {
    if rest <= 0.0 {
        return;
    }
    let before = chosen();
    let mut after = before;
    let mut save = false;
    let mut border = |ui: &mut egui::Ui, x: f32, which: u8, drag: &dyn Fn(f32) -> TrackColumns| {
        // The divider (and its grab zone) stands as far before the
        // column's label as TITLE after "#"; dragging moves the border.
        let line = x + GAP * 0.5 - divider_gap;
        let area = egui::Rect::from_center_size(
            egui::pos2(line, rect.center().y),
            egui::vec2(14.0, rect.height()),
        );
        let response = ui
            .interact(
                area,
                ui.id().with(("column-resize", which)),
                Sense::click_and_drag(),
            )
            .on_hover_cursor(egui::CursorIcon::ResizeHorizontal);
        // Always a faint divider, so the border can be found; brighter
        // under the pointer, accent while dragged.
        let (width, color) = if response.dragged() {
            (2.0, theme::accent())
        } else if response.hovered() {
            (1.0, ui.visuals().text_color())
        } else {
            (1.0, ui.visuals().widgets.noninteractive.bg_stroke.color)
        };
        ui.painter().vline(
            line,
            egui::Rangef::new(rect.center().y - 8.0, rect.center().y + 8.0),
            egui::Stroke::new(width, color),
        );
        if response.double_clicked() {
            after = TrackColumns::default();
            save = true;
        } else if response.dragged() && response.drag_delta().x != 0.0 {
            // Refit, so a border pushed too far stops where the columns do;
            // a column this list does not show keeps its saved width.
            let wanted = drag(x + GAP * 0.5 + response.drag_delta().x);
            let fitted = extra.fit_with(rest, wanted);
            let refit = |wanted: Option<f32>, fitted: Option<f32>| match fitted {
                Some(width) => wanted.map(|_| width / rest),
                None => wanted,
            };
            after = TrackColumns {
                album: refit(wanted.album, fitted.album),
                date: refit(wanted.date, fitted.date),
            };
        }
        if response.drag_stopped() {
            save = true;
        }
    };
    if let Some(album) = columns.album {
        let album_end = album_left + album;
        border(ui, album_left - GAP * 0.5, 0, &|start| TrackColumns {
            album: Some((album_end - start) / rest),
            ..before
        });
    }
    if let Some(date) = columns.date {
        let date_end = date_left + date;
        border(ui, date_left - GAP * 0.5, 1, &|start| {
            let width = date_end - start;
            TrackColumns {
                // The album gives or takes what the date does, so the
                // title stays where it is.
                album: columns
                    .album
                    .map(|album| (album + date - width) / rest)
                    .or(before.album),
                date: Some(width / rest),
            }
        });
    }
    if after != before {
        choose(after);
        ui.ctx().request_repaint();
    }
    if save {
        crate::diagnostics::event(
            "ui",
            if after.is_default() {
                "track columns reset"
            } else {
                "track columns resized"
            },
        );
        if !cfg!(test) {
            let _ = std::thread::Builder::new()
                .name("save-track-columns".into())
                .spawn(move || crate::storage::preferences::save_track_columns(after));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn track(id: i64, title: &str, duration: u32, added: Option<i64>) -> Track {
        let mut track = crate::app::tests::page(1, &[id]).items.remove(0);
        track.title = title.into();
        track.duration = duration;
        track.added = added;
        track
    }

    #[test]
    fn columns_sort_both_ways_then_return_to_vk_order() {
        let tracks = [
            track(1, "beta", 200, Some(30)),
            track(2, "Alpha", 100, Some(10)),
            track(3, "gamma", 300, Some(20)),
        ];
        let by = |sort| order(&tracks, 0..tracks.len(), sort);
        let mut sort = Sort::default();
        assert_eq!(by(sort), [0, 1, 2]);
        sort = sort.clicked(Column::Title);
        assert_eq!(by(sort), [1, 0, 2]);
        sort = sort.clicked(Column::Title);
        assert_eq!(by(sort), [2, 0, 1]);
        sort = sort.clicked(Column::Title);
        assert!(!sort.active());
        sort = sort.clicked(Column::Added);
        assert_eq!(by(sort), [0, 2, 1], "dates start with the newest");
        sort = sort.clicked(Column::Added);
        assert_eq!(by(sort), [1, 2, 0]);
        sort = sort.clicked(Column::Duration);
        assert_eq!(by(sort), [1, 0, 2]);
        // A filtered list keeps only its rows.
        assert_eq!(order(&tracks, [2, 0].into_iter(), sort), [0, 2]);
        sort = sort.clicked(Column::Original);
        assert!(sort.reversed());
        assert_eq!(by(sort), [2, 1, 0], "# lists from the end");
        sort = sort.clicked(Column::Original);
        assert!(!sort.active());
    }

    #[test]
    fn a_kept_page_order_is_only_for_its_own_unchanged_list() {
        let tracks = |first: i64| -> Vec<Track> {
            (first..first + 5)
                .map(|id| track(id, &format!("{}", id % 3), id as u32, None))
                .collect()
        };
        let sort = Sort::default().clicked(Column::Title);
        let local: Arc<[Track]> = tracks(1).into();
        let kept = PageOrder::new(PageList::Local(&local), sort);
        let list = PageList::Local(&local);
        assert_eq!(
            kept.rows_of(list, sort).as_deref(),
            Some(&order(&local, 0..5, sort)[..])
        );
        assert!(kept.rows_of(list, sort.clicked(Column::Title)).is_none());
        // A list freed and another made in its place, as after a scan: the
        // allocator likes to give the same address again.
        let mut local = local;
        for first in 2..200 {
            let kept = PageOrder::new(PageList::Local(&local), sort);
            drop(std::mem::take(&mut local));
            local = tracks(first).into();
            assert!(kept.rows_of(PageList::Local(&local), sort).is_none());
        }
        // Every edit of a stored page goes through `make_mut`, whether or
        // not something else holds the page then.
        let mut page = Arc::new(DetailPage::Album(crate::vk::api::AlbumPage {
            kind: Default::default(),
            album: AlbumRef {
                id: 1,
                owner_id: 1,
                title: String::new(),
                access_key: None,
                cover_url: None,
            },
            artists: Vec::new(),
            year: None,
            description: None,
            creator: None,
            tracks: tracks(1),
            total_tracks: None,
            stats: Default::default(),
        }));
        for held in [false, true] {
            let kept = PageOrder::new(PageList::Detail(&page), sort);
            assert!(kept.rows_of(PageList::Detail(&page), sort).is_some());
            let _held = held.then(|| page.clone());
            if let DetailPage::Album(album) = Arc::make_mut(&mut page) {
                album.tracks[0].title = "9".into();
            }
            assert!(kept.rows_of(PageList::Detail(&page), sort).is_none());
        }
    }

    #[test]
    fn the_date_header_and_its_sort_arrow_fit_before_the_row_buttons() {
        let ctx = egui::Context::default();
        crate::ui::theme::install(&ctx);
        let mut output = ctx.run_ui(egui::RawInput::default(), |_| {});
        output.textures_delta.clear();
        for label in ["ДАТА ДОБАВЛЕНИЯ", "DATE ADDED"] {
            let width = ctx.fonts_mut(|fonts| {
                fonts
                    .layout_no_wrap(
                        label.into(),
                        egui::FontId::proportional(11.5),
                        theme::muted(),
                    )
                    .size()
                    .x
            });
            // The label, the sort arrow (4 + 7 px) and a clear gap.
            assert!(width + 11.0 + 10.0 <= DATE_WIDTH, "{label}: {width}");
        }
    }

    #[test]
    fn dragging_a_header_border_moves_only_that_border_and_a_double_click_resets() {
        const INDEX: f32 = 30.0;
        const CONTROLS: f32 = 100.0;
        let ctx = egui::Context::default();
        let both = Extra {
            album: true,
            date: true,
        };
        let place = std::cell::Cell::new((0.0, 0.0));
        let frame = |events: Vec<egui::Event>| {
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1000.0, 60.0),
                    )),
                    events,
                    ..Default::default()
                },
                |ui| {
                    place.set((ui.max_rect().left(), ui.available_width()));
                    header(
                        ui,
                        Language::English,
                        Sort::default(),
                        both,
                        INDEX,
                        false,
                        CONTROLS,
                    );
                },
            );
            output.textures_delta.clear();
        };
        frame(Vec::new());
        // The header's own arithmetic: a 4 px inset, then index and cover.
        let (origin, width) = place.get();
        let rest = width - 8.0 - INDEX - 6.0 - 40.0 - 6.0 - CONTROLS;
        let left = origin + 4.0 + INDEX + 6.0;
        // Each divider (and its grab zone) stands this far before its
        // column's label: as far as TITLE after "#".
        let hash = ctx.fonts_mut(|fonts| {
            fonts
                .layout_no_wrap("#".into(), egui::FontId::proportional(11.5), theme::muted())
                .size()
                .x
        });
        let divider_gap = left - (origin + 4.0 + (INDEX + hash) * 0.5);
        let start = both.fit(rest);
        let drag = |x: f32, dx: f32| {
            let y = 8.0 + 15.0;
            frame(vec![egui::Event::PointerMoved(egui::pos2(x, y))]);
            frame(vec![egui::Event::PointerButton {
                pos: egui::pos2(x, y),
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: Default::default(),
            }]);
            for step in 1..=8 {
                frame(vec![egui::Event::PointerMoved(egui::pos2(
                    x + dx * step as f32 / 8.0,
                    y,
                ))]);
            }
            frame(vec![egui::Event::PointerButton {
                pos: egui::pos2(x + dx, y),
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: Default::default(),
            }]);
            frame(Vec::new());
        };

        // Title | Album: the album gives the title its width, the date stays.
        let title_album = left + 46.0 + start.title + GAP - divider_gap;
        drag(title_album, 60.0);
        let moved = both.fit(rest);
        let grown = moved.title - start.title;
        assert!(grown > 40.0 && grown <= 60.5, "{grown}");
        assert!((moved.album.unwrap() + grown - start.album.unwrap()).abs() < 0.01);
        assert_eq!(moved.date, start.date);

        // Album | Date: the date grows into the album, the title stays.
        let album_date = left + 46.0 + moved.title + GAP + moved.album.unwrap() + GAP - divider_gap;
        drag(album_date, -50.0);
        let wider = both.fit(rest);
        let date_grown = wider.date.unwrap() - moved.date.unwrap();
        assert!(date_grown > 30.0 && date_grown <= 50.5, "{date_grown}");
        assert!((wider.title - moved.title).abs() < 0.01);
        assert!((wider.album.unwrap() + date_grown - moved.album.unwrap()).abs() < 0.01);

        // Pushed far past the title's minimum, the border stops there.
        let title_album = left + 46.0 + wider.title + GAP - divider_gap;
        drag(title_album, -600.0);
        assert!((both.fit(rest).title - TITLE_MIN).abs() < 0.01);

        // A double click on a border brings back every column's own width.
        let border = left + 46.0 + both.fit(rest).title + GAP - divider_gap;
        frame(vec![egui::Event::PointerMoved(egui::pos2(border, 23.0))]);
        for _ in 0..2 {
            for pressed in [true, false] {
                frame(vec![egui::Event::PointerButton {
                    pos: egui::pos2(border, 23.0),
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: Default::default(),
                }]);
            }
        }
        assert_eq!(chosen(), TrackColumns::default());
        assert_eq!(both.fit(rest), start);
    }

    #[test]
    fn narrow_lists_drop_the_date_first_then_the_album() {
        let both = Extra {
            album: true,
            date: true,
        };
        let wide = both.fit(800.0);
        assert!(wide.date == Some(DATE_WIDTH) && wide.album.is_some());
        assert!((wide.title + GAP + wide.album.unwrap() + GAP + DATE_WIDTH - 800.0).abs() < 0.01);
        assert!((wide.album.unwrap() - (wide.title + wide.album.unwrap()) * 0.4).abs() < 0.01);
        let middle = both.fit(TITLE_MIN + GAP + ALBUM_MIN + 20.0);
        assert!(middle.date.is_none() && middle.album.is_some_and(|album| album >= ALBUM_MIN));
        assert!(middle.title >= TITLE_MIN);
        let narrow = both.fit(TITLE_MIN + 20.0);
        assert!(narrow.date.is_none() && narrow.album.is_none());
        assert_eq!(narrow.title, TITLE_MIN + 20.0);
        // A list without albums keeps its date longer.
        let dated = Extra {
            album: false,
            date: true,
        }
        .fit(TITLE_MIN + GAP + DATE_WIDTH);
        assert!(dated.date.is_some());
    }

    #[test]
    fn albums_sort_by_title_with_albumless_tracks_last() {
        let mut tracks = vec![
            track(1, "a", 1, None),
            track(2, "b", 1, None),
            track(3, "c", 1, None),
        ];
        for (track, album) in tracks.iter_mut().zip([Some("Beta"), None, Some("alpha")]) {
            track.album = album.map(|title| crate::model::AlbumRef {
                owner_id: -1,
                id: 1,
                title: title.into(),
                access_key: None,
                cover_url: None,
            });
        }
        let sort = Sort::default().clicked(Column::Album);
        assert_eq!(order(&tracks, 0..3, sort), [2, 0, 1]);
        assert_eq!(order(&tracks, 0..3, sort.clicked(Column::Album)), [0, 2, 1]);
    }

    #[test]
    fn dates_read_naturally_in_both_languages() {
        use chrono::TimeZone;
        let noon = chrono::Local
            .with_ymd_and_hms(2022, 8, 8, 12, 0, 0)
            .single()
            .unwrap()
            .timestamp();
        assert_eq!(date_label(noon, Language::Russian), "8 авг. 2022");
        assert_eq!(date_label(noon, Language::English), "Aug 8, 2022");
    }
}

#[cfg(test)]
mod layout_tests {
    use super::*;
    use crate::app::tests::{account_ui_frame, account_ui_text_rect, page, search_test_app};

    #[test]
    fn album_column_lines_up_with_rows_and_narrow_windows_drop_date_then_album() {
        let ctx = egui::Context::default();
        let mut app = search_test_app(&ctx);
        // Enough rows for the scrollbar the header leaves room for.
        let ids: Vec<i64> = (1..=40).collect();
        let mut tracks = page(ids.len(), &ids).items;
        for (index, track) in tracks.iter_mut().enumerate() {
            track.owner_id = 42;
            track.added = Some(1_660_000_000 + index as i64);
            track.album = Some(crate::model::AlbumRef {
                owner_id: -9,
                id: 5 + index as i64,
                title: format!("Record {index}"),
                access_key: None,
                cover_url: None,
            });
        }
        app.library.tracks = tracks;
        app.library.exhausted = true;
        app.page = MusicPage::Library;
        let mut frame = 0;
        let mut shown = Vec::new();
        for width in [1400.0, 940.0, 700.0] {
            let size = egui::vec2(width, 760.0);
            let mut output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
            for _ in 0..3 {
                output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
            }
            let album = account_ui_text_rect(&output, "ALBUM");
            let date = account_ui_text_rect(&output, "DATE ADDED");
            if let Some(header) = album {
                let row = account_ui_text_rect(&output, "Record 0").unwrap();
                assert!(
                    (row.left() - header.left()).abs() < 1.5,
                    "{row:?} {header:?}"
                );
                if let Some(date) = date {
                    assert!(date.left() > row.right());
                }
            } else {
                assert!(account_ui_text_rect(&output, "Record 0").is_none());
            }
            shown.push((album.is_some(), date.is_some()));
        }
        assert_eq!(shown, [(true, true), (true, false), (false, false)]);
    }
}
