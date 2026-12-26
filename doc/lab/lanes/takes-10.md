# Графика Windows в candidate-56

Код `22a41b1`, база `a976701`. Проверен каталог `work/box/candidate-56` 17 декабря 2026 года на Linux x86-64. SHA-256 файла `share/dawlab/runtime.json` равен `9bf4244c3984621a8a4f5c7221b40be13808ee2c63f2542e0f3c18826427cec8`.

**Итог для пользователя.** Чтобы включить DXVK или vkd3d-proton для 64-разрядного Windows-плагина, нужны системный загрузчик Vulkan x86-64, драйвер Vulkan своей видеокарты, доступ графического сеанса к GPU и рабочий вывод окна. На машине проверки загрузчик и четыре библиотеки драйверов найдены. Установить модель видеокарты, доступ к ней и реальную поддержку функций по этим файлам невозможно. Не блокируйте запуск DAW и обычный режим Wine из-за отсутствия необязательной графики Direct3D.

## Кнопка «Проверить окружение»

[graphics_check.py](../../../tools/lab/distribution/graphics_check.py) — отдельная программа на стандартной библиотеке Python 3.9+. Для кнопки передайте ей каталог Studio и только выбранные режимы. Без флагов проверяются оба. Можно вызывать функцию `check(root, dxvk=True, vkd3d=False)`. В комплект 56 скрипт не устанавливался. Существующие кнопки, префиксы и программы не менялись.

- Код выхода 0 и `ok=true` означают, что есть необходимые файлы по заголовкам и как минимум один кандидат ICD, а вызывающая программа не сообщила о проблеме доступа. Код 1 означает выявленную проблему. Покажите `message`, затем подробности `errors`, `warnings` и `drivers`. Поле `ready` всегда равно `null`. В интерфейсе уместна подпись «Файлы найдены, GPU не проверен».
- Коды `loader_missing`, `loader_arch` и `loader_permission` относятся к libvulkan.so.1. При `no_driver` проверьте `drivers[].code`. Есть отдельные причины для повреждённого описания, недоступного файла, другой архитектуры, старой версии API, внесистемного пути и программного рендеринга. Признак программного драйвера определяется эвристически по имени lvp, lavapipe или swiftshader. Несколько ICD могут сосуществовать. Пригодность конкретного GPU не выводится из наличия любого исправного файла.
- `bundle_*` относится к комплектной DLL или ELF, `no_backend` означает отсутствие обоих модулей вывода Wine. Для vkd3d-proton отдельно обязателен DXGI из DXVK. Встроенная DLL Wine с соответствующей меткой в заголовке не годится в качестве внешней замены.
- По умолчанию `render_access=unknown`. Только при наличии независимых сведений сеанса можно передать `--render-access denied`, `absent` или `allowed`. Первые два дают `gpu_denied` и `gpu_absent`. Последний не подтверждает возможности GPU. Ошибки чтения файлов проверяются отдельно. Скрипт не опрашивает /dev, группы пользователя, дисплей и драйверы.
- Системные каталоги приведены в LIBS и ICDS. Переопределения VK_DRIVER_FILES, VK_ICD_FILENAMES, LD_LIBRARY_PATH и другие из OVERRIDES отмечаются только по имени. Их значения и пользовательские каталоги не обходятся. Установщик Studio фильтрует окружение, поэтому фактический выбор драйвера в другом процессе может отличаться. Модель не воспроизводит кеш ld.so, RUNPATH, XDG, Flatpak, нештатные каталоги и пользовательские слои Vulkan.

## Проверенные файлы и происхождение

| Компонент | Наблюдение |
|---|---|
| Wine Staging 11.22-1 | В runtime.json указан пакет wine-staging из pacman. С локальной установкой побайтно совпали vulkan-1.dll и winevulkan.dll обеих архитектур, а также x86_64-unix/{winevulkan,ntdll,win32u,winex11,winewayland}.so. В notices есть LGPL-2.1-or-later. |
| DXVK 2.7.1-1 | Пакет dxvk-bin из pacman. Все десять DLL x32 и x64 совпали с /usr/share/dxvk. Для режима x64 комплектный dawlab-windows-vst выбирает dxgi, d3d8, d3d9, d3d10core, d3d11. |
| vkd3d-proton 3.2 | В записи github-release указаны x64 d3d12 и d3d12core. Обе суммы совпали с полем x64 в LICENSES/provenance.json. Для архива релиза записан SHA-256 `48c7bec7ce0846d045d97998a66a9d1a34bc7643ef6dae75a3cb81e810d08d9b`. Это сверка метаданных, бинарный архив повторно не загружался. Включённый архив исходников имеет SHA-256 `46ef7092c439fed11df4dc3204b9bd203013bd84ae0cb5df76e8a30324c340d1`. |
| Система Manjaro | vulkan-icd-loader 1.4.363.0-1 предоставляет libvulkan.so.1. Установлены vulkan-intel, vulkan-nouveau и vulkan-radeon версии 1:26.2.7-1. В /usr/share/vulkan/icd.d для Intel HasVK заявлен API 1.3.354, для Intel, Nouveau и Radeon — 1.4.354. У всех четырёх ELF найден экспорт vk_icdGetInstanceProcAddr. |

**Для распространения остаются незакрытые материалы.** В runtime.json стоит `complete=false`, указаны `dxvk:license`, `dxvk:source` и `wine:source`. В SOURCES.json у Wine и DXVK поле archive пустое. Внутренние суммы не доказывают подлинность релиза или воспроизводимость сборки.

