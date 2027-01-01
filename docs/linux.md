# Linux x86-64

AppImage и tar.gz содержат приложение со встроенным Rust-декодером. PipeWire, fontconfig и графические библиотеки используются из дистрибутива и не копируются в пакеты. Начиная с 0.4.0 WebKitGTK и GTK не нужны. Требуется glibc 2.39+ и работающий PipeWire.

Установите системные зависимости, если их ещё нет:

| Дистрибутив | Пакеты |
| --- | --- |
| Ubuntu 24.04+ / Debian с glibc 2.39+ | `libpipewire-0.3-0t64`, `fontconfig` |
| Arch Linux и производные | `pipewire`, `fontconfig` |
| Fedora | `pipewire-libs`, `fontconfig` |

Графические драйверы, X11/Wayland и шрифты берутся из системы. При отсутствии библиотек загрузчик покажет сообщение со списком недостающих компонентов.

```sh
chmod +x VK-Fast-0.16.0-linux-x86_64.AppImage
./VK-Fast-0.16.0-linux-x86_64.AppImage
```

Если FUSE недоступен, используйте `--appimage-extract-and-run` или tar.gz:

```sh
tar -xzf VK-Fast-0.16.0-linux-x86_64.tar.gz
./VK-Fast-0.16.0-linux-x86_64/vk-fast
```

Настройки и кэши находятся в обычных XDG-каталогах. Пакеты не содержат пользовательские данные. Звук декодируется внутри приложения.

Память, освобождённая после пиков (обложки, буфер трека), возвращается системе: при запуске приложение закрепляет пороги glibc (`docs/features/system.md`). Они важнее переменных `MALLOC_MMAP_THRESHOLD_` и `MALLOC_TRIM_THRESHOLD_`.

## Ссылки VK Музыки

Переключатель **Настройки → Общие → Открывать ссылки VK Музыки в VK Fast** делает приложение обработчиком веб-ссылок пользователя. Ссылки на треки, альбомы, плейлисты и исполнителей (`vk.ru/audio…`, `vk.ru/music/album/…`, `vk.ru/music/playlist/…`, `vk.ru/artist/…`, а также `vkfast://`) открываются в VK Fast, все остальные сразу передаются прежнему браузеру без открытия окна плеера.

При включении приложение запоминает текущий обработчик `x-scheme-handler/https`, создаёт `$XDG_DATA_HOME/applications/vk-fast-links.desktop` и назначает его через `xdg-mime default` для `http`, `https` и `vkfast`. При выключении прежний браузер назначается обратно, а файл удаляется. Перехватываются ссылки из других приложений (мессенджеры, Discord, документы); ссылки внутри самого браузера система не передаёт. Если AppImage переместился, путь в записи обновляется при следующем запуске.

## Хранилище паролей

Сохранённый вход (`~/.local/state/vk-fast/music-session.json`) зашифрован ключом, который лежит в хранилище паролей рабочего стола через Secret Service: GNOME Keyring, KWallet (Plasma 6 отвечает по Secret Service), KeePassXC с включённой интеграцией Secret Service и другие. В хранилище видна запись `VK Fast` / `music-session-key` — это только ключ, без данных аккаунта. Если хранилище не запущено (например, голый оконный менеджер без `gnome-keyring-daemon`) или заблокировано, вход сохраняется как раньше, файлом с правами `0600`, и шифруется при следующем запуске, когда хранилище отвечает. Зашифрованный файл без ключа не удаляется: после разблокировки хранилища и перезапуска вход восстановится.

Проверка с настоящим GNOME Keyring идёт в отдельной D-Bus-сессии со своим демоном и временной домашней папкой, не в хранилище пользователя. Каталог сокетов должен быть коротким: путь Unix-сокета ограничен 108 байтами.

```sh
bin=$(cargo test --locked --no-run 2>&1 | grep -o 'target/[^)]*vk_fast_core-[a-z0-9]*' | head -1)
home=$(mktemp -d) runtime=/run/user/$(id -u)/vkft
mkdir -m 700 "$runtime"
env -i PATH=/usr/bin:/bin HOME="$home" XDG_RUNTIME_DIR="$runtime" dbus-run-session -- sh -c '
  printf synthetic | gnome-keyring-daemon --foreground --components=secrets --unlock >/dev/null 2>&1 &
  sleep 1
  VK_FAST_KEYRING_ISOLATED_TEST=1 "$0" vk::music_session_store::tests::isolated_system_keyring_keeps_and_forgets_the_key --ignored --exact' "$PWD/$bin"
rm -rf "$home" "$runtime"
```

## Сборка пакетов

Нужны зависимости сборки из README, Python 3.11+, curl, make, patch, tar/xz/bzip2, binutils и pkg-config. Для распространения используйте Ubuntu 24.04 либо эквивалентную базу glibc 2.39.

```sh
VK_FAST_OUTPUT="$PWD/dist" ./scripts/build-linux.sh
```

Упаковщик удаляет ненужные символы из копий исполняемых файлов и создаёт AppImage/tar.gz из явного небольшого набора файлов. linuxdeploy, копии системных библиотек и модулей PipeWire для упаковки не нужны.

Уведомления о распространяемых компонентах сжаты в `usr/share/doc/vk-fast/LICENSES.txt.gz`; соответствующие рецепты и ссылки находятся в [licensing.md](licensing.md).
