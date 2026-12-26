# Данные DAW Lab при выборе профиля Wine

Код контрольного приложения `6b447ba8b3e20abad8f7d40b9221d29890b61234`, ветка `lab/layout`. Проверка 17 декабря 2026 года. Изменения рабочего лаунчера приведены только в конце этой заметки.

**Рекомендация** — оставить у DAW исходный каталог данных. В проверенной Linux-поставке оба загрузчика yabridge находят комплектную библиотеку через первый каталог `PATH`. Перенос всего `XDG_DATA_HOME` в ревизию для этого не требуется. Сохранить приватное окружение синхронизации и отдельных хостов.

## Результаты

Использованы готовые библиотеки и заголовки интегратора, его `launch_windows.py` из `7679f1a` и соседняя поставка DAW-Lab-Linux. SHA-256 исходного лаунчера начинается с `acd083f03d0d27d8`, комплектного `start.sh` с `343a28d941d24492`, загрузчиков VST2 и VST3 с `b9aa776000c716eb` и `90935fc600cbcd4a`. Изменения соседнего дерева во время работы не фиксируют версию всех ELF одним Git-хешем.

Каждый прогон проверил 12 сценариев в 42 отдельных процессах Dummy при 48 кГц. На каждый из трёх режимов пришлось по 14 процессов. Проверены первый запуск с явно заданными каталогами XDG и с умолчаниями, ранее сохранённая обычная конфигурация и пользовательские пути. После запуска с ревизией A выбиралась ревизия B, затем обычный запуск без профиля. Для двух ранее настроенных вариантов сначала создавалась сессия без профиля.

| Режим | Подмена данных в активном профиле | После выхода остался путь в ревизию |
| --- | ---: | ---: |
| Исходный лаунчер | 4 из 4 | 2 из 4 |
| Кандидат из заметки | 0 из 4 | 0 из 4 |
| Принудительно сохранён исходный каталог, оба прогона | 0 из 4 в каждом | 0 из 4 в каждом |
| Принудительно задан каталог ревизии, оба прогона | 4 из 4 в каждом | 2 из 4 в каждом |

* Оба сбоя относятся к первому запуску. В `libs/ardour/clip_library.cc` значение `@default@` превращается в абсолютный путь. После сохранения конфигурации `rev-A/data/sounds/clips` остаётся выбранным и при B, и без профиля. Явно заданная библиотека и ранее вычисленный обычный путь сохранились. Патч не переносит уже созданные материалы. Перед удалением старой ревизии нужно проверить содержимое библиотеки и вернуть нужный путь в настройках. Автоматически переписывать пользовательский путь рискованно.
* При подмене во всех вариантах менялись вычисляемая библиотека по умолчанию, каталог демосессий и каталог данных GLib. Маркер `recently-used.xbel` становился невидим по пути YTK. Проверка основана на `g_get_user_data_dir()` и `libs/tk/ytk/gtkrecentmanager.c`. Закладки `~/.gtk-bookmarks` оставались на месте. Сам диалог файлов не открывался.
* Восстановлены каталоги конфигурации и кэша `dawlab9`, родительская папка проектов с кириллицей, последняя сессия Voice, ручное подключение входов, нативные пути LXVST и VST3. Путь каждой ревизии подставлялся в начале поиска для процесса. Он не вытеснил пользовательские пути в настройках. Имена индексов VST2 и VST3 вычислялись реальным движком, байты маркеров сохранились. Содержимое индексов, обработка клавиш и MIDI-сообщений не проверялись. Обе карты MIDI и два файла привязок найдены через реальные пути поиска, включая `dawlab-9.8.keys`.
* При ревью ранний вариант с немедленным повторным открытием в том же процессе один раз вернул пустые выходы. Причина не установлена. Итоговая проверка дожидается `wait_for_auto_connect()`, сохраняет собственную разводку мастера 1 → playback_2, 2 → playback_1 через `save_state_after_auto_connect()` и сверяет оба списка после запуска новых процессов. Подключение по умолчанию такую проверку не пройдёт. Все 84 процесса в двух итоговых прогонах прошли.
* Комплектный `start.sh` передал `DAWLAB_LOCALEDIR`. CLI вернул «Аудио» из каталога `ardour9` при `ru_RU.UTF-8` и `LANGUAGE=ru`, «Audio» при `LANGUAGE=en` или `LC_ALL=C`. Числа остались в локали C. Реальная функция `translations_are_enabled()` читала оба состояния `.translate`. CLI выбирает язык из окружения независимо от этого флага, GUI использует его в `gtk2_ardour/main.cc`. Отрисовка и смена языка GUI не проверялись.

