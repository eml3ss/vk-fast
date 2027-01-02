<div align="center">

<img src="assets/vk-fast-icon.png" width="96" height="96" alt="">

# VK Fast

**Быстрый нативный клиент VK Музыки для Linux, Windows и macOS. Версия для iPhone в разработке.**

[![релиз](https://img.shields.io/github/v/release/eml3ss/vk-fast?label=%D1%80%D0%B5%D0%BB%D0%B8%D0%B7&color=3670c4&labelColor=171b21)](https://github.com/eml3ss/vk-fast/releases/latest)
![Linux Wayland | X11](https://img.shields.io/badge/Linux-Wayland%20%7C%20X11-20262f?labelColor=171b21)
![Windows 10 | 11](https://img.shields.io/badge/Windows-10%20%7C%2011-20262f?labelColor=171b21)
![macOS 11+](https://img.shields.io/badge/macOS-11%2B-20262f?labelColor=171b21)
[![iPhone: в разработке](https://img.shields.io/badge/iPhone-%D0%B2%20%D1%80%D0%B0%D0%B7%D1%80%D0%B0%D0%B1%D0%BE%D1%82%D0%BA%D0%B5-20262f?labelColor=171b21)](#iphone)
![сделано на Rust + egui](https://img.shields.io/badge/%D1%81%D0%B4%D0%B5%D0%BB%D0%B0%D0%BD%D0%BE%20%D0%BD%D0%B0-Rust%20%2B%20egui-20262f?labelColor=171b21)
[![поддержать на Boosty](https://img.shields.io/badge/%D0%BF%D0%BE%D0%B4%D0%B4%D0%B5%D1%80%D0%B6%D0%B0%D1%82%D1%8C-Boosty-3670c4?labelColor=171b21)](https://boosty.to/emless/single-payment/donation/845270/target?share=target_link)
[![лицензия GPL-3.0](https://img.shields.io/badge/%D0%BB%D0%B8%D1%86%D0%B5%D0%BD%D0%B7%D0%B8%D1%8F-GPL--3.0-20262f?labelColor=171b21)](LICENSE)

[Скачать](https://github.com/eml3ss/vk-fast/releases/latest) ·
[Возможности](#возможности) ·
[Установка](#установка) ·
[iPhone](#iphone) ·
[Вход](#вход) ·
[Сборка](#сборка) ·
[Изменения](CHANGELOG.md) ·
[Лицензия](#лицензия)

</div>

<br>

Слушайте свою музыку в нативном окне вместо вкладки браузера: библиотека, миксы, тексты песен
и эквалайзер в одной программе, которая быстро открывается и почти не нагружает компьютер.
Чтобы войти, достаточно отсканировать QR-код приложением VK на телефоне.

<p align="center">
  <img src="docs/screenshots/theme-cycle.webp" width="900" alt="VK Fast: главная во всех темах по очереди">
</p>

## Возможности

- **Музыка.** «Моя музыка», плейлисты, альбомы и подписанные исполнители с быстрым поиском;
  VK Микс, рекомендации, история и общий поиск.
- **Страницы.** Исполнители с дискографией и участием в релизах, альбомы, плейлисты, пользователи
  и сообщества.
- **Плейлисты.** Создание и редактирование, добавление треков, перетаскивание, закрепление.
- **Обложки.** Если у трека в VK нет обложки, её подбирают Deezer, iTunes, SoundCloud
  и NetEase по названию и исполнителю.
- **Свои треки.** Загрузка MP3 с названием и исполнителем, скачивание треков с обложкой и тегами.
- **Тексты песен.** Синхронный текст из VK, Musixmatch, LRCLIB и NetEase, обычный — из Genius;
  полноэкранный режим с живым фоном из обложки.
- **Звук.** Выбор качества вплоть до FLAC, десятиполосный эквалайзер с пресетами, нормализация
  громкости, плавный переход между треками, аудиокэш до 20 ГБ.
- **Оформление.** Девять тем (в том числе Kanagawa, Catppuccin, Tokyo Night и Rosé Pine),
  [свои темы из JSON](docs/themes.md) и любой цвет акцента.
- **Удобства.** Очередь с «Воспроизвести следующим», блокировка исполнителей, горячие клавиши,
  медиаклавиши и управление из системы (MPRIS, SMTC), статус в Discord.
- **Система.** Открытие ссылок VK Музыки прямо в плеере, работа в трее (на macOS — в Dock),
  обновления на Windows и macOS из приложения.

## Установка

Файлы — на странице [последнего релиза](https://github.com/eml3ss/vk-fast/releases/latest).

| Система | Файл | Что нужно |
| --- | --- | --- |
| Linux | `VK-Fast-…-linux-x86_64.AppImage` или `.tar.gz` | glibc 2.39+ (Ubuntu 24.04+, Arch, Fedora), PipeWire, fontconfig |
| Linux | `VK-Fast-…-linux-x86_64.flatpak` | Flatpak; ставится командой `flatpak install --user VK-Fast-…-linux-x86_64.flatpak` |
| Windows 10 / 11 | `VK-Fast-…-windows-x86_64-setup.exe` — установщик | — |
| Windows 10 / 11 | `VK-Fast-…-windows-x86_64.zip` — без установки | — |
| macOS 11+ | `VK-Fast-…-macos-universal.dmg` — Apple silicon и Intel | при первом запуске разрешить в «Конфиденциальность и безопасность» |

Подробнее: [Linux](docs/linux.md), [Flatpak](docs/flatpak.md), [Windows](docs/windows.md), [macOS](docs/macos.md).
На Windows и macOS приложение само предлагает обновиться, когда выходит новая версия.

## iPhone

Отдельное приложение для iOS 26 и новее: родные экраны на Swift, а вход, звук и очередь — те же, что
на компьютере. Уже есть главная с VK Миксом, библиотека, поиск, страницы исполнителей, очередь,
тексты песен и управление с экрана блокировки.

Приложение ещё в разработке, поэтому в релизах его пока нет. Код и инструкция по сборке — в ветке
[`ios`](https://github.com/eml3ss/vk-fast/tree/ios), подробнее в [docs/ios.md](https://github.com/eml3ss/vk-fast/blob/ios/docs/ios.md).

## Вход

Только по QR-коду: отсканируйте его приложением VK на телефоне и подтвердите вход. Пароль
и браузер не нужны. Сохранённая сессия восстанавливается при запуске, «Выйти из аккаунта»
удаляет её с компьютера. Она зашифрована ключом из хранилища паролей системы: на Linux — через
Secret Service (GNOME Keyring, KWallet, KeePassXC), на Windows — в диспетчере учётных данных, на
macOS — в связке ключей. Без
хранилища сессия лежит в файле, доступном только вашей учётной записи.

## Сборка

Rust 1.98+ и Cargo; зависимости закреплены в Cargo.lock.

```sh
cargo build --release --locked
cargo run --release --locked
```

Для Linux нужны pkg-config, Clang/libclang, X11/Wayland, OpenGL/EGL и PipeWire; для Windows — MSVC
(Visual Studio Build Tools с «Разработкой классических приложений на C++»), Git с Git Bash и Python 3.11+;
для macOS — Xcode Command Line Tools.
Пакеты для сборки:

| Система | Пакеты |
| --- | --- |
| Arch Linux | `base-devel rust pkgconf clang libx11 libxcursor libxi libxrandr libxkbcommon wayland mesa libpipewire` |
| Debian / Ubuntu | `build-essential pkg-config libclang-dev libxkbcommon-dev libx11-dev libxcursor-dev libxi-dev libxrandr-dev libwayland-dev libegl1-mesa-dev libgl1-mesa-dev libpipewire-0.3-dev libspa-0.2-dev` |
| Windows (winget) | `Rustlang.Rustup Microsoft.VisualStudio.2022.BuildTools Git.Git Python.Python.3.12` |

Для запуска Linux-пакетов используются библиотеки дистрибутива. Подробнее: [Linux: запуск и упаковка](docs/linux.md),
[Windows: сборка](docs/windows.md), [macOS](docs/macos.md).
Пакеты выпусков собирает GitHub Actions: [выпуск](docs/release.md).

## Лицензия

VK Fast — бесплатный проект с открытым исходным кодом под GPL-3.0-only. Лицензии используемых
компонентов сохраняются: [подробнее](docs/licensing.md).

<sub>VK Fast делается сторонним разработчиком: это не продукт VK, и компания за него не отвечает.
Для работы нужна ваша учётная запись VK.</sub>
