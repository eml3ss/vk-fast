//! Local settings search. It never shares queries with the VK music search.
use eframe::egui::{self, Response, Sense};

use crate::{
    i18n::Language,
    ui::field_plate,
    ui::icons::{self, Icon},
    ui::theme,
};

#[derive(Clone, Copy)]
pub enum Setting {
    Language,
    StartPage,
    Theme,
    Accent,
    UiScale,
    MixStyle,
    SystemTitlebar,
    CompactSeek,
    DoubleClickPlay,
    SearchLists,
    MiddleAutoscroll,
    ExplicitBadge,
    Bitrate,
    DeezerCovers,
    AnimatedBackdrop,
    CoverFullscreen,
    FullscreenInWindow,
    HidePlayerInFullscreen,
    TrackButtons,
    Quality,
    VolumeKeys,
    MixAfterQueue,
    Crossfade,
    Normalization,
    Broadcast,
    ShareListening,
    Lyrics,
    Equalizer,
    Animations,
    MinimizeToTray,
    LinkHandler,
    Logging,
    DownloadFolder,
    LocalMusic,
    DiscordRpc,
    LocalRemote,
    CacheLimit,
    CacheClear,
    CacheStatus,
    About,
    #[cfg(any(windows, target_os = "macos", test))]
    Updates,
}

pub struct Query {
    words: Vec<String>,
}

