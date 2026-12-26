# Проверка Wine и Proton перед установкой плагина

Код и тесты `1f0a9d372ce1fa89bad1466f43e75d0b8184d103`, база ветки `ccbdfae`. Проверены интерфейсы installer.py, windows_vst.py и launch_windows.py из `7679f1ab995dc49e11bbaeb67c5229a913899bb7`. [compat_check.py](../../../tools/lab/distribution/compat_check.py) — отдельный модуль стандартной библиотеки Python 3.11+ для Linux x86-64. Изменения в GTK, стартеры, упаковку и сам installer не входят.

## Применение в диалоге

Проверку можно выполнять при выборе окружения, ещё до выбора EXE. Передайте абсолютные пути. Код завершения 0 означает допустимый вариант, включая план первичной подготовки. При ошибке код 1. В stdout один JSON с `schema=1`, `dry_run=true`, `ok`, `ready`, `code` и русским `message`. Покажите также предупреждения из `warnings` и ограничение `limits`, когда они присутствуют. При ошибке результат может содержать только уже проверенные поля.

| Условие | Что показать или разрешить |
|---|---|
| `ok=true`, `code=ready` | Файлы окружения и готового префикса прошли проверку. Нужен отдельный выбор и подтверждение установки. |
| `ok=true`, `code=prepare_default`, `ready=false` | Пока нет префикса. При согласии пользователя установщик сможет запросить его первичную подготовку. Проверка ничего не создаёт. |
| `ok=false` | Отобразить `message` рядом с полем выбора. При `wine`, `server` проверить загрузчик и wineserver, при `proton_*` комплект Proton и compatdata, при `prefix_*`, `registry`, `drive_c` или `not_writable` каталог префикса. |
| `incomplete`, `foreign_prefix`, `marker`, `wine_mismatch`, `dll_changed` | Не обновлять существующую папку автоматически. Выбрать исходное окружение, явно указать пригодный внешний префикс или использовать другой путь. |
| `vst.ok=false` | Отдельно показать `vst.message`. Установка во внешний префикс может быть доступна без рабочего моста. `bridge_layout` указывает на несовместимую с лаунчером раскладку bin/lib. |

Поле `vst.ok` проверяет компоненты моста и форму окружения. Оно не подтверждает наличие просканированных плагинов, активной ревизии или успешный запуск. Проверка SHA-256 профиля остаётся в [лаунчере](midi-6.md).

Примеры с условными путями стенда из корня исходников. Все команды работают только на чтение.

```sh
tool=tools/lab/distribution/compat_check.py
root=/opt/DAW-Lab-Linux
"$tool" --root "$root" --prepare-default
"$tool" --root "$root" --wine /opt/Wine/bin/wine64 --prefix /srv/lab/voice/pfx
"$tool" --root "$root" --wine /opt/Proton/proton --prefix /srv/lab/compatdata/314159/pfx
```

При наличии установщика добавьте `--exe /путь/Setup.exe`. Проверяются расширение, обычный файл и MZ, как у installer. Установленный под `lib/ardour9` помощник может определить корень по собственному расположению. Для варианта с импортом оставьте доступным имя модуля `compat_check.py`.

## Вызов из installer

При упаковке с `python3 -I` импортируйте модуль из доверенного соседнего файла по пути от `__file__`. Например, загрузите его один раз через `importlib.util.spec_from_file_location` и `module_from_spec`. Не используйте для импорта текущую папку, путь из профиля или каталог выбранного Wine. Пример вставки перед существующей логикой `installer.plan` после импорта модуля как `compat` приведён ниже.

```python
environ = compat.installer_environ(environ)
report = compat.require_compatible(
    root, wine, prefix, environ,
    installer=installer, prepare_default=prepare_default,
    dxvk=dxvk, vkd3d=vkd3d,
)
```

Функция `check` принимает те же параметры и возвращает словарь даже при отказе. `require_compatible` при отказе выбрасывает `CompatibilityError`, подкласс ValueError с полем `code`. Его перехватывает обработчик installer.main из проверенного коммита. Отсутствующие параметры wine и prefix передавайте как None. Для диалога без выбранного EXE опустите installer. Вызовите прежние проверки и сборку команды в installer перед реальным запуском. Показанные `environment` — диагностические поля Wine и Steam. Не используйте их как полное окружение процесса и не передавайте отчёт командной оболочке.

