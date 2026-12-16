//! The newer interface animations, each switched on or off and timed in
//! Settings → Animations (`preferences` key `animations`). The settings live
//! per UI thread, as the theme does: animations are drawn there, and tests
//! never see one another's.
use std::cell::Cell;
use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::i18n::Language;

/// The shortest and longest an animation may take, in milliseconds.
pub const MIN_MS: u16 = 100;
pub const MAX_MS: u16 = 2000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// The new theme spreading from the card clicked (`theme_reveal`).
    Theme,
    /// The play sign turning into pause and back (`icons`).
    PlayPause,
    /// A track's heart swelling, filling from its middle and throwing out
    /// dots as it is added to My music (`icons::heart_button`).
    Like,
    /// A small copy of the cover flying from the track to the queue button
    /// (`queue_flight`).
    QueueAdd,
    /// Fullscreen lyrics: the cover flying in and the scene growing out of
    /// it (`cover_flight`), the lines rising into place one after another
    /// and the cover moving to the middle when there are none (`lyrics_ui`);
    /// one length for all three, kept in their proportions (`scaled`).
    FullscreenLyrics,
    /// The hidden player bar sliding up from the bottom edge of fullscreen
    /// lyrics on hover (`lyrics_app`).
    FullscreenPlayer,
    /// An album cover flying from the artist page to the album's (`page_flight`).
    AlbumCover,
    /// The selection sliding to the item chosen (`nav_pill`).
    Selection,
    /// The VK Mix card's colours moving while the mix plays; untimed.
    MixCard,
}

impl Kind {
    pub const ALL: [Self; 9] = [
        Self::Theme,
        Self::PlayPause,
        Self::QueueAdd,
        Self::FullscreenLyrics,
        Self::FullscreenPlayer,
        Self::AlbumCover,
        Self::Selection,
        Self::Like,
        Self::MixCard,
    ];

    fn index(self) -> usize {
        Self::ALL.iter().position(|kind| *kind == self).unwrap_or(0)
    }

