# Проверка материалов Studio 62 с тремя внешними редакторами

**Локальная подборка воспроизводится. Публикация остаётся закрытой.** В частном каталоге `work/bridge-upgrade/source-62-v3` находятся 356 позиций, 289 МиБ. Контрольная сумма SHA‑256 ведомости равна `4b15a89066521ea54ec89e5280e851bce130a3a33e62b0aec49a520ea35856e2`. Повторная подготовка в новом каталоге дала тот же результат. [Предыдущая подборка](source-review-2.md) вложена в `inherited61/` с собственной ведомостью. Её отчёт относится к старой версии. Для Studio 62 актуален корневой `evidence.json`.

Проверено содержимое всех 4279 позиций ведомости Studio 62, включая 48 относительных файловых ссылок внутри комплекта. По сравнению с 61 совпали 4206 позиций. Изменились README редакторов и три пути к libardour, включая две ссылки. Появились 69 позиций Deesser. Ведомости внешних редакторов EQ10Q Stereo и Compressor не изменились.

## От какого кода получены бинарные файлы Deesser

1. SHA‑256 ведомости Studio 62 составляет `089acc3d25c7c68e8f041c435b4a73bd66c470bf86873be4c4cb01d877fa5f76`. Скрипт проверяет `share/dawlab/editors/deesser/overlay.json` по хешу `ce7bff4a86b1a295431d2b3ac1826a997b19790ea596c21ef35b90b2ade147b8` и сопоставляет URI и хеш TTL с `calf.lv2/Deesser.ttl`.
2. Вложенный `source/calf-0.90.9.tar.gz` извлекается в память из `share/dawlab/licenses/calf/recipe/source.tar.gz`. SHA‑256 исходника составляет `2d304eed88e87438b2b8857a2f4480046bf4003bce2e17a042abdbbf7d59122f`. С ним совпадают 58 PNG, оригинальный XML и четыре файла авторства и лицензий. Проверены преобразования XML и GTK RC из [рецепта](../../../tools/lab/ui_peer/calf/build.py). В XML переключено условие `directlink` на `lv2gui`, в RC указан относительный к процессу путь к ресурсам.
3. [Модель](../../../tools/lab/ui_peer/calf/deesser/model.h), [кривая](../../../tools/lab/ui_peer/calf/deesser/curve.h), [частота](../../../tools/lab/ui_peer/calf/deesser/rate.h) и [описание ExternalUI](../../../tools/lab/ui_peer/calf/deesser/manifest.ttl) добавлены в `2aa75aa`. [Регистрация в libardour](../../../libs/ardour/lv2_plugin.cc) и [упаковка](../../../tools/lab/distribution/assemble.py) закреплены в `49b7bbf`. Для повторения использован снимок `ebc6fbd511fca093acf851b3c4aee7c344e7b711`. [23 закреплённых файла](../../../tools/lab/distribution/source_review/recipes-62.json) лежат в `studio62/recipes/`.
4. [Проверяющий скрипт](../../../tools/lab/distribution/source_review/editor62.py) собрал только Deesser GUI в сетевом пространстве без подключения и изолированной файловой системе bwrap. Временная копия calf.so используется для сверки хеша. DSP, исполняемые файлы Studio, Wine и готовый редактор при этом не запускались. Waf не использован. Сборка использовала GCC 16.2.1, CMake 4.5.0, Ninja 1.13.2, GTK 2.24.33, LV2 1.18.10, Expat 2.10.0, FluidSynth 2.6.2.
5. Все 68 файлов и сама ведомость совпали по SHA‑256. Это повторилось при сборке из вложенных рецептов уже после подготовки подборки. SHA‑256 отчёта `studio62/rebuild.json` составляет `4e7deb503b1c1edd1a1bc3847efdfd24610c509fab0d386a2bc09e429bdbde2d`. Результат ограничен проверенной средой сборки.

| Бинарный файл | SHA‑256 сборки и поставки |
| --- | --- |
| `deesser-ui.so` | `7b4cac3f360e2c9e167798616ccbd3d239b90f9e84a9a024a1a749969c3c52ec` |
| `deesser-peer` | `2061d592a7e505bbe19363a31405a331cd4a669d394935cc2b631d9efc292679` |
| `libcalflv2gui.so` | `c705a778709f5e0aef126dd37dcbf17ace26bee092bf838f221e7daced792e6d` |

### Тесты редакторов

В `studio62/prior-tests.json` зафиксированы SHA‑256 и 22 строки PASS из ранее выполненной проверки Deesser, ещё 16 из общей проверки. У [теста Deesser](../../../tools/lab/ui_peer/calf/test_studio.py) проверены отдельное окно вместе с Compressor и EQ10Q, изменение Split с 6000 до 6302,8125 Гц, сохранение Threshold, повторное открытие, состояние после потери рабочего процесса и переход к стандартной панели при повреждённых ресурсах. [Тест совместного открытия](../../../tools/lab/ui_peer/test_bundled.py) охватывает повторную загрузку и отключение внешних редакторов. Это ранее записанные результаты. Новый запуск GUI не проводился.

## Проверка готового каталога

Команды выполняются из общего рабочего каталога. Нужен Python 3.11 или новее. Контрольную сумму самой утилиты следует сверить с внешней записью до запуска. Это проверка идентичности, подпись издателя отсутствует.

