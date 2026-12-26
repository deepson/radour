# M2 · Гонка при регистрации портов Dummy в libardour

17 декабря 2026 года. База `ef88ffd`. Исправление `86c6e64baa147ce4d6fc730370d5e61149637e25`, тесты `89c6acc556df63a1ef469fab25fc036722190d9c`. Затронут обработчик подключений IO-01. Правки AutoConnect при экспорте и код MIDNAM не менялись.

## Причина и исправление

В `work/verify13.log`, строки 80–83, штатный `dawlab9-new_session -m 2 -s 48000` завершился с кодом 0. При отключённом MIDNAM в журнале была ошибка соединения двух **выходов** `Unit-Test:auditioner/audio_out 2` и `Unit-Test:Click/audio_out 1`.

1. [Конструктор Port](../../../libs/ardour/port.cc#L94) подписывает порт на общий сигнал. [PortManager::register_port](../../../libs/ardour/port_manager.cc#L633) публикует его в реестре позже, после установки размера буфера.
2. Между этими действиями [поток Dummy](../../../libs/backends/dummy/dummy_audiobackend.cc#L998) может доставить событие подключения Click к системному выходу. В [connect_callback](../../../libs/ardour/port_manager.cc#L978) системному порту соответствует пустой указатель. Поиск ещё не опубликованного auditioner по имени тоже возвращает пустой указатель.
3. Старый обработчик сравнивал эти указатели. Равенство двух пустых указателей приводило к записи Click в `_int_connections` постороннего порта. При [hookup_io](../../../libs/ardour/session.cc#L1692) вызов [Port::reconnect](../../../libs/ardour/port.cc#L734) пытался реализовать лишнюю связь. [PortEngineSharedImpl::connect](../../../libs/ardour/port_engine_shared.cc#L694) возвращал 0 после вызова `BackendPort::connect`, несмотря на его отказ. Поэтому проверка одного кода возврата пропускала ошибку.
4. Теперь [Port::port_connected_or_disconnected](../../../libs/ardour/port.cc#L163) проверяет `p0.get () == this` и `p1.get () == this`. Объекты обоих концов удерживаются через `weak_ptr::lock`. Пустой указатель не может совпасть с получателем. Убраны поиск по имени и его побочный эффект проверки переименования в этом обработчике. Новых блокировок и ожиданий в libardour нет. Автоподключения остаются включёнными.

## Доказательство и регрессия

- Обычные 25 запусков старой версии сами по себе не воспроизвели редкое совпадение по времени. [Автономный тест](../../../tools/lab/test_routing_ref_ports.cc) удерживает реальный `AudioPort` между подпиской и публикацией. К Click подключается виртуальный выход Dummy. Тест ждёт уведомления о нужном соединении и следующего `GraphReordered`, без подбора пауз. На старой версии в XML порта уже есть Click до `reconnect()`. Затем получена в точности ошибка из журнала. Проверена исходная установка и отдельная перелинковка старого `port.cc`.
- Для отдельной диагностики CLI во временной копии `port_manager.cc` сразу после `newport->set_buffer_size` при создании `auditioner/audio_out 2` повторно доставлен сигнал существующей связи Click с `system:playback_1`. Проверены наличие связи и отсутствие нового порта в реестре. При отключённом MIDNAM с исходным `port.cc` утилита вернула 0, вывела исходную ошибку и записала `<Connection other="Click/audio_out 1"/>` в `session_port.rc` второго выхода auditioner. С тем же диагностическим объектом и исправленным `port.cc` утилита вернула 0 без ошибки и лишней связи. Повтор события не входит в поставку.
- На исправленной версии проверены подключение и отключение внешнего приёмника, внешнего источника и пары внутренних портов. Проверено отсутствие ложных уведомлений у ожидающего публикации порта. [Скрипт](../../../tools/lab/test_routing_ref_ports.py) проверяет путь загрузки libardour, код возврата, оба потока вывода, частоту в `Base.ardour` и сохранённые назначения в нём и `session_port.rc`. Master и auditioner подключены поканально к `system:playback_1/2`, Click к обоим. Любое `[ERROR]` или `[FATAL]` отклоняет запуск даже при коде 0. Предупреждение о выборе Reasonable Synth видно в выводе.

## Повторить приёмку

Команды для Linux x86-64 с уже собранным деревом DAW Lab и соответствующей установкой Studio. Нужны штатные g++, binutils, Python 3, pkg-config, заголовки glibmm, giomm и libxml2, готовые объекты Waf и локальный кэш Cargo. Для автономной сверки выделяется отдельный каталог. Скрипт читает настройки Waf, собирает только тест и один объект `port.cc`, затем линкует частную библиотеку с готовыми объектами и отдельным архивом daw-cues. Тестовые HOME, XDG и пути плагинов создаются заново в каждом запуске. Реальные MIDI- и аудиоустройства не открываются.

```sh
set -eu
cd /path/to/radour
LAB=/path/to/lab
NATIVE="$LAB/outputs/ArdourFork"
scratch="$(mktemp -d /tmp/dawlab-routing4.XXXXXXXX)"
export HOME="$scratch/home" TMPDIR="$scratch"
export XDG_CONFIG_HOME="$scratch/config" XDG_CACHE_HOME="$scratch/cache"
mkdir -p "$HOME" "$XDG_CONFIG_HOME" "$XDG_CACHE_HOME"
export RUSTUP_HOME="$LAB/work/rustup" RUSTUP_TOOLCHAIN=stable
export CARGO_HOME="$LAB/work/cargo" CARGO_NET_OFFLINE=true
export CARGO_BUILD_JOBS=1 CARGO_INCREMENTAL=0 CARGO_TARGET_DIR="$scratch/target"
export ROUTING_TARGET_DIR="$CARGO_TARGET_DIR"
cargo build --manifest-path rust-daw/Cargo.toml --offline --locked -j1 -p daw-cues
python3 -B tools/lab/test_routing_ref_ports.py "$NATIVE" \
    --relink-with "$CARGO_TARGET_DIR/debug/libdaw_cues.a" \
    --library-dir "$scratch/verified" --repeats 5
python3 -B "$NATIVE/tools/lab/test_midnam_shutdown.py" \
    --library-dir "$scratch/verified" --repeats 5
git diff --check ef88ffd HEAD
git status --short --branch
```

При наличии установленного исправления можно обойтись без частной перелинковки. Следующие команды используют переменные выше. Вторая команда повторяет [проверку многоканального PCM](routing-2.md) для установленной библиотеки.

```sh
python3 -B tools/lab/test_routing_ref_ports.py "$NATIVE" --repeats 3
python3 -B tools/lab/test_routing_ref.py "$NATIVE"
```

Для отрицательного контроля достаточно запустить первый скрипт на исходной установке. Если установка уже обновлена, можно подставить старый исходный файл во временный каталог. Следующая команда **должна завершиться с ошибкой** `auditioner falsely stored Click before reconnect` и сообщением `cannot inter-connect output ports`. Ошибка сборки или смена объектов во время линковки не подтверждает воспроизведение.

```sh
prior="$scratch/prior"
mkdir -p "$prior/tools/lab" "$prior/libs/ardour"
cp tools/lab/test_routing_ref_ports.cc tools/lab/test_routing_ref_ports.py "$prior/tools/lab/"
git show ef88ffd:libs/ardour/port.cc > "$prior/libs/ardour/port.cc"
python3 -B "$prior/tools/lab/test_routing_ref_ports.py" "$NATIVE" \
    --relink-with "$CARGO_TARGET_DIR/debug/libdaw_cues.a" \
    --library-dir "$scratch/old" --repeats 1
```

## Результаты и ревью

| Проверка | Результат |
|---|---|
| Исходная установка и отдельная библиотека со старым `port.cc` | Тест обнаружил лишнюю связь до восстановления и исходную ошибку после него |
| Частная библиотека с исправлением | Оба варианта MIDNAM, по 5 запусков CLI и проверка сохранённых подключений, все прошли |
| Штатный `test_midnam_shutdown.py` с частной библиотекой | Оба режима, завершение и повторная инициализация, ещё 10 запусков CLI прошли |
| Обновлённая установка интегратора | Оба режима, 6 запусков CLI с проверкой XML прошли. Многоканальный ACE и PDC дали 301 716 побитовых совпадений |
| Сравнение объектов | У частной сборки и объекта Waf интегратора один SHA-256 `4f9821ec3e2fb68aa8fed5f21e995f64f7c20be055307f7240d4e07b31275e01` для `port.cc.1.o` |

SHA-256 `libardour.so.3` в прогонах до исправления — `d38f2586096f1b335ce94b576ace8834a131f40e992397f102a3beb48a1b00af` (установка) и `4933dede6d3713ca08d3a7ddb5601f2b76c0624f12fbaccbf3863dcb45708804` (отдельная сборка). В итоговой серии после исправления — `bef84f940d2feeb2a103a398344157377eef93935f914855b9efe8acc0855d2f` (частная сборка) и `eddc2ed91c0914c20fb237f25ad1133f586bc1f8f9b285a30c459ca446973307` (установка). Между этапами менялись другие объекты общей сборки. Во время двух дополнительных попыток отрицательного контроля скрипт обнаружил замену объектов Waf и прервал проверку. После стабилизации объектов команда отрицательного контроля выше снова воспроизвела ошибку. При сообщении о замене объектов следует повторить запуск в новом каталоге на стабильной сборке. Частную библиотеку из прерванного запуска использовать нельзя.

При отдельном разборе diff проверены обе ориентации внешнего подключения, внутренние соединения, время жизни объектов, очистка портов и контроль XML. Независимую проверку обеспечили исходная libardour и штатная утилита. Другой разработчик этот diff не ревьюировал.

Исправлена конкретная причина записи чужой связи. Возврат статуса бэкенда и уже сохранённые лишние связи в старых профилях не менялись. Вне проверки остались стороннее переименование портов, реальный JACK/PipeWire, аппаратное переподключение, экспорт и GUI. Полную сборку Waf и измерения realtime этот этап не включал.
