# VKD3D-Proton 3.2 для Linux x86-64

Подготовлена отдельная копия локального окружения `windows-2` для входа `assemble.py --runtime`. Компонент требуется только для графики Direct3D 12 у 64-битных Windows-приложений. В обычном режиме DLL не выбираются. В новом управляемом префиксе явный флаг `--vkd3d` выбирает `d3d12.dll`, `d3d12core.dll` и `dxgi.dll` из DXVK. Сочетание с `--dxvk` добавляет остальные четыре библиотеки DXVK. Действующие префиксы сохраняют прежний выбор. Встроенный в Wine вариант D3D12 остаётся на месте.

**Проверка статическая.** В ходе подготовки не запускались Wine, DLL, установщики или программы из архивов. Не создавались префиксы. Работоспособность конкретного VST, GPU, Vulkan и графического окна не подтверждена. По [описанию версии 3.2](https://github.com/HansKristian-Work/vkd3d-proton/blob/v3.2/README.md) требуются Vulkan 1.3, дополнительные функции драйвера и DXGI из DXVK 2.1 или новее. В копии присутствуют DXVK 2.7.1-1, Wine Staging 11.22-1 и yabridge 5.1.1-10. Импорт `CreateDXGIFactory1` из `dxgi.dll` в `d3d12core.dll` найден в экспорте комплектной библиотеки.

## Происхождение

Выбран [официальный выпуск 3.2 от 4 декабря 2026 года](https://github.com/HansKristian-Work/vkd3d-proton/releases/tag/v3.2). Сверены идентификаторы выпуска и файла, URL, размер и SHA-256 по [GitHub Releases API](https://api.github.com/repos/HansKristian-Work/vkd3d-proton/releases/tags/v3.2). Перед любым разбором архива проверяется контрольная сумма. Из готового архива копируются только два заранее заданных файла `x64` с индивидуальными хешами, проверяются секции PE32+ AMD64 и признак внешней DLL. Скрипт установки и x86 в поставку не входят.

Зафиксирован [коммит версии 3.2](https://github.com/HansKristian-Work/vkd3d-proton/commit/16ff748bd71a8662ac993fdf66f79370357608c4). Обычного архива исходников недостаточно из-за [подмодулей](https://github.com/HansKristian-Work/vkd3d-proton/blob/v3.2/.gitmodules). Собраны основное дерево, SPIRV-Headers, Vulkan-Headers, dxil-spirv, его SPIRV-Headers, SPIRV-Tools, SPIRV-Cross, dxbc-spirv и ещё одна ревизия SPIRV-Headers внутри dxbc-spirv.

В [release.json](../../../tools/lab/distribution/vkd3d/release.json) для каждого из девяти архивов сохранены репозиторий, ревизия, путь, SHA-256 и идентификатор Git tree. Последний сверяется по адресу `https://api.github.com/repos/<repo>/git/commits/<commit>` в поле `tree.sha`. При подготовке и проверке готового комплекта дерево вычисляется из самих файлов с учётом их режимов и ссылок Git на вложенные ревизии. После смены упаковки архива на GitHub несовпадение SHA-256 потребует повторного ревью. Подлинность не подтверждалась отдельной цифровой подписью. Битовая воспроизводимость самих DLL из исходников не устанавливалась.

Под `share/dawlab/sources/vkd3d-proton/` находится один архив исходников с восстановленными вложенными путями, 11 940 обычных файлов. Внутри сохранены файлы сборки Meson и инструкция upstream. В `share/dawlab/notices/vkd3d-proton/LICENSES/` лежат [условия основного проекта](https://github.com/HansKristian-Work/vkd3d-proton/blob/v3.2/COPYING) LGPL-2.1-or-later, AUTHORS, сопутствующие лицензионные тексты подмодулей и `provenance.json` со списком входов и хешами. Всего 24 файла атрибуции и лицензий плюс отчёт о происхождении.

## Повторение без запуска Windows-кода

Нужны Python 3.14 с поддержкой zstd в tarfile, GNU readelf и objdump. Все команды выполняются из корня форка. Только первый блок требует доступа к публичным ресурсам GitHub. Для повторной обработки уже скачанных архивов задайте `w` равным папке с ними, а для результатов используйте новые имена.

```sh
set -eu
d=tools/lab/distribution
w=../../work/vkd3d-lab-fresh
base=../../work/box/windows-1
mkdir "$w"
python3 -IB "$d/vkd3d/prepare.py" --urls > "$w/urls.txt"
while read -r file url; do
    curl --disable --fail --location --proto '=https' --max-filesize 41943040 \
         --max-time 120 --no-clobber --output "$w/$file" "$url"
done < "$w/urls.txt"
```

Отдельный компонент, совместимый с существующим `bundle_wine.py`, проверяется без обращения к установленным пакетам. В отчёте такого одиночного входа ожидаются три отсутствующих компонента.

```sh
python3 -IB "$d/vkd3d/prepare.py" --archives "$w" --out "$w/input"
python3 -IB "$d/bundle_wine.py" --out "$w/single" --no-system --allow-partial \
    --vkd3d-proton "$w/input/vkd3d-proton" \
    --source "vkd3d-proton=$w/input/vkd3d-proton-3.2-source.tar.gz"
```

Для полной локальной копии используйте отдельную команду. Она повторно готовит компонент из архивов, проверяет зафиксированную базу, создаёт независимые копии файлов из её описи, сохраняет метаданные прежних пакетов и обновляет индексы с контрольными суммами. Готовый `windows-2` можно передать в `assemble.py --runtime`.

```sh
python3 -IB "$d/vkd3d/upgrade.py" --base "$base" --archives "$w" --out "$w/windows-2"
python3 -IB "$d/vkd3d/test_release.py" --base "$base" --archives "$w" --runtime "$w/windows-2"
python3 -IB "$d/bundle_wine.py" --verify "$w/windows-2" --allow-partial
python3 -IB "$d/windows_vst.py" status --root "$(realpath "$w/windows-2")" --dxvk --vkd3d
```

На стенде проверки прошли, `static_ok=true`, `dry_run=true`, пропусков компонентов, проверяемых библиотек и ABI нет. Отказ подтверждён для повреждённого архива, изменённого ответа Releases API, символьной ссылки и существующего результата. Выбор библиотек в `windows_vst.py` проверен на настоящих файлах. Вызов из `installer.py` проверен с подменой запуска дочернего процесса. Два независимых формирования исходников дали одинаковые байты.

**Статус публикации остаётся `complete=false`.** Сохранились четыре причины из исходного комплекта — `dxvk:license`, `dxvk:source`, `wine:source`, `yabridge:source`. Флаг `--allow-partial` допускает эти пробелы только для локального стенда. Целостность файлов продолжает проверяться.

SHA-256 проверенных экземпляров приведены ниже.

```text
48c7bec7ce0846d045d97998a66a9d1a34bc7643ef6dae75a3cb81e810d08d9b  vkd3d-proton-3.2.tar.zst
c53ef84c0948df474b71c50c70dfd3e885101af3a5582c276a48e181e760c90b  x64/d3d12.dll
9718e470804f3f1bd78fa2cb6af8dbecbb1b2184d2becab35b513723be8a5340  x64/d3d12core.dll
46ef7092c439fed11df4dc3204b9bd203013bd84ae0cb5df76e8a30324c340d1  vkd3d-proton-3.2-source.tar.gz
7b85b48f2b2287658f14b398c4c7db78149653784d9fab4a4401564417d07ae0  windows-1/share/dawlab/runtime.json
7ab9dc8eca0d7cb5cb3cbfacec2b2a8918876ae35d0a00a05950341cfb732f8a  windows-2/share/dawlab/runtime.json
```
