# M2.12. «Установить EXE» с Wine и Proton

Код и отдельный патч в `145f6762657367f3034d4f07f84cd1ca649e73ac`.
Проверены объекты Git ровно из `89995335426f05ab5e57416d82dfba1c853b2198`.
Установленная Studio и исходники продукта не изменялись.

## Дефект

В `gtk2_ardour/lab_installer.cc` около строк 871–888 только «Проверить
окружение» вызывает `check_environment`. «Проверить и продолжить…» сверяет
выбранный файл и просит подтверждение. После согласия запускается
`dawlab-installer`. Для нового именованного каталога `reserve_named` вызывает
диагностику. Для обычного готового префикса без маркера DAW Lab
`managed_runtime` возвращает пустой словарь. Остальные проверки в `plan`
допускают следующие сочетания.

| Выбор или изменение | Отказ dawlab-compat-check | 8999533 после согласия | Предложение |
|---|---|---|---|
| Обычный Wine с compatdata/123/pfx | proton_prefix | обработчик вызван | код 2 |
| Нет wineserver рядом с Wine | server | обработчик вызван | код 2 |
| У Experimental после успешной проверки исчез files/bin/wineserver | server | обработчик вызван | код 2 |
| В system.reg указан win32 | prefix_arch | обработчик вызван | код 2 |
| dosdevices/c: указывает на drive_c другого профиля | drive_c | обработчик вызван | код 2 |
| Пустой version рядом с pfx | proton_version | обработчик вызван | код 2 |

Это шесть расхождений с правилами продукта. В частности, указание чужого
диска C создаёт риск записи в другой профиль. Реальной записи Windows мы не проверяли.

## Проверка

Из корня worktree с доступным объектом 8999533, Linux x86-64, Python 3.10+,
Git, g++ с C++17, pkg-config, заголовки GLib 2, GNU patch и исполняемый временный каталог.

```sh
d=tools/lab/distribution/dual_prefix
git cat-file -e '89995335426f05ab5e57416d82dfba1c853b2198^{commit}'
python3 -IB "$d/test_installer_flow.py" -v
python3 -IB "$d/test_installer_flow.py" --proposal -v
```

По 12 из 12 тестов прошли в каждом режиме. Первый фиксирует исходное поведение
и печатает шесть строк `handler reached despite`. Второй собирает только
предложенный installer.py через stdout GNU patch с нулевым допуском контекста,
сверяет SHA-256 и для тех же шести случаев требует код 2, пустой stdout,
точное сообщение диагностики и неизменность снимка файлов. Проверяется
также отказ при отсутствующем помощнике и при ссылке вместо него.

Тест получает исходники через git show. Временная сборка `installer_fixture.cc`
включает настоящий `lab_installer.cc` с DAWLAB_INSTALLER_TEST и
`lab_plugin_policy.cc`. Проверяются load_paths, installer_file, same_installer,
compat_arguments, arguments и as_argv. Вместо GTK и posix_spawn Python
передаёт полученный через NUL массив аргументов помощнику без оболочки.
Дальше работают исходные installer.py, compat_check.py, windows_vst.py
и настоящий execve в наши приёмники. ELF-имитатор отвечает также на
wineboot.exe -i и wineserver -w. «proton» является локальным Python-скриптом.
EXE содержит только искусственный заголовок PE32+ без кода с правами 0600.
Все профили, политика и файлы создаются во временных каталогах.

* Wine получает два аргумента с учётом argv[0], WINEPREFIX, WINELOADER и
  соседний WINESERVER. Proton получает три аргумента `proton run <путь>`,
  WINEPREFIX и STEAM_COMPAT_DATA_PATH, равный родителю pfx. Чужие WINELOADER,
  WINESERVER и пути библиотек редактора не передаются. Проверена строка
  резервного пути клиента под временным HOME. Steam не открывался.
* Пробелы, кириллица, кавычки, знаки оболочки и смешанный регистр .ExE
  сохраняются в одном аргументе. Рабочий каталог равен родителю EXE.
  Проверены отмена до запуска, пропавший префикс, неверный MZ и коды 37/38 от приёмников.
* Политика выбирает два pfx для Windows_VST 123 и 456 и внешний Wine для
  789 по умолчанию. Проверены создание и повторное использование стандартного
  префикса и двух именованных, включая отказ при занятом имени. Каталог
  DAWLAB_WINDOWS_DATA_HOME имеет приоритет над XDG_DATA_HOME.
* При обновлении макета Experimental по прежнему пути меняются скрипт,
  метка комплекта и состав files/bin. В плане VST выбирается появившийся
  wine64, установщик продолжает использовать скрипт proton. Метка рядом
  с pfx остаётся 11.0-100. Она описывает префикс. Её строковое сравнение
  с номером сборки комплекта не доказывает совместимость.

## Патч и ревью

`tools/lab/distribution/dual_prefix/installer.patch` оставлен отдельно.
CLI загружает require_compatible из фиксированного соседнего помощника после
проверки типа, владельца и режима файла. Вызов внутри проверки неизменности
EXE предшествует созданию префикса. Старая диагностика отсутствующего префикса
сохранена. Прямым внутренним вызовам plan без preflight прежняя семантика
оставлена для совместимости. В installer_probe обновлён хеш, сохранены ранее
разрешённые версии и добавлено доступное только для чтения подключение проверенного
помощника для нового установщика. Есть тесты порядка проверки и состава подключений.

Проверил diff, `git diff --check`, `git apply --check --whitespace=error-all`
на копиях четырёх исходных файлов и побайтовое совпадение всех разделов
патча с проверенными временными файлами. Дополнительная проверка в отдельном
временном каталоге воспроизводится из того же корня.

```sh
set -eu
p="$PWD/tools/lab/distribution/dual_prefix/installer.patch"
t=$(mktemp -d)
mkdir -p "$t/tools/lab/distribution" "$t/tools/lab/wine_probe"
for f in tools/lab/distribution/installer.py tools/lab/distribution/test_installer.py \
  tools/lab/distribution/compat_check.py tools/lab/distribution/windows_vst.py \
  tools/lab/wine_probe/installer_probe.py tools/lab/wine_probe/test_installer_probe.py \
  tools/lab/wine_probe/runner.py tools/lab/wine_probe/studio_runtime.py
do
  git show "8999533:$f" > "$t/$f"
done
(
  cd "$t"
  git apply --check --whitespace=error-all "$p"
  patch --batch --fuzz=0 -p1 < "$p"
  export HOME="$t" TMPDIR="$t"
  python3 -B tools/lab/distribution/test_installer.py
  python3 -IB tools/lab/wine_probe/test_installer_probe.py --work "$t"
)
```

Получено 6/6 тестов плана, 9 успешных проверок probe и один штатный пропуск
компиляции PE. Не использовались GUI, Wine, Proton, Windows-код, Steam, сеть,
устройства и пользовательские данные. Не проверены установка и миграция
префиксов настоящим Experimental, отрисовка ошибок GTK и загрузка DLL.
Проверка структуры не фиксирует версию рантайма и не исключает замену файлов
после проверки. Выбирать следует только доверенные комплекты и установщики.
