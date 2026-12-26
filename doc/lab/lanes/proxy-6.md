# D2. Добавление обёрток в нативный поиск Ardour

Коммит `565eeac` добавляет `gtk2_ardour/lab_scan_paths.h`, `gtk2_ardour/lab_scan_paths.cc` и `tools/lab/test_scan_paths.cc`. Существующий `lab_scan_windows.cc` и общие файлы сборки не менялись.

## Точка подключения для интегратора

Включить `lab_scan_paths.cc` в те же Linux-цели, что и `lab_scan_windows.cc`. Нужны C++17, GLib, YTKmm, заголовок `nlohmann/json.hpp`, PBD и libardour с `ardour/rc_configuration.h`. Новых динамических зависимостей у окна нет.

В `lab_scan_windows.cc` добавить `#include "lab_scan_paths.h"`. Для отдельного действия после успешного sync добавить в `Report` поле `bool can_register = false;` и в конце `interpret` после всех проверок, перед `return result;`, присвоить `result.can_register = ok && sync && active > 0;`. Так кнопка остаётся выключенной при ошибке, даже когда помощник вернул пути старой ревизии. Если требуется регистрация уже созданной ревизии после повторного открытия, можно также разрешить успешный просмотр с `active > 0 && active == count`.

Внутри `show_scan_windows` объявить ещё одну кнопку рядом с `preview` и `sync`. Добавить её в `actions` до упаковки этой строки в `box`. Подключить обработчик вместе с остальными кнопками до `dialog.run()`.

```cpp
Button add_paths ("Добавить в поиск Ardour…");
actions.pack_start (add_paths, PACK_SHRINK);
add_paths.signal_clicked ().connect ([&] {
    const auto& p = controller->plan;
    const auto& r = controller->report;
    if (controller->pending || !r.can_register) return;
    show_scan_paths (dialog, {p.root, p.prefix, p.wine, r.vst2, r.vst3});
});
```

Внутри существующего `controller->render` обновлять доступность кнопки вместе с `sync`.

```cpp
add_paths.set_sensitive (!controller->pending && result.can_register);
```

Функция `DAWLab::show_scan_paths(Gtk::Window&, DAWLab::ScanPaths)` получает копию полных эффективных путей. Пропущенный формат передаётся пустой строкой. Вызывать в GTK-потоке по явному нажатию пользователя. Сама синхронизация не регистрирует пути.

## Что увидит пользователь

Перед применением окно перечисляет добавляемые, заменяемые и повторные записи для каждого формата, выбранный Wine / Proton и префикс. Изменения общие для всех сессий, даже при открытии из настроек отдельного плагина. Фокус и действие по умолчанию — «Отмена». Уже зарегистрированный набор не записывается повторно.

Добавление каталогов не меняет окружение работающего редактора. Для поиска и загрузки нужны соответствующие Wine / Proton, префикс и окружение моста из профиля. Запустить DAW Lab с подходящим окружением и повторить поиск в менеджере плагинов нужно отдельно. Сканирование может выполнить код плагинов. Окно не запускает сканирование и не включает отключённые форматы.

## Проверки и правила замены

- Ключ хранилища совпадает с `scan_windows.py`. Это SHA-256 путей установки, префикса и выбранного Wine с нулевыми разделителями. База определяется по XDG_DATA_HOME или HOME. Проверяются владелец и закрытый режим каталога ключа, `current.json`, точное имя ревизии, контрольная сумма и поля `profile.json`, принадлежность каталогов обёрток. Ссылки на месте манифеста или каталогов, посторонние пути, неподходящие разделители и переменные в пути данных отклоняются. Ardour раскрывает переменные даже внутри абсолютного пути.
- Нативные Linux VST2 используют `plugin_path_lxvst`. Дополнительные VST3 используют `plugin_path_vst3`. Встроенные каталоги VST3 и Windows VST2 `plugin_path_vst` остаются прежними. Если нужное поле ещё содержит служебное `@default@`, операция отменяется до штатной инициализации путей менеджером плагинов.
- Новая запись занимает место первой распознанной ревизии того же ключа и формата либо добавляется в конец. Остальные повторы этих управляемых путей убираются. Если формат исчез из новой ревизии, при подтверждении убираются старые записи этого формата для того же ключа. Файлы прежних ревизий остаются на диске. Сопоставление прежних записей выполняется по точной структуре пути с `rev-` и 32 строчными шестнадцатеричными цифрами. Это работает и для уже удалённых каталогов.
- Существующие пользовательские пути, их порядок и дубли вне данного профиля сохраняются. Учитываются обычные варианты завершающей косой черты, `~`, HOME и XDG_DATA_HOME в начале записи. Чужие ключи, неподходящие суффиксы и пути с переходами `..` не мигрируют.
- После подтверждения снова проверяются ревизия и исходные настройки. Запись идёт только через сеттеры `ARDOUR::Config`, как в редакторе настроек. Сохранение на диск остаётся за обычным механизмом Ardour. Принудительного `save_state()` нет. У двух сеттеров нет общей транзакции. При отказе или конфликте модуль пытается вернуть только значения, которые по-прежнему совпадают с его записью. Уже доставленные уведомления слушателям отменить нельзя.