## Границы проверки

Python вызывает `storage`, `active`, `check_routes`, `studio_environment` на двух синтетических манифестах и парах ссылок. В отдельном `bwrap --unshare-all` комплектный `start.sh` выполняет вместо редактора контрольный ELF с TestUI, libardour и единственным доступным модулем Dummy. У каждого сценария свой временный HOME. Настоящие профили, дисплей, сокеты, сеть, аудиоустройства и Wine не подключались. Само контрольное приложение не выполняет `status`, сканирование и `--launch`. Переход через подтверждение и автозапуск отдельно проверен синтетическими тестами помощников.

В каждом прогоне выполнено 16 проверок двух нативных Linux chainloader. Вместо хоста доступен пустой файл с битом исполнения. Заглушка библиотеки печатает выбранный путь и завершает процесс в конструкторе. В окружении поставки первым найден комплектный каталог даже с конкурирующей копией в XDG. Без хоста в `PATH` сработали варианты поиска через `LD_LIBRARY_PATH` или XDG, а без всех трёх источников загрузка ожидаемо провалилась. Переменной `DAWLAB_YABRIDGE_LIBDIR` самой по себе недостаточно. Реальные Wine, PE, внешние плагины, GUI и звук через мост не запускались. Перед выпуском отдельно нужна проверка настоящего хоста и повторного открытия VST в сборке.

Не изменять окружение родительской оболочки. Оба прогона подтвердили неизменность словаря вызывающего кода и `os.environ`. В рабочем запуске `execve` заменяет процесс лаунчера, передавая отдельную карту переменных DAW и далее её потомкам. Сохранить ограниченный `PATH` с каталогами yabridge и Wine первыми, фильтрацию чужих Wine и LD-переменных, `DAWLAB_WINDOWS_DATA_HOME`, ссылки и привязку к подтверждённой ревизии. Полностью скрыть эти переменные от самой DAW, передавая их только Wine, этим способом нельзя. Chainloader выбирает библиотеку внутри загружающего процесса. Другие дочерние программы DAW тоже могут унаследовать окружение.

## Повторение

Нужны доверенные исходники интеграции с готовой `build/` с NLS, LXVST, VST3, Dummy и API ожидания автоподключения, соответствующий Linux-комплект 9.8, x86-64 с layout `/usr/lib`, ru_RU.UTF-8, Python 3, C++17, nlohmann/json, pkg-config, readelf и разрешённые пользовательские пространства имён bubblewrap. Сборка Waf и установки не нужны. При отказе изоляции тест завершается. Запускать из корня ветки с тестом.

```bash
I=/path/to/lab/outputs/ArdourFork
D="$I/../DAW-Lab-Linux"
python3 -IB tools/lab/distribution/test_profile_data.py --source "$I" --studio "$D"
```

Диагностика принимает оба известных режима исходного лаунчера и выводит JSON. Для приёмки исправления добавить `--require-preserved`. После изменения все четыре строки `policy=launcher` должны дать `redirected=false` и `saved_revision_after_exit=false`. У отрицательного контроля `redirect` остаются два воспроизведения.

Временная копия кандидата проверена на 32 тестах запуска и восстановления. Патч основан на интеграции с уже появившимся файлом `test_start_windows.py`. При проверке этот файл ещё не был закоммичен в основной копии. Следующие команды извлекают патч, проверяют применимость и меняют только временные копии. Каталог `$S` остаётся для проверки результатов.

