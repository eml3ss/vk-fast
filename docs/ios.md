# iOS (экспериментально, ветка `ios`)

Порт в работе: приложения для iOS пока нет. Сборки ставятся через SideStore или LiveContainer, без платного аккаунта Apple.

## Что уже сделано

- Приложение собирается и линкуется под `aarch64-apple-ios` (iOS 15+): задание `.github/workflows/ios.yml` запускается на пуш в ветку `ios` или вручную и выкладывает `VK-Fast-X.Y.Z-ios.ipa` артефактом запуска (Actions → запуск → Artifacts, 14 дней), не в релизы. IPA подписан ad-hoc; SideStore и LiveContainer подписывают его сами. Бандл: `Payload/VK Fast.app` с бинарником, `Info.plist` (тот же bundle id, что у macOS, `CFBundleVersion` — номер запуска) и `Assets.car` со значком (actool из одной картинки 1024).
- Окно рисуется через wgpu (Metal): у glutin нет OpenGL на iOS. На остальных системах по-прежнему glow (`Cargo.toml`: eframe с `glow` для не-iOS, с `wgpu` для iOS; `main.rs` выбирает `Renderer`). Хук выхода eframe без glow не получает контекст GL, поэтому `window_shell` держит общую часть в `WindowApp::exit`.
- Звук — CPAL (Core Audio), тот же код, что на macOS и Windows (`audio_output`). При запуске аудиосессия переводится в категорию playback (`eframe::use_playback_audio_session`, безопасная обёртка в `vendor/eframe/src/native/ios.rs`), а `Info.plist` объявляет `UIBackgroundModes: audio`: звук не глушится беззвучным режимом и играет в фоне и на заблокированном экране.
- «Исполняется» — souvlaki (MPNowPlayingInfoCenter), собирается под iOS как есть.
- Ключ сессии — связка ключей с защитой данных (`apple-native-keyring-store`, фича `protected`: на iOS другой нет). Если она недоступна (например, в LiveContainer), вход хранится файлом формата 1, как без хранилища на других системах.
- Папки: iOS даёт писать только в контейнер приложения (`HOME`). Настройки и состояние — `Library/Application Support/vk-fast` (одна папка, как на Windows), кэши — `Library/Caches/vk-fast` (система может их чистить), загрузки и папка «Музыка» — `Documents`. Все модули берут папки через `app_paths::base`; на Linux и macOS он отдаёт прежние XDG-пути.
- Без single-instance: iOS сама держит одну копию приложения, а общей папки для сокета в песочнице нет (`single_instance::platform` для iOS — только канал активации).
- Диалогов выбора файлов нет: `rfd` под iOS не собирается, `file_dialog` на iOS отвечает «отменено» (загрузка своих MP3, обложки, «Сохранить как…», выбор папок пока не работают).
- Трея, обновлений, обработчика ссылок, глобальных клавиш на iOS нет — эти модули и раньше были только для своих систем.
- `Documents` видна в приложении «Файлы» (`UIFileSharingEnabled`, `LSSupportsOpeningDocumentsInPlace`).
- Значок — `assets/vk-fast-icon-ios.png`: тот же рисунок, что у macOS, но квадрат во весь холст без прозрачности и тени (форму значка iOS накладывает сама).

## Что дальше

- Прерывания звука (звонок, отключение наушников).
- Интерфейс под сенсорный экран: экранная клавиатура, safe area, касания вместо наведения и правого клика, маленький экран.
- Резервные шрифты письменностей (CJK и др.) из системных шрифтов iOS: сейчас их поиск идёт через fontconfig, которого нет.
- Диалоги файлов через UIDocumentPicker.

## Проверка на Linux

Для `cargo check` (без линковки) нужен iOS SDK только ради C-части `ring`. Вместо него хватает пустой папки с заглушками `TargetConditionals.h`, `assert.h` и `string.h` в `usr/include`:

```sh
rustup target add aarch64-apple-ios
SDKROOT=/путь/к/заглушке CC_aarch64_apple_ios=clang cargo check --locked --target aarch64-apple-ios
```

Настоящая сборка — только в CI на macOS (`ios.yml`).
