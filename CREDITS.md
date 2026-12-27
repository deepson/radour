# Авторы и заимствования Radour 0.2

Radour вырос из [Ardour 9.8](https://github.com/Ardour/ardour/tree/22ed8656c2533e325322ff11831448e5123e0d4b). В основе проекта — работа Paul Davis, Robin Gareus и всего сообщества разработчиков, переводчиков, дизайнеров и тестировщиков Ardour. Программа сохраняет их код и использует libardour для работы с сессиями и звуком. За изменения 17–27 декабря 2026 года отвечают разработчики независимого форка Radour. В историях изменений, исходниках и путях встречается прежнее рабочее имя DAW Lab.

Имена авторов и условия использования приведены в заголовках соответствующих файлов. См. также [список участников Ardour](gtk2_ardour/about.cc), [переводчиков](TRANSLATORS), [авторов gtkmm2ext](libs/gtkmm2ext/AUTHORS), [уведомление о перенесённых материалах](rust-daw/upstream/ardour-source/NOTICE.md) и [лицензионную ведомость](LICENSES/README.md).

## Что перенесено из Ardour

| Вклад | Где его найти |
| --- | --- |
| Модель сессии, транспорт, запись, MIDI, граф обработки, дорожки, шины и плагины — Paul Davis, Robin Gareus, David Robillard, Carl Hetherington и соавторы | [libardour](libs/ardour/), [классический интерфейс GTK](gtk2_ardour/), [адаптер Radour](tools/lab/engine/) |
| Математика фейдера — Robin Gareus | [Оригинал](libs/pbd/pbd/control_math.h), [перенос в Rust](rust-daw/crates/core/src/ardour.rs) и [сравнение](rust-daw/docs/port.md) |
| ChanMapping и часть PluginInsert — David Robillard, Robin Gareus, Tim Mayberry, Paul Davis, Carl Hetherington, Sampo Savolainen, Johannes Mueller и соавторы | [Отображение каналов](libs/ardour/chan_mapping.cc), [вставки](libs/ardour/plugin_insert.cc), [перенос](rust-daw/crates/core/src/pins.rs) и [проверки](rust-daw/docs/pins.md) |
| WaveView, интерполяция Evoral и кривые AudioRegion — Paul Davis, David Robillard, Robin Gareus, Tim Mayberry, Carl Hetherington, Ben Loftis и Nick Mainsbridge | [Волны](rust-daw/crates/desktop/src/ardour/live/view/waves.rs), [огибающие](rust-daw/crates/audio/src/automation.rs), [блочная интерполяция](rust-daw/crates/audio/src/automation/vector.rs), [чтение регионов](rust-daw/crates/audio/src/region.rs) и [фейды](rust-daw/crates/desktop/src/ardour/live/view/fades.rs) |
| Редактор MIDI и инспектор, автоматизация, нормализация и спектральный анализ — в числе авторов Hans Baier, John Emmas, André Nusser, Doug McLain, Taybin Rutkin, Colin Fletcher и Sampo Savolainen | [MIDI](rust-daw/crates/desktop/src/ardour/live/view/music/tools.rs), [точки](rust-daw/crates/desktop/src/ardour/live/view/rulers/points.rs), [нормализация](tools/lab/engine/normalize.inc.h) и [FFT](tools/lab/engine/fft.inc.h) |
| Графики громкости и графика инструментов — Robin Gareus | [Измерения](rust-daw/crates/desktop/src/ardour/live/view/measurements.rs), [оригинальные значки](libs/widgets/ardour_icon.cc) и [подготовка изображений](tools/lab/engine/render_icons.py) |
| Эффекты ACE и Reasonable Synth — Damien Zammit, Robin Gareus, Johannes Mueller, Fredrik Kilander, Will Panther и соавторы | [Исходники встроенных LV2](libs/plugins/) |

## Интерфейс, обработка и видео

- **[GPUI](https://github.com/zed-industries/gpui)** от Zed Industries и участников проекта. Используются [версия 0.3.0](https://docs.rs/crate/gpui/0.3.0) и [локальная копия Linux-бэкенда](rust-daw/vendor/gpui_platform_linux/) под [Apache-2.0](rust-daw/vendor/gpui_platform_linux/LICENSE-APACHE). Правки касаются [расписания кадров X11 и отпускания клавиш](rust-daw/vendor/gpui_platform_linux/DAWLAB.md). [Реализация буфера обмена](rust-daw/vendor/gpui_platform_linux/src/linux/x11/clipboard.rs) частично основана на работе участников [Arboard](https://github.com/1Password/arboard).
- **ArtCraft Team и участники [FilmCraft](https://github.com/storytold/filmcraft/tree/290cbd5a9b9369947cff1d260be6a20613bfca13) и [craft-libs](https://github.com/storytold/craft-libs/tree/a754ce614e68eaa6f767c8ede383085666f89264)**. [Видеомодуль](rust-daw/crates/film/Cargo.toml) использует библиотеки FilmCraft для проекта, времени, движка, платформы и кодеков. Сохранены [NOTICE FilmCraft](rust-daw/upstream/filmcraft/NOTICE), [ATTRIBUTION](rust-daw/upstream/filmcraft/ATTRIBUTION.md), [MIT](rust-daw/upstream/filmcraft/LICENSE-MIT), [Apache](rust-daw/upstream/filmcraft/LICENSE-APACHE), а также [NOTICE craft-libs](rust-daw/upstream/craft-libs/NOTICE), [MIT](rust-daw/upstream/craft-libs/LICENSE-MIT) и [Apache](rust-daw/upstream/craft-libs/LICENSE-APACHE). Эти документы описывают и компоненты полных upstream-проектов. Логотипы и фирменные материалы ArtCraft не относятся к лицензии кода.
- **[yabridge](https://github.com/robbert-vdh/yabridge/tree/7529c2d67330f7507649e903ce90782b58153a95)**. Copyright © 2020–2026 Robbert van der Helm. Radour включает изменённые исходники хоста VST2/VST3. Изменены сборка, точки входа, запуск рабочих процессов, обмен сообщениями, планирование и работа с редакторами. См. [происхождение](tools/lab/winhost/ORIGIN), [описание](tools/lab/winhost/README.md) и [GPL](tools/lab/winhost/COPYING). Включены [SmallVector из LLVM](tools/lab/winhost/src/include/llvm/) под [Apache-2.0](LICENSES/Apache-2.0.txt) с [исключением LLVM](LICENSES/LLVM-exception.txt) и [VeSTige из LMMS](tools/lab/winhost/src/include/vestige/aeffectx.h) © 2006 Javier Serrano Polo.
- **Steinberg Media Technologies GmbH**, интерфейсы [SDK VST3](libs/vst3/LICENSE.txt). Выбран вариант GPLv3 для файлов с таким разрешением. [Расширения PreSonus](libs/vst3/pslextensions/) опубликованы PreSonus Software Ltd. как общественное достояние. Дополнительные зависимости сборки хоста и их условия перечислены в [ведомости](LICENSES/README.md).
- **CPAL, Hound, Symphonia, resvg, ICU4X и другие проекты Rust**. Версии, ссылки и обозначения лицензий приведены в [перечне зависимостей Linux x86-64](LICENSES/cargo-linux-x86_64.tsv). Для сборок с [jpeg-encoder](LICENSES/IJG-jpeg-encoder.txt) приводим требуемое уведомление. This software is based in part on the work of the Independent JPEG Group.

## Библиотеки внутри исходного дерева

| Компонент и авторы | Уведомления и источники |
| --- | --- |
| Lua.org, PUC-Rio. LuaBridge — Vinnie Falco, Nigel Atkinson, Nathan Reed, Andrei Alexandrescu | [Lua 5.3.5](libs/lua/lua-5.3.5/lua.h) и [LuaBridge](libs/lua/LuaBridge/README) под MIT |
| FluidSynth, libltc, PTformat и GTK. Среди авторов Maarten de Boer, Robin Gareus, Damien Zammit, Red Hat и участники GTK | [FluidSynth](libs/fluidsynth/README), [libltc](libs/libltc/decoder.c), [PTformat](libs/ptformat/) и [GTK](libs/tk/ytk/gtkfilechooserentry.c) под соответствующими редакциями LGPL. [Suil](libs/tk/suil/suil_internal.h) — David Robillard, ISC |
| Centre for Digital Music, Queen Mary University of London, Chris Cannam, Dan Stowell и соавторы | [QM-DSP](libs/qm-dsp/COPYING), [pYIN](libs/vamp-pyin/) и [Vamp](libs/vamp-plugins/) с лицензиями отдельных файлов |
| Edward Tomasz Napierała, Mark Borgerding и Alan Ott с командой libusb | [libsmf](libs/evoral/libsmf/COPYING), [KISS FFT](libs/qm-dsp/ext/kissfft/COPYING) и [HIDAPI](libs/hidapi/hidapi/hidapi.h) с [вариантом BSD](LICENSES/HIDAPI-BSD.txt) |
| Fons Adriaensen и Adrien Gesta-Fline | [Zita Convolver](libs/zita-convolver/), [Zita Resampler](libs/zita-resampler/) и [LibAAF](libs/aaf/) |
| StaffPad из Audacity, Julien Pommier, Hayati Ayguen, Paul Swarztrauber и UCAR | [StaffPad](libs/staffpad/README), [PFFFT и FFTPACK](libs/staffpad/pffft/pffft.c), [адаптация sse_mathfun_extension](libs/staffpad/SimdComplexConversions_sse2.h) под [Zlib](LICENSES/Zlib.txt) |
| Thomas Nagy, Daniel Stenberg и участники curl, Apple | [Waf](waf), [фрагмент curl](libs/pbd/ccurl.cc) с [условиями curl](LICENSES/curl.txt) и [утилиты CoreAudio](libs/appleutility/) с отдельными условиями в файлах |

## Шрифты и веб-интерфейсы

- [ArdourMono](gtk2_ardour/ArdourMono.ttf), цифровые данные © 2007 Google Corporation, Ascender Corporation. [ArdourSans](gtk2_ardour/ArdourSans.ttf) — Monotype Design Team. В метаданных обоих шрифтов указана [Apache-2.0](LICENSES/Apache-2.0.txt).
- Шрифт [Square](https://strlen.com/square/) — Wouter van Oortmerssen. [Копия в веб-интерфейсе транспорта](share/web_surfaces/builtin/transport/square.ttf) сохранена из Ardour 9.8 без изменений под [CC BY 3.0 Unported](LICENSES/CC-BY-3.0.txt).
- [Junge](share/web_surfaces/index/junge-regular-webfont.ttf) и [вариант WOFF](share/web_surfaces/index/junge-regular-webfont.woff) — Alexei Vanyashin. Copyright © 2011 Cyreal, Reserved Font Name “Junge”. [SIL Open Font License 1.1](LICENSES/OFL-1.1.txt).
- [Toolkit](https://github.com/DeutscheSoft/toolkit) — Markus Schmidt, Arne Gödeke и участники DeutscheSoft. Сохранены [веб-компоненты и лицензия](share/web_surfaces/builtin/mixer/toolkit/COPYING), включая ресурсы [исходного каталога шрифтов](share/web_surfaces/builtin/mixer/toolkit/styles/fonts/). Отдельное разрешение на встраивание Toolkit.ttf вне этого комплекта не проверялось.

Благодарим команды JACK, PipeWire, ALSA, FFmpeg, Wine, LSP, Calf и EQ10Q за совместимые инструменты и библиотеки. Упоминание компонента или демонстрация его интерфейса не означает, что он включён в архив или его авторы поддерживают этот форк.