[Аудит разработчика](../../../tools/lab/distribution/audit_graphics.py) сверил 17 записей SHA-256 сверх самого runtime.json. Это 14 графических файлов x64 и три материала с данными о происхождении и исходниками. Для проверки конкретной комплектации 56 аудит требует оба комплектных модуля Wine. Для удовлетворения внешних зависимостей достаточно одного исправного пути вывода. Поля `runtime_complete` и `missing_materials` независимы от результата статической проверки совместимости.

Статический разбор objdump показал перенаправление vkGetInstanceProcAddr из vulkan-1.dll в winevulkan и импорт CreateDXGIFactory1 из dxgi.dll в d3d12core.dll. У комплектного DXGI этот экспорт есть. Указанное для vkd3d-proton требование DXVK от 2.1 выполнено по номеру версии. В d3d11.dll, dxgi.dll и d3d12core.dll присутствует строка vulkan-1.dll. В winevulkan.so зависимости DT_NEEDED ведут к ntdll.so, win32u.so и libc.so.6. Имя libvulkan.so.1 встречается в строках win32u.so и winex11.so вне DT_NEEDED. Поэтому загрузчик проверяется отдельно.

В комплектном архиве исходников vkd3d-proton файл include/vkd3d.h задаёт минимум VK_API_VERSION_1_3. В libs/vkd3d/device.c проверяются версии загрузчика и устройства. README.md дополнительно требует descriptor indexing с большими лимитами UpdateAfterBind, samplerMirrorClampToEdge, shaderDrawParameters, VK_EXT_robustness2 и VK_KHR_push_descriptor. Порог 1.3 применяется консервативно к обоим режимам этой коробки. Независимой проверки всех требований именно DXVK по его исходникам не было.

Проверка DT_NEEDED и версий символов в модели [native.py](../../../tools/lab/distribution/compat_ui/native.py) не выявила пропусков. Winex11 требует среди прочего libX11.so.6 и libXext.so.6, winewayland требует libwayland-client.so.0, libwayland-egl.so.1, libxkbcommon.so.0 и libxkbregistry.so.0. Для четырёх системных ICD дерево занимает от 26 до 34 системных имён. Локальный загрузчик и проверенные модули Wine импортируют символы вплоть до GLIBC_2.38, Nouveau до GLIBC_2.39. Это характеристики этих библиотек на данной машине. Общий минимум Studio здесь не определялся.

## Воспроизведение

Из корня репозитория задайте в `studio` абсолютный путь к candidate-56. Для аудита разработчика и [13 автономных тестов](../../../tools/lab/distribution/test_graphics.py) нужны Python 3.11+, системный pyelftools (проверен 0.33), для тестов также /usr/bin/cc. Единственная маленькая сборка создаёт синтетический ELF без запуска. Проверка для кнопки работает с отключёнными site-packages.

```sh
set -eu
u=tools/lab/distribution
work=$(mktemp -d)
export HOME="$work" TMPDIR="$work"
unset DISPLAY WAYLAND_DISPLAY
python3 -IB "$u/test_graphics.py" -v
python3 -ISB "$u/graphics_check.py" --root "$studio"
python3 -ISB "$u/graphics_check.py" --root "$studio" --dxvk --json > "$work/dxvk.json"
python3 -ISB "$u/graphics_check.py" --root "$studio" --vkd3d --json > "$work/vkd3d.json"
python3 -IB "$u/audit_graphics.py" --root "$studio" > "$work/graphics.json"
rc=0
python3 -ISB "$u/graphics_check.py" --root "$studio" --render-access denied --json > "$work/denied.json" || rc=$?
test "$rc" = 1
grep -q gpu_denied "$work/denied.json"
```

Отдельная сверка локальных пакетов на этой машине выполняется в Bash без запуска проверяемого кода.

```sh
pacman -Q wine-staging dxvk-bin vulkan-icd-loader vulkan-intel vulkan-nouveau vulkan-radeon
wine_lib="$studio/runtime/wine/lib/wine"
for dll in "$studio"/runtime/dxvk/x*/*.dll; do
    cmp "$dll" "/usr/share/dxvk/${dll#"$studio/runtime/dxvk/"}"
done
for file in "$wine_lib"/*-windows/*vulkan*.dll "$wine_lib"/x86_64-unix/{winevulkan,ntdll,win32u,winex11,winewayland}.so; do
    cmp "$file" "/usr/lib/wine/${file#"$wine_lib/"}"
done
objdump -p "$wine_lib/x86_64-windows/vulkan-1.dll" | grep vkGetInstanceProcAddr
objdump -p "$studio/runtime/vkd3d-proton/x64/d3d12core.dll" | grep -Ei 'dxgi.dll|CreateDXGIFactory1'
objdump -p "$studio/runtime/dxvk/x64/dxgi.dll" | grep CreateDXGIFactory1
tar -xOf "$studio/share/dawlab/sources/vkd3d-proton/vkd3d-proton-3.2-source.tar.gz" vkd3d-proton-3.2/include/vkd3d.h | grep VKD3D_MIN_API_VERSION
```

Пройдено 13 из 13, включая TMPDIR с кириллицей и пробелами. Повторный аудит дал побайтно одинаковый JSON. Ревью выявило необходимость изолировать сбой разбора дополнительного ICD. Добавлена проверка с обрезанной таблицей секций рядом с исправным ELF. Проверены отказы в чтении, неверные архитектуры, программный драйвер, старый API, отсутствие DXGI, повреждение архива, имитация отказа GPU. Реальные права устройства, создание VkInstance, GPU, расширения, запуск Wine, EXE, окон, VST и звук не проверялись. Общее содержимое архива Studio и рабочий пакет не менялись.
