# D2. Lab Click Probe для Win64 VST2

Код `761c781475b64b326ef92ec6fb44f67e0fa9b124`. Исходники находятся
в `tools/lab/ui_win_probe`. Стерео Gain, атомарный параметр и пул экземпляров
адаптированы из `tools/lab/wine_probe/gain.c` интеграционной копии.
Используется заголовок VeSTige проекта. Файлы DAW и запуска не менялись.
В Git нет собранных DLL или двоичных файлов хоста.

**Проверены кросс-сборка, статический разбор PE и нативная логика.
DLL, Wine, yabridge, Xvfb и собранный X11-хост на этом этапе не запускались.**
Наличие или причину смещения в реальном окне ещё предстоит проверить.

## Повторить безопасную проверку

В отдельном сеансе Bash в корне рабочего дерева под Linux нужны Python 3, 64-битные GCC и MinGW-w64
для x86-64, заголовки и библиотеки X11 и Xtst. Для дополнительного разбора
нужны LLVM и MinGW binutils. Временный каталог должен позволять исполнение
нативного теста. Все компиляции последовательные. Первая команда Python
делает свою сборку в автоматически удаляемом подкаталоге. Вторая оставляет
артефакты и `index.json` для проверки.

```bash
set -euo pipefail
umask 077
u=tools/lab/ui_win_probe
work=$(mktemp -d /tmp/dawlab-click.XXXXXXXX)
out="$work/out"
export HOME="$work" TMPDIR="$work" PATH=/usr/bin:/bin
unset DISPLAY WAYLAND_DISPLAY WINEPREFIX WINELOADER WINESERVER
python3 -IB "$u/test_probe.py"
python3 -IB "$u/build.py" --out "$out"
sha256sum "$out/ClickProbe.dll"
llvm-readobj --file-headers --coff-exports --coff-imports "$out/ClickProbe.dll"
x86_64-w64-mingw32-objdump -p "$out/ClickProbe.dll"
gcc -std=c11 -O1 -Wall -Wextra -Werror -Ilibs/ardour \
    -fsanitize=undefined -fno-sanitize-recover=all "$u/test_logic.c" -o "$work/logic"
"$work/logic"
```

`build.py` отказывается перезаписывать выходной каталог. Он запускает только
компиляторы и нативный тест из исходного кода с подменёнными оконными
операциями. Имя DLL при двух сборках одинаково, каталоги разные. Это важно
для адреса образа, который выбирает GNU PE ld. Ключи `-nostdlib`,
`--entry,0` и `--no-insert-timestamp` исключают инициализацию CRT и метку
времени линкера. На выходе у DLL режим 0600. Статический анализатор рассчитан
на формат этой сборки и проверяет точный перечень символов.

### Результаты 17 декабря 2026 года

- MinGW-w64 GCC 16.2.0. Обе DLL побайтно совпали, повторная сборка дала
  тот же SHA-256 `05cb0ec4408dbc3f258fb15b32b98e6414c5ec857dba05a83671134a1ec7e79d`.
  Это локальная проверка для указанной версии компилятора.
- PE32+ AMD64 DLL. Единственный экспорт `VSTPluginMain` с номером 1.
  Импортируются 19 функций USER32 и 4 GDI32. Полный список указан в
  `build.py` и `index.json`. Точка входа, TLS и отложенные импорты нулевые.
  Таблицы дополнительно просмотрены через `llvm-readobj` и `objdump`.
- Три теста Python прошли. Проверялись усечение PE, подмена архитектуры,
  временной метки, точки входа, TLS, отложенного импорта, имени экспорта,
  имён библиотек и конкретных импортов. Изменения делались в памяти.
- Нативные проверки прошли с оптимизацией и отдельно с UBSan. Проверены
  границы каждой кнопки по всем пикселям обоих размеров, отмена захвата,
  несовпадение нажатия и отпускания, отказ при изменении размера, порядок
  событий автоматизации, стереобуфер на месте и 16 отдельных экземпляров.
  После закрытия экземпляра сохранённое значение восстановилось в новом.
  Неверный размер, повреждение каждого байта состояния, NaN, бесконечность
  и выход за диапазон отклонены. Для измерителя проверены нулевой сдвиг,
  сдвиги (+1, 0), (−13, +17) и отсутствие контрольной метки.