    /// Its key in `preferences.json`.
    pub fn key(self) -> &'static str {
        match self {
            Self::Theme => "theme",
            Self::PlayPause => "play_pause",
            Self::Like => "like",
            Self::QueueAdd => "queue_add",
            Self::FullscreenLyrics => "fullscreen_lyrics",
            Self::FullscreenPlayer => "fullscreen_player",
            Self::AlbumCover => "album_cover",
            Self::Selection => "selection",
            Self::MixCard => "mix_card",
        }
    }

    /// How long it takes unless the user changed it.
    pub const fn default_ms(self) -> u16 {
        match self {
            Self::Theme => 900,
            Self::PlayPause => 220,
            Self::Like => 550,
            Self::QueueAdd => 600,
            Self::FullscreenLyrics => 400,
            Self::FullscreenPlayer => 200,
            Self::AlbumCover => 450,
            Self::Selection => 250,
            // Untimed: it runs as long as the mix plays.
            Self::MixCard => 0,
        }
    }

    pub const fn default_seconds(self) -> f32 {
        self.default_ms() as f32 / 1000.0
    }

    /// Whether its length can be set: the mix card moves for as long as
    /// the mix plays.
    pub fn timed(self) -> bool {
        self.default_ms() > 0
    }

    /// Whether the user sets its length: not the mix card (untimed) nor the
    /// heart, which keeps its own.
    pub fn adjustable(self) -> bool {
        self.timed() && self != Self::Like
    }

    pub fn label(self, language: Language) -> &'static str {
        match self {
            Self::Theme => language.text("Смена темы", "Theme change"),
            Self::PlayPause => language.text("Кнопка воспроизведения", "Play button"),
            Self::Like => language.text("Добавление в «Мою музыку»", "Adding to My music"),
            Self::QueueAdd => language.text("Добавление в очередь", "Adding to the queue"),
            Self::FullscreenLyrics => language.text("Полноэкранный текст", "Fullscreen lyrics"),
            Self::FullscreenPlayer => language.text(
                "Скрытие плеера в полноэкранном режиме",
                "Hiding the player in fullscreen",
            ),
            Self::AlbumCover => language.text("Переход к альбому", "Opening an album"),
            Self::Selection => language.text("Переключение пунктов меню", "Switching menu items"),
            Self::MixCard => language.text("Карточка VK Микса", "VK Mix card"),
        }
    }

    pub fn hint(self, language: Language) -> &'static str {
        match self {
            Self::Theme => language.text(
                "Новая тема расходится кругом от места клика.",
                "The new theme spreads in a circle from where you clicked.",
            ),
            Self::PlayPause => language.text(
                "Значок воспроизведения плавно превращается в паузу и обратно.",
                "The play sign smoothly turns into pause and back.",
            ),
            Self::Like => language.text(
                "Сердце чуть раздувается, заливается цветом от центра, и от него разлетаются точки.",
                "The heart swells a little, fills with colour from its middle and throws out dots.",
            ),
            Self::QueueAdd => language.text(
                "Маленькая копия обложки летит от трека к кнопке очереди.",
                "A small copy of the cover flies from the track to the queue button.",
            ),
            Self::FullscreenLyrics => language.text(
                "Обложка перелетает на своё место, текст вырастает из неё, а строки выплывают одна за другой. Без текста обложка плавно переезжает в центр.",
                "The cover flies to its place, the lyrics grow out of it and the lines rise one after another. Without lyrics the cover smoothly moves to the middle.",
            ),
            Self::FullscreenPlayer => language.text(
                "Когда включена настройка «Скрывать плеер в полноэкранном режиме», панель плеера плавно выезжает снизу при наведении на нижний край полноэкранного текста.",
                "When \"Hide the player in fullscreen lyrics\" is on, the player bar slides up smoothly when you hover the bottom edge of fullscreen lyrics.",
            ),
            Self::AlbumCover => language.text(
                "Обложка перелетает со страницы исполнителя на страницу альбома и обратно.",
                "The cover flies from the artist page to the album page and back.",
            ),
            Self::Selection => language.text(
                "Подсветка плавно переезжает к пункту, который вы выбрали в боковой панели или в настройках.",
                "The highlight slides smoothly to the item you pick in the sidebar or in settings.",
            ),
            Self::MixCard => language.text(
                "Цвета карточки на главной движутся, пока играет микс.",
                "The card's colours on Home move while the mix plays.",
            ),
        }
    }
}

/// One animation's choice: on or off, and how long it takes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Setting {
    pub on: bool,
    pub ms: u16,
}

impl Setting {
    fn default_for(kind: Kind) -> Self {
        Self {
            on: true,
            ms: kind.default_ms(),
        }
    }

    fn clamped(self, kind: Kind) -> Self {
        Self {
            on: self.on,
            ms: if kind.adjustable() {
                self.ms.clamp(MIN_MS, MAX_MS)
            } else {
                kind.default_ms()
            },
        }
    }
}

/// Every animation's choice.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Settings([Setting; Kind::ALL.len()]);

impl Default for Settings {
    fn default() -> Self {
        Self(Kind::ALL.map(Setting::default_for))
    }
}

impl Settings {
    pub fn get(&self, kind: Kind) -> Setting {
        self.0[kind.index()]
    }

    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }

    pub fn set(&mut self, kind: Kind, setting: Setting) {
        self.0[kind.index()] = setting.clamped(kind);
    }
}

impl Serialize for Settings {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        Kind::ALL
            .iter()
            .map(|kind| (kind.key(), self.get(*kind)))
            .collect::<BTreeMap<_, _>>()
            .serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for Settings {
    /// Lenient: an unknown key is ignored, a broken entry keeps its default,
    /// a length out of bounds is brought within them.
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let mut settings = Self::default();
        let serde_json::Value::Object(map) = serde_json::Value::deserialize(deserializer)? else {
            return Ok(settings);
        };
        for kind in Kind::ALL {
            let Some(entry) = map.get(kind.key()).and_then(|value| value.as_object()) else {
                continue;
            };
            let mut setting = Setting::default_for(kind);
            if let Some(on) = entry.get("on").and_then(|value| value.as_bool()) {
                setting.on = on;
            }
            if let Some(ms) = entry.get("ms").and_then(|value| value.as_u64()) {
                setting.ms = ms.min(u64::from(u16::MAX)) as u16;
            }
            settings.set(kind, setting);
        }
        Ok(settings)
    }
}

