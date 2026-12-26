# Сборка и установка Radour 0.2 на Linux

Цель этой инструкции — установить программу из исходников на ПК разработчика с Linux x86-64. Понадобятся Bash, стандартные утилиты GNU, Python 3.10+, C++17 и Rust с Cargo. Ключи и кэши предыдущего компьютера не нужны. Вводите команды из корня распакованного архива или клона Git. Выберите отдельный каталог с правом записи и без пробелов в пути. Встроенные оболочки CLI Ardour подставляют префикс установки напрямую.

## Зависимости

На Ubuntu 24.04 с включённым Universe используйте [перечень пакетов](../../tools/release/linux/ubuntu-24.04.txt). Это отправная точка для этой версии дистрибутива. При подборе учтены [зависимости Ardour в Noble](https://packages.ubuntu.com/en/source/noble/amd64/sound/ardour) и [заголовки LV2](https://packages.ubuntu.com/en/noble/lv2-dev). На другой системе сверяйте имена через pkg-config. Команда с sudo нужна только для системных пакетов.

```bash
sudo apt-get update
xargs -a tools/release/linux/ubuntu-24.04.txt sudo apt-get install -y --no-install-recommends
```

Установите [rustup](https://rustup.rs/) для своего пользователя. Версия компилятора, использованная при подготовке выпуска, зафиксирована в следующем примере. При первом запуске Cargo потребуется доступ к реестру crates.io и репозиториям Git из `rust-daw/Cargo.lock`.

```bash
rustup toolchain install 1.100.1 --profile minimal --component rustfmt --component clippy
export RUSTUP_TOOLCHAIN=1.100.1
tools/release/build-linux.sh --check
```

Сценарий проверяет основные исполняемые файлы, доступность Python 3 по командам `python` и `python3`, пакеты pkg-config, заголовки C++ и структуру рабочего пространства Cargo. Окончательная проверка заголовков и библиотек проходит при сборке Waf и Cargo. Скрипт не устанавливает пакеты и не изменяет настройки аудиосервера.

На других дистрибутивах ищите следующие группы зависимостей.

- Clang и libclang для bindgen, GCC с g++, GNU gettext, binutils, Git, CMake и pkg-config.
- ALSA, JACK, PipeWire и SPA, libsndfile, libsamplerate, FFTW3f, Vamp, aubio, Rubber Band, liblo, TagLib, FLAC и Ogg.
- LV2 версии 1.18.6 или новее для Octet, Lilv, Serd, Sord и Sratom.
- GLib и glibmm 2.4, libxml2, Boost 1.68+, nlohmann/json (в Ubuntu пакет `nlohmann-json3-dev`), Cairo и cairomm, Pango и pangomm, libarchive, curl, Wayland, XKB, X11 с XTest и XComposite. GTK2 нужен для отдельного помощника GTK2, Xvfb для виртуального дисплея плагинов.
- Для тестов библиотеки сэмплов установите утилиту `flac` вместе с библиотекой libFLAC. Для демонстрационного видео нужны FFmpeg и ffprobe. Видеомонитор старого клиента GTK дополнительно требует заголовки libavformat 62+, libavcodec 62+, libavutil 60+, libswscale 9+ и libass 0.17+. Если эта опция Waf недоступна, видеопроцесс GPUI по-прежнему собирается отдельно на FilmCraft.

## Первая установка

```bash
JOBS=2 tools/release/build-linux.sh
tools/release/build-linux.sh --smoke
```

Скрипт собирает Rust-библиотеку субтитров, запускает [сборку Waf](../../tools/lab/build.sh) с локальным префиксом, затем собирает рабочее пространство Cargo с `--release --locked`. Из тех же заголовков и библиотек Waf собираются хост libardour и помощники редакторов. Для трёх учебных сессий используются синтетические материалы. В Music пустая [схема подключения](../../tools/release/linux/Music.template.xml) собрана заранее с помощью [prepare.lua](../../tools/lab/music/prepare.lua). Установщик генерирует шесть MIDI-файлов и встраивает в состояние Octet банк из текущей сборки. Это исключает нестабильную перекоммутацию 16 выходов через Lua при установке. После автоматической проверки скрипт устанавливает результат в новый каталог.

| Каталог | Назначение |
|---|---|
| `build/` и `share/` | Библиотеки, бэкенды, панорамы, LV2 и данные, нужные и при запуске |
| `local/Studio/` | Совместимый клиент GTK, CLI и служебные файлы Ardour 9.8 |
| `local/GPUI/` | Radour, видеопроцесс, хост, Octet, примеры и скрипт запуска |
| `local/GPUI/exports/` | Новые рабочие копии пользовательских сессий и экспорты |
| `rust-daw/target/` | Артефакты Cargo по умолчанию и статическая библиотека субтитров для Waf |

**Храните рабочие копии отдельно при переносе или очистке проекта.** Хост использует пути к дереву Waf, а `host/lib` содержит ссылки на локальные библиотеки. После переноса на другой компьютер соберите всё заново. Для переноса работы сохраняйте целиком папки сессий с медиафайлами и отдельно связанные внешние материалы. Каталог `local/` исключён из Git.

Сборка рассчитана на собственные плагины ACE и Octet. Закрытые плагины, Wine, окружение Windows VST и старые дополнительные наборы плагинов в этот сценарий не входят. Пункты интерфейса для дополнительных компонентов могут требовать установки соответствующего комплекта. Историческая команда `./run.sh --box` относится к отдельным поставкам.

## Интерфейсы плагинов

Для встроенных редакторов нужен Xvfb, в том числе при запуске главного окна в Wayland. На Ubuntu он входит в список пакетов. Если в системе нет `/usr/bin/Xvfb`, добавьте при сборке параметр `--xvfb /путь/к/Xvfb`. Скрипт установит этот доверенный локальный бинарник в `GPUI/host`. Ему по-прежнему нужны совместимые библиотеки и данные клавиатуры XKB. Закрытые плагины и ваши префиксы в каталог сборки не копируются.

## Хост Windows VST

При наличии доверенного локального комплекта DAW Lab Linux 67 можно подготовить независимую установку с Wine. Сначала соберите базовую программу, чтобы получить два сканера из `local/Studio`. Понадобятся Python 3.12+, GCC с C++20, Wine development с `wineg++`, Ninja, patch, заголовки D-Bus, libsystemd и XCB. Исходники клиентов и рабочего процесса находятся в [winhost](../../tools/lab/winhost/README.md). Девять входных архивов SDK и заголовочных библиотек перечислены в [SHA256SUMS](../../tools/lab/winhost/SHA256SUMS). Команда `inputs.py` без ключа `--fetch` работает без сети. С этим ключом она скачивает недостающее с GitHub.

```bash
python3 -B tools/lab/winhost/inputs.py local/winhost-sources --fetch
python3 -B tools/release/linux/wine_kit.py --parent local/windows \
  --from-kit /путь/к/DAW-Lab-Linux-67
bash tools/release/build-linux.sh --tree . --output local/windows/GPUI \
  --winhost-sources local/winhost-sources
bash tools/release/build-linux.sh --smoke --output local/windows/GPUI
local/windows/GPUI/start.sh --ardour local/windows/GPUI/examples/Studio/Studio.ardour --live
```

Первая команда подготовки комплекта проверяет контрольные суммы файлов Wine, DXVK и VKD3D-Proton по локальному манифесту. Источник комплекта должен быть вам известен. Чужие префиксы, плагины и исполняемые файлы yabridge не копируются. Сканеры берутся из текущей установки Studio. Папка `DAW-Lab-Linux-67` рядом с `GPUI` сохраняет идентификатор каталога плагинов. Если комплект там уже есть, пропустите подготовку или проверьте его командой `python3 -B tools/release/linux/wine_kit.py --parent local/windows`. Самостоятельная сборка распространяемого Wine и проверка прав на его поставку остаются в плане.

После запуска откройте Windows VST в параметрах, выберите префикс, выполните поиск и активируйте каталог. Для установки через EXE выбирайте только доверенный файл. Сканирование с активацией загружает код плагинов. Перед открытием существующего префикса в другой версии Wine сделайте резервную копию. Поддержка конкретных коммерческих плагинов требует проверки.

## Запуск

Для живого режима нужны Wayland или X11, графический драйвер GPUI и активный JACK либо PipeWire с совместимостью JACK. Частота сервера должна совпадать с частотой сессии, в примерах 48 кГц. При выборочном подключении JACK через PipeWire можно использовать `pw-jack ./run.sh --gpui --cinema`. Выберите выход в матрице коммутации.

```bash
./run.sh --gpui --cinema
./run.sh --gpui --music
./run.sh --gpui --example --live
./run.sh --gpui --version
```

Запускайте примеры по отдельности. Для существующей сессии сначала сохраните резервную копию и закройте другие редакторы. Папку для новых копий создайте за пределами исходной сессии. Замените путь к файлу в примере.

```bash
mkdir -p "$HOME/RadourSessions"
./run.sh --gpui --ardour "/путь/к/сессии.ardour" --live --out "$HOME/RadourSessions"
```

[Руководство по редактору](lanes/gpui-workspaces.md) и [работа с музыкой](lanes/gpui-music.md) описывают горячие клавиши и ограничения.

## Проверки и повторная сборка

Проверка `--smoke` работает без дисплея и без подключения к оборудованию. Она проверяет версию, открытие копий Base и Music в libardour с бэкендом Dummy, сохранность исходного файла Base, состав Studio, загрузку инструментов и шин Music, запись WAV, каталог команд и импорт тестового видео в FilmCraft. Запись через физическое устройство, графические редакторы плагинов и длительные измерения задержек проверяются отдельно.

Полную проверку Rust запускайте из корня командой `bash tools/release/check.sh`. Для проверки графического сценария в изоляции дополнительно требуются Bubblewrap с разрешёнными пространствами имён пользователей, Xvfb, ImageMagick 7, XTest, Vulkan, D-Bus, PipeWire и WirePlumber. Если установлен системный Xvfb в `/usr/bin`, указывать его каталог не требуется.

```bash
python3 -B tools/lab/engine/test_cinema.py --gpui local/GPUI
```

При повторной сборке назначьте новый каталог, чтобы сохранить старые рабочие копии. Следующий пример повторно использует **уже собранный** Waf и CLI в той же ревизии. Если изменились библиотеки, ABI или настройки Waf, уберите `--tree "$PWD"` и заново выполните полную сборку. Для принудительной настройки Waf можно задать `RECONFIGURE=1`.

```bash
tools/release/build-linux.sh --tree "$PWD" --output local/GPUI-next
tools/release/build-linux.sh --smoke --output local/GPUI-next
local/GPUI-next/start.sh --ardour "$PWD/local/GPUI-next/examples/Studio/Studio.ardour" --live
```

По умолчанию `--tree` ищет CLI в `TREE/local/Studio`. Для другого совместимого префикса укажите `--studio /путь/к/Studio`. Для независимых Git worktree задайте каждому отдельный `CARGO_TARGET_DIR` и дерево Waf. С полным кэшем Cargo можно установить `CARGO_NET_OFFLINE=true`. Если загрузка зависимостей при этом завершается ошибкой, сначала выполните `cargo fetch --manifest-path rust-daw/Cargo.toml --locked` с доступом к сети.
