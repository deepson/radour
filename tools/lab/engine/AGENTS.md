# Процесс dawlab-engine

Главная точка входа — `engine.cc`. Включаемые части `*.inc.h` разделяют контекст хоста. Запись и транспорт находятся в `live.inc.h`, маршруты — в `routes.inc.h`, `sends.inc.h`, `key_sends.inc.h` и `pins.inc.h`, плагины — в `effects.inc.h`, `windows_catalog.inc.h`, `windows_editor.inc.h`. Сверяйте изменения с кодом [клиента Rust](../../../rust-daw/crates/control/AGENTS.md) и [окнами GPUI](../../../rust-daw/crates/desktop/AGENTS.md).

## Контракт и сохранность

- До открытия сессии клиент выполняет `hello`. Проверяйте версию, ID запроса, экземпляр, ревизию, права режима и типы полей. Сохраняйте выдачу списка операций и ветку ошибки для незнакомой команды. Ответы идут в stdout. Диагностика идёт в stderr. PCM живого тракта остаётся в движке.
- Проверяйте допустимость изменения при записи, воспроизведении, экспорте и закрытии. Отказ не оставляет частично применённый граф или фиктивную запись в истории. Для снимков проверьте коллизию имени, отказ записи, повторное чтение и активацию.
- `build.py` использует ABI из `build/c4che/_cache.py` и библиотеки этого же дерева. Пересобирайте хост после изменения заголовков, определений или конфигурации Waf. Ссылки `host/lib` в каталоге разработки привязаны к дереву сборки. Для установленного комплекта используйте `tools/release/build-linux.sh`. Он собирает движок с `--installed` и включает локальные зависимости в отдельной временной директории. Проверка переноса выполняется через `tools/release/linux/test_relocation.py`.

## Проверки из корня Git

После сборки Waf используйте отдельный выходной каталог. Проверьте пути заголовков хоста до сборки. Остальные режимы `--check-*` компилируют и запускают тесты отдельными вызовами.

```sh
python3 -B tools/lab/engine/build.py local/check-host --check-headers
python3 -B tools/lab/engine/build.py local/check-host
python3 -B tools/lab/engine/build.py local/check-host --check-read-mask
python3 -B tools/lab/engine/build.py local/check-host --check-vst3-display
```

Для сравнения с нативным клиентом нужны локальные утилиты Studio, штатный экспортёр Ardour 9 и заполненный кэш Cargo. Для записи через виртуальный JACK дополнительно нужны зависимости [стенда M1](../../../doc/lab/lanes/gpui-live.md).

```sh
python3 -B tools/lab/engine/test_dummy.py --host local/check-host/dawlab-engine --studio-bin local/Studio/bin
python3 -B tools/lab/engine/test_live.py --host local/check-host/dawlab-engine --studio-bin local/Studio/bin --series --quantum 512
```

Для проверки интерфейса с подготовленным GPUI и учебной Studio используйте `python3 -B tools/lab/engine/test_cinema.py --gpui local/GPUI`. Нужны bwrap, Xvfb, PipeWire, WirePlumber, D-Bus и ImageMagick. Специализированные сценарии `test_live_ui.py` принимают `--fixture`, `--client`, `--host` и дополнительные флаги. При внешнем дереве проверьте `--tree` либо `--engine-root` у конкретного скрипта. Проверку Windows VST проводите отдельно по [инструкции winhost](../winhost/AGENTS.md).
