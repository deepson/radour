# Одна Studio с активной ревизией Windows VST

База `fb5daed`. Включить в поставку оба изменения.

- `2343fee0baadc1aa7745ad0f56ac162d816e25bc` добавляет каталоги выбранной ревизии в [поиск плагинов](../../../libs/ardour/plugin_manager.cc) на время процесса.
- `3e9ae6099c0aed12f1c51c8e6df3fe82ef30a70c` содержит [лаунчер](../../../tools/lab/distribution/launch_windows.py) и [автономные тесты](../../../tools/lab/distribution/test_launch_windows.py).

Это явный запуск основного редактора с одним окружением Wine. Для двух разных префиксов одновременно понадобится [отдельный хост на профиль](midi-5.md). В одной DAW переменные наследуют все экземпляры yabridge, в том числе обёртки из других каталогов. Не открывайте с такой настройкой сессию, которой нужны несовместимые префиксы.

## Подключение к пакету

Скопируйте `launch_windows.py` как исполняемый обычный файл `lib/ardour9/dawlab-launch-windows` рядом с `dawlab-windows-vst` и `dawlab-scan-windows`. Режим 0755, Python 3.11+, Linux x86-64. Сохраните штатный `start.sh` и плоскую раскладку `runtime/yabridge`. Интегратору нужно включить файл в сборку и её проверки, пересобрать libardour с первым коммитом. Сборочные списки и стартеры здесь не менялись.

Лаунчер определяет корень по собственному физическому пути. Необязательный `--root` только сверяет установку. Это исключает запуск подставного помощника из профиля или произвольного каталога через аргументы CLI. Доверие к самой поставке и выбранной сборке Wine обязательно. Нельзя передать исполняемый файл, произвольную команду или аргументы DAW.

## Порядок запуска на стенде

Нужны готовый префикс и ревизия, уже активированная через `dawlab-scan-windows --sync`. Лаунчер сам не запускает sync. Используйте тот же XDG_DATA_HOME и те же пути, что при сканировании. Достаточно пропустить оба параметра при стандартном выборе Wine и префикса.

```sh
studio=/opt/DAW-Lab-Linux
tool="$studio/lib/ardour9/dawlab-launch-windows"
set -- --prefix /srv/lab/voice/pfx --wine "$studio/runtime/wine/bin/wine"
"$tool" "$@" --dry-run
```

Без `--dry-run` результат тот же. Проверьте `ok`, `profile`, `prefix`, `wine`, `plugins`, `scan` и `environment`. В отчёт входят выставляемые лаунчером переменные. Он не выводит полное окружение пользователя. Для [Proton](midi-4.md) укажите тот же скрипт `proton` и уже подготовленный `pfx`. В WINELOADER должен быть ELF Wine.

**Следующая команда действительно запускает GUI на целевом стенде.** В отдельной оболочке с переменными из примера укажите вручную все 64 символа поля `sha256` проверенной ревизии.

```sh
"$tool" "$@" --launch --confirm-sha256 'ВСТАВЬТЕ_ПРОВЕРЕННЫЙ_SHA256'
```

После повторной проверки `execve` передаёт управление только `<Studio>/start.sh`, без аргументов. Дальше действует код выхода DAW. До передачи управления код 0 означает успешный просмотр, 1 — ошибку проверки, 2 — неверную форму команды. После изменения ревизии старое подтверждение перестаёт действовать. Для обычного запуска закройте редактор и запустите стандартный `start.sh` из исходной оболочки. Окружение родителя сохраняется. Лаунчер не откатывает изменения, сделанные самой DAW, плагинами или Wine.

## Как проверяется и применяется ревизия

1. Как у сканера, ключ каталога — SHA-256 путей Studio, префикса и запрошенного Wine с двумя разделителями NUL. Значение WINEPREFIX родителя не участвует. Для стандартного выбора используются `$XDG_DATA_HOME/dawlab9/windows/default/pfx` и `<Studio>/runtime/wine/bin/wine`. При отсутствии XDG_DATA_HOME берётся `$HOME/.local/share`.
2. В `dawlab9/windows/scan/<ключ>` берётся общая блокировка каталога, совместимая с исключительной блокировкой сканера. Проверяются `current.json`, имя `rev-<32 hex>`, владелец, режим, отсутствие перенаправления путей, точный SHA-256 байтов `profile.json`, количество целей и пути обёрток. Повторные ключи JSON запрещены.
3. Только установленный `dawlab-windows-vst status --root … --prefix … --profile …` с соответствующим Wine проверяет комплект, префикс, DLL и обёртки без запуска Wine. Сверяются код выхода, обязательные разделы JSON, окружение и соответствие каждой обёртки одной цели правильного формата. Перед передачей управления повторно читаются оба файла. Блокировка завершается при exec. Хеш ревизии не удостоверяет происхождение DLL и не замораживает их содержимое.
4. Как в `tools/lab/wine_probe/session_probe.py`, поиск моста идёт через `XDG_DATA_HOME=<ревизия>/data`, `DAWLAB_YABRIDGE_LIBDIR=<Studio>/runtime/yabridge` и PATH с yabridge и Wine перед системными каталогами. WINEPREFIX, WINELOADER, WINESERVER и допустимые WINEDLLPATH либо WINEDLLOVERRIDES восстанавливаются по status. Унаследованные Wine, Proton, Steam compatibility, yabridge и LD_* отбрасываются. Штатный start.sh сам задаёт LD_LIBRARY_PATH из `lib/ardour9`. Это исключает дублирование и подмешивание библиотек другой DAW. Сборки, требующие внешнего LD_LIBRARY_PATH, могут не работать.
5. HOME, XDG_CONFIG_HOME, XDG_CACHE_HOME, XDG_RUNTIME_DIR, настройки дисплея, звука и ARDOUR_NO_AUTOCONNECT сохраняются. Лаунчер не читает и не перезаписывает личный конфиг. Поскольку XDG_DATA_HOME указывает на данные ревизии, зависящие от него библиотека клипов и диалоги установки или сканирования могут видеть другой каталог. Новые ревизии создавайте из обычного окружения. Кэш DAW остаётся общим.
6. Пути VST2 и VST3 добавляются первыми в соответствующие LXVST_PATH и VST3_PATH. Сохраняются остальные пути за исключением предыдущих управляемых ревизий и дублей. Если LXVST_PATH отсутствовал, учитывается LXVST_PLUGINS. В исходной 9.8 эти переменные задают только начальное значение при `@default@`. Ранее сохранённый путь может скрыть добавление, а чистая конфигурация может сохранить временный каталог. Поэтому обновлённый PluginManager исключает ровно временный первый компонент из исходного значения настроек и добавляет DAWLAB_WINDOWS_VST2 и DAWLAB_WINDOWS_VST3 непосредственно при поиске. Личные и системные пути остаются доступны. Возможны конфликты идентификаторов с уже установленными плагинами.

