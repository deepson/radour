# Переносимые каталоги gettext в консольных клиентах Linux

17 декабря 2026 года. Код и тест `678b8366e8364405a85ee870dfe310cacfb94a61` поверх `547b818` в `lab/layout`. За основу взята диагностика `takes-5.md` из дерева интегратора.

## Что изменилось

До вызова `ARDOUR::init` программы `hardour`, `luasession` и три утилиты на базе `session_utils/common.cc` выбирают каталог сообщений через `DAWLab::init_cli_locale`. На Linux с NLS принимается существующий абсолютный каталог из `DAWLAB_LOCALEDIR`. Пустая или отсутствующая переменная, относительный путь, файл вместо каталога и отсутствующий каталог оставляют прежний `LOCALEDIR`. При отключённой NLS и вне Linux сохраняется прежнее поведение. Скопированная строка живёт до конца вызова `ARDOUR::init`, где libardour привязывает домен `ardour9`.

В отдельной пробе с `LC_ALL=C.UTF-8` вызов `Gio::init()` оставил `LC_MESSAGES` в состоянии `C`. Поэтому при действующем переносимом пути активируется язык сообщений из окружения процесса. При `LC_ALL=C` остаётся исходный текст. `LC_NUMERIC` и `LC_CTYPE` не меняются. Системные параметры и окружение родительского процесса не изменяются. В сценариях, разбирающих диагностику буквально, учитывайте возможность перевода сообщений libardour. Строки самой утилиты без gettext не переводятся.

Выбор каталога не проверяет наличие каждого MO. Если в корректном каталоге нет перевода домена или нужная системная локаль недоступна, перевод не гарантирован. Переключения на второй каталог для отдельных строк нет. Прямой вызов ELF без переменной по-прежнему использует штатный путь сборки.

## Проверка путей комплекта

Образец `DAW-Lab-Linux` совпадает с `takes-5.md` по SHA-256 файла `SHA256SUMS` — `6babe839a591ca7f3f11975414099d15cb9e5b05178738b79d85c43385ea995b`. Это отметка образца, полная перепроверка всех файлов не выполнялась. С помощью `path_report.py` повторно проверены восемь конкретных ELF без их загрузки и выполнения. Все девять совпадений ниже находятся в `.rodata`.

| Файлы | Вхождения | Как выбирается путь |
|---|---:|---|
| `ardour-9.8.10` | 1 | В основной копии интеграция `36ca134` уже учитывает `DAWLAB_LOCALEDIR` и выбор переводов пользователя в `bundle_env_linux.cc`. Начальное значение в `main.cc` берётся из `LOCALEDIR`. Старый режим `ARDOUR_BUNDLED` использует собственную структуру каталогов. |
| `hardour-9.8.10`, `luasession`, `utils/dawlab9-{export,new_session,new_empty_session}` | 5 | Все пять используют скомпилированный `LOCALEDIR`. После пересборки с этим коммитом он станет запасным путём. Для прямого запуска hardour переменную нужно передать отдельно. |
| `libytk.so.2.24.23` | 2 | В `gtkmain.c` переменная `GTK_LOCALEDIR` имеет приоритет над одноимённой константой. Её задаёт уже интегрированный GUI. В `gtkmodules.c` и `gtkrc.c` остаются обращения к `GTK_LIBDIR`. `GTK_PATH` дополняет поиск, `GTK_EXE_PREFIX` задаёт другую базу стандартных путей GTK. |
| `libsuil.so.0.10.8` | 1 | `suil_internal.h` читает `SUIL_MODULE_DIR` через getenv, при отсутствии использует константу. Даже пустое значение считается заданным. Комплектный запуск задаёт абсолютный `lib/ardour9`, где присутствует `libsuil_x11_in_gtk2.so`. |

