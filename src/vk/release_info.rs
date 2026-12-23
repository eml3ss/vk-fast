//! A release's metadata: how long it plays (beside its "Tracks" heading, from
//! the complete track list), and its plays and last change (under it).
//! Missing VK fields are omitted. Dates use the desktop's local timezone.
use chrono::{DateTime, Datelike, Local, TimeZone, Timelike};
use eframe::egui::{self, Sense};

use crate::{
    i18n::Language,
    model::Track,
    ui::icons::{self, Icon},
    ui::theme,
    vk::api::AlbumStats,
};

#[derive(Clone, PartialEq)]
struct Key {
    language: Language,
    stats: AlbumStats,
}

#[derive(Clone)]
struct Info {
    key: Key,
    plays: Option<String>,
    /// The last change, or when it was created, to the day.
    date: Option<String>,
    /// Everything in full, for the hint.
    full: String,
}

/// A muted line: headphones with the number of plays, and the date of the last
/// change. Hovering it tells all of it in full, to the minute. Returns whether
/// VK gave any of it.
pub fn show(ui: &mut egui::Ui, language: Language, stats: &AlbumStats) -> bool {
    const ICON: f32 = 14.0;
    const GAP: f32 = 5.0;
    let key = Key {
        language,
        stats: stats.clone(),
    };
    let id = ui.make_persistent_id("release-information");
    let info = ui
        .ctx()
        .data(|data| data.get_temp::<Info>(id))
        .filter(|info| info.key == key)
        .unwrap_or_else(|| {
            // Cache presentation too: timezone conversion is not repeated each frame.
            let info = information(key);
            ui.ctx().data_mut(|data| data.insert_temp(id, info.clone()));
            info
        });
    let parts: Vec<_> = [info.plays.as_deref(), info.date.as_deref()]
        .into_iter()
        .flatten()
        .collect();
    if parts.is_empty() {
        return false;
    }
    let icon = if info.plays.is_some() {
        ICON + GAP
    } else {
        0.0
    };
    let font = egui::TextStyle::Small.resolve(ui.style());
    let mut job = theme::dotted_line(&parts.join(" · "), &font, theme::muted());
    job.wrap = egui::text::TextWrapping::truncate_at_width((ui.available_width() - icon).max(0.0));
    let text = ui.painter().layout_job(job);
    ui.add_space(4.0);
    let (rect, response) = ui.allocate_exact_size(
        egui::vec2(icon + text.size().x, text.size().y),
        Sense::hover(),
    );
    let label = text.text().to_owned();
    if info.plays.is_some() {
        // On the first digit's middle: the line's own is lower, for the
        // tails of the month's letters.
        let middle = text
            .rows
            .first()
            .and_then(|row| {
                let glyph = row.row.glyphs.first()?;
                let ink = glyph.uv_rect;
                Some(row.pos.y + glyph.pos.y + ink.offset.y + ink.size.y * 0.5)
            })
            .unwrap_or(text.size().y * 0.5);
        icons::paint(
            ui.painter(),
            egui::Rect::from_center_size(
                rect.min + egui::vec2(ICON * 0.5, middle),
                egui::Vec2::splat(ICON),
            ),
            Icon::Headphones,
            theme::muted(),
        );
    }
    theme::paint_dotted(
        ui.painter(),
        rect.min + egui::vec2(icon, 0.0),
        text,
        font.size,
        theme::muted(),
    );
    response
        .widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Label, true, label.as_str()));
    response.on_hover_text(&info.full);
    true
}

pub fn counted(value: u64, language: Language, russian: [&str; 3], english: [&str; 2]) -> String {
    let noun = if language == Language::Russian {
        if (11..=14).contains(&(value % 100)) {
            russian[2]
        } else {
            match value % 10 {
                1 => russian[0],
                2..=4 => russian[1],
                _ => russian[2],
            }
        }
    } else if value == 1 {
        english[0]
    } else {
        english[1]
    };
    format!("{} {noun}", grouped(value, language))
}

fn grouped(value: u64, language: Language) -> String {
    let digits = value.to_string();
    let mut grouped = String::new();
    for (index, digit) in digits.chars().enumerate() {
        if index != 0 && (digits.len() - index).is_multiple_of(3) {
            grouped.push(if language == Language::Russian {
                ' '
            } else {
                ','
            });
        }
        grouped.push(digit);
    }
    grouped
}

/// How long `tracks` play in all, in short: "7 ч. 30 мин.", "32 мин.", "45 сек.".
/// `None` when no length is known.
pub fn total_length(tracks: &[Track], language: Language) -> Option<String> {
    let seconds: u64 = tracks.iter().map(|track| u64::from(track.duration)).sum();
    (seconds > 0).then(|| length(seconds, language))
}