## Приёмка без Wine и GUI

Из корня исходников в отдельной оболочке выполните команды ниже. Тесты строят синтетическую установку и создают профиль через windows_vst с подменённым контроллером. Файлы PE и ELF содержат только искусственные заголовки. Реальные копии Python-помощников работают в тестовом каталоге. Временный start.sh возвращает окружение и аргументы, не запуская DAW.

```sh
set -eu
tmp=$(mktemp -d)
export TMPDIR="$tmp" HOME="$tmp/home" XDG_CONFIG_HOME="$tmp/config"
export XDG_DATA_HOME="$tmp/data" XDG_CACHE_HOME="$tmp/cache"
mkdir "$HOME" "$XDG_CONFIG_HOME"
unset DISPLAY WAYLAND_DISPLAY WINEPREFIX WINELOADER WINESERVER STEAM_COMPAT_DATA_PATH
python3 -B -W error tools/lab/distribution/test_launch_windows.py -v
tools/lab/distribution/launch_windows.py --help
git diff --check fb5daed 3e9ae60
```

Дополнительная сверка после объединения с веткой сканера использует только временные каталоги. В своей ветке я сверял с такой же копией сканера из основной рабочей копии интегратора.

```sh
python3 -IB - <<'PY'
from contextlib import ExitStack
from pathlib import Path
import json, shutil, subprocess, sys
dist = Path("tools/lab/distribution").resolve()
sys.path.insert(0, str(dist))
from test_launch_windows import StudioTests
for kind in ("bundled", "proton"):
    with ExitStack() as stack:
        case = StudioTests()
        stack.callback(case.doCleanups)
        case.setUp()
        if kind == "proton":
            case.prefix = case.base / "compatdata/1/pfx"
            case.wine = case.base / "Proton/proton"
            case.options = ["--prefix", case.prefix, "--wine", case.wine]
        case.revision()
        helper = case.lib / "dawlab-scan-windows"
        shutil.copyfile(dist / "scan_windows.py", helper)
        helper.chmod(0o700)
        scan = json.loads(subprocess.check_output([helper, *case.options],
                          env=case.env, cwd=case.base, timeout=10))
        plan = case.invoke()
        assert all(scan[k] == plan[k] for k in ("active_file", "sha256", "profile",
                   "scan", "plugins", "root", "wine", "prefix"))
        assert scan["dry_run"] and plan["dry_run"] and not case.started.exists()
        print(kind, plan["plugins"])
PY
```

## Результаты и пределы проверки

На Python 3.14.10 прошли 12 тестов. Подтверждены смена активной ревизии, исключение чужого WINEPREFIX из окружения и отказ при устаревшем SHA-256, повреждении цепочки обёрток, дублирующей цели, блокировке сканера, небезопасных файлах и попытке передать команду. При ревью дополнительно проверены сохранность личных настроек и защитных переменных DAW, отказ от пустых путей, сверка ревизии после status. Для комплектного Wine и Proton на макетах совпали ответы сканера и лаунчера, по два модуля на профиль. Проверены `git diff --check`, синтаксис всего plugin_manager.cc через `g++ -fsyntax-only` с заголовками и флагами из уже имеющейся сборки и отдельный синтетический тест двух функций разбора путей на C++17.

Waf, реальный редактор, сессии, X11, Wine, Proton, GUI, yabridgectl и Windows-код не запускались. Живой сценарий интегратора нужен отдельно. На чистом стенде проверьте обнаружение плагинов после повторного сканирования, затем с ранее сохранёнными путями и после обычного перезапуска. Убедитесь, что временный путь не остался в конфигурации, личные настройки сохранены, используемый wine и библиотека yabridge относятся к выбранной установке, а вставка открывается с сохранённым состоянием. Сравнение с session_probe выполнено по исходному коду.