Проверены текст запуска `start.sh`, обёртки Lua и утилит, наличие `ru/LC_MESSAGES/{ardour9,gtk2_ardour9,gtkmm2ext3,ytk9}.mo`. Эти файлы не менялись. В GUI, YTK, Suil, Waf и скриптах изменений нет. Для самой ветки до интеграции обработка GUI из `36ca134` не предполагается.

## Воспроизведение

Из корня ветки на Linux с GNU gettext, GLib, C++17 и доступной `ru_RU.UTF-8`. Тест сам создаёт два синтетических MO, перемещает дерево в каталог с пробелом и кириллицей, сверяет реальный перевод «Voice» в «Голос», режим C, запасной каталог и сохранение числовой локали.

```sh
T=$(mktemp -d)
export TMPDIR="$T"
set -e
for nls in 1 0; do
  g++ -std=c++17 -Wall -Wextra -Werror -DENABLE_NLS=$nls -Ilibs/ardour tools/lab/test_portable_locale.cc $(pkg-config --cflags --libs glib-2.0) -o "$T/check-$nls"
  env -i HOME="$T" TMPDIR="$T" XDG_CONFIG_HOME="$T" "$T/check-$nls"
  echo "ENABLE_NLS=$nls passed"
done
g++ -std=c++17 -Wall -Wextra -Werror -U__linux__ -DENABLE_NLS=1 -Ilibs/ardour tools/lab/test_portable_locale.cc $(pkg-config --cflags --libs glib-2.0) -o "$T/check-other"
env -i HOME="$T" TMPDIR="$T" XDG_CONFIG_HOME="$T" "$T/check-other"
git diff --check 547b818..678b836
```

Прошли сборка теста с `-Werror` и выполнение при `ENABLE_NLS=1` и `0`. Прогон с `-U__linux__` проверяет только запасную ветвь на Linux. При саморевью сверены все пять точек использования общего кода в поставке, место вызова до инициализации движка и срок жизни строки. Проверка синтаксиса трёх изменённых единиц трансляции прошла с заголовками и настройками уже подготовленного дерева интегратора. Запускать последовательно после задания `T` и `TMPDIR` выше.

```sh
I=/path/to/lab/outputs/ArdourFork
B="$I/build"
D="$I/../DAW-Lab-Linux"
python3 -B - "$B" <<'PY'
import ast, subprocess, sys
from pathlib import Path
build = Path(sys.argv[1])
cache = {}
for line in (build / 'c4che/_cache.py').read_text().splitlines():
    key, _, value = line.partition(' = ')
    if key in ('CXX', 'CXXFLAGS', 'DEFINES') or key.startswith('INCLUDES_'):
        cache[key] = ast.literal_eval(value)
dirs = [Path('libs'), build / 'libs']
for root in (Path('libs'), build / 'libs'):
    for sub in ('', 'ctrl-interface', 'tk'):
        dirs.extend(p for p in (root / sub).iterdir() if p.is_dir())
for key, paths in cache.items():
    if key.startswith('INCLUDES_'):
        dirs.extend(p for p in paths if p)
args = cache['CXX'] + ['-I' + str(d) for d in dict.fromkeys(dirs)] + cache['CXXFLAGS']
args += ['-D' + d for d in cache['DEFINES']]
args += ['-O0', '-fsyntax-only', '-Wno-deprecated-declarations', '-pthread',
         '-DVERSIONSTRING="9.8"', '-DLOCALEDIR="/opt/dawlab/share/ardour9/locale"']
for source in ('headless/load_session.cc', 'luasession/luasession.cc', 'session_utils/common.cc'):
    print(source, flush=True)
    spec = [] if source.startswith('headless') else ['-DPACKAGE="ARDOURUTILS"']
    if subprocess.call(args + spec + [source]):
        sys.exit(1)
PY
python3 -B - "$I" "$D" <<'PY'
from pathlib import Path
import runpy, mmap, sys
root = Path(sys.argv[2]) / 'lib/ardour9'
inspect = runpy.run_path(sys.argv[1] + '/tools/lab/distribution/path_report.py')['inspect']
for name in ('ardour-9.8.10', 'hardour-9.8.10', 'luasession', 'utils/dawlab9-export',
             'utils/dawlab9-new_session', 'utils/dawlab9-new_empty_session',
             'libytk.so.2.24.23', 'libsuil.so.0.10.8'):
    with (root/name).open('rb') as f, mmap.mmap(f.fileno(), 0, access=mmap.ACCESS_READ) as data:
        groups, notes = inspect(data, [])
        print(name, [(g['section'], g['cause'], g['count']) for g in groups if g['cause'] in ('locale_dir','module_dir')], notes)
PY
```

