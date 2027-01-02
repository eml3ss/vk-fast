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

/// The tracks a page shows of its list, in the order it shows them.
#[derive(Clone)]
pub(super) struct PageRows {
    /// Their places in the list.
    pub indices: Arc<[usize]>,
    /// The number of each row, from 0, when it is not the row's own: a track
    /// found by a search keeps the one it has in the whole list.
    numbers: Option<Arc<[usize]>>,
}

impl PageRows {
    fn new(tracks: &[Track], sort: Sort, query: &str) -> Self {
        let all = order(tracks, 0..tracks.len(), sort);
        if query.is_empty() {
            return Self {
                indices: all.into(),
                numbers: None,
            };
        }
        let query = query.to_lowercase();
        let (numbers, indices): (Vec<_>, Vec<_>) = all
            .into_iter()
            .enumerate()
            .filter(|(_, index)| tracks[*index].matches(&query))
            .unzip();
        Self {
            indices: indices.into(),
            numbers: Some(numbers.into()),
        }
    }

    pub(super) fn number(&self, row: usize) -> usize {
        self.numbers
            .as_ref()
            .and_then(|numbers| numbers.get(row).copied())
            .unwrap_or(row)
    }
}

/// The rows of a sorted or searched page and the list they were made from.
///
/// The weak pointer is a stamp that cannot go stale: while it lives, its
/// address is not given to another list, and a change in place
/// (`Arc::make_mut`) moves a list with weak pointers to a new address. So
/// the same address means the same, unchanged tracks, whoever edits them.
pub(super) struct PageOrder {
    source: PageSource,
    sort: Sort,
    query: String,
    rows: PageRows,
}

impl PageOrder {
    pub(super) fn new(list: PageList, sort: Sort, query: &str) -> Self {
        Self {
            source: match list {
                PageList::Detail(page) => PageSource::Detail(Arc::downgrade(page)),
                PageList::Local(tracks) => PageSource::Local(Arc::downgrade(tracks)),
            },
            sort,
            query: query.to_owned(),
            rows: PageRows::new(list.tracks(), sort, query),
        }
    }

    /// The kept rows, if they are of this very list in this sort and search.
    pub(super) fn rows_of(&self, list: PageList, sort: Sort, query: &str) -> Option<PageRows> {
        let same = match (&self.source, list) {
            (PageSource::Detail(kept), PageList::Detail(page)) => {
                std::ptr::addr_eq(kept.as_ptr(), Arc::as_ptr(page))
            }
            (PageSource::Local(kept), PageList::Local(tracks)) => {
                std::ptr::addr_eq(kept.as_ptr(), Arc::as_ptr(tracks))
            }
            _ => false,
        };
        (same && self.sort == sort && self.query == query).then(|| self.rows.clone())
    }

    pub(super) fn rows(&self) -> PageRows {
        self.rows.clone()
    }
}

/// Width of the date column in a track row: wide enough for its Russian
/// header and sort arrow to stay clear of the row buttons.
pub(super) const DATE_WIDTH: f32 = 138.0;
/// The middle of a usual duration ("2:14"), from the row's inner right edge.
const DURATION_CENTER: f32 = 37.0;
/// The space a row, and the header with it, leaves free on either side.
const ROW_INSET: f32 = 4.0;

/// The middle of the header's clock in a list that ends at `right`.
pub(super) fn clock_x(right: f32) -> f32 {
    right - ROW_INSET - DURATION_CENTER
}
/// Narrowest title before the list drops a column.
const TITLE_MIN: f32 = 200.0;
const ALBUM_MIN: f32 = 140.0;
const GAP: f32 = 6.0;

/// What a row keeps on the right for its duration.
const DURATION_ROOM: f32 = 54.0;
/// While a column hidden or shown from the header's menu is on its way, the
/// list counts as another one this much wider: only a change of the room
/// starts a move (`flow::settle_at`).
const CHOICE: f32 = 100_000.0;

/// The optional columns a list offers.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Extra {
    pub album: bool,
    pub date: bool,
    /// The list has a header, whose menu hides its columns. Any other list
    /// always shows its durations: there they could not be brought back.
    pub header: bool,
}