impl Query {
    pub fn new(text: &str) -> Self {
        Self {
            words: text
                .to_lowercase()
                .replace('ё', "е")
                .split_whitespace()
                .map(str::to_owned)
                .collect(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.words.is_empty()
    }

    pub fn matches(&self, setting: Setting) -> bool {
        // The Flatpak sandbox cannot become the system's link handler.
        if matches!(setting, Setting::LinkHandler) && !crate::platform::link_router::available() {
            return false;
        }
        // macOS keeps its own window frame and buttons (`window_shell::decorations`).
        // A closed macOS window always stays in the Dock (`preferences::minimize_to_tray`).
        if matches!(setting, Setting::SystemTitlebar | Setting::MinimizeToTray)
            && cfg!(target_os = "macos")
        {
            return false;
        }
        // Wayland lets no application take keys globally, and macOS gives its
        // volume keys to no application: no switch at all.
        if matches!(setting, Setting::VolumeKeys)
            && (cfg!(target_os = "macos")
                || crate::platform::volume_keys::support()
                    == crate::platform::volume_keys::Support::Wayland)
        {
            return false;
        }
        let keywords = match setting {
            Setting::Language => {
                "общие язык языки интерфейса русский английский перевод локализация general interface language languages russian english translation localization"
            }
            Setting::MixStyle => {
                "интерфейс вк vk микс микса на главной стиль карточки вид карточка градиент строка веер обложек interface vk mix on home style look card gradient strip fan covers"
            }
            Setting::StartPage => {
                "общие страница при запуске старт стартовая начальная открывать главная поиск моя музыка вкладка general page at start startup launch open home search my music tab"
            }
            Setting::Theme => {
                "интерфейс тема темы оформление цвет цвета цветовая схема тёмная темная чёрная черная oled олед графит серая полночь синяя фон палитра внешний вид создать тему новая своя редактор изменить удалить папка тем файлы interface theme themes appearance colour color colors scheme dark black oled amoled graphite grey gray midnight blue background palette look create new custom own editor edit delete folder files"
            }
            Setting::Accent => {
                "интерфейс цвет акцента акцент основной оттенок синий фиолетовый розовый красный оранжевый зелёный зеленый бирюзовый кнопки ссылки выделение тема оформление interface accent colour color main tint hue blue violet purple pink red orange green teal buttons links highlight theme appearance"
            }
            Setting::UiScale => {
                "интерфейс масштаб масштабирование автомасштаб автоматически авто разрешение монитор экран размер крупнее мельче увеличить уменьшить шрифт текст зум приближение interface scale scaling auto automatic resolution monitor screen dpi size zoom bigger smaller larger font text"
            }
            Setting::SystemTitlebar => {
                "интерфейс системный заголовок окна панель оформление рамка кнопки interface system title bar titlebar custom window decoration frame caption controls"
            }
            Setting::CompactSeek => {
                "интерфейс полоса полоска воспроизведения на всю ширину растягивает плеер вид прогресс перемотка interface full width playback seek bar stretches player progress timeline layout"
            }
            Setting::DoubleClickPlay => {
                "интерфейс воспроизведение запускать трек треки один одним щелчок щелчком клик кликом двойной двойным одинарный одинарным нажатие два раза мышь interface playback play track tracks single double click clicks mouse"
            }
            Setting::SearchLists => {
                "интерфейс поиск история поиска недавние запросы популярные запросы подсказки список показывать скрыть очистить interface search history recent searches popular searches suggestions list show hide clear"
            }
            Setting::MiddleAutoscroll => {
                "интерфейс автопрокрутка прокрутка колёсико колесико средняя кнопка мыши щелчок interface autoscroll auto scroll middle click mouse wheel button"
            }
            Setting::ExplicitBadge => {
                "интерфейс значок иконка метка буква е e explicit эксплисит нецензурный ненормативная лексика мат 18+ треки название interface badge icon label letter explicit content mature lyrics tracks title"
            }
            Setting::Bitrate => {
                "интерфейс показывать битрейт качество звука кбит кбит/с килобит трек название плеер формат кодек частота устройство вывода подробности mp3 aac flac флак interface show bitrate bit rate audio quality kbps kbit track title player format codec sample rate output device details"
            }
            Setting::DeezerCovers => {
                "интерфейс обложки обложка трека нет обложки заглушка нота deezer дизер itunes айтюнс apple netease soundcloud саундклауд найти загрузить картинка interface covers cover art artwork missing placeholder note deezer find image"
            }
            Setting::AnimatedBackdrop => {
                "анимации анимированный анимация фон размытый размытие обложка полноэкранный полный экран текст плеер interface animated animation background backdrop blur blurred cover fullscreen lyrics player animations"
            }
            Setting::CoverFullscreen => {
                "интерфейс обложка трека клик щелчок нажатие плеер полноэкранный полный экран на весь экран текст альбом interface track cover artwork click player fullscreen full screen lyrics album"
            }
            Setting::FullscreenInWindow => {
                "интерфейс полноэкранный полный экран на весь экран текст в пределах окна окно размер развернуть разворачивать монитор interface fullscreen full screen lyrics within window size maximize expand monitor"
            }
            Setting::HidePlayerInFullscreen => {
                "интерфейс скрывать скрыть плеер панель плеера полноэкранный полный экран текст interface hide player bar fullscreen full screen lyrics"
            }
            Setting::TrackButtons => {
                "интерфейс кнопки у трека справа плеер списки сердечко лайк нравится не нравится дизлайк микс по треку скачать загрузить воспроизвести следующим добавить в очередь в плейлист удалить из плейлиста копировать данные ссылку контекстное меню показывать скрыть порядок сортировка перетащить interface track buttons player lists heart like dislike mix download play next add to queue playlist remove copy details link context menu show hide order sort drag"
            }
            Setting::LocalMusic => {
                "общие локальная музыка локальные файлы треки с компьютера папка путь сканировать mp3 flac диск general local music files tracks computer folder path scan disk library"
            }
            Setting::DownloadFolder => {
                "общие папка сохранения скачивание скачать загрузки загрузить треки музыка файлы путь general download folder save location downloads tracks music files path"
            }
            Setting::Quality => {
                "воспроизведение качество звука звук без потерь лослесс высокое среднее низкое экономия трафика трафик битрейт кбит флак аудио playback sound audio quality lossless high medium low data saver traffic bitrate kbps flac mp3 aac hifi hi-fi"
            }
            Setting::VolumeKeys => {
                "воспроизведение громкость клавиши кнопки мультимедийные ctrl контрол глобально горячие сочетание приложения playback volume keys media multimedia keyboard ctrl control global hotkey shortcut app"
            }
            Setting::MixAfterQueue => {
                "воспроизведение микс конец очереди закончится продолжать продолжение автоматически по треку похожие playback mix end of queue continue autoplay similar track radio"
            }
            Setting::Broadcast => {
                "общие транслировать трансляция статус страница моя аудиозаписи музыка друзья general broadcast status page profile now playing friends"
            }
            Setting::ShareListening => {
                "общие учитывать прослушивания рекомендации вк vk микс статистика слушаю скип пропуск отправлять general listening history recommendations share send statistics skip"
            }
            Setting::Lyrics => {
                "воспроизведение текст тексты песни слова синхронизация мусиксматч музиксматч playback lyrics musixmatch vk genius lrclib лрклиб netease нетиз 163 sources fallback synced источники источник запасные запасной резервный таймкоды порядок сортировка перетащить order sort drag"
            }
            Setting::Crossfade => {
                "воспроизведение кроссфейд плавный переход между треками затухание наложение смена следующий трек длительность секунды playback crossfade cross fade smooth transition between tracks fade overlap next track length seconds gapless"
            }
            Setting::Normalization => {
                "воспроизведение нормализация громкости громкость одинаковая выравнивание уровень тихие громкие треки lufs playback volume normalization normalize loudness level equal quiet loud tracks replaygain"
            }
            Setting::Equalizer => {
                "эквалайзер эквалайзера эквалайзер полосы частоты басы бас низкие высокие средние пресет пресеты звук тембр усиление дб гц equalizer eq bands frequencies bass treble mid preset presets sound tone boost gain db hz"
            }
            Setting::Animations => {
                "анимации анимация плавность плавно скорость длительность отключить выключить перелёт обложка альбом очередь выделение строки текста плеер скрытие полноэкранный микс animations animation motion smooth speed length duration disable turn off flight cover album queue selection lyrics lines player hiding fullscreen mix"
            }
            Setting::MinimizeToTray => {
                "общие системный трей сворачивать свернуть при закрытии закрытие фон значок general minimize minimise to system tray when close closing background icon"
            }
            Setting::LinkHandler => {
                "общие ссылки ссылка открывать открытие браузер браузере по умолчанию вк vk музыка музыки обработчик приложение general links link open browser default handler vk music app"
            }
            Setting::Logging => {
                "общие логи логирование журнал диагностика отладка запись файла ошибки general logs logging log diagnostic diagnostics debug file errors"
            }
            Setting::LocalRemote => {
                "общие управление пульт локальная сеть wi-fi вай-фай устройства телефон айфон компьютер связать general remote control local network devices phone iphone computer pair"
            }
            Setting::DiscordRpc => {
                "общие дискорд активность статус музыка general discord rpc rich presence status activity music"
            }
            Setting::CacheLimit => {
                "кеш кэш аудиокэш аудиокеш лимит размер гигабайты хранение диск удалять старые неиспользуемые дни срок cache audio limit size budget storage disk gib gb remove old unused days age"
            }
            Setting::CacheClear => {
                "кеш кэш очистить очистка удалить обложки аудио история cache clear delete remove artwork audio history"
            }
            Setting::CacheStatus => {
                "кеш кэш хранилище занято свободно данные загруженное аудио обложки история прослушиваний cache storage used free status space loaded audio data artwork play history"
            }
            Setting::About => {
                "о приложении приложение описание версия лицензия лицензии компонентов библиотек about application version license licenses third-party gpl vk fast"
            }
            #[cfg(any(windows, target_os = "macos", test))]
            Setting::Updates => {
                "о приложении обновление обновления автоматически проверить новая версия windows macos github ota update updates automatically automatic check download version release канал стабильный бета channel stable beta pre-release"
            }
        };
        self.words.iter().all(|word| keywords.contains(word))
    }
}

pub fn input(ui: &mut egui::Ui, query: &mut String, language: Language) -> Response {
    field_plate::show(ui, theme::surface(), |ui, plate| {
        ui.set_min_width(ui.available_width());
        ui.spacing_mut().interact_size.y = 24.0;
        ui.spacing_mut().item_spacing.x = 8.0;
        ui.horizontal(|ui| {
            icons::show(ui, Icon::Search, theme::muted(), 18.0);
            let show_clear = !query.is_empty();
            let width = (ui.available_width() - if show_clear { 32.0 } else { 0.0 }).max(0.0);
            let mut edit = ui.add(
                egui::TextEdit::singleline(query)
                    .id_salt("settings-search-input")
                    .char_limit(256)
                    .frame(egui::Frame::NONE)
                    .desired_width(width)
                    .hint_text(language.text("Поиск по настройкам", "Search settings")),
            );
            plate.hand_over(&edit, query);
            if show_clear {
                let (rect, clear) = ui.allocate_exact_size(egui::vec2(24.0, 24.0), Sense::click());
                icons::paint(
                    ui.painter(),
                    rect.shrink(2.0),
                    Icon::Close,
                    if clear.hovered() {
                        ui.visuals().text_color()
                    } else {
                        theme::muted()
                    },
                );
                let label = language.text("Очистить поиск настроек", "Clear settings search");
                clear.widget_info(|| {
                    egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), label)
                });
                if clear
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .on_hover_text(label)
                    .clicked()
                {
                    query.clear();
                    edit.mark_changed();
                    edit.request_focus();
                }
            }
            edit
        })
        .inner
    })
    .inner
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn discord_rpc_matches_general_and_activity_terms_in_both_languages() {
        for query in [
            "Discord Rich Presence",
            "GENERAL DISCORD",
            "rpc status",
            "activity music",
            "ДИСКОРД",
            "общие активность",
            "статус музыка",
        ] {
            assert!(
                Query::new(query).matches(Setting::DiscordRpc),
                "Missing {query}"
            );
        }
        assert!(!Query::new("discord").matches(Setting::Logging));
        assert!(!Query::new("cache limit").matches(Setting::DiscordRpc));
        assert!(!Query::new("активность").matches(Setting::VolumeKeys));
    }

