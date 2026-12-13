# iOS (экспериментально, ветка `ios`)

Порт в работе: приложения для iOS пока нет. Сборки ставятся через SideStore или LiveContainer, без платного аккаунта Apple.

## Что уже сделано

- Приложение целиком компилируется под `aarch64-apple-ios` (проверка без линковки, см. ниже).
- Окно рисуется через wgpu (Metal): у glutin нет OpenGL на iOS. На остальных системах по-прежнему glow (`Cargo.toml`: eframe с `glow` для не-iOS, с `wgpu` для iOS; `main.rs` выбирает `Renderer`). Хук выхода eframe без glow не получает контекст GL, поэтому `window_shell` держит общую часть в `WindowApp::exit`.
- Звук — CPAL (Core Audio), тот же код, что на macOS и Windows (`audio_output`).
- «Исполняется» — souvlaki (MPNowPlayingInfoCenter), собирается под iOS как есть.
- Ключ сессии — связка ключей с защитой данных (`apple-native-keyring-store`, фича `protected`: на iOS другой нет). Если она недоступна (например, в LiveContainer), вход хранится файлом формата 1, как без хранилища на других системах.
- Папки: iOS даёт писать только в контейнер приложения (`HOME`). Настройки и состояние — `Library/Application Support/vk-fast` (одна папка, как на Windows), кэши — `Library/Caches/vk-fast` (система может их чистить), загрузки и папка «Музыка» — `Documents`. Все модули берут папки через `app_paths::base`; на Linux и macOS он отдаёт прежние XDG-пути.
- Без single-instance: iOS сама держит одну копию приложения, а общей папки для сокета в песочнице нет (`single_instance::platform` для iOS — только канал активации).
- Диалогов выбора файлов нет: `rfd` под iOS не собирается, `file_dialog` на iOS отвечает «отменено» (загрузка своих MP3, обложки, «Сохранить как…», выбор папок пока не работают).
- Трея, обновлений, обработчика ссылок, глобальных клавиш на iOS нет — эти модули и раньше были только для своих систем.
- Значок — `assets/vk-fast-icon-ios.png`: тот же рисунок, что у macOS, но квадрат во весь холст без прозрачности и тени (форму значка iOS накладывает сама).

## Что дальше

- Неподписанный IPA из CI (отдельный workflow ветки `ios`): бандл, Info.plist, значок, линковка.
- AVAudioSession (категория playback) и `UIBackgroundModes: audio` для фонового звука; прерывания (звонок, наушники).
- Интерфейс под сенсорный экран: экранная клавиатура, safe area, касания вместо наведения и правого клика, маленький экран.
- Резервные шрифты письменностей (CJK и др.) из системных шрифтов iOS: сейчас их поиск идёт через fontconfig, которого нет.
- Диалоги файлов через UIDocumentPicker.

## Проверка на Linux

Для `cargo check` (без линковки) нужен iOS SDK только ради C-части `ring`. Вместо него хватает пустой папки с заглушками `TargetConditionals.h`, `assert.h` и `string.h` в `usr/include`:

```sh
rustup target add aarch64-apple-ios
SDKROOT=/путь/к/заглушке CC_aarch64_apple_ios=clang cargo check --locked --target aarch64-apple-ios
```

Настоящая сборка — только в CI на macOS.