/// Column widths of one row; header and rows share them.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Columns {
    pub title: f32,
    pub album: Option<f32>,
    pub date: Option<f32>,
    /// How strongly the album and the date show: less than fully while the
    /// list, wider or narrower than before, gains or drops their column.
    pub album_shown: f32,
    pub date_shown: f32,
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

/// Remembers the columns for the next run.
fn save(columns: TrackColumns) {
    if !cfg!(test) {
        let _ = std::thread::Builder::new()
            .name("save-track-columns".into())
            .spawn(move || crate::storage::preferences::save_track_columns(columns));
    }
}

/// Whether the header's menu has hidden this column.
pub(super) fn hidden(column: Column) -> bool {
    let chosen = chosen();
    match column {
        Column::Album => chosen.hide_album,
        Column::Added => chosen.hide_date,
        Column::Duration => chosen.hide_duration,
        Column::Original | Column::Title => false,
    }
}

impl Extra {
    /// How much of the durations shows: it goes and comes smoothly.
    pub(super) fn duration_shown(self, ctx: &egui::Context) -> f32 {
        if !self.header {
            return 1.0;
        }
        let shown = f32::from(u8::from(!chosen().hide_duration));
        let id = egui::Id::new("track-duration-column");
        crate::ui::flow::settle_at(ctx, id, shown * CHOICE, shown)
    }

    /// The width a row keeps on the right for `buttons` and the duration.
    pub(super) fn controls_width(
        self,
        ctx: &egui::Context,
        buttons: crate::ui::track_buttons::Set,
    ) -> f32 {
        download_app::controls_width(buttons) - DURATION_ROOM * (1.0 - self.duration_shown(ctx))
    }

    /// Fits the columns into `rest`, the width for title, album and date.
    /// A narrow list drops the date first, then the album.
    #[cfg(test)]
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
        let mut date = self.date && !chosen.hide_date;
        let mut album = self.album && !chosen.hide_album;
        if date && rest < need(album, true) {
            date = false;
        }
        if album && rest < need(true, date) {
            album = false;
        }
        Self {
            album,
            date,
            ..self
        }
        .widths(rest, chosen)
    }

    /// The widths with exactly these columns shown.
    fn widths(self, rest: f32, chosen: TrackColumns) -> Columns {
        let Self { album, date, .. } = self;
        let date_wanted = chosen
            .date
            .map_or(DATE_WIDTH, |share| (share * rest).max(DATE_MIN));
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
                album_shown: 1.0,
                date_shown: 1.0,
            }
        } else {
            Columns {
                title: flexible,
                album: None,
                date,
                album_shown: 1.0,
                date_shown: 1.0,
            }
        }
    }

    /// [`Self::fit`] for this frame: a column that a wider or narrower list
    /// gains or drops grows out of the title's room or shrinks back into it.
    /// The header and its rows, asking one after another, move as one.
    pub(super) fn flow(self, ctx: &egui::Context, rest: f32) -> Columns {
        let chosen = chosen();
        let fitted = self.fit_with(rest, chosen);
        if !self.album && !self.date {
            return fitted;
        }
        // Beside the sliding panel, from the one end straight to the other.
        if let Some(slide) = crate::ui::flow::slide(ctx) {
            let without = self.fit_with(rest + slide.wider, chosen);
            let beside = self.fit_with(rest - slide.narrower, chosen);
            return Columns::mixed([(1.0 - slide.share, without), (slide.share, beside)]);
        }
        // The first to ask in a frame moves the columns for all of its list.
        let id = egui::Id::new(("track-columns", self.album, self.date));
        let frame = ctx.cumulative_pass_nr();
        let kept = ctx.data(|data| data.get_temp::<(u64, f32, f32, f32)>(id));
        let (album, date) = match kept {
            // Another list, of another width: it stands as it fits.
            Some((drawn, room, ..)) if drawn == frame && (room - rest).abs() > 1.0 => {
                return fitted;
            }
            Some((drawn, _, album, date)) if drawn == frame => (album, date),
            _ => {
                let settle = |key: &str, column: Option<f32>, hidden: bool| {
                    let shown = f32::from(u8::from(column.is_some()));
                    let room = if hidden { rest + CHOICE } else { rest };
                    crate::ui::flow::settle_at(ctx, id.with(key), room, shown)
                };
                let album = settle("album", fitted.album, chosen.hide_album);
                let date = settle("date", fitted.date, chosen.hide_date);
                ctx.data_mut(|data| data.insert_temp(id, (frame, rest, album, date)));
                (album, date)
            }
        };
        let there = |column: Option<f32>| f32::from(u8::from(column.is_some()));
        if (album, date) == (there(fitted.album), there(fitted.date)) {
            return fitted;
        }
        self.between(rest, chosen, album, date)
    }

    /// The widths with `album` and `date` shown in part.
    fn between(self, rest: f32, chosen: TrackColumns, album: f32, date: f32) -> Columns {
        let widths = |album: bool, date: bool| {
            let shown = Self {
                album,
                date,
                ..self
            };
            shown.widths(rest, chosen)
        };
        Columns::mixed([
            (album * date, widths(true, true)),
            (album * (1.0 - date), widths(true, false)),
            ((1.0 - album) * date, widths(false, true)),
            ((1.0 - album) * (1.0 - date), widths(false, false)),
        ])
    }
}