## Отдельное предложение для Waf, не применено

Даже с новым выбором каталога компилятор хранит запасной строковый литерал. В отдельной пробе `g++ -O2 -ffile-prefix-map=/home/synthetic=/build` оставил в объектном файле явно заданный `/home/synthetic/stage/share/ardour9/locale`. При такой же компиляции со стабильным `/opt/dawlab/share/ardour9/locale` домашнего пути в объекте не было.

Предпочтительно отделить стабильный логический префикс от промежуточного каталога через DESTDIR с учётом последующего копирования из `tools/lab/build.sh`. Если необходимо оставить прежние физические пути установки, ниже альтернативный патч для отдельной Linux-сборки с `DAWLAB_PORTABLE_FALLBACKS=1`. Он меняет только запасные константы локали и модулей. Без этой переменной остаются прежние выражения. Использовать фиксированный каталог модулей допустимо при доверенной, защищённой от записи посторонними установке в `/opt/dawlab`. При запуске из перемещённого комплекта по-прежнему нужны переменные обёртки. Переменную сборки задавать одинаково для всех шагов, включая install.

Извлечь предложение и проверить применимость без изменения файлов можно так

```sh
sed -n '/^```diff$/,/^```$/p' doc/lab/lanes/layout-6.md | sed '1d;$d' > "$T/locale.diff"
git apply --check "$T/locale.diff"
```

