# Выпуск Radour

[English](RELEASING.md) · **Русский** <!-- languages -->

Для переноса на новый компьютер клонируйте [основной репозиторий](https://github.com/deepson/radour) и выполните [сборку Linux](../doc/lab/build-linux.ru.md). Нужен современный Git с поддержкой формата SHA-256. Внутренние идентификаторы старых отчётов о тестах относятся к архивной ветке разработки. Оригинальная база Ardour 9.8 обозначена её upstream SHA-1 `22ed8656c2533e325322ff11831448e5123e0d4b`. Публичная история начинается со снимка исходников Ardour и изменений форка. В Git не поставляются кэши, старый профиль, префиксы Wine и рабочие сессии.

## Подготовка

1. Сверьте [план](../ROADMAP.ru.md), [авторов](../CREDITS.ru.md) и [условия распространения](../LICENSES/README.ru.md). Зафиксируйте вид поставки, проверенные платформы, ограничения и дату изменений.
2. Обновите `VERSION`, `rust-daw/Cargo.toml`, `Cargo.lock`, README, названия версий в справке, проверки и `docs/release/<версия>.md`. У версии 0.4.1 тег `v0.4.1`, версия крейтов `0.4.1`, ABI движка 9.8. Не перенумеровывайте формат сессий.
3. Пересоберите локальный справочник командой `python3 -B tools/lab/book.py` с установленным cmark-gfm. Сравните ведомость Cargo по [инструкции](../LICENSES/README.ru.md). Проверьте конфигурации действий через actionlint.
4. В чистом клоне выполните `tools/release/check.sh`, сборку и `--smoke`. Протокол с повторным использованием старого Waf помечайте отдельно. Ручной workflow [Full Linux source build](../.github/workflows/linux.yml) проверяет полный цикл на Ubuntu 24.04. При изменении UI повторите [изоляционные проверки](../tools/lab/engine/AGENTS.md). Открытые проверки явно укажите в заметках.

## Проверка кандидата

Следующие команды упаковывают ровно HEAD. Незакоммиченные правки не попадут в архив. Контрольная сумма позволяет проверить переданный файл. Подлинность тега проверяется отдельно.

```bash
git status --short --branch
git diff --check
tools/release/source.sh
version=$(cat VERSION)
(cd dist && sha256sum -c "radour-$version-source.tar.gz.sha256")
dest=$(mktemp -d)
tar -xzf "dist/radour-$version-source.tar.gz" -C "$dest"
(cd "$dest/radour-$version" && tools/release/check.sh --quick && tools/release/build-linux.sh --check)
```

[Проверка состава](../tools/release/audit-source.py) сверяет список файлов с деревом и выявляет некоторые опасные вложения. Вручную просмотрите новые медиа, пути, примеры, историю коммитов и права на ресурсы.

## Публикация сопровождающим

1. Соберите чистый комплект. Для локальной проверки в Ubuntu выполните `tools/release/package-linux.sh --deb --with-sources`. Проверьте `bash tools/release/linux/test-installer.sh dist/*.run` в среде с Bubblewrap. Установщик использует временный каталог /opt внутри изолированной среды. Для проверки архива без установки добавьте `--extract-only`.
2. Выполните `tools/release/aur/prepare.sh` после создания исходного архива. Проверьте рецепт в чистом Arch. Отдельно запускайте `--rpm` на целевом RPM-дистрибутиве. Снимки справки получайте из учебного проекта через `python3 -B tools/lab/engine/test_cinema.py --gpui local/GPUI --documentation --screens /tmp/radour-en`. Используйте английскую локаль для обоих языков справки.
3. Отправьте проверенный коммит в main. Дождитесь [Linux checks](../.github/workflows/ci.yml) и [Full Linux source build](../.github/workflows/linux.yml) для этой же ревизии. Если сборка пакетов не запустилась или срок хранения файлов истёк, запустите её на main вручную. Срок хранения составляет десять дней.
4. После проверки состава, прав и доступности соответствующих исходников поставьте новый тег. Существующие теги сохраняйте.

```bash
version=$(cat VERSION)
git tag -a "v$version" -m "Radour $version"
git push origin "refs/tags/v$version"
```

[Публикация](../.github/workflows/release.yml) проверяет ревизию, сравнивает архив Git и суммы, прикладывает к предварительному выпуску пакеты, рецепт Arch и два архива исходников. Скачайте вложения и перепроверьте суммы. Для автономной сборки распакуйте архив зависимостей в отдельную папку, скопируйте `cargo/vendor` и `cargo/.cargo/config.toml` в корень проекта как `vendor` и `.cargo/config.toml`. Запускайте сборку из корня с `CARGO_NET_OFFLINE=true`.