impl Columns {
    /// So much of each of these widths. Title, columns and the gaps before
    /// them fill what they fill together.
    fn mixed<const N: usize>(parts: [(f32, Columns); N]) -> Self {
        let (mut title, mut album, mut date) = (0.0, (0.0, 0.0), (0.0, 0.0));
        for (part, widths) in parts {
            title += part * widths.title;
            for (sum, width) in [(&mut album, widths.album), (&mut date, widths.date)] {
                if let Some(width) = width {
                    sum.0 += part * (GAP + width);
                    sum.1 += part;
                }
            }
        }
        // One too narrow to draw leaves its last points to the column before
        // it, so nothing starts elsewhere when it goes.
        let drawn = |taken: f32| (taken > GAP + 1.0).then_some(taken - GAP);
        let mut album_width = drawn(album.0);
        if album_width.is_none() {
            title += album.0;
        }
        let date_width = drawn(date.0);
        if date_width.is_none() {
            *album_width.as_mut().unwrap_or(&mut title) += date.0;
        }
        Self {
            title,
            album: album_width,
            date: date_width,
            album_shown: album.1,
            date_shown: date.1,
        }
    }
}

/// Draws what follows in `ui`, a column that shows in part, only within it.
pub(super) fn fade_column(ui: &mut egui::Ui, shown: f32) {
    if shown < 1.0 {
        ui.multiply_opacity(shown);
        ui.set_clip_rect(ui.clip_rect().intersect(ui.max_rect()));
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
    buttons: crate::ui::track_buttons::Set,
) -> Option<Column> {
    let controls = extra.controls_width(ui.ctx(), buttons);
    columns_header(ui, language, Some(sort), extra, index_width, controls)
}

/// The same header over a list that keeps its order (a release in an
/// artist's discography): the columns are labels, not sort buttons.
pub(super) fn plain_header(ui: &mut egui::Ui, language: Language, index_width: f32, controls: f32) {
    columns_header(ui, language, None, Extra::default(), index_width, controls);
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
    crate::ui::modes::paint_list_shuffle(
        ui.painter(),
        response.id,
        egui::Rect::from_center_size(
            egui::pos2(cover_left + 20.0, rect.center().y),
            egui::vec2(20.0, 20.0),
        ),
        response.clicked(),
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

/// "Shuffle" of My music, among the buttons beside its title.
pub(super) fn shuffle_button(ui: &mut egui::Ui, language: Language) -> bool {
    let label = language.text("Перемешать", "Shuffle");
    crate::ui::icons::title_button(ui, label, true, |painter, response, place, _| {
        crate::ui::modes::paint_list_shuffle(
            painter,
            response.id,
            place,
            response.clicked(),
            theme::accent(),
        );
    })
    .clicked()
}

fn columns_header(
    ui: &mut egui::Ui,
    language: Language,
    sort: Option<Sort>,
    extra: Extra,
    index_width: f32,
    // What the rows keep on the right for their buttons and duration.
    controls: f32,
) -> Option<Column> {
    let sortable = sort.is_some();
    let sort = sort.unwrap_or_default();
    // As wide as the rows: a list's own scroll bar lies over them.
    let sense = if sortable {
        Sense::click()
    } else {
        Sense::hover()
    };
    let (rect, mut bar) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 30.0), sense);
    // The same insets as a track row: 4 px, then index, cover and title.
    let inner = rect.shrink2(egui::vec2(ROW_INSET, 0.0));
    let title_left = inner.left() + index_width + 6.0;
    let rest = inner.width() - index_width - 6.0 - 40.0 - 6.0 - controls;
    let columns = extra.flow(ui.ctx(), rest);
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
            // A row's duration follows its buttons; the clock sits over the
            // middle of it.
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
        // A right click anywhere on the header opens its menu.
        bar = bar.union(response);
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
    let opacity = ui.opacity();
    if let Some(width) = columns.album {
        ui.set_opacity(opacity * columns.album_shown);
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
        ui.set_opacity(opacity * columns.date_shown);
        cell(
            ui,
            Column::Added,
            mid(date_left, width),
            Some(t("ДАТА ДОБАВЛЕНИЯ", "DATE ADDED")),
            egui::Align2::LEFT_CENTER,
            t("Сортировать по дате добавления", "Sort by date added"),
        );
    }
    let duration = extra.duration_shown(ui.ctx());
    if duration > 0.0 {
        ui.set_opacity(opacity * duration);
        cell(
            ui,
            Column::Duration,
            mid(inner.right() - 80.0, 80.0),
            None,
            egui::Align2::RIGHT_CENTER,
            t("Сортировать по длительности", "Sort by duration"),
        );
    }
    ui.set_opacity(opacity);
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
        rect.x_range(),
        rect.bottom() - 0.5,
        egui::Stroke::new(1.0, ui.visuals().widgets.noninteractive.bg_stroke.color),
    );
    ui.add_space(4.0);
    if sortable {
        columns_menu(&bar, language, extra);
    }
    clicked
}