- По умолчанию выбираются `runtime/wine/bin/wine` и `dawlab9/windows/default/pfx` в исходном каталоге данных. `installer_environ` возвращает копию окружения и восстанавливает XDG_DATA_HOME из DAWLAB_WINDOWS_DATA_HOME, как окно установки в активной Windows-ревизии. Затем учитывается XDG_DATA_HOME либо `$HOME/.local/share`. Чужой WINEPREFIX не определяет выбор. Поиска по PATH, обхода домашнего каталога или обнаружения установок Steam нет.
- Для внешнего Wine `wine` — путь выбора, `loader` и `server` — физические пути ELF. При ссылке installer сохраняет выбранный путь в WINELOADER и ищет соседний wineserver. Хост VST использует разрешённые пути. Принимаются узнаваемые имена wine и wine64 с вариантами суффиксов или ссылка на такой файл. Нестандартные скрипты-обёртки Wine, win32 и отсутствие соседнего сервера отклоняются. Это более строгая проверка на пригодность для VST x86-64, чем минимальные условия для внешнего префикса в installer.
- Для Proton выберите **сам скрипт proton** и явно готовый `pfx`. В `installer.program` попадёт скрипт, `installer.verb` равен `run`, в окружении установки задан STEAM_COMPAT_DATA_PATH, WINELOADER отсутствует. Для VST используется прямой Wine из files, для старой раскладки из dist при отсутствии files. Выбирается wine64, при его отсутствии wine. Проверяются Unix-библиотека ntdll, сервер, версия рядом с pfx и привязка диска C. Скрипт Proton не передаётся в WINELOADER. Каталог Steam по умолчанию вычисляется как строка по правилам installer, его наличие не проверяется.
- Подготовка допустима только при `--prepare-default` без явного prefix и без Proton. Вариант нового префикса проверяет возможность записи и при запросе `--dxvk` либо `--vkd3d` заголовки штатных 64-битных DLL. Для существующего префикса учитываются только библиотеки с подтверждёнными хешами из метки. В installer для существующей метки вызывается status с обязательным yabridge, для внешнего префикса этого вызова нет. Раздельные bin/lib допустимы в windows_vst, для launch_windows требуется плоский `runtime/yabridge`.

## Приёмка и ревью

Из корня дерева в отдельной оболочке запустите команды ниже. Во втором прогоне используются только локальные исходники целевого коммита. Подготовка макетов выполняется тестами в одноразовых каталогах. На время вызова диагностики тесты запрещают запуск процессов, создание каталогов и обход дерева через scandir.

```sh
set -eu
tmp=$(mktemp -d)
export TMPDIR="$tmp" HOME="$tmp/home" XDG_CONFIG_HOME="$tmp/config"
export XDG_DATA_HOME="$tmp/data" XDG_CACHE_HOME="$tmp/cache"
mkdir "$HOME" "$XDG_CONFIG_HOME" "$tmp/ref"
unset DISPLAY WAYLAND_DISPLAY WINEPREFIX WINELOADER WINESERVER STEAM_COMPAT_DATA_PATH DAWLAB_WINDOWS_DATA_HOME
dist=tools/lab/distribution
python3 -B -W error "$dist/test_compat_check.py" -v
for file in installer.py test_installer.py windows_vst.py test_windows_vst.py launch_windows.py test_launch_windows.py
do
    git show "7679f1a:$dist/$file" > "$tmp/ref/$file"
done
cp "$dist/compat_check.py" "$dist/test_compat_check.py" "$tmp/ref/"
python3 -B -W error "$tmp/ref/test_compat_check.py" -v
python3 -B -W error "$tmp/ref/test_installer.py" -v
git diff --check ccbdfae 1f0a9d3
```

На Python 3.14.10 прошли 13 [тестов диагностики](../../../tools/lab/distribution/test_compat_check.py) в ветке и те же 13 на варианте 7679f1a, а также 5 штатных тестов installer из указанного коммита. В самой ветке файла installer.py нет. В контрольном прогоне сравнены реальные функции installer.plan, windows_vst.status и launch_windows.execute на макетах внешнего Wine со ссылкой, Proton и префикса DAW Lab. Передача status между модулями подменена в памяти, вызовы Wine и EXE блокировались. Для vkd3d-proton сверена подготовка по старому dry-run. При ревью дополнительно проверены исключение посторонних программ, различие раскладок моста, обработка отсутствующего helper, отказ при изменении DLL, опасных ссылках и смене архитектуры.

Статически проверены файлы упаковки DAW-Lab-Linux и внешний `/usr/bin/wine` с пустым временным XDG. Для обоих получены `prepare_default`, `ready=false` и `bridge_ok`, каталог данных не создан. Настоящие Proton, Wine, установщик, плагины, GUI и устройства не запускались. Не установлены подлинность файлов, соответствие версий Proton и префикса, наличие всех динамических зависимостей, Steam Runtime, работоспособность Vulkan и звук. Конкурентные изменения после проверки возможны. Выбирайте доверенные файлы и отдельную копию префикса.