    #[test]
    fn settings_queries_match_both_languages_case_and_multiple_words() {
        assert!(Query::new("  ГРОМКОСТЬ  ").matches(Setting::VolumeKeys));
        assert!(Query::new("MeDiA volume").matches(Setting::VolumeKeys));
        assert!(Query::new("volume keys").matches(Setting::VolumeKeys));
        assert!(Query::new("мультимедийные клавиши").matches(Setting::VolumeKeys));
        assert!(Query::new("minimize tray closing").matches(Setting::MinimizeToTray));
        assert!(Query::new("системный трей").matches(Setting::MinimizeToTray));
        assert!(!Query::new("громкость").matches(Setting::CacheLimit));
        assert!(Query::new("cache limit").matches(Setting::CacheLimit));
        assert!(!Query::new("cache limit").matches(Setting::CacheClear));
        assert!(Query::new("кэш очистить").matches(Setting::CacheClear));
        assert!(Query::new("title bar").matches(Setting::SystemTitlebar));
        assert!(Query::new("двойным щелчком").matches(Setting::DoubleClickPlay));
        assert!(Query::new("double click").matches(Setting::DoubleClickPlay));
        assert!(Query::new("одинарный клик").matches(Setting::DoubleClickPlay));
        assert!(!Query::new("double click").matches(Setting::VolumeKeys));
        assert!(Query::new("gpl").matches(Setting::About));
        assert!(Query::new("лицензии").matches(Setting::About));
        assert!(!Query::new("nonexistent").matches(Setting::Language));
        assert!(Query::new(" \n ").is_empty());
        assert!(Query::new("").matches(Setting::VolumeKeys));
    }
}