```sh
k=work/bridge-upgrade/source-62-v3
pin=4b15a89066521ea54ec89e5280e851bce130a3a33e62b0aec49a520ea35856e2
printf '%s  %s\n' 90b3e1d3312f982cced48f4feaecabce6422b42b7dde41e28adc1f1632bc06a1 "$k/tools/verify62.py" | sha256sum --check -
python3 -IB "$k/tools/verify62.py" "$k" "$pin"
```

Повторение сборки Deesser требует перечисленных компиляторов и заголовков, доступа к локальным пространствам имён Linux и bwrap. Временный каталог создаётся отдельно от Studio. Удобно сравнить полученный JSON с вложенным отчётом.

```sh
studio=outputs/DAW-Lab-Linux-62
w=work/bridge-upgrade
python3 -IB "$k/tools/editor62.py" --studio "$studio" --work "$w" > "$w/rebuild62-repeat.json"
cmp "$k/studio62/rebuild.json" "$w/rebuild62-repeat.json"
```

## Cargo без сети

Перечень `cargo-urls.tsv` выведен из Cargo.lock проверенного yabridge. Четыре столбца без заголовка описывают файл, вид проверки, ожидаемый хеш или коммит и URL. Хеш списка равен `bf8368aa5b9e4a2afdd51fd0a65ecdb19fbc9e5b43e5bd19dea4541c9f3c02cf`. У 138 архивов registry проверены SHA‑256, имя и версия по Cargo.toml. Архив reflink 0.1.3 дополнительно закреплён SHA‑256 `ef0b857c2a2ce72c1b2da07a73c9c6c67e8a436f676fa1f12f57b892fbe830d1`. Комментарий PAX совпал с Git-коммитом `e8d93b465f5d9ad340cd052b64bbc77b8ee107e2` из lockfile.

[Утилита](../../../tools/lab/distribution/source_review/cargo62.py) создаёт каталог vendor и локальную конфигурацию Cargo. Путь назначения должен быть свободным. Рабочая копия для проверки метаданных использует пустой CARGO_HOME, исходники только для чтения и отдельное сетевое пространство. В результате получено 140 узлов, включая сам yabridgectl. Команда не собирает приложение.

```sh
k="$PWD/work/bridge-upgrade/source-62-v3"
w="$PWD/work/bridge-upgrade"
bridge="$k/inherited61/evidence/share/dawlab/sources/yabridge/yabridge-7529c2d6-source.tar.gz"
python3 -IB "$k/tools/cargo62.py" --bridge "$bridge" --cargo "$k/cargo" --out "$w/vendor-repeat"
t="$PWD/work/rustup/toolchains/stable-x86_64-unknown-linux-gnu"
/usr/bin/unshare --user --map-root-user --net /usr/bin/bwrap \
  --unshare-pid --unshare-ipc --die-with-parent --new-session --clearenv \
  --setenv PATH /rust/bin:/usr/bin:/bin --setenv HOME /tmp \
  --setenv CARGO_HOME /tmp/cargo --setenv CARGO_TARGET_DIR /tmp/target \
  --ro-bind /usr /usr --symlink usr/bin /bin --symlink usr/lib /lib --symlink usr/lib /lib64 \
  --dev /dev --proc /proc --tmpfs /tmp --ro-bind "$t" /rust \
  --ro-bind "$w/vendor-repeat" /workspace --chdir /workspace -- \
  /rust/bin/cargo metadata --format-version 1 --offline --locked --frozen > "$w/metadata62-repeat.json"
```

Архивы registry включают 2812 файлов с расширением .a, шесть .lib и две тестовые DLL из libloading 0.7.4. Проверка не исполняла код архива. Наличие архивов нельзя считать доказательством полноты исходников всех вложенных объектов.

## Создание новой копии и границы результата

[Сборщик материалов](../../../tools/lab/distribution/source_review/studio62.py) проверяет входные файлы, собирает результат в закрытом временном каталоге и сверяет итоговый хеш перед переносом. Для повтора с нуля нужны входные данные прежней проверки. Команды для повторной сборки редактора и получения метаданных Cargo приведены выше.

```sh
d=outputs/ArdourFork/tools/lab/distribution/source_review
w=work/bridge-upgrade
python3 -IB "$d/studio62.py" --base "$w/source-61-v2" --studio outputs/DAW-Lab-Linux-62 \
  --cargo "$w/cargo-62" --metadata "$w/metadata62-repeat.json" --reports work/box \
  --proof "$w/rebuild62-repeat.json" --out "$w/source-62-repeat"
python3 -IB "$d/studio62.py" --verify "$w/source-62-repeat"
python3 -IB "$d/test_prepare.py"
python3 -IB "$d/test_extend.py"
python3 -IB "$d/test_studio62.py"
```

Все 27 тестов прошли. Новые проверки охватывают в том числе подмену архива или графа Cargo, ссылки в архивах, утерю исполняемого режима рабочего процесса и перезапись существующего результата.

В отчёте материалов остаётся десять отдельных проверок.

* Три относятся к исходникам. Требуется подтвердить происхождение DLL dxvk-bin, остальные ресурсы Calf и точный исходный снимок всего форка с прочими компонентами.
* Три относятся к подлинности. Требуется проверка подписей Arch и тега Wine, подписи Debian DSC и подписи Studio.
* Четыре относятся к условиям зависимостей и SDK, уведомлениям об авторстве, приватности архивов и независимым пересборкам остальных компонентов.

У самой Studio 62 сохранились 19 блокирующих замечаний и два предупреждения из отдельного аудита. Подготовка материалов их автоматически не закрывает.