/// The header's own menu: which of the columns this list offers are shown. It
/// stays open while they are chosen, and holds for every list.
fn columns_menu(bar: &egui::Response, language: Language, extra: Extra) {
    egui::Popup::context_menu(bar)
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .show(|ui| {
            ui.set_width(210.0);
            ui.spacing_mut().item_spacing.y = 2.0;
            let before = chosen();
            let mut after = before;
            for (offered, hide, ru, en) in [
                (extra.album, &mut after.hide_album, "Альбом", "Album"),
                (
                    extra.date,
                    &mut after.hide_date,
                    "Дата добавления",
                    "Date added",
                ),
                (true, &mut after.hide_duration, "Длительность", "Duration"),
            ] {
                if offered {
                    let mut shown = !*hide;
                    theme::check_item(ui, &mut shown, language.text(ru, en));
                    *hide = !shown;
                }
            }
            if after != before {
                choose(after);
                save(after);
                crate::diagnostics::event("ui", "track columns chosen");
                ui.ctx().request_repaint();
            }
        });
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
    let mut done = false;
    let mut border =
        |ui: &mut egui::Ui, x: f32, which: u8, shown: f32, drag: &dyn Fn(f32) -> TrackColumns| {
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
                egui::Stroke::new(width, color.gamma_multiply(shown)),
            );
            if response.double_clicked() {
                after = TrackColumns {
                    album: None,
                    date: None,
                    ..before
                };
                done = true;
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
                    ..before
                };
            }
            if response.drag_stopped() {
                done = true;
            }
        };
    if let Some(album) = columns.album {
        let album_end = album_left + album;
        border(
            ui,
            album_left - GAP * 0.5,
            0,
            columns.album_shown,
            &|start| TrackColumns {
                album: Some((album_end - start) / rest),
                ..before
            },
        );
    }
    if let Some(date) = columns.date {
        let date_end = date_left + date;
        border(ui, date_left - GAP * 0.5, 1, columns.date_shown, &|start| {
            let width = date_end - start;
            TrackColumns {
                // The album gives or takes what the date does, so the
                // title stays where it is.
                album: columns
                    .album
                    .map(|album| (album + date - width) / rest)
                    .or(before.album),
                date: Some(width / rest),
                ..before
            }
        });
    }
    if after != before {
        choose(after);
        ui.ctx().request_repaint();
    }
    if done {
        crate::diagnostics::event(
            "ui",
            if after.album.is_none() && after.date.is_none() {
                "track columns reset"
            } else {
                "track columns resized"
            },
        );
        save(after);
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
        let kept = PageOrder::new(PageList::Local(&local), sort, "");
        let list = PageList::Local(&local);
        assert_eq!(
            kept.rows_of(list, sort, "")
                .map(|rows| rows.indices.to_vec()),
            Some(order(&local, 0..5, sort))
        );
        assert!(
            kept.rows_of(list, sort.clicked(Column::Title), "")
                .is_none()
        );
        assert!(kept.rows_of(list, sort, "1").is_none());
        // A list freed and another made in its place, as after a scan: the
        // allocator likes to give the same address again.
        let mut local = local;
        for first in 2..200 {
            let kept = PageOrder::new(PageList::Local(&local), sort, "");
            drop(std::mem::take(&mut local));
            local = tracks(first).into();
            assert!(kept.rows_of(PageList::Local(&local), sort, "").is_none());
        }
        // Every edit of a stored page goes through `make_mut`, whether or
        // not something else holds the page then.
        let mut page = Arc::new(DetailPage::Album(crate::vk::api::AlbumPage {
            unfinished: false,
            next_track: None,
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
            let kept = PageOrder::new(PageList::Detail(&page), sort, "");
            assert!(kept.rows_of(PageList::Detail(&page), sort, "").is_some());
            let _held = held.then(|| page.clone());
            if let DetailPage::Album(album) = Arc::make_mut(&mut page) {
                album.tracks[0].title = "9".into();
            }
            assert!(kept.rows_of(PageList::Detail(&page), sort, "").is_none());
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
    fn a_column_without_room_leaves_gradually_and_the_rest_fill_the_row() {
        let both = Extra {
            album: true,
            date: true,
            header: true,
        };
        let sum = |columns: Columns| {
            let column = |width: Option<f32>| width.map_or(0.0, |width| GAP + width);
            columns.title + column(columns.album) + column(columns.date)
        };
        let chosen = TrackColumns::default();
        let mut before = f32::INFINITY;
        for step in 0..=20 {
            let shown = 1.0 - step as f32 / 20.0;
            let columns = both.between(500.0, chosen, shown, 1.0);
            assert!((sum(columns) - 500.0).abs() < 0.01, "{shown}: {columns:?}");
            let album = columns.album.unwrap_or(0.0);
            assert!(album < before || album == 0.0, "{shown}: {columns:?}");
            before = album;
        }
        assert_eq!(before, 0.0);

        // A list that gets narrower: the frame that drops the date still has
        // all of it, and the next ones less and less.
        let ctx = egui::Context::default();
        let at = |time: f64, rest: f32| {
            let mut seen = Vec::new();
            let mut output = ctx.run_ui(
                egui::RawInput {
                    time: Some(time),
                    ..Default::default()
                },
                |ui| {
                    // The header, a row, and a list of another width.
                    seen = [rest, rest, 900.0]
                        .map(|rest| both.flow(ui.ctx(), rest))
                        .to_vec();
                },
            );
            output.textures_delta.clear();
            assert_eq!(seen[0], seen[1], "the header and the rows move as one");
            assert_eq!(seen[2], both.fit(900.0));
            seen[0]
        };
        let narrow = TITLE_MIN + GAP + ALBUM_MIN + 20.0;
        assert!(both.fit(narrow).date.is_none());
        assert_eq!(at(1.0, 800.0), both.fit(800.0));
        assert_eq!(at(1.01, narrow).date_shown, 1.0);
        let leaving = at(1.1, narrow);
        assert!(leaving.date_shown > 0.0 && leaving.date_shown < 1.0);
        assert_eq!(at(2.0, narrow), both.fit(narrow));
    }

    #[test]
    fn dragging_a_header_border_moves_only_that_border_and_a_double_click_resets() {
        const INDEX: f32 = 30.0;
        const BUTTONS: crate::ui::track_buttons::Set = crate::ui::track_buttons::Set::PLAYER;
        let controls = download_app::controls_width(BUTTONS);
        let ctx = egui::Context::default();
        let both = Extra {
            album: true,
            date: true,
            header: true,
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
                    header(ui, Language::English, Sort::default(), both, INDEX, BUTTONS);
                },
            );
            output.textures_delta.clear();
        };
        frame(Vec::new());
        // The header's own arithmetic: a 4 px inset, then index and cover.
        let (origin, width) = place.get();
        let rest = width - 8.0 - INDEX - 6.0 - 40.0 - 6.0 - controls;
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
            header: true,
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
            header: true,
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
    use crate::app::tests::{
        account_ui_click, account_ui_frame, account_ui_text_rect, page, search_test_app,
    };

    #[test]
    fn a_right_click_on_the_header_hides_and_shows_columns_smoothly() {
        let ctx = egui::Context::default();
        let mut app = search_test_app(&ctx);
        let mut tracks = page(3, &[1, 2, 3]).items;
        for track in &mut tracks {
            track.owner_id = 42;
            track.duration = 245;
            track.added = Some(1_660_000_000);
        }
        app.library.tracks = tracks;
        app.library.exhausted = true;
        app.page = MusicPage::Library;
        app.set_sort(Column::Duration);
        assert!(app.current_sort().active());
        let size = egui::vec2(1400.0, 760.0);
        let mut tick = 0;
        let mut frames = |app: &mut MusicApp, count: usize| {
            let mut output = egui::FullOutput::default();
            for _ in 0..count {
                output = account_ui_frame(&ctx, app, size, &mut tick, Vec::new());
            }
            output
        };
        let place = account_ui_text_rect;
        let output = frames(&mut app, 4);
        let album = place(&output, "ALBUM").unwrap();
        let date = place(&output, "DATE ADDED").unwrap();
        assert!(place(&output, "4:05").is_some());
        let mut tick = 100;
        for pressed in [true, false] {
            let events = vec![
                egui::Event::PointerMoved(album.center()),
                egui::Event::PointerButton {
                    pos: album.center(),
                    button: egui::PointerButton::Secondary,
                    pressed,
                    modifiers: Default::default(),
                },
            ];
            account_ui_frame(&ctx, &mut app, size, &mut tick, events);
        }
        let mut choose = |app: &mut MusicApp, name: &str| {
            let mut output = egui::FullOutput::default();
            for _ in 0..3 {
                output = account_ui_frame(&ctx, app, size, &mut tick, Vec::new());
            }
            // The menu stays open from one choice to the next.
            assert!(account_ui_text_rect(&output, "Date added").is_some());
            let row = account_ui_text_rect(&output, name).unwrap().center();
            account_ui_click(&ctx, app, size, &mut tick, row);
            let first = account_ui_frame(&ctx, app, size, &mut tick, Vec::new());
            for _ in 0..40 {
                output = account_ui_frame(&ctx, app, size, &mut tick, Vec::new());
            }
            (first, output)
        };
        let (moving, output) = choose(&mut app, "Album");
        assert!(place(&moving, "ALBUM").is_some(), "it goes gradually");
        assert!(place(&output, "ALBUM").is_none());
        assert_eq!(
            place(&output, "DATE ADDED").map(|now| now.left()),
            Some(date.left())
        );
        // Without the durations, the date moves into their room, and the list
        // is not sorted by what it does not show.
        let (_, output) = choose(&mut app, "Duration");
        assert!(place(&output, "4:05").is_none());
        assert!(place(&output, "DATE ADDED").unwrap().left() > date.left() + 40.0);
        assert!(!app.current_sort().active());
        assert!(chosen().hide_album && chosen().hide_duration && !chosen().hide_date);
        // Back again, everything stands where it stood.
        choose(&mut app, "Duration");
        let (_, output) = choose(&mut app, "Album");
        assert_eq!(place(&output, "ALBUM"), Some(album));
        assert_eq!(place(&output, "DATE ADDED"), Some(date));
        assert!(app.current_sort().active() && place(&output, "4:05").is_some());
        assert!(chosen().is_default());
        // A list without a header keeps its durations.
        super::choose(TrackColumns {
            hide_duration: true,
            ..Default::default()
        });
        assert_eq!(Extra::default().duration_shown(&ctx), 1.0);
        super::choose(TrackColumns::default());
    }

    #[test]
    fn album_column_lines_up_with_rows_and_narrow_windows_drop_date_then_album() {
        let ctx = egui::Context::default();
        let mut app = search_test_app(&ctx);
        // Enough rows for the scroll bar, which lies over them as it does
        // outside tests and must not move the columns.
        theme::fade_bars_in_tests(true);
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
        for width in [1400.0, 926.0, 700.0] {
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
        theme::fade_bars_in_tests(false);
    }
}