```bash
set -eu
S="$(mktemp -d /tmp/lab-profile-check.XXXXXXXX)"
doc=doc/lab/lanes/layout-7.md
sed -n '/^```diff$/,/^```$/p' "$doc" | sed '1d;$d' > "$S/candidate.diff"
git -C "$I" apply --check "$S/candidate.diff"
mkdir -p "$S/tools/lab/distribution" "$S/tools/lab/wine_probe"
cp "$I/tools/lab/start.sh" "$S/tools/lab/"
cp "$I/tools/lab/wine_probe/session_probe.py" "$S/tools/lab/wine_probe/"
for file in launch_windows remember_windows scan_windows windows_vst assemble \
            test_launch_windows test_remember_windows test_windows_vst test_start_windows
do
    cp "$I/tools/lab/distribution/$file.py" "$S/tools/lab/distribution/"
done
git -C "$S" apply "$S/candidate.diff"
(
    cd "$S/tools/lab/distribution"
    env -i HOME="$S" TMPDIR="$S" PATH=/usr/bin:/bin LC_ALL=C.UTF-8 \
        python3 -B -m unittest test_launch_windows test_remember_windows test_start_windows
)
python3 -IB tools/lab/distribution/test_profile_data.py --source "$I" --studio "$D" \
    --launcher "$S/tools/lab/distribution/launch_windows.py" --require-preserved
```

## Патч для интегратора

Обновить одновременно запуск и проверку запомненного профиля. При отсутствующей переменной явно передаётся уже вычисленный путь `$HOME/.local/share`. Оставить изоляцию `windows_vst.py` и `profile_launch.py`. Проверка `session_probe.py` ниже предложена для будущей приёмки с Wine, здесь она не исполнялась.