- Хост скомпилирован GCC. Дополнительная проверка синтаксиса хоста и
  нативного теста выполнена Clang. При ревью проверены границы обработчиков
  Win32, замена оконных операций в нативном тесте и отсутствие запуска
  интеграционного хоста при сборке.

## Как читать редактор

VST ID `LCk1`, стереовход и стереовыход. Один автоматизируемый параметр
Gain в диапазоне от 0 до 1. Начальное значение 1. Сохранение через
`effGetChunk` и `effSetChunk` работает для программы и банка. Двенадцать байт
содержат `DLC1`, биты float32 и их инверсию в порядке little-endian.
Плагин не пишет файлы. Размер окна и координаты клика в состояние не входят.

`effEditOpen` создаёт дочерний HWND класса экземпляра в окне родителя.
Отрисовка через GDI. Для принятия клика нужны нажатие и отпускание левой
кнопки в одной зоне. Координаты берутся из знаковых полей сообщения
относительно клиентской области. Правая и нижняя границы исключены.
Масштаб переключает центральная кнопка через `audioMasterSizeWindow`.
При отказе хоста старый размер сохраняется, кнопка становится оранжевой.

| Действие | Прямоугольник при 360×216 | Центр 100% | Центр 150% при 540×324 |
| --- | --- | --- | --- |
| Gain 0,25 | [24,124) × [36,92) | 74,64 | 111,96 |
| Gain 0,50 | [236,336) × [36,92) | 286,64 | 429,96 |
| Gain 0,75 | [24,124) × [124,180) | 74,152 | 111,228 |
| Gain 1,00 | [236,336) × [124,180) | 286,152 | 429,228 |
| Изменить размер | [136,224) × [88,128) | 180,108 | 270,162 |

Квадрат 5×5 цвета `#ff264e` отмечает точку принятого отпускания. Синий
и жёлтый цвета центрального индикатора чередуются даже при повторном
выборе того же значения. Длина зелёной полосы пропорциональна Gain.
Метки `#ff00ff` и `#00ffff` у противоположных углов проверяют размещение
окна. Вызовы автоматизации идут в порядке BeginEdit, Automate, EndEdit.
Аудиообработка читает атомарный параметр без вызовов Win32.

## Отдельный будущий прогон интегратором

Следующий блок предназначен для отдельного разрешённого испытания. Он
**запускает Wine и DLL**. В текущую проверку этот запуск не входил.
Использовать в том же Bash после сборки выше только с доверенным
проверенным комплектом Studio и Xvfb. Пример использует пути к комплекту
51 и к локальной копии Xvfb. При другой поставке проверить её состав.
Не запускать `xhost` из каталога сборки прямо на рабочем экране.

Внутри `bwrap` отдельные сеть, PID, IPC, временные каталоги, устройства,
HOME и одноразовый префикс. Из поставки берутся только Wine и yabridge,
из стенда только собственная DLL и скомпилированный Linux-хост. Реальные
каталоги плагинов пользователя, профили, сессии, сокеты X11, PipeWire и
каталог `runtime` пользователя не подключаются. Для Xvfb используется
приватный дисплей `:3` без TCP. Команда не требует регистрации обёртки в
настройках DAW или запуска yabridgectl.