```diff
--- a/wscript
+++ b/wscript
@@ -1639,2 +1639,9 @@
     bld.env['lwrcase_dirname'] = lwrcase_dirname
+    # Constants only. Keep the staging and installation paths unchanged.
+    bld.env['DAWLAB_LOCALE_FALLBACK'] = ''
+    bld.env['DAWLAB_MODULE_FALLBACK'] = ''
+    if (sys.platform.startswith('linux') and bld.env['build_target'] not in ('msvc', 'mingw')
+            and os.environ.get('DAWLAB_PORTABLE_FALLBACKS') == '1'):
+        bld.env['DAWLAB_LOCALE_FALLBACK'] = os.path.join('/opt/dawlab/share', lwrcase_dirname, 'locale')
+        bld.env['DAWLAB_MODULE_FALLBACK'] = os.path.join('/opt/dawlab/lib', lwrcase_dirname)

--- a/gtk2_ardour/wscript
+++ b/gtk2_ardour/wscript
@@ -584,3 +584,3 @@
                 'CONFIG_DIR="' + autowaf.normpath(bld.env['SYSCONFDIR']) + '"',
-                'LOCALEDIR="' + autowaf.normpath(bld.env['LOCALEDIR']) + '"',
+                'LOCALEDIR="' + autowaf.normpath(bld.env['DAWLAB_LOCALE_FALLBACK'] or bld.env['LOCALEDIR']) + '"',
                 ]
@@ -694,3 +694,3 @@
         'CONFIG_DIR="' + autowaf.normpath(bld.env['SYSCONFDIR']) + '"',
-        'LOCALEDIR="' + autowaf.normpath(bld.env['LOCALEDIR']) + '"',
+        'LOCALEDIR="' + autowaf.normpath(bld.env['DAWLAB_LOCALE_FALLBACK'] or bld.env['LOCALEDIR']) + '"',
         ]
--- a/headless/wscript
+++ b/headless/wscript
@@ -37,3 +37,3 @@
         'CONFIG_DIR="' + autowaf.normpath(bld.env['SYSCONFDIR']) + '"',
-        'LOCALEDIR="' + os.path.join(autowaf.normpath(bld.env['DATADIR']), 'locale') + '"',
+        'LOCALEDIR="' + (bld.env['DAWLAB_LOCALE_FALLBACK'] or os.path.join(autowaf.normpath(bld.env['DATADIR']), 'locale')) + '"',
         ]
--- a/luasession/wscript
+++ b/luasession/wscript
@@ -59,3 +59,3 @@
         'CONFIG_DIR="' + autowaf.normpath(bld.env['SYSCONFDIR']) + '"',
-        'LOCALEDIR="'  + os.path.join(autowaf.normpath(bld.env['DATADIR']), 'locale') + '"',
+        'LOCALEDIR="'  + (bld.env['DAWLAB_LOCALE_FALLBACK'] or os.path.join(autowaf.normpath(bld.env['DATADIR']), 'locale')) + '"',
         'PACKAGE="'    + "ARDOURUTILS" + '"',
--- a/session_utils/wscript
+++ b/session_utils/wscript
@@ -41,3 +41,3 @@
         'CONFIG_DIR="' + autowaf.normpath(bld.env['SYSCONFDIR']) + '"',
-        'LOCALEDIR="'  + os.path.join(autowaf.normpath(bld.env['DATADIR']), 'locale') + '"',
+        'LOCALEDIR="'  + (bld.env['DAWLAB_LOCALE_FALLBACK'] or os.path.join(autowaf.normpath(bld.env['DATADIR']), 'locale')) + '"',
         'PACKAGE="'    + "ARDOURUTILS" + '"',
--- a/libs/tk/ytk/wscript
+++ b/libs/tk/ytk/wscript
@@ -288,4 +288,4 @@
                             'GTK_DATA_DIR="' + bld.env['DATADIR'] + '"',
-                            'GTK_LIBDIR="' + bld.env['LIBDIR'] + '"',
-                            'GTK_LOCALEDIR="' + bld.env['LOCALEDIR'] + '"',
+                            'GTK_LIBDIR="' + (bld.env['DAWLAB_MODULE_FALLBACK'] or bld.env['LIBDIR']) + '"',
+                            'GTK_LOCALEDIR="' + (bld.env['DAWLAB_LOCALE_FALLBACK'] or bld.env['LOCALEDIR']) + '"',
                           ]
--- a/libs/tk/suil/wscript
+++ b/libs/tk/suil/wscript
@@ -21,3 +21,3 @@
     cflags     = [ bld.env['compiler_flags_dict']['pic'], bld.env['compiler_flags_dict']['c99'] ]
-    defines    = [ 'SUIL_DIR_SEP="/"', 'SUIL_MODULE_DIR="' + module_dir +'"', 'SUIL_SHARED', 'SUIL_INTERNAL']
+    defines    = [ 'SUIL_DIR_SEP="/"', 'SUIL_MODULE_DIR="' + (bld.env['DAWLAB_MODULE_FALLBACK'] or module_dir) +'"', 'SUIL_SHARED', 'SUIL_INTERNAL']

```

Проверены синтаксис предложенных изменений через Python AST и `git apply --check` в обоих деревьях. Waf не запускался. Комплект не пересобирался. Патч не решает утечки путей в Rust, `config_text.cc`, иных константах и ресурсах Calf из `takes-5.md`. В частности, абсолютные `CONFIG_DIR` и `DATA_DIR` по-прежнему передаются компилятору. Изменение кода может сделать видимыми ранее неиспользованные строки. После новой сборки нужны повторные `path_report.py` и `audit.py --mode redistributable`, перенос в другой каталог и отдельная проверка переводов, поиска модулей YTK и адаптера Suil. Реальные программы, графика, устройства и пользовательские сессии здесь не запускались.
