# Выпуск

Пакеты выпуска собирает GitHub Actions (`.github/workflows/release.yml`), а не компьютер разработчика: локально нужны только обычные `cargo test`/`clippy`.

## Шаги

1. Поднимите версию в `Cargo.toml` (и `Cargo.lock`: `cargo update -p vk-fast --offline`), версии в примерах `docs/linux.md` и `docs/windows.md`, запись `<release version="X.Y.Z" date="ГГГГ-ММ-ДД"/>` первой в `<releases>` файла `flatpak/io.github.eml3ss.VkFast.metainfo.xml` (без неё сборка Flatpak остановится), добавьте раздел `## X.Y.Z` в начало `CHANGELOG.md`. Полный `cargo test --locked`, `cargo clippy --locked --all-targets -- -D warnings`, коммит в `main`.
2. Отправьте тег:

   ```sh
   git tag vX.Y.Z
   git push origin vX.Y.Z
   ```

3. Workflow собирает:
   - на Ubuntu 24.04 (база glibc 2.39) — `scripts/build-linux.sh`: AppImage и tar.gz, затем проверяет, что AppImage запускается (`--help`);
   - на Ubuntu 24.04 — Flatpak-пакет `VK-Fast-X.Y.Z-linux-x86_64.flatpak` из `flatpak/` ([flatpak.md](flatpak.md)), затем ставит его и проверяет запуск (`--help`, `--check-tls`) в песочнице;
   - на Windows Server 2022 нативным MSVC — `scripts/build-windows.sh --installer`: portable ZIP (только `vk-fast.exe` в корне, это проверяется) и установщик NSIS, затем проверяет запуск `vk-fast.exe --print-data-paths`.
   - на `macos-latest` — `VK-Fast-X.Y.Z-macos-universal.dmg`: обе архитектуры, `lipo`, бандл с помощником ссылок, ad-hoc подпись, окно установщика dmgbuild ([macos.md](macos.md)), затем проверяет запуск (`--help`, `--check-tls`).
   Все пакеты собираются с `lto = "thin"` и `codegen-units = 1`: файл меньше и быстрее, но сборка дольше. Это задано только переменными `CARGO_PROFILE_RELEASE_*` в workflow и манифесте Flatpak; в `Cargo.toml` их не переносите, чтобы локальная release-сборка оставалась быстрой.
4. Когда все сборки прошли, workflow сверяет тег с версией `Cargo.toml`, проверяет, что файлов ровно шесть с ожидаемыми именами, и создаёт **черновик** релиза `VK Fast X.Y.Z` с описанием из раздела `CHANGELOG.md`. Черновик не виден OTA и пользователям.
5. Опубликуйте черновик:

   ```sh
   gh release edit vX.Y.Z --draft=false --latest
   ```

## Бета-версии

Бета — обычный выпуск с обычной версией (`0.14.0`, без `-beta.1`: прежние версии такую не установят), который при публикации помечен pre-release:

```sh
gh release edit vX.Y.Z --draft=false --prerelease
```

Его получают только пользователи Windows и macOS на канале «Бета» (настройки → «Обновления»); на «Стабильном» он не виден. Чтобы сделать бету стабильной, снимите метку (`--prerelease=false --latest`).

Ручной запуск workflow (**Actions → Release → Run workflow** или `gh workflow run release.yml`) собирает те же пакеты как артефакты запуска (хранятся 14 дней) без релиза — для проверки сборки перед тегом.

Локальная сборка пакетов (`scripts/build-linux.sh`, `scripts/build-windows.sh`) по-прежнему работает, см. [linux.md](linux.md) и [windows.md](windows.md), но для выпусков не нужна.