```diff
--- a/tools/lab/distribution/launch_windows.py
+++ b/tools/lab/distribution/launch_windows.py
@@ -199,9 +199,9 @@
                       "GTK_PATH", "SUIL_MODULE_DIR", "VAMP_PATH", "ARDOUR_SELF",
                       "ARDOUR_DLL_PATH", "ARDOUR_CONFIG_PATH", "ARDOUR_DATA_PATH")}
-    folder = Path(summary["profile"])
+    # Keep the DAW data root stable. The bundled host is first in PATH.
     bridge = root / "runtime/yabridge"
     # The qualified audio runs use quiet Wine. Keep plugin host diagnostics
     # available and let Wine choose the supported sync implementation.
-    changes = {**wine_env, "WINEDEBUG": "-all", "XDG_DATA_HOME": str(folder / "data"),
+    changes = {**wine_env, "WINEDEBUG": "-all", "XDG_DATA_HOME": str(data),
                "DAWLAB_WINDOWS_DATA_HOME": str(data),
                "DAWLAB_YABRIDGE_LIBDIR": str(bridge),
@@ -264,5 +264,5 @@
                 "limits": [
                     "Один Wine-префикс на весь процесс, включая другие обёртки yabridge.",
-                    "HOME и XDG_CONFIG_HOME сохраняются. XDG_DATA_HOME привязан к ревизии.",
+                    "HOME, настройки и кэш сохраняются. XDG_DATA_HOME указывает на каталог данных пользователя.",
                     "start.sh задаёт LD_LIBRARY_PATH из lib/ardour9. Внешние LD_* сброшены.",
                     "Без обновления PluginManager ранее сохранённые пути могут скрыть ревизию.",
--- a/tools/lab/distribution/remember_windows.py
+++ b/tools/lab/distribution/remember_windows.py
@@ -98,5 +98,5 @@
             and result.get("start") == str(root / "start.sh")
             and isinstance(changes, dict) and changes.get("WINEPREFIX") == record["prefix"]
-            and changes.get("XDG_DATA_HOME") == str(profile / "data")
+            and changes.get("XDG_DATA_HOME") == str(data)
             and changes.get(ORIGINAL) == str(data),
             "Неверные пути ревизии или несовместимый dawlab-launch-windows")
--- a/tools/lab/distribution/test_launch_windows.py
+++ b/tools/lab/distribution/test_launch_windows.py
@@ -175,5 +175,5 @@
                     "DISPLAY", "PIPEWIRE_REMOTE", "ARDOUR_NO_AUTOCONNECT"):
             self.assertEqual(env[key], self.env[key])
-        self.assertEqual(env["XDG_DATA_HOME"], str(self.folder / "data"))
+        self.assertEqual(env["XDG_DATA_HOME"], str(self.data))
         self.assertEqual(env["DAWLAB_WINDOWS_DATA_HOME"], str(self.data))
         self.assertEqual(env["WINEPREFIX"], str(self.prefix))
@@ -237,4 +237,5 @@
         self.revision(("vst2",), dxvk=True)
         env, _ = self.invoke(*self.confirm)
+        self.assertEqual(env["XDG_DATA_HOME"], str(self.data))
         self.assertEqual(env["WINEDLLOVERRIDES"], "dxgi=n")
         self.assertEqual(env["LXVST_PATH"], env["DAWLAB_WINDOWS_VST2"] + ":/native")
@@ -266,5 +267,5 @@
         self.assertEqual(self.invoke()["profile"], str(updated))
         env, _ = self.invoke(*self.confirm)
-        self.assertEqual(env["XDG_DATA_HOME"], str(updated / "data"))
+        self.assertEqual(env["XDG_DATA_HOME"], str(self.data))

     def test_pointer_and_profile_drift(self):
--- a/tools/lab/distribution/test_remember_windows.py
+++ b/tools/lab/distribution/test_remember_windows.py
@@ -42,5 +42,5 @@
 base = data / "dawlab9/windows/scan" / key
 profile = base / ("rev-" + "0"*32)
-changes = {"DAWLAB_WINDOWS_DATA_HOME":str(data), "XDG_DATA_HOME":str(profile / "data"),
+changes = {"DAWLAB_WINDOWS_DATA_HOME":str(data), "XDG_DATA_HOME":str(data),
            "WINEPREFIX":prefix}
 if sys.argv[5:] == ["--dry-run"]:
@@ -279,5 +279,5 @@
         self.assertFalse(error)
         self.assertEqual(env[helper.ORIGINAL], str(case.data))
-        self.assertEqual(env["XDG_DATA_HOME"], str(case.folder / "data"))
+        self.assertEqual(env["XDG_DATA_HOME"], str(case.data))
         self.assertEqual(env["WINEPREFIX"], str(case.prefix))
         self.assertEqual(env["WINELOADER"], str(case.wine))
--- a/tools/lab/distribution/test_start_windows.py
+++ b/tools/lab/distribution/test_start_windows.py
@@ -184,5 +184,5 @@
             self.assertEqual(env[key], str(c.lib))
         if expected == RESUME:
-            self.assertEqual(env["XDG_DATA_HOME"], str(c.folder / "data"))
+            self.assertEqual(env["XDG_DATA_HOME"], str(c.data))
             self.assertEqual(env[ORIGINAL], str(c.data))
             self.assertEqual(env["WINEPREFIX"], str(c.prefix))
--- a/tools/lab/wine_probe/session_probe.py
+++ b/tools/lab/wine_probe/session_probe.py
@@ -42,5 +42,5 @@
 assert c["ok"] and c["dry_run"] and all(a[k] == c[k] for k in ("profile", "plugins", "scan", "sha256", "prefix"))
 env = c["environment"]
-assert env["DAWLAB_WINDOWS_DATA_HOME"] == "/profile/share" and env["XDG_DATA_HOME"] == a["profile"] + "/data"
+assert env["DAWLAB_WINDOWS_DATA_HOME"] == "/profile/share" and env["XDG_DATA_HOME"] == "/profile/share"
 assert env["DAWLAB_WINDOWS_VST2"] == a["scan"]["vst2"] and env["WINEPREFIX"] == a["prefix"]
 assert env["WINELOADER"] == "/studio/runtime/wine/bin/wine" and env["WINESERVER"] == "/studio/runtime/wine/bin/wineserver"
@@ -50,5 +50,5 @@
 export LXVST_PATH="$profile/home/.vst/yabridge"
 test -f "$LXVST_PATH/Gain.so"
-export XDG_DATA_HOME="$profile/data"
+test "$XDG_DATA_HOME" = /profile/share
 export ARDOUR_DLL_PATH="$lib" ARDOUR_DATA_PATH=/studio/share/ardour9 ARDOUR_CONFIG_PATH=/studio/etc/ardour9
 export DAWLAB_YABRIDGE_LIBDIR=/studio/runtime/yabridge
```