thread_local! {
    static ACTIVE: Cell<Settings> = Cell::new(Settings::default());
}

/// The settings in effect on this (UI) thread.
pub fn current() -> Settings {
    ACTIVE.with(Cell::get)
}

pub fn apply(settings: Settings) {
    ACTIVE.with(|active| active.set(settings));
}

pub fn on(kind: Kind) -> bool {
    current().get(kind).on
}

/// How long `kind` takes, or `None` while it is off.
pub fn seconds(kind: Kind) -> Option<f32> {
    let setting = current().get(kind);
    (setting.on && kind.timed()).then(|| {
        if kind.adjustable() {
            f32::from(setting.ms.max(MIN_MS)) / 1000.0
        } else {
            kind.default_seconds()
        }
    })
}

/// How far `elapsed` seconds carry `kind` along its course (1 is all of
/// it); all at once while it is off.
pub fn progress(kind: Kind, elapsed: f32) -> f32 {
    seconds(kind).map_or(f32::INFINITY, |length| elapsed / length)
}

/// How much longer (above 1) or shorter than by default `kind` takes, or
/// `None` while it is off: one length for several movements keeps them
/// in proportion.
pub fn scaled(kind: Kind) -> Option<f32> {
    seconds(kind).map(|length| length / kind.default_seconds())
}

/// [`progress`] for a part of `kind` that takes `own` seconds by default.
pub fn part_progress(kind: Kind, own: f32, elapsed: f32) -> f32 {
    scaled(kind).map_or(f32::INFINITY, |scale| elapsed / (own * scale))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_round_trip_and_bad_entries_keep_their_defaults() {
        let mut settings = Settings::default();
        settings.set(
            Kind::Theme,
            Setting {
                on: false,
                ms: 1500,
            },
        );
        settings.set(Kind::Selection, Setting { on: true, ms: 9000 });
        assert_eq!(settings.get(Kind::Selection).ms, MAX_MS);
        let json = serde_json::to_string(&settings).unwrap();
        let restored: Settings = serde_json::from_str(&json).unwrap();
        assert_eq!(restored, settings);

        let odd: Settings = serde_json::from_str(
            r#"{"theme":{"on":"no","ms":5},"play_pause":7,"mix_card":{"ms":900},"later":{}}"#,
        )
        .unwrap();
        assert_eq!(
            odd.get(Kind::Theme),
            Setting {
                on: true,
                ms: MIN_MS
            }
        );
        assert_eq!(
            odd.get(Kind::PlayPause),
            Setting::default_for(Kind::PlayPause)
        );
        assert_eq!(odd.get(Kind::MixCard), Setting { on: true, ms: 0 });
        let broken: Settings = serde_json::from_str("[1, 2]").unwrap();
        assert_eq!(broken, Settings::default());
    }

    #[test]
    fn an_animation_turned_off_finishes_at_once_and_a_slower_one_takes_longer() {
        assert_eq!(progress(Kind::PlayPause, 0.11), 0.5);
        let mut settings = Settings::default();
        settings.set(Kind::PlayPause, Setting { on: true, ms: 2000 });
        settings.set(Kind::Selection, Setting { on: false, ms: 250 });
        apply(settings);
        assert_eq!(progress(Kind::PlayPause, 1.0), 0.5);
        assert_eq!(seconds(Kind::Selection), None);
        assert!(progress(Kind::Selection, 0.0) >= 1.0);
        assert_eq!(seconds(Kind::MixCard), None);
        // The heart keeps its own length whatever is saved.
        settings.set(Kind::Like, Setting { on: true, ms: 2000 });
        apply(settings);
        assert_eq!(seconds(Kind::Like), Some(Kind::Like.default_seconds()));
        // A part of one, twice as slow with it.
        settings.set(Kind::FullscreenLyrics, Setting { on: true, ms: 800 });
        apply(settings);
        assert_eq!(scaled(Kind::FullscreenLyrics), Some(2.0));
        assert_eq!(part_progress(Kind::FullscreenLyrics, 0.45, 0.45), 0.5);
        assert!(on(Kind::MixCard));
        apply(Settings::default());
    }
}
