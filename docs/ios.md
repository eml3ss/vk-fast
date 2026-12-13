# iOS (экспериментально, ветка `ios`)

Порт в работе: приложения для iOS пока нет. Сборки ставятся через SideStore или LiveContainer, без платного аккаунта Apple.

## Что уже сделано

- Окно рисуется через wgpu (Metal): у glutin нет OpenGL на iOS. На остальных системах по-прежнему glow (`Cargo.toml`: eframe с `glow` для не-iOS, с `wgpu` для iOS; `main.rs` выбирает `Renderer`). Хук выхода eframe без glow не получает контекст GL, поэтому `window_shell` держит общую часть в `WindowApp::exit`.
- eframe 0.36 (с патчами `vendor/eframe`) и souvlaki (MPNowPlayingInfoCenter) собираются под `aarch64-apple-ios`.
- Значок — `assets/vk-fast-icon-ios.png`: тот же рисунок, что у macOS, но квадрат во весь холст без прозрачности и тени (форму значка iOS накладывает сама).

## Что дальше

- `rfd` под iOS не собирается (нет диалогов): его, трей, обновления, помощник ссылок, глобальные клавиши, Discord, single-instance и папки XDG нужно выключить или заменить для iOS.
- AVAudioSession и фоновый звук, Info.plist, неподписанный IPA из CI (отдельный workflow ветки `ios`).

## Проверка на Linux

Для `cargo check` (без линковки) нужен iOS SDK только ради C-части `ring`. Вместо него хватает пустой папки с заглушками `TargetConditionals.h`, `assert.h` и `string.h` в `usr/include`:

```sh
rustup target add aarch64-apple-ios
SDKROOT=/путь/к/заглушке CC_aarch64_apple_ios=clang cargo check --locked --target aarch64-apple-ios
```

Настоящая сборка — только в CI на macOS.