```bash
base=/path/to/lab
studio="$base/outputs/DAW-Lab-Linux-51"
xvfb="$base/work/bridge/xvfb/usr/bin/Xvfb"
bridge="$studio/runtime/yabridge"
test -x "$xvfb"
test -x "$out/xhost"
test -f "$bridge/libyabridge-chainloader-vst2.so"
printf 'probe:x:%s:%s:Probe:/profile:/bin/false\n' "$(id -u)" "$(id -g)" > "$work/passwd"
printf 'probe:x:%s:\n' "$(id -g)" > "$work/group"
printf '["ClickProbe.so"]\n' > "$work/yabridge.toml"
env -i PATH=/usr/bin:/bin timeout -k 5s 120s \
    bwrap --unshare-all --die-with-parent --new-session --clearenv --cap-drop ALL \
    --proc /proc --dev /dev --tmpfs /tmp --tmpfs /run --tmpfs /profile \
    --dir /profile/share --perms 0700 --dir /profile/run \
    --ro-bind /usr /usr --ro-bind /bin /bin --ro-bind /lib /lib --ro-bind /lib64 /lib64 \
    --ro-bind /etc/fonts /etc/fonts --ro-bind /etc/X11/xkb /etc/X11/xkb \
    --ro-bind /etc/ld.so.cache /etc/ld.so.cache --ro-bind /etc/localtime /etc/localtime \
    --ro-bind "$work/passwd" /etc/passwd --ro-bind "$work/group" /etc/group \
    --ro-bind "$xvfb" /xvfb --ro-bind "$studio/runtime/wine" /runtime/wine \
    --ro-bind "$bridge" /runtime/yabridge --symlink /runtime/yabridge /profile/share/yabridge \
    --ro-bind "$out/xhost" /probe/check --ro-bind "$out/ClickProbe.dll" /probe/fixture/ClickProbe.dll \
    --ro-bind "$bridge/libyabridge-chainloader-vst2.so" /probe/wrappers/ClickProbe.so \
    --ro-bind "$work/yabridge.toml" /probe/wrappers/yabridge.toml \
    --symlink ../fixture/ClickProbe.dll /probe/wrappers/ClickProbe.dll --chdir /probe \
    --setenv HOME /profile --setenv DISPLAY :3 --setenv LAB_CLICK_XVFB private \
    --setenv PATH /runtime/yabridge:/runtime/wine/bin:/usr/bin:/bin --setenv LC_ALL C \
    --setenv XDG_RUNTIME_DIR /profile/run --setenv XDG_DATA_HOME /profile/share \
    --setenv XDG_CONFIG_HOME /profile/config --setenv XDG_CACHE_HOME /profile/cache \
    --setenv WINEPREFIX /profile/wine --setenv WINELOADER /runtime/wine/bin/wine \
    --setenv WINESERVER /runtime/wine/bin/wineserver --setenv WINEDEBUG -all \
    --setenv WINEDLLOVERRIDES "mscoree,mshtml,winemenubuilder.exe=" \
    -- /bin/bash -euc '
        ulimit -c 0
        umask 077
        mkdir -p /tmp/.X11-unix
        /xvfb :3 -screen 0 1280x720x24 -nolisten tcp -noreset >&2 &
        pid=$!
        for n in {1..100}; do
            kill -0 "$pid"
            test ! -S /tmp/.X11-unix/X3 || break
            sleep .025
        done
        test -S /tmp/.X11-unix/X3
        touch /profile/private-xvfb
        /runtime/wine/bin/wine wineboot.exe -i >&2
        /runtime/wine/bin/wineserver -w >&2
        test -f /profile/wine/system.reg
        exec /probe/check
    ' 2>&1 | tee "$work/click.log"
```

### Приёмка будущего прогона

1. Убедиться, что в `click.log` мост загрузил именно `ClickProbe.dll`
   из изолированного каталога. При ошибке инициализации стенда остановиться.
   Если отсутствуют метки по углам, сначала проверить встраивание, размеры,
   видимость и глубину цвета.
2. Хост ставит родителя в (81,93), переносит его в (411,246), меняет
   клиентскую область с 360×216 на 540×324, снова перемещает в (157,151)
   и возвращает размер 100%. XTest посылает события в координатах корня,
   добавляя запланированное положение родителя к локальной точке.
   `sent` и `received` в отчёте приведены к системе координат клиента.
3. Ожидать при принятом клике `pixels=25`, `dx=0`, `dy=0`, `edits=1`,
   смену цвета индикатора и совпадение Gain с полосой и значением хоста.
   Разность вычисляется как фактическая точка отпускания минус целевая.
   При `pixels=0` нет измерения. При повторном клике сохранённый маркер
   сам по себе попадание не доказывает.
4. Не должны менять Gain и маркер нажатие в промежутке, правая кнопка,
   перетаскивание между зонами, клик в (124,64) и при 150% в (186,96).
   Соседний (123,64) при 100% должен сработать. Хост сохраняет 0,75,
   меняет на 1,00 и проверяет восстановление 0,75 из 12 байт.
5. Критерий успеха — нулевой код и строка `PASS private XTest`.
   Хост завершает проверку при первом расхождении. Сопоставить этапы
   `init`, `move`, `150%`, `move-150%` и `restore`. Изменение размера
   проверяет масштаб интерфейса плагина. Системное масштабирование DPI,
   оконный менеджер, встраивание непосредственно в GTK Ardour, звук и
   поведение сторонних плагинов этим сценарием не проверяются.