fn length(seconds: u64, language: Language) -> String {
    let (hours, minutes) = (seconds / 3600, seconds / 60 % 60);
    let hour = language.text("ч.", "h");
    let minute = language.text("мин.", "min");
    match (hours, minutes) {
        (0, 0) => format!("{seconds} {}", language.text("сек.", "s")),
        (0, _) => format!("{minutes} {minute}"),
        (_, 0) => format!("{} {hour}", grouped(hours, language)),
        _ => format!("{} {hour} {minutes} {minute}", grouped(hours, language)),
    }
}

fn date_label<T: TimeZone>(
    date: &DateTime<T>,
    language: Language,
    current_year: i32,
    time: bool,
) -> String {
    let months = if language == Language::Russian {
        [
            "января",
            "февраля",
            "марта",
            "апреля",
            "мая",
            "июня",
            "июля",
            "августа",
            "сентября",
            "октября",
            "ноября",
            "декабря",
        ]
    } else {
        [
            "January",
            "February",
            "March",
            "April",
            "May",
            "June",
            "July",
            "August",
            "September",
            "October",
            "November",
            "December",
        ]
    };
    let year = if date.year() == current_year {
        String::new()
    } else {
        format!(" {}", date.year())
    };
    let day = format!("{} {}{year}", date.day(), months[date.month0() as usize]);
    if !time {
        return day;
    }
    format!(
        "{day} {} {:02}:{:02}",
        language.text("в", "at"),
        date.hour(),
        date.minute()
    )
}

fn information(key: Key) -> Info {
    let language = key.language;
    let year = Local::now().year();
    let dates: Vec<_> = [
        (key.stats.created_at, language.text("создано", "created")),
        (key.stats.updated_at, language.text("изменено", "updated")),
    ]
    .into_iter()
    .filter_map(|(timestamp, label)| {
        let date = DateTime::from_timestamp(timestamp.filter(|timestamp| *timestamp > 0)?, 0)?
            .with_timezone(&Local);
        Some((label, date))
    })
    .collect();
    let full = key
        .stats
        .plays
        .map(|plays| {
            counted(
                plays,
                language,
                ["прослушивание", "прослушивания", "прослушиваний"],
                ["play", "plays"],
            )
        })
        .into_iter()
        .chain(
            dates
                .iter()
                .map(|(label, date)| format!("{label} {}", date_label(date, language, year, true))),
        )
        .collect::<Vec<_>>()
        .join("\n");
    Info {
        plays: key.stats.plays.map(|plays| grouped(plays, language)),
        date: dates
            .last()
            .map(|(label, date)| format!("{label} {}", date_label(date, language, year, false))),
        full,
        key,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn release_summary_uses_real_plays_and_correct_plural_forms() {
        let key = Key {
            language: Language::Russian,
            stats: AlbumStats {
                plays: Some(861),
                ..Default::default()
            },
        };
        let info = information(key);
        assert_eq!(info.plays.as_deref(), Some("861"));
        assert_eq!(info.full, "861 прослушивание");
        assert_eq!(info.date, None);
        for (count, expected) in [
            (1, "1 трек"),
            (2, "2 трека"),
            (5, "5 треков"),
            (11, "11 треков"),
            (21, "21 трек"),
            (24, "24 трека"),
        ] {
            assert_eq!(
                counted(
                    count,
                    Language::Russian,
                    ["трек", "трека", "треков"],
                    ["track", "tracks"]
                ),
                expected
            );
        }
        for (seconds, russian, english) in [
            (45, "45 сек.", "45 s"),
            (377, "6 мин.", "6 min"),
            (3600, "1 ч.", "1 h"),
            (27_059, "7 ч. 30 мин.", "7 h 30 min"),
        ] {
            assert_eq!(length(seconds, Language::Russian), russian);
            assert_eq!(length(seconds, Language::English), english);
        }
        assert_eq!(total_length(&[], Language::Russian), None);
    }

    #[test]
    fn unknown_fields_are_omitted_and_zero_plays_are_not_fabricated_as_unknown() {
        let key = Key {
            language: Language::English,
            stats: AlbumStats::default(),
        };
        let unknown = information(key.clone());
        assert_eq!((unknown.plays, unknown.date), (None, None));
        assert!(unknown.full.is_empty());
        let mut known = key;
        known.stats.plays = Some(0);
        let known = information(known);
        assert_eq!(
            (known.plays.as_deref(), known.full.as_str()),
            (Some("0"), "0 plays")
        );
        assert_eq!(grouped(1234567, Language::Russian), "1 234 567");
        assert_eq!(grouped(1234567, Language::English), "1,234,567");
    }

    #[test]
    fn dates_use_the_given_timezone_and_show_the_year_for_older_releases() {
        let zone = chrono::FixedOffset::east_opt(3 * 3600).unwrap();
        let date = zone.with_ymd_and_hms(2026, 7, 30, 20, 51, 0).unwrap();
        assert_eq!(
            date_label(&date, Language::Russian, 2026, true),
            "30 июля в 20:51"
        );
        assert_eq!(
            date_label(&date, Language::English, 2026, true),
            "30 July at 20:51"
        );
        assert_eq!(
            date_label(&date, Language::Russian, 2027, true),
            "30 июля 2026 в 20:51"
        );
    }
}
