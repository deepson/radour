# Выпуск из исходников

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

[Проверка состава](../tools/release/audit-source.py) сверяет список файлов с деревом и выявляет некоторые опасные вложения. Вручную просмотрите новые медиа, пути, примеры, историю коммитов и права на ресурсы. Для бинарных выпусков потребуется отдельная ведомость и доступ к соответствующим исходникам.

## Публикация сопровождающим

После проверки выбранного коммита в main создайте аннотированный тег. Публикуйте только нужный тег. Опубликованные теги не перемещайте.

```bash
version=$(cat VERSION)
git tag -a "v$version" -m "Radour $version"
git push origin "refs/tags/v$version"
```

[Radour source release](../.github/workflows/release.yml) проверяет тег, краткую серию тестов и состав архива, создаёт предварительный GitHub Release и добавляет исходники с SHA-256. Если автоматизация недоступна, проверьте наличие релиза и загруженных файлов вручную. После успешной локальной проверки в доверенном клоне соответствующего тега можно создать отсутствующий выпуск с помощью GitHub CLI.

```bash
version=$(cat VERSION)
test "$(git rev-parse HEAD)" = "$(git rev-parse "v$version^{commit}")"
tools/release/source.sh
gh release create "v$version" --verify-tag --prerelease --title "Radour $version" \
  --notes-file "docs/release/$version.md" \
  "dist/radour-$version-source.tar.gz" "dist/radour-$version-source.tar.gz.sha256"
```

Проверьте публичную страницу тега и релиза, скачайте приложенный архив и повторите проверку контрольной суммы. Резервный перенос без сети возможен через `git bundle create radour.bundle main "v$version"` и `git clone -b main radour.bundle radour`. Для установки зависимостей без сети потребуется заранее подготовленный кэш.