## Воспроизведение без настоящих профилей

Из корня worktree в Bash. Автономный тест включает реализацию с `DAWLAB_TEST_SCAN_PATHS`. Он использует подмену модели настроек и собственные временные каталоги, без подключения GTK и libardour.

```bash
set -eu
ulimit -c 0
d=$(mktemp -d)
export TMPDIR="$d" HOME="$d" XDG_CONFIG_HOME="$d/config" XDG_DATA_HOME="$d/data" XDG_CACHE_HOME="$d/cache"
unset DISPLAY WAYLAND_DISPLAY WINEPREFIX WINELOADER WINESERVER
c++ -std=c++17 -Wall -Wextra -Werror -Igtk2_ardour tools/lab/test_scan_paths.cc \
    $(pkg-config --cflags --libs glib-2.0) -o "$d/paths-test"
G_DEBUG=fatal-warnings "$d/paths-test"
```

Ожидается `PASS  registration, migration, duplicates, cancellation, conflicts and profile checks`. Следующие команды в той же оболочке проверяют рабочий файл по заголовкам готовой Waf и связывают проверочную библиотеку без её загрузки. На другой машине заменить `build`.

```bash
build=/path/to/lab/outputs/ArdourFork/build
python3 -B - "$build" "$d" <<'PY'
import ast, subprocess, sys
from pathlib import Path
build, out = map(Path, sys.argv[1:])
cache = {}
for line in (build / 'c4che/_cache.py').read_text().splitlines():
    key, _, value = line.partition(' = ')
    if key in ('CXX', 'CXXFLAGS', 'DEFINES') or key.startswith('INCLUDES_'):
        cache[key] = ast.literal_eval(value)
inc = [Path('gtk2_ardour'), build/'gtk2_ardour', build, Path('libs'), build/'libs']
for base in (Path('libs'), build/'libs'):
    for sub in ('', 'ctrl-interface', 'tk'):
        inc.extend(p for p in (base/sub).iterdir() if p.is_dir())
for key, value in cache.items():
    if key.startswith('INCLUDES_'):
        inc.extend(value)
cmd = cache['CXX'] + cache['CXXFLAGS'] + ['-D'+s for s in cache['DEFINES']] + ['-I'+str(p) for p in inc]
subprocess.run(cmd + ['-Wno-deprecated-declarations', '-O1', '-fPIC', '-c', '-o',
                      out/'paths.o', 'gtk2_ardour/lab_scan_paths.cc'], check=True)
PY
c++ -shared -Wl,-z,defs "$d/paths.o" \
    "$build"/libs/{ardour/libardour,pbd/libpbd,tk/ytkmm/libytkmm,tk/ytk/libytk}.so \
    $(pkg-config --libs pangomm-1.4 giomm-2.4) -o "$d/check.so"
```

## Результаты и пределы проверки

17 декабря 2026 года прошли автономный тест GCC, повтор с Clang и `-O0 -fsanitize=address,undefined -fno-sanitize-recover=all -fno-omit-frame-pointer`, отдельная компиляция рабочего файла и линковка с `-Wl,-z,defs`. Использовался `ASAN_OPTIONS=detect_leaks=0`. Утечки не проверялись. На дополнительном временном стенде настоящий Python-модуль `scan_windows.py` с подменой запуска помощника активировал синтетическую ревизию VST2 и VST3. Её JSON, ключ и контрольная сумма приняты C++-проверкой. Типы вызова проверены компиляцией отдельного примера с исходными `Controller` и `Report` окна.

При ревью проверены сохранность сторонних записей, отмена, повторное применение, исчезновение одного формата, устаревшие и подменённые данные, смена настроек во время подтверждения, отказ второго сеттера и откат при исключении слушателя. Проверка структуры профиля не заменяет проверку кода обёрток и не устраняет риск конкурентной замены файлов. Предполагается доверенный личный каталог данных.

Подключение кнопки, настоящий GUI, сохранение после перезапуска, поиск и загрузка плагинов остаются для общей приёмки. На изолированном стенде проверить, что до sync кнопка недоступна, а после него «Отмена» и Esc оставляют оба поля прежними. После подтверждения сверить нативные настройки, затем создать вторую ревизию и проверить замену без потери сторонних каталогов. Реальный профиль, Wine, Proton, EXE, пользовательские плагины и устройства в этой проверке не использовались.
