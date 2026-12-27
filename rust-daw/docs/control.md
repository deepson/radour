# Управление редактором из Lua и MCP

Режимы `--lua` и `--mcp` открывают редактор с окном GPUI. Каждый запуск управляет своим экземпляром и его текущим проектом. Одновременно выбирается один режим. С `--render` эти ключи несовместимы. Без выбранного источника можно работать с демонстрационным проектом.

У демонстрационного проекта **16 инструментов**. В режиме `--live` действует отдельный каталог из **364 команд**, включая 20 музыкальных. Команда `./run.sh --gpui --music --mcp` открывает сессию с двумя инструментами LV2. Поля музыкальных операций и пример Lua приведены в [инструкции M2](../../doc/lab/lanes/gpui-music.md). Реестр, проверка типов и диапазонов общие для обоих интерфейсов. Запуск Lua из MCP, shell, файловые операции, произвольные плагины вне комплекта и управление произвольной отдельной сессией в каталог не входят. План дальнейшего переноса описан в [спецификации API](automation-api.md).

## Контроль записи

В живой сессии запрос `session.status` возвращает общие `xruns` движка и счётчики текущего окна. `last_capture_xruns` показывает число XRUN во время последнего завершённого дубля, `capture_xruns_total` суммирует их по завершённым дублям. Отменённый дубль эти значения не сбрасывает. `failed_takes` учитывает случаи ошибки записи канала, полученные при завершении дубля. В других версиях эти поля могут отсутствовать. Счётчики не сохраняются в сессию. При XRUN проверьте звук и положение маркеров. После сообщения об ошибке записи проверьте файлы в рабочей копии. Клавиши записи остаются локальными.

## Управление живым окном M3 и монтажом V1

Запуск `./run.sh --gpui --workspace --mcp` даёт клиенту доступ к живой копии сессии. Параметр окружения `DAW_MCP_READ_ONLY=1` ограничивает MCP чтением. Имена, типы и диапазоны описаны в [реестре](../crates/control/src/lib.rs). В таблице приведены обязательные поля аргумента, для запроса без полей передавайте пустой объект.

| Операция | Аргументы и результат |
|---|---|
| `session.key` | `root` 0…11 от C и `intervals` из `music.snapshot().properties.key.modes`. Бит с номером n соответствует n полутонам выше тоники. Например, `daw.session.key({root=9,intervals=1453})` выбирает ля минор. Команда доступна на остановке, не транспонирует ноты. В списке возвращаются числовые идентификаторы и названия из реестра libardour |
| `session.timecode` | `format` из списка в схеме. Есть 12 вариантов, включая `29.97df` (30000/1001) и `29.97000df` (ровно 29,97). Частота звука сохраняется |
| `session.timecode_offset` | `samples` со знаком до суток при 48 кГц. Положительное смещение увеличивает показание часов |
| `session.option` | `key` и логическое `enabled`. Ключи `transport_fades`, `monitor_fades`, `region_fades`, `show_fades`, `number`, `take`, `midi_opaque`, `count_in`. Отдельное отображение фейдов хранится в `show_fades`, применение при чтении в `region_fades` |
| `session.take_name` | `name` задаёт начало имени следующих записей. Для подстановки включить `take` |
| `session.media` | `file` из `wav`, `bwf`, `mbwf`, `w64`, `caf`, `rf64`, `rf64wav`, `flac` и `bits` из 16, 24, 32 (float, кроме FLAC). Пара применяется вместе. Для этих пяти операций требуется остановка без готовности к записи и внешней синхронизации. Чтение через `music.snapshot().properties`, состояние диалога через `workspace.status().session_properties` |
| `session.versions` | Без параметров. Имена снимков в рабочей копии (`names`), активное имя (`active`) и признак несохранённых правок (`dirty`). |
| `session.branch` | `name` (1–80 символов, до 160 байт, без расширения), `activate` (логическое). Создаёт новый файл снимка через libardour на остановке. С `true` дальнейшие сохранения идут в него. Существующие файлы не заменяются. Активное имя видно и в `session.status.snapshot`. Команды отмены не удаляют файлы. |
| `video.snapshot` | Для [связанного проекта](../../doc/lab/lanes/gpui-video.md). Возвращает `rate`, `end`, `fps`, `frame_ticks`, `ticks_per_second`, массивы `video` и `audio`, число реплик `captions`, дорожку `track`, глубины `undo` и `redo`. У каждого фрагмента есть `start`, `end` и `offset` в отсчётах, а также `ticks`, `duration_ticks` и `in_ticks` в тиках. Правая граница исключена |
| `video.step` | Логическое `forward` выбирает направление покадрового перехода. Возвращает состояние транспорта |
| `video.edit` | Строка `edit` принимает `split`, `in`, `out`, `left`, `right`, `remove`, `undo` или `redo`. Команда работает на остановке в позиции курсора, сохраняет рабочую копию и возвращает состояние монтажа |
| `workspace.status` | Возвращает предпочтения `layout`, выбранную полосу `selected`, начало и ширину окна `start` и `span` в отсчётах, размер окна, DPI, число дисплеев, доступность кадра и миниатюр. `lanes` хранит отклонения для дорожек по ID, `waveforms` содержит числа ожидающих, готовых и ошибочных проекций. `probe` под указателем содержит канал с единицы, `start`, исключённый `end`, знаковые `low`, `high` и `rms` в линейных единицах с учётом статического усиления. Без измерения возвращается `null` |
| `workspace.show` | `page` принимает `editor`, `mixer`, `split`, `piano`, `recorder` или `cues`. Для нот нужен MIDI-регион |
| `workspace.panel` | `panel` принимает `strip`, `routes`, `devices`, `video`, `regions`, `ruler`, `dialogue`, `cue_tools`, `clip_tools`, `master`, `heights` и названия линеек `minutes`, `timecode`, `samples`, `beats`, `tempo`, `ranges`, `positions`. Поле `enabled` логическое. При нехватке места вид временно ограничен |
| `workspace.resolution` | `samples` задаёт число отсчётов на физический пиксель при ×1, от 1 до 1048576. Ноль вписывает сессию. Сбрасывает горизонтальное увеличение |
| `workspace.grid` | `snap` логическое. `grid` принимает `bar`, `quarter`, `eighth`, `sixteenth`, `thirtysecond`, `triplet`, `frame`, `second`, `tenth`, `sample`, `edges`, `marks`. Деления по темпу требуют `music.snapshot.simple` |
| `workspace.clock` | `secondary` выбирает вторые часы, `mode` принимает `bbt`, `timecode`, `minutes`, `seconds`, `samples` |
| `location.add` | `name` от 1 до 128 символов, `start` и `end` в отсчётах сессии. Равные границы создают позицию. Списки `markers` и `ranges` с ID и признаком `editable` возвращает `music.snapshot` |
| `location.midi_scene` | На остановленном транспорте привязать смену банка и программы к обычной метке `id`. Канал `channel` 0…15, банк `bank` 0…16383 (128×MSB+LSB), программа `program` 0…127. Значение −1 пропускает команду. Оба значения −1 снимают привязку. Текущие числа в `music.snapshot().markers[].midi_scene`. В окне «Позиции» показано на единицу больше, ноль означает пропуск. |
| `location.flag` | `id`, `flag` (hidden, locked, cd или section), `enabled`. К доступным для настройки меткам относятся `configurable` в списках markers, ranges и hidden_locations ответа `music.snapshot`. Защищённые и скрытые обычные метки можно вернуть. Смена типа требует видимой разблокированной метки. У CD и границ аранжировки разные режимы, Cue сохраняет свой тип. |
| `location.cd_text` | `id` метки CD, `key`, `value`. Для isrc до 12 знаков, для performer или composer до 100. Значение on включает scms, preemph. Пустая строка удаляет одно поле. Исходные данные сохраняются при отключении флага CD. |
| `location.rename` / `location.move` / `location.remove` | Передайте `id`. Для переименования нужен `name`, для переноса `start` и `end` без смены типа. Движок должен быть остановлен. Работает общая история `edit.undo` и `edit.redo` |
| `workspace.tool` | `mode` выбирает инструмент `smart`, `object`, `range`, `cut`, `stretch` или `draw` |
| `workspace.time_selection` | `start`, `end` в отсчётах. Как перетаскивание верхних красных треугольников, выделяет время без выбора каналов. Читайте `selection.timeline`, для дорожек по-прежнему `selection.ranges`. Отмена через workspace.selection_history |
| `arrangement.edit` | `id` первой границы секции, `mode` равен copy, move или delete. `at` задаёт итоговое начало копии или перенесённой секции в отсчётах, при удалении задайте 0. Охватывает **все плейлисты**, включая неактивные, MIDI, автоматизацию и маркеры. Временная разметка субтитров остаётся на месте. Только на остановке при постоянных темпе и размере, без привязанного монтажа. Отмена через edit.undo |
| `location.section`, `location.cd`, `location.cue` | `start` в отсчётах, `name` для метки. Для Cue также `cue` от 0 до 15 для A…P, −1 останавливает все сцены. Возвращаемый music.snapshot список markers содержит kind и номер cue. У граничной метки frame равен end, для выбора секции берите frame двух последовательных меток section и workspace.time_selection. В музыкальной сессии отсчёт округляется до ближайшего тика. Правки на остановке, общая история edit.undo и edit.redo |
| `cue.inbox` | Возвращает `files`, список обычных SRT, ASS, SSA из папки Import рабочей сессии |
| `cue.import` | Имя `file` из cue.inbox. Заменяет текст и правила всех ролей, встраивает исходные байты в сессию. Только на остановке. Отмена через edit.undo |
| `cue.configure` | `track` равен project или ID аудиодорожки. Регулярное выражение `pattern` для имени роли. При пустой строке и `auto=true` выбирается имя дорожки, при отсутствии совпадений видны все роли. `visible` управляет видимостью, `lead` задаёт отступ 0…30 000 мс, `offset` сдвигает время в пределах ±86 400 000 мс. Переключает текущую выборку, возвращаемую cue.list с полями settings и override. Отмена через edit.undo |
| `cue.segment` | `index` в текущей выборке cue.list, `action` и `tail_ms` от 0 до 30 000. listen играет точно по интервалу, context добавляет отступ до и после. loop и punch ставят только границы на остановке, без включения или записи. Для этих трёх действий без отступа передайте tail_ms=0. Границы можно отменить через edit.undo |
| `workspace.cue_select` | `first` от нуля и `count` от 1 до 128. Выделить время последовательных строк в текущей выборке на дорожке роли, для всего проекта на выбранной аудиодорожке. Перекрытия объединяются. Возврат через workspace.selection_history |
| `workspace.cue_tail` | `ms` от 0 до 30 000 для «Прослушать с отступами» из меню, по умолчанию 500. Читайте layout.cue_tail. Отмена через workspace.history |
| `workspace.bindings` | Без аргументов. Текущие и исходные сочетания в `bindings[]` с постоянными id. Поле local отмечает изменения, доступные только с клавиатуры пользователя |
| `workspace.bind` | `id`, `key`. Например, next_cue и Shift+F2. Пустая строка освобождает клавишу, default возвращает исходную. Занятые сочетания и локальные команды отклоняются. Отмена через workspace.history |
| `workspace.keymap` | `profile` — `ardour` или `lab`. Чтение через `workspace.status.keymap` |
| `workspace.edit_point` | `source` — `mouse` или `playhead`. Точка для S, V и фейдов. Вне дорожек используется позиция транспорта |
| `workspace.edit_mode` | `mode` — `slide`, `lock`, `ripple`, `ripple_audio` или `interview`. Сдвиг применяется к вырезанию и удалению диапазонов, а также к вставке из буфера. При `lock` перенос мышью сохраняет позицию в отсчётах, смена дорожки доступна. Чтение через `workspace.status.edit_mode` |
| `workspace.browser` | Открыть список в редакторе. `page` принимает tracks, sources, regions, groups, markers. `query` до 128 символов или пустая строка. `order` принимает default, name, channels, position, length, tags, effects. `descending` меняет порядок. `workspace.status.browser` возвращает параметры, `total` и первые 256 ID. Закрыть через `workspace.panel`, `panel="regions"` |
| `workspace.select_xrun` | `forward` — направление от текущей позиции с переходом через край. Выбирает видимые регионы с ближайшей сохранённой отметкой XRUN. Возвращает `frame` и `regions`. Транспорт остаётся на месте до команды `transport.seek`. В `workspace.status.xrun_regions` доступно число затронутых регионов, включая скрытые |
| `workspace.select_objects` | `regions` — от 1 до 256 разных ID на видимых аудиодорожках. Последний получает фокус. Чтение через `workspace.status.selection.regions` |
| `workspace.select_ranges` | `tracks` — от 1 до 256 разных ID полос, `ranges` — от 1 до 128 пар [начало, конец) в отсчётах. `workspace.status.selection` возвращает дорожки, интервалы и доступность отмены и повтора |
| `workspace.selection_history` | `redo=false` отменяет выбор, `true` возвращает его. История не меняет сессию |
| `workspace.selection_action` | `action` — `all`, `invert` или `clear`. Инверсия выбирает оставшиеся дорожки с теми же границами |
| `workspace.range` | `route`, `start`, `end`. Выделяет интервал в режиме R. Порядок границ произвольный, равенство снимает выделение. Само аудио сохраняется |
| `workspace.select` | `route` — строковый идентификатор полосы |
| `workspace.fx_waves` | `enabled` включает отображение сигнала после Region FX при активной обработке волн. `workspace.status.fx_waves` показывает выбор `enabled`, совместимость с режимом волн `active`, ID `ready`, `pending`, причины `skipped` и размер PCM `bytes`. Расчёт на стопе, моно/стерео до 30 с и 2 880 000 значений, до 32 областей и 64 МиБ. Сохранение в профиле. Доступа к файлам через команды нет. |
| `workspace.wave_style` | `rectified` сворачивает обе полярности в модуль, `zero` показывает нулевую линию в двуполярном виде, `processed` учитывает огибающие и фейды. При `false` остаётся усиление региона. Все три поля логические. Только вид |
| `workspace.waveform` | `gain` принимает 1, 2, 4, 8. `log` и `rms` логические. `zoom_power` от 0 до 30 задаёт степень двойки для масштаба времени. Звук сохраняется |
| `workspace.layers` | `route` — ID звуковой дорожки. `mode` — `stacked` (стопка) или `overlaid` (наложение). Результат в `lanes[id].stacked`, при отсутствии записи — false. Своя история вида, без изменения звука. |
| `workspace.lane` | `route` — ID дорожки или шины, кроме мастера. `height` от 26 до 768 логических пикселей либо 0 для общей настройки. `narrow` сужает полосу микшера, `visible` управляет видимостью дорожки и полосы. Оба поля логические |
| `workspace.follow` | `mode` принимает `off`, `page`, `smooth` или `fixed`. Поле `reduced` логическое |
| `workspace.history` / `workspace.reset` | История принимает `redo` логического типа. Сброс не требует полей. Общие настройки сохраняются в профиле, индивидуальные параметры дорожек рядом с рабочей копией |
| `console.playlist` | `route`, `playlist`, `mode`, `name`. Для `use` передайте ID целевого плейлиста. Для `copy`, `new`, `rename`, `clear` нужен ID текущего. Имя пустое только для `use` и `clear`. Список `console.snapshot.strips[].playlists` содержит ID, имя, группу, признак активности, доступность правки и число регионов. |
| `console.playlists` | `tracks` — уникальные ID дорожек. `mode=new/copy` создаёт общий набор с заданным `name`, `use` выбирает его по `group`, `first` возвращает каждую дорожку к её первому плейлисту. Неиспользуемые строки `name` и `group` пустые. Команда доступна при остановке, входит в историю одним действием. |
| `console.freeze` | `route`, `enabled`. Заморозить звуковую дорожку в границах сессии или вернуть исходный плейлист. Транспорт остановлен, нет записи. `console.snapshot.strips[].frozen` показывает состояние дорожки, `slots[].frozen` показывает включённые в файл позиции. Первый активный посыл или вставка с подключённым боковым входом остаётся за границей. `edit.undo` и `edit.redo` переиспользуют тот же файл. |
| `console.active` | `route`, `enabled` переключают активность одной дорожки или шины. Признак `active` доступен в `console.snapshot`. Остановите транспорт. |
| `console.remove_tracks` | Убирает из рабочей сессии массив `tracks` из 1–16 различных ID дорожек и шин. Внешние порты должны быть отключены. Файлы и неиспользуемые плейлисты сохраняются, `edit.undo` возвращает все полосы с посылами и соединениями до перезапуска. Вызов выполняет удаление напрямую. Локальный диалог доступен для чтения в `workspace.status.remove_dialog`. |
| `console.duplicate` | `tracks` — непустой список уникальных ID обычных дорожек или шин, `count` — число экземпляров каждой, не более 16 новых каналов всего. При остановленном транспорте. `playlist` принимает `copy` и `new`, `at` — `first`, `before`, `after`, `last`. Разводка основных портов внутри сессии и внутренние AUX-посылы сохраняются, внешние порты не подключаются. В `workspace.status.duplicate_dialog` видны параметры открытого диалога. Результат в `console.snapshot`, `session.regions` и `music.snapshot`. Одна отмена на группу копий. |
| `console.create_at` | Поля `console.create` плюс `at` из `first`, `before`, `after`, `last`, `target` с ID опорного канала для относительной позиции либо пустой строкой и `instrument`. Для аудио укажите `none`. Для `midi` и `midi_bus` укажите `channels=1` и либо `none` с `master=false` для передачи событий, либо `reasonable` для ACE Reasonable Synth и стереовыхода. Для MIDI-дорожки можно указать `octet`. Он даёт восемь независимых стереопар и сквозной MIDI. Для раздельных шин выберите `master=false`. При `master=true` все пары суммируются. Связи MIDI настраиваются отдельно через `console.midi_patch`. |
| `console.create` | `kind` — `track`, `midi` или `bus`. `channels` — от 1 до 8 аудиовходов, для MIDI один порт и ACE Reasonable Synth. `count` от 1 до 16, `name` — основа имени. `master` — направить выходы на мастер с чередованием L и R. Число аудиовыходов равно числу входов, минимум два. Массив новых `id` определяется разностью снимков `console.snapshot`, отмена всей пачки за один шаг |
| `music.transfer` | `clip`, `track`, `at` в отсчётах, `mode` принимает `move` (сохранить ID), `link` (новая область с общим источником) или `fork` (независимая партия). Только между MIDI-дорожками, можно на ту же. |
| `music.trim`, `music.split` | `clip` и `at` в отсчётах. Для обрезки передайте `edge` со значением `left` или `right`. Позиции хранятся в тиках. Разрез сохраняет общий источник, два новых ID. |
| `music.flag`, `music.rename`, `music.delete` | Для текущей MIDI-области `clip`. Флаг `flag` принимает `muted`, `opaque` или `position_locked`, значение `enabled` логическое. При переименовании передайте `name`. В `music.snapshot.clips` поле `region_name` указывает название области, `name` — дорожки, `layer` — слой, `source` — общий источник. При нескольких точках темпа `note_frames` содержит начало и конец каждой ноты в сэмплах сессии, в порядке `notes`. |
| `music.region` | `track` — ID MIDI-дорожки, `start` и `end` — границы свободного промежутка в отсчётах сессии, правая исключена. В `music.snapshot.clips` время фигурирует и в тиках, и в отсчётах. Для `music.add` используйте `clip` из `id` созданной области |
| `console.snapshot` | Возвращает `strips`, `markers`, `effects` и `mixes`. Сцены микшера `mixes` содержат номер `slot` от 1 до 8, флаг `stored`, название `name` и признак последнего обращения `last` в текущем окне. Идентификаторы `route` и `slot` берите из `id` полосы и вставки. Уровни при воспроизведении есть в `session.status`, максимум полосы в `analysis.peaks`, до 32 каналов в `analysis.channels[route]` в дБ, тишина обозначена `null`. Число каналов в точке измерения см. в `meter_channels`. При `session.status.adjusting` включён предварительный просмотр перемещения микшера. В этот момент `console.snapshot` показывает текущие значения в движке. Номер ревизии обновляется при отпускании кнопки |
| `console.trim` | `route`, линейный `value` от 0,1 до 10 (±20 дБ), только при `trim_writable` |
| `console.meter_type` | `route`, `type` (peak, peak0, rms, din, nordic, bbc, ebu, k20, k14, k12, vu), `scope` (strip, group, kind, all). Выбор типа измерителя для полосы, её группы, полос того же вида или всех полос. Одна отмена возвращает все исходные типы. В `console.snapshot.strips` поля `meter_type`, `meter_channels` (аудио), `meter_midi` (MIDI). По ID в `session.status.analysis` доступны `channels` (пики каналов в dBFS), `indicators` (другие типы, дБ до поправки шкалы), `midi_activity` (активность по портам от 0 до 1), `maxima` (накопленный максимум) |
| `console.meter_point` | `route`, `point` (`input`, `pre`, `post`, `output`, `custom`) и `all` для одновременного изменения всех полос. `meter_point` возвращается в снимке полосы. В режиме `custom` индикатор перемещается через `console.place` |
| `console.meter_reset` | `route` и `all`. Обнуляет удерживаемый максимум `session.status.analysis.maxima[route]` вне истории проекта. Тишина обозначена `null` |
| `console.send` | `route`, `target` (ID аудиошины), `post`. Один внутренний посыл на пару полос. Начальный уровень −∞. Прямой выход остаётся подключённым |
| `console.room` | `enabled` добавляет или удаляет штатный стереомонитор. Остановите транспорт и снимите Solo. Выбранная пара выходов остаётся прежней. `console.snapshot.room` содержит состояние секции или null. |
| `console.room_switch` | `channel=0` для `control=cut, dim, mono`. Для левого и правого каналов укажите 1 и 2 соответственно, доступны `cut, dim, solo, invert`. `enabled` задаёт новое состояние. |
| `console.room_level` | `value` — линейный коэффициент. `control=gain` от 0 до `room.max`, `attenuation` от 0,1 до 1, `boost` от 1 до √10, `background` от 0 до 1. Последний меняет слышимость несолируемых каналов в SiP. |
| `console.room_listen` | `mode` принимает `sip`, `pfl` или `afl`. Действует до выхода из движка, как и `background`. При активном солировании смена отклоняется. |
| `console.foldback` | `route` — ID сценического монитора. Создайте его через `console.create_at` с `kind="foldback"`, `channels=1` или `2`, `at="last"`, `target=""`, `instrument="none"`, `master=false`. В `tracks` передайте 1…32 разных ID моно- или стереоисточников, в `mode` выберите `pre`, `post` или `remove`. Смена места сохраняет ID посыла, уровень и панораму. Вся группа занимает один шаг отмены. |
| `console.foldback_mix` | `route` — ID монитора, `mode` принимает `copy`, `silent` или `unity`. Скопировать основные уровни в соответствующие посылы, заглушить посылы или выставить 0 дБ. |
| console.io_add | route, input, channel. Добавить моно ACE EQ перед записью (true) или после выхода полосы (false). Каналы с нуля. В списке io_processors видны slot, input, channel, uri, value и connected. В выбранной ячейке workspace.connections поле via содержит slot, uri и value обработчика. Подключить внешний порт можно только в GPUI. |
| console.io_level | route, input, channel, slot, value. Общий уровень ACE EQ на порте от −20 до +20 дБ. |
| console.io_remove | route, input, channel, slot. Удалить эффект со свободной внешней стороной. Все три операции требуют остановки и поддерживают отмену. |
| console.port_insert | route, post. На остановке добавить выключенную внешнюю вставку до или после фейдера обычной аудиополосы. В port_insert поля width, sends, returns и measured (задержка в сэмплах). Коммутация, тестовый сигнал и включение доступны локально в микшере. |
| console.port_remove | route, slot. Удалить выключенную внешнюю вставку без подключений. При Undo подключения устройств не создаются. |
| `console.send_external` | На остановке создаёт стереопосыл JACK для звуковой полосы. Поля route и post. Вначале уровень равен нулю, назначения пустые. В `aux.target` возвращается `JACK:ID`. Внешние порты выбираются локально. Перед удалением отключите действующие связи. |
| `console.send_link` | Для стереопосыла с `slot.aux.panning` передайте route, slot и enabled на остановке. Если enabled включён, посыл следует панораме основной полосы. Для независимой настройки отключите связь. |
| `console.send_pan` | `route` — ID источника, `slot` из `slots[].id` при `aux.panning.writable` или `cue_sends[].id`, `value` от 0 до 1. Центр 0,5. Доступно, если `pan` задан. В `console.snapshot` список `cue_sends` хранится отдельно от видимых `slots`. Параметры `console.send_gain` и `console.send_enable` действуют и на такие посылы. |
| `workspace.foldback_view` | `route` — ID монитора, `enabled` переключает фейдеры микшера на его посылы. В `workspace.status.foldback` возвращаются `id`, `show` и список `tracks`. При отсутствии мониторов значение равно null. |
| `console.send_gain` | `route`, `slot` и линейный `value` от нуля до `slot.aux.max`. `slot.aux` содержит также `target`, `gain` и `writable`. Для штатных процессоров других видов поле пусто |
| `console.send_enable` | `route`, `slot` и `enabled` для обхода или включения |
| `console.send_place` | `route`, `slot` и `post`. При `false` перед фейдером, при `true` в конце цепочки |
| `console.send_remove` | `route` и `slot`. Восстановление нативного состояния через `edit.undo` |
| `console.panner` | `route` и `mode` (`balance` или `stereo`) для совместимой стереополосы. Текущий режим в `stereo_mode` |
| `console.width` | `route` и `value` от −1 до +1. Отрицательная ширина меняет каналы местами. Оба края `pan ± abs(width)/2` должны остаться в пределах 0…1 |
| `console.mix_store` / `console.mix_rename` | `slot` от 1 до 8, `name` (непустая строка до 128 байт UTF-8). Сохранить весь микс с заменой ячейки или переименовать существующую сцену. В сессию пишутся штатные `MixerScenes` |
| `console.mix_recall` | `slot` от 1 до 8, `routes` — уникальные идентификаторы каналов. Пустой массив `[]` вызывает сцену для всех каналов. Запись, мониторинг, управляемые автоматизацией и зависимые регуляторы не переключаются. Индекс `last` относится к последнему вызову или сохранению и не гарантирует совпадения всех параметров |
| `console.mix_clear` | `slot` от 1 до 8. Очистить занятую ячейку, сохранив текущие уровни. Правки сцен поддерживают `edit.undo` / `edit.redo`. Для запуска клипов используется другая команда `music.scene` |
| `console.gain` / `console.pan` | `route`, `value`. Для фейдера 1 означает 0 дБ, верхний предел указан в `max`. Панорама от 0 до 1 с учётом ширины. Проверяйте `pan_writable` и `width_writable` |
| `export.loudness` | Стереомастер на остановке. Измерить отрезок [`start`, `end`) в отсчётах. Как и экспорт, перед запуском сохраняет правки в рабочей копии. Аудиофайл не создаёт. Состояние в `session.status.export`, остановка через `export.cancel` |
| `export.analysis` | Последний успешный отчёт до начала следующего задания. `report.measurement` содержит `sample_dbfs`, `true_dbtp`, `integrated_lufs`, `short_lufs`, `momentary_lufs`, `range_lu`, исходный `output_db`. `graph` содержит тройки I/S/M в LUFS с равным шагом по интервалу. Нет данных — null. После изменения сессии `current=false`, повторите измерение |
| `console.master_volume` | Отдельный регулятор стереовыхода `db` от −40 до +40 дБ. Вводится абсолютный уровень, а не приращение. Остановите транспорт и снимите готовность записи. Действует только при `console.snapshot.output_post=true`. Текущий уровень — `output_db`. Отмена через `edit.undo` |
| `export.start` | Остановленная сессия. Сохраняет правки в рабочей копии. `start`, `end` в отсчётах, интервал [start, end), `format` (wav, bwf, flac, aiff, caf, w64), `bits` 16 / 24 / 32 (float), `dither` (TPDF для 16 / 24), `normalize` и `peak` от −60 до 0 дБFS, `label` до 96 байт без разделителей пути, `routes` (пустой массив для мастера или до 32 уникальных ID полос для стемов). FLAC только целочисленный. Частота сессии. Публикация в новую папку внутри `export`. При совпадении имени добавляется номер |
| `export.midi` | `start`, `end` и `label` как в export.start. Обязателен массив `routes` из 1…32 разных ID с одним MIDI-выходом каждый. На каждую полосу выдаётся отдельный файл .mid с событиями после обработки. Результат в `session.status.export`, `format` midi и `bits` 0. Прерывание через export.cancel |
| `export.cancel` | Без аргументов. Отменяет ещё не опубликованную партию. Состояние `session.status.export` (null или объект с `state` running / finished / cancelled / failed, `start`, `done`, `total`, `post`, `folder`, `files`, `reason`). Следующий запуск не удаляет прошлые файлы. На время экспорта редактирование сессии недоступно |
| `transport.punch` | `in_enabled,out_enabled` раздельно включают вход и выход только с готовыми маркерами в остановленной сессии. `music.snapshot.punch_in,punch_out`. В `session.status` поле `recording` охватывает весь запущенный локально дубль, `capturing` отражает активную запись по транспорту. Команды начала записи через MCP и Lua нет |
| `transport.set_loop`, `transport.set_punch` | `start,end` задают отдельные маркеры Ardour в отсчётах при остановке. В `music.snapshot` это `cycle,punch_range`. Задание границ не включает запись |
| `transport.loop` | `enabled=true` запускает воспроизведение петли длиной от одного блока, `false` продолжает воспроизведение вне петли |
| `transport.shuttle` | `speed` задаёт знаковый коэффициент скорости от −2 до −1/16 или от 1/16 до 2. Ноль останавливает. Действует только на линейное воспроизведение. Считывать фактическую скорость через `session.status.speed`, состояние ползунка через `workspace.status.shuttle`. Обычный пуск сохраняет исходную скорость. |
| `transport.play_range` | `start,end` проигрывает один интервал [start,end) |
| `transport.preroll` | `lead` из half, one, two, five, bar, bars. Запустить воспроизведение за 0,5, 1, 2 или 5 секунд либо за 1 или 2 такта до головки с возвратом после стопа. Только на остановленном транспорте без активной петли или диапазона. Микрофон не включается. |
| `transport.play_from` | `frame` запускает с этой позиции с возвратом после останова. Во время воспроизведения останавливает и ставит головку на `frame` |
| `transport.auto_return`, `transport.metronome` | `enabled`. Первый сохраняется в сессии, второй действует в данном процессе. В `session.status.analysis` видны `loop_play,range_play,auto_return,click` |
| `transport.panic` | Без аргументов. Штатное отключение зависших MIDI-нот |
| `transport.monitor` | `choice` задаёт общую маску прослушивания в сессии. 0 — авто, 1 — вход, 2 — диск, 3 — оба. Явный режим дорожки приоритетен. Чтение через `session.status.session_monitor`. Отмена через `edit.undo` |
| `transport.auto_input` | `enabled` меняет штатное автоматическое прослушивание. Состояние `session.status.auto_input` независимо от запуска после перехода `auto_play` |
| `console.monitor` | `route`, `choice` (0 автоматически, 1 вход, 2 диск, 3 оба), `scope` (normal, single, inverse, selection, all), `routes` (только для selection от 1 до 256 разных ID дорожек, включая route, иначе пустой массив). В `console.snapshot` доступны `monitor`, `monitor_writable` и `monitor_state` на момент обновления. Текущее состояние во время записи и воспроизведения см. в `session.status.analysis.monitoring` по ID. Не подключает порты |
| `console.mute_point` | `route`, `point` (pre, post, listen, main, surround), `enabled`. В снимке `mute_points` содержит соответствующие биты 1 / 2 / 4 / 8 / 16 |
| `console.switch` | `route`, `control` (mute или solo), `enabled`, `scope` (normal, single, inverse, selection, all, exclusive), `routes` (для selection от 1 до 256 разных ID, включая route, иначе пустой массив). Exclusive включает только solo с enabled=true. All пропускает мастер. `implicit_solo` и `implicit_mute` в снимке учитывают косвенное действие |
| `console.mute` / `console.solo` | `route`, `enabled`. Соло мастера недоступно |
| `console.safe` / `console.isolate` | `route`, `enabled`. Защита соло от переключения и собственная изоляция от солирования других каналов. Проверяйте `can_solo` |
| `console.polarity` | `route`, `enabled`, `channel` с нуля в пределах `polarity` текущей полосы |
| `console.enable` | `route`, `slot`, `enabled`. Ложь включает обход |
| `workspace.record_lead` | `lead` из того же набора. Меняет `layout.record_lead` для локальных команд предпуска. При записи `session.status.analysis.record_lead` показывает фактический запас в отсчётах, `count_in_remaining` показывает остаток музыкального отсчёта. Команды запуска и сброса самой записи доступны только в интерфейсе. |
| `workspace.record_targets` | `tracks` — упорядоченный массив уникальных ID. Пустой список снимает выбор. Для совместного дубля нужны подключённые входы, не более 8 каналов аудио и 1 дорожки MIDI. Выбор не запускает запись. В `workspace.status` поля `record_targets` и `record_target` показывают список и первую дорожку, `capture_tracks` содержит во время совместной записи пары [ID, число входов] в порядке каналов предпросмотра, ноль у MIDI. |
| `workspace.record_target` | `route` — ID доступной монодорожки, дорожки с 2–8 подключёнными аудиовходами (по одному внешнему источнику на вход), MIDI-дорожки с подключённым входом или `""` для следующего звукового дубля на новой дорожке. Выбор временный. Запуск записи только из локального интерфейса. `console.snapshot` сообщает `midi_track`, `recordable`, `record_safe`. В `workspace.status.capture_wave.channels` по очереди для каждого аудиовхода видны `start`, `end`, `skip`, `missed` предпросмотра в отсчётах, отдельно от фактической записи. В `workspace.status.midi_take` ID во время MIDI-записи, а в `midi_preview` число отображаемых и удерживаемых нот, номер прохода, число вытесненных из предпросмотра нот и до 16 последних `[начало в сэмплах, конец или null, высота, канал с нуля]`. После остановки читать `music.snapshot.clips` с `region_name`, `name` дорожки и сохранёнными нотами в тиках. |
| `console.record_safe` | `route`, `enabled` — защита дорожки от записи при остановленном транспорте. |
| `transport.record_mode` | `mode` — `layered` (верхний дубль закрывает предыдущие) или `sound_on_sound` (сумма) или `replace` (замена участка на одной MIDI-дорожке без цикла). Для записи групп, звука или циклов верните режим наложения или смешивания. Не включает запись. |
| `workspace.automation` | `route`, `mode` — `existing` (с точками), `all` (все доступные) или `hide`. Одно действие в истории вида. Независимая полоса усиления дорожки управляется отдельно |
| `workspace.fx_lane` | `route`, `slot`, `index`, `enabled`. Показать или скрыть полосу под каналом. У `slot.kind=fader` индексы 0 Фейдер, 1 Trim, 2 Mute, 3 панорама, 4 ширина. У внутреннего `send` индекс 0 для уровня. Используйте только присутствующие в `slot.controls` параметры с непустым объектом `automation`. Для них работают те же `console.curve_*`. Для фейдера это та же самая кривая, что и у `automation.snapshot` на аудиодорожке. В `console.curve_point` передавайте положение ползунка 0…1, в `automation.point` линейное усиление. Верх полосы панорамы соответствует левому краю. Режимы чтения осей связаны через Pannable. Открытые полосы в `workspace.status.lanes[route].automation`, история вида `workspace.history` |
| `workspace.follow_knob` | `enabled`. При касании регулятора в GPUI открывать его временную полосу. Проверка через `workspace.status.layout.follow_knob`. Состояние записи от этого не меняется. |
| `workspace.touch_knob` | `route, slot, index`. Перенести регулятор в начало списка последних и показать его полосу при включённом автопоказе. Без изменения значения, кривой или режима воспроизведения. В `workspace.status.touched` до 32 адресов с полями `label, effect, temporary, pinned`. Временная полоса одна, входит в `lanes` при чтении, не записывается в файл. |
| `workspace.pin_edited` | `enabled`. Закреплять временную полосу при подтверждённом изменении точек. Выключено по умолчанию. Во время записи плагина `workspace.status.pass_preview_points` показывает общее число точек предварительного отображения. Для чтения результата после остановки используйте `console.snapshot`. |
| `console.curve_values` | `route`, `slot`, `index` задают параметр, `first`, `last` и `from` — позиции существующих точек в отсчётах сессии. Интервал замкнут. Все эти точки смещаются на `at−from`. При `write=true` им присваивается `value` в **собственных единицах** контроллера, при `write=false` передайте 0, значения сохраняются. Менять порядок точек нельзя. |
| `console.curve_point` | `route`, `slot`, `index`, `from` и `at` в сэмплах, `value` от 0 до 1. Равные позиции создают или заменяют точку. Для переноса используйте фактический `from` после округления по темпу |
| `console.curve_range` | Те же адрес и `value`, `start` и `end` в сэмплах и `ramp_ms` 0…5000. Плато заменяет точки внутри. Переход на каждой стороне занимает минимум один шаг шкалы |
| `console.curve_remove` | `route`, `slot`, `index`, `from`. После удаления последней точки включается ручной режим |
| `console.curve_mode` | `route`, `slot`, `index`, `mode` из `manual`, `play`, `clear`. Правки кривой при остановленном транспорте. Отмена через `edit.undo`. В `console.snapshot` у параметра поле `automation` содержит `play`, `beats`, `step` и `points` в виде [сэмпл, доля шкалы, значение плагина]. `null` означает недоступную полосу |
| `workspace.status.plugin_picker` (поле) | Текущие `query`, `count`, индекс выбранной строки с нуля и `uri`. Вне выбора эффекта возвращает null. |
| `workspace.status.ui_frames` (поле) | До 120 последних замеров по каждому из действий `clip`, `scrub`, `rolling`, `zoom`. `frames` и `events` считают кадры и обработанные события указателя или зума. `build_ms` от входа в render до последнего элемента сцены, `interval_ms` между началами соседних кадров того же действия, без пауз от 250 мс. Пары [медиана, 95-й процентиль] или null при нехватке данных. Затраты GPU и момент вывода на экран измеряются отдельно. |
| `workspace.status.waveform_reuse` (поле) | Внутри результата `workspace.status` поля `exact` и `preview` показывают число возвратов к точным пикам из кэша и временных подстановок более широкого вида. Временный вид нельзя использовать для измерений. `waveform_jobs` считает заказы фонового расчёта. |
| `workspace.metering` | Все поля обязательны. `hold_ms` 0/1600/4000/8000, `falloff_tenths` 0/66/86/120/133/200/320 (десятые дБ/с), `lineup` и `din` −24/−20/−18/−15, `vu` −2/0/4/8, `threshold_tenths` от −100 до 0. Типы `master`, `track`, `bus` из console.meter_type для новых объектов. Состояние в workspace.status.metering. Перед обратной передачей исключите служебные поля pending и error. История workspace.history |
| `clip.loudness` | `tracks`, `regions` и `ranges` по правилам спектра ниже. Запрошенные диапазоны на каждой дорожке дают отдельные результаты, до 8 суммарно. Моно или стерео. `graphs:false` возвращает имя, границы в отсчётах, число каналов и уровни. При `true` дополнительно возвращаются 800 знаковых пар min/max на канал в `peaks`, номера колонок истинных пиков в `overs`, гистограмма и `spectrum_hex` 800×200 по строкам сверху вниз. Две шестнадцатеричные цифры на точку, 00 соответствует полу −120 дБ, ff соответствует 0 дБ. `freq_y` даёт высоты для 50, 100, 500, 1000, 5000, 10000 Гц. |
| `workspace.loudness_view` | `visible`, `refresh`, `tab` (0…7), `logarithmic`, `rectified`. После открытия ждите `workspace.status.loudness_view.visible && !busy`, проверяйте `error` и `stale`. Строки `rows` содержат `levels` и `checks` (−1 тише, 0 в пределах, 1 выше, null если данных недостаточно). F5 измеряет текущее выделение заново. |
| `clip.spectrum` | `tracks` (1…8 ID аудиодорожек), `regions` (до 8 ID) и `ranges` (до 32 упорядоченных непересекающихся интервалов в отсчётах, конец не включён). Заполните ровно один из двух последних списков. Ответ содержит revision, rate, size и rows с полями track, region, name, windows, min, mean, max. Частота ячейки k равна k × rate / size, индекс от нуля. Данные в десятых дБ, до пропорциональной коррекции |
| `workspace.spectral_view` | `visible`, `refresh`, `fit`, `bands`, `pink` и `hidden` (индексы скрытых кривых от нуля). Первое открытие или refresh запрашивает расчёт по текущему выделению. В workspace.status.spectral_view проверяйте busy, error, generation и stale |
| `workspace.rta` | `visible`, `routes` (0…7 разных ID полос со звуком, мастер добавляется автоматически, всего до 16 каналов), `speed` rapid/fast/moderate/slow/noise, `warp` bark/medium/high и `pause`. Для заморозки требуется готовый кадр с теми же настройками. Фактическое состояние окна, pending, ready, error и номер seq в workspace.status.rta |
| `workspace.rta_frame` | Без параметров. Если есть кадр, возвращает номер seq, признак pause, массив частот hz и объект tenths, где ключи соответствуют ID полос, а значения содержат уровни в десятых дБ с коррекцией на розовый шум. Шкала не предназначена для измерения пиков dBFS |
| `console.keyboard_link` | `route`, `channel` (вход с нуля), `enabled`. Внутренний порт виртуальной клавиатуры, доступна отмена. Требуется остановка, отпущенные ноты и педаль. |
| `workspace.keyboard` | `visible`, `channel` 1…16, `octave` −1…7, `span` 2…11, `velocity` 1…127, `transpose` −12…12. Мониторинг и подключение включаются отдельно. Состояние, звучащие ноты и внутренние соединения [ID полосы, номер входа с нуля] в `workspace.status.keyboard`. |
| `workspace.key` | `note` 0…127 до транспозиции, `velocity` 1…127 для нажатия, 0 для отпускания. Режим живого исполнения, без вставки нот в регионы. |
| `workspace.key_control`, `workspace.key_panic` | Для первой команды `controller` 0…127 и `value` 0…127 либо специальный номер 128 для pitch bend со значением 0…16383. Вторая команда без аргументов отпускает ноты и сбрасывает контроллеры. |
| `workspace.midi_log` | `visible`, `route` (пустая строка для клавиатуры), `input`, `channel` (порт с нуля), `enabled`, `decimal`, `delta`, `follow`, `lines` (20…2000). Изменение порта очищает список. Состояние в `workspace.status.midi_log`. |
| `workspace.midi_view` | Фильтр открытого журнала. Тип `kind` — `all`, `notes`, `cc`, `pressure`, `pitch`, `program`, `sysex` или `system`. Номер MIDI-канала `channel` от 0 до 15 или −1 для всех. Для `sysex` и `system` передайте −1. Снимок `workspace.status().midi_log` показывает `kind`, `midi_channel`, число видимых событий `shown` и полный размер `count`. Запись, воспроизведение и `workspace.midi_events` сохраняют все события независимо от фильтра. |
| `workspace.midi_events`, `workspace.midi_clear` | Без параметров. События открытого журнала в порядке получения [отсчёт часов движка, длина сообщения, до 256 первых байт, до 16 со старым хостом]. В dropped число пропущенных при переполнении кольца. Вторая команда очищает журнал. |
| `workspace.recorder` | На странице `recorder` задаёт `filter` (all, audio, midi), `index` входа от 0, для all передать 0. `compact` сворачивает историю уровней, `journal` открывает журнал реплик при наличии субтитров и достаточной ширине окна |
| `workspace.input_levels` | Пока открыта F9, возвращает номер обновления `frame`, оценку `remaining_seconds` либо null, ID видимых дорожек `tracks`, аудио и MIDI по индексам. В каждой записи `ready`, число подключённых дорожек и признак фильтра. Для аудио `db`, `peak_db`, для MIDI маска `activity` из 17 бит. При `ready=true` и `db=null` уровень ниже порога. Без имён физических портов и отсчётов |
| `workspace.reset_inputs` | Сбрасывает пики входов на F9 без изменения истории |
| `workspace.plugin_response` | `route`, `slot`, `visible`, `phase`, `range_db` (6, 12, 15, 24, 36, 64), `signal` (off, ratio, input, output, input40, output40). Развернуть частотный анализ в регуляторах хоста или свернуть его. Один активный экземпляр. Без изменения истории сессии. Статус в workspace.status.plugin_response. |
| `workspace.response_frame` | `route`, `slot`. Последний кадр открытого анализатора. Когда ready, поля rate (Гц), latency (отсчёты), enabled, impulse (Гц, дБ, градусы), live (Гц, дБ на входе и на выходе). Частоты соответствуют столбцам графика. В live нет визуальной поправки +40 дБ. Массив пуст при выключенном или ещё не готовом сборе. Вызов не запускает сбор аудио и не возвращает PCM. |
| `workspace.plugin_load` | `visible`, `sort` (route, peak, mean). Замеры DSP отдельных вставок. Порядок по каналу либо по возрастанию максимума или среднего. Состояние в `workspace.status.plugin_load`, включая ready, paused, sequence и resets. |
| `workspace.load_frame` | Последний полный замер при открытом окне. cycle_us, sequence, rows. В каждой строке route, track, slot, name, enabled и us (минимум, максимум, среднее, стандартное отклонение в мкс, либо null при нехватке данных). |
| `workspace.reset_load` | `slot` — ID вставки или пустая строка для сброса всех показаний. Не меняет историю. Сброс асинхронный. |
| `workspace.window` | `name` (clock, transport или locations), `visible`. Отдельное плавающее окно. Состояние в `workspace.status.windows[name]`. Дождитесь visible с pending=false, прежде чем отправлять жесты. Открытие окна само по себе не запускает транспорт. |
| `workspace.big_clock` | `mode` (timecode, bbt, minutes, seconds, samples). Независимый режим большого счётчика. Его показания доступны в `workspace.status.windows.clock.text`, пока он открыт. |
| `session.option` → `music.snapshot().properties.meterbridge` | Для панели Alt+B используйте ключи `bridge_midi`, `bridge_busses`, `bridge_master`, `bridge_rec`, `bridge_mute`, `bridge_solo`, `bridge_monitor`, `bridge_fader`, `bridge_name`. В ответе поля без префикса `bridge_`. Эти настройки управляют видимостью элементов в отдельном окне. Сами переключатели и регуляторы используют прежние команды микшера |
| `workspace.meterbridge` | `visible` открывает и закрывает отдельную панель уровней. В `workspace.status.meterbridge` поле `visible` показывает фактическое состояние, `pending` отмечает незавершённое открытие или закрытие. Входы и готовность записи не меняются |
| `workspace.connections` | `enabled`, `sources`, `targets`, `row`, `column`. Открыть или закрыть матрицу, выбрать ячейку с нулевой нумерацией. Для пустой оси указать 0. Банки `tracks`, `buses`, `devices`, `apps`. Хотя бы одна ось должна быть внутренней. В `workspace.status.connections` есть `sources_list`, `targets_list`, индексы и `connected` (null у недоступной пары). Команда меняет только вид. Для внутренних соединений есть `console.patch`. Внешние меняются локально. |
| `workspace.midi_connections` | Те же поля, что у `workspace.connections`, только MIDI-порты. В результате `connections.midi` равно true. При выборе аудиоматрицы оно равно false. |
| `workspace.editor_view` | `slot` от 1 до 12 и `action` из `save`, `recall`, `clear`. Поле `editor_views` в `workspace.status` перечисляет занятые позиции, начало, охват и верхнюю дорожку. Восстановление не двигает транспорт, Ctrl+Alt+Z и `workspace.history` возвращают прежнюю позицию. Параметры `summary` и `vertical_summary` команды `workspace.panel` включают независимые обзоры внизу и справа. |
| `workspace.summary_height` | `height` от 21 до 240 в логических пикселях. В тесном окне обзор временно уменьшается. Поле `summary` в `workspace.status` после отрисовки содержит фактические `[x,y,ширина,высота]` или `null` при скрытом обзоре. |
| `workspace.mini_timeline` | `seconds` выбирает 30, 60, 120, 300, 600 или 1200 с на навигационной шкале вокруг головки, без изменения транспорта и масштаба редактора. Текущее значение в `workspace.status.layout.mini_seconds` |
| `workspace.zoom_focus` | `mode` принимает `left`, `right`, `center`, `playhead`, `mouse`, `edit`. Меняет точку привязки масштаба в `layout.zoom_focus`. |
| `workspace.navigate` | `action` принимает `in`, `out`, `all`, `selection`, `toggle`, `up`, `down`, `forward`, `back`, `screen_forward`, `screen_back`. Последние две команды перемещают вид на целую ширину экрана, `forward` и `back` на три четверти. Прокрутка не меняет транспорт. Для `selection` нужны выбранные области или диапазон. Поля `start`, `span`, `previous_zoom`, `scroll_row` и `scroll_offset` проверяются через `workspace.status` после отрисовки. |
| `workspace.find_route` | `query`, `row`, `action`. Поиск `search` по части имени дорожки или шины, начиная с нулевой строки. Ответ `workspace.status.finder` содержит строку поиска, индекс и упорядоченные ID в `matches`. Команда `reveal` показывает совпадение с заданным номером в редакторе и при необходимости возвращает скрытую полосу. Выделение и транспорт прежние. `cancel` закрывает поиск. |
| `workspace.track_layout` | `mode` принимает `grow`, `shrink`, `reset`, `fit`, `hide`. Изменить высоту выбранных дорожек, сбросить, уместить в редакторе или скрыть одним шагом. Состояние в `workspace.status.lanes`, отмена через `workspace.history`. |
| `workspace.editor_mode` | `uri`, `mode`. С пустым URI выбрать `native` или `generic` для двойного щелчка по вставкам. Для конкретного LV2 из комплекта можно также выбрать `default`, чтобы убрать исключение. `workspace.status.editor_mode` возвращает `default`, словарь `overrides` по URI и `external_enabled` (включены ли внешние окна в клиенте). Отмена через `workspace.history`. Текущие окна не закрываются. |
| `workspace.plugin_manager` | `enabled`, `query` (0…96), `filter` из `all`, `favorites`, `hidden`, `used`, `native`, `generic`, `sidechain`. Открыть, отфильтровать или закрыть таблицу доступных LV2. В `workspace.status.plugin_manager.results` возвращаются URI, поддержка отдельного окна, категория, число вставок в полосах (без регионов). |
| `workspace.hidden_plugin` | `uri`, `enabled`. Управляет видимостью нового эффекта в списках вставок дорожки, шины и области. Скрытие снимает звезду. Добавление в избранное возвращает видимость. Отмена через `workspace.history`. Массив `workspace.status.hidden_plugins` содержит URI. Существующие экземпляры, доступ через `console.insert` и сигнал не меняются. |
| `workspace.inline_controls` | `route`, `slot`, `display`, `ports`. Показать выбранные регуляторы в полосе канала. Индексы входных портов из `console.snapshot`, без повторов, до 512. График включается отдельно. `display=true, ports=[]` возвращает исходный вид. Состояние в `workspace.status.lanes[route].inserts[slot]`, отмена через `workspace.history`. `console.snapshot` сообщает о поддержке встроенного графика во вставке через `inline_display`. В `workspace.status.inline_updates` доступны количество видимых графиков `visible`, размер кэша `cached`, счётчики запросов `requests` и принятых кадров `frames`, объёмы принятых данных с Base64 `bytes` и пикселей `bgra_bytes`. Внутренний запрос `console.inline` обновляет до трёх видимых вставок за раз. Пиксели остаются внутри приложения. |
| `workspace.native_editor` | `route`, `slot`, `enabled`. Открыть или закрыть отдельное окно X11 (LSP, Calf, EQ10Q LV2 или индексированные RNNoise и LSP VST3) существующей вставки. `workspace.status.native_editors` перечисляет отдельные окна с полями `route`, `slot`, `uri`, `ready`. `workspace.status.native_editor` указывает на последнее запрошенное из открытых окон. Повторный запрос поднимает окно, а `enabled:false` закрывает только эту вставку. Поле `meter_packets` считает переданные обновления, `ports` содержит последние пары номера порта и значения для выходов и автоматизированных входов. Для LSP LV2 поле `graph_packets` считает сетки, принятые самим редактором. Для LSP VST3 в этот счётчик входят Mesh и Meters. Поле `skipped_packets` отражает сбои пересылки из GPUI, в него не входит объединение обновлений в хосте. Результаты промежуточных вычислений одного графика между двумя обновлениями отбрасываются до пересылки. Предел в восемь окон общий с универсальными панелями. Правка входов использует `console.values` и общую историю. |
| `workspace.plugin` | `route`, `slot`, `enabled`, `query`. Открыть или закрыть универсальную панель конкретного экземпляра. Пустая строка снимает фильтр. `workspace.status.plugins` содержит все панели от дальней к передней с раздельными полями `route`, `slot`, `query`, `position` (координаты до ограничения краями экрана), `ports`, `editing` и `presets`. Передняя панель доступна также в `workspace.status.plugin`. Предел в 8 редакторов общий для панелей и внешних окон. Переключение между видами редактора относится к одной вставке. |
| `console.value` | `route`, `slot`, `index`, `value` в единицах порта. Сверяйте `min`, `max`, `integer`, `toggle`, `writable`. Для сброса передайте `normal`. Форматированная подпись в `display`. Отмена через `edit.undo` |
| `console.presets` | `route`, `slot`. Для вставки перечисляет настройки из комплекта и профиля. `active` означает совпадение всех перечисленных входных портов, `user` отличает собственные наборы. `writable`, `undo`, `redo` относятся к библиотеке данного URI в профиле. |
| `console.preset` | `route`, `slot`, `action`, `name`, `new_name`. Применение `apply` даёт один шаг `edit.undo` при изменении значений. Действия `save`, `update`, `rename`, `delete` записывают настройки в профиль. `undo` и `redo` меняют только его библиотеку для данного URI. Имя до 64 знаков, новое имя только для `rename`, неиспользуемые поля строк передаются пустыми. |
| `console.values` | `route`, `slot`, `indices`, `values`. Параллельные списки от 1 до 512 портов и их числовых значений. Индексы входных портов уникальны. При недопустимом значении или защищённой автоматизации отклоняется вся правка. Одно действие в истории на весь набор. В `console.snapshot` поле `meters` содержит названия и пределы выходных портов, в `workspace.status.plugin.ports` доступны их текущие показания для открытой панели. |
| `console.parameter` | `route`, `slot`, `index` из списка `controls`, `value` от 0 до 1 в шкале интерфейса. Текущее значение в этой шкале возвращается как `unit` |
| `console.group` | `group` — пустая строка для создания или существующий ID для редактирования. Передайте все `tracks`, `name`, `rgb`, и логические `active`, `gain`, `relative`, `mute`, `solo`, `select`, `color`. Состав меняется на остановленном транспорте. Канал не может состоять в двух группах. Список доступен в `console.snapshot.groups` |
| `console.vca_create` | `name` (например, `VCA %n`), `count` 1…16. На остановке добавить VCA без сигнальных портов. В `console.snapshot.vcas` видны номер, ID вида `vca:1`, эффективный линейный уровень, собственные и унаследованные переключатели и прямые участники `members` |
| `console.vca_assign` | `route` — ID дорожки, шины или дочернего VCA. `number` — номер родителя, `enabled` — назначить или снять. При `number=0, enabled=false` снять все назначения. Повторный путь через другой VCA влияет на уровень дополнительно. Циклы запрещены |
| `console.vca_gain` | `number`, `value` — желаемый итоговый линейный уровень ведущего с учётом его родителей, 1 даёт 0 дБ |
| `console.vca_mute`, `console.vca_solo` | `number`, `enabled`. Управляют собственными переключателями ведущего |
| `console.vca_rename`, `console.vca_remove` | `number`. Для переименования ещё `name`. Удаление на остановке при `removable=true`, отмена возвращает номер и идентификаторы регуляторов |
| `console.ungroup` | `group` — ID. Расформировать на остановке, оставив дорожки и параметры на месте. Группы с подгруппами или VCA защищены |
| `console.reorder` | `tracks` — от 1 до 256 разных ID, включая шины. Для `mode` = `up` или `down` шаг на одну позицию, `target` — пустая строка. Для `before` и `after` укажите в `target` ID другой полосы. Сохраняется порядок выбранных дорожек в сессии. Мастер закреплён |
| `console.color` | `route`, `rgb` — целое от 0 до 16777215, без альфа-канала |
| `console.comment` | `route`, `text` — текст до 16384 байт UTF-8, разрешены табуляция и перевод строки LF. Пустая строка очищает комментарий |
| `console.rename` | `route`, `name`. Новое имя дорожки или шины |
| `console.midi_patch` | `route`, `out`, `target`, `in`, `enabled`. Индексы по MIDI-портам с нуля независимо от номеров аудиопортов. `console.snapshot` возвращает `midi_inputs`, `midi_outputs` и внутренние соединения `midi_patch`. Самоподключение и циклы недопустимы. |
| `console.patch_bank` | Группа из `count` последовательных связей (1–32) от `route`, `out` к `target`, `in`. Для `type` выберите `audio` или `midi`. `mode` со значением `add` или `remove` требует пустую строку `old_target` и `old_in=0`. Для `replace` укажите прежнюю полосу и номер её первого входа. Прочие ответвления сохраняются. Допустимо при воспроизведении. Один шаг истории. |
| `console.patch` | `route` и `out` задают источник, `target` и `in` задают приёмник. Индексы от нуля. `enabled` соединяет или разъединяет. Текущие внутренние связи перечислены в `patch` исходной полосы по три значения `[out,target,in]`. Внешние порты доступны только из локального окна |
| `workspace.favorite` | `uri`, `enabled`. Избранное в окне. Читать `workspace.status.favorites`, отменять через `workspace.history` |
| `console.pin` | `route`, `slot`, `instance`, `path`, `pin`, `channel`, `enabled`. Индексы от нуля. Для `in` пин получает вход полосы, за основными входами идут входы боковой цепи. Для `out` пин ведёт на выход полосы. Для `thru` задайте `instance=0`, `pin` равен выходу, `channel` равен входу. У выхода один источник. |
| `console.scene_link` | Соединить внутренний `Scene out` с MIDI-входом полосы `route` при `enabled=true` или снять связь при `false`. Здесь `channel` — номер входного порта с нуля. Остановите транспорт. В `console.snapshot().strips[].scene_inputs` перечислены связанные входы. Мониторинг и внешние подключения не меняются. |
| `console.midi_chase` | `route`, `enabled`. На остановленной MIDI-дорожке разрешить новый Note On при переходе в середину ноты. Снимите готовность к записи и отпустите клавиши. В `console.snapshot.strips[].midi_chase` поле `enabled` хранится в сессии, `available` показывает глобальное разрешение движка только для чтения. Для применения смените позицию. |
| `console.midi_filter` | Фильтр каналов MIDI-дорожки до записи (input) или для клипов перед инструментом (playback). Передайте route, source, mode и mask. Биты 0…15 соответствуют каналам 1…16. Режим all принимает 65535, filter пропускает указанные каналы (0 глушит все), force переводит на один выбранный бит. Остановите транспорт, снимите готовность к записи и отпустите клавиши. Обе настройки доступны в midi_filter полосы. |
| `console.instrument` | Замена встроенного инструмента на остановленной MIDI-дорожке. Укажите `route`, `slot`, `instrument` и `outputs`. Для `octet` требуется 16, для `reasonable` — 2. Сохраняет первую пару. При переходе на стерео сначала отключите выходы 3–16. Ручная карта следующей вставки и посылы блокируют замену. Один шаг Undo. |
| `console.soundfont` | Требует одноимённой возможности в `hello.ops`. Передайте `route`, текущий `slot` и `file`, например `Lab.sf2` из `music.snapshot.soundfonts`. Принимается только имя файла до 200 байт в `Import` частной сессии. На остановке ACE Fluid Synth заменяет стереоинструмент Reasonable или Fluid. При ручной карте сначала восстановите штатную схему. Для следующей команды заново получите `id` слота из `console.snapshot`. Поле `soundfont` хранит имя банка, `soundfont_missing` предупреждает о потере копии. Для замены можно повторить эту команду или вызвать `console.instrument` с `instrument="reasonable"` и `outputs=2`. Для параметров инструмента служат `controls`, `console.value` и `console.parameter`. |
| `console.pin_wire` | Поля `console.pin` и обязательный `type` со значением `audio` или `midi`. Типы адресуются раздельно, в том числе у инструментов. При включении выходного пина предыдущий источник этого выхода отключается. Неявный сквозной MIDI 0 → 0 защищён. |
| `console.pin_map` | Заменяет все связи одного типа за один шаг истории. Передайте `route`, `slot`, `type`, текущее число `instances`, массивы `incoming` и `outgoing` по экземплярам в порядке локальных пинов, `thru` по выходам полосы. Каналы с нуля, свободное место задаётся числом −1. Другой тип сохраняется. При неверной длине, недоступном буфере, занятом выходе или устаревшем хосте команда отклоняется. |
| `console.pin_count` | `route`, `slot`, `count`. Ноль возвращает автоконфигурацию, 1…64 включает ручной режим. До 512 аудио- и MIDI-пинов на вставку в сумме. Схема должна быть совместима с маршрутом и плагином. |
| `console.pin_memory` | Поля route, slot, bank (0–2), mode (store, replace, recall, erase). На остановке сохраните обе карты, число экземпляров и ручной режим. Для перезаписи занятой ячейки явно укажите replace. Состояние каждой ячейки видно в pins.memory. Несовместимые входы, выходы или детекторы блокируют восстановление. Подключения оборудования, посылы и параметры обработки в снимок не входят. |
| `console.pin_default` | `route`, `slot`. Восстановить штатную разводку, сохраняя число экземпляров. |
| console.pan_bypass | route, enabled. На остановке включить прямую передачу 1:1 в обход панорамы для 3–32 каналов одной ширины. На полосе видно состояние pan_bypass. |
| `console.output_count` | На остановке измените число выходов звуковой полосы на один. Поля route, count (новая ширина 1–32). Требуется гибкий режим. Добавленный выход остаётся свободным. Удаление невозможно при соединении, сохранённом назначении или недостатке каналов после последнего процессора. |
| `console.strict_io` | На остановке переключите Strict I/O для всей полосы. Поля route, enabled. Нужны автоматические моно- или стереоэффекты, без ручных связей, инструментов и боковых цепей. Выход полосы и вход мастера должны быть стерео. Состояние видно во всех pins.strict. |
| `console.pin_ports` | На остановке измените число аудиовходов боковой цепи на один. Поля route, slot, count. Новое число от 1 до 64. Нельзя убрать занятый порт или порт с сохранённой меткой. |
| `console.pin_sidechain` | `route`, `slot`, `enabled`. Добавить стандартные порты боковой цепи или убрать их после отключения всех источников. |
| `console.pin_key` | `route`, `slot`, `source`. На одном автоматическом экземпляре с одним или двумя аудиовходами детектора добавляет боковую цепь и отдельный посыл до фейдера на каждый её порт. Все аудиоканалы посыла сводятся на соответствующий вход. При занятости любого порта, ручной разводке или обратной связи операция отклоняется. Параметры детектора не меняются. Отмена возвращает исходную карту и наличие боковой цепи. |
| `console.pin_mix` | На остановке добавить посыл с другой полосы на вход, где уже есть один или несколько посылов. Поля совпадают с `console.pin_send`. Повторный источник и вход с прямой или внешней связью отклоняются. Количество внешних подключений видно в `pins.external_count`. Имена и управление доступны только локально. |
| `console.pin_send` | `route`, `slot`, `in` задают свободный вход боковой цепи получателя. `source` задаёт дорожку, с которой посылаются все аудиоканалы до фейдера. Пара идентификаторов источника и посыла доступна в `pins.keys[in]`. Для уровня, положения, обхода и удаления используйте `console.send_*` на полосе источника. |
| `console.pin_patch` | `route`, `slot`, `in` у получателя, `source` и `out` у отправителя, `enabled`. Прямое подключение выхода маршрута. Текущие пары отправитель/выход в `pins.sc[in]`. Индекс `in` от нуля внутри боковой цепи. |
| `console.alias` | `route`, `slot`, `name`. Подпись экземпляра в проекте, пустая строка сбрасывает. Читать `alias` рядом с исходными `name` и `uri`, отменять через `edit.undo` |
| `console.insert` | `route`, `uri` из `console.snapshot.effects` (например `urn:ardour:a-eq`), `post`. Истина ставит после фейдера, ложь до |
| `console.clone` | `route` полосы назначения, `slot` исходного эффекта и `post`. Копирует значения, шкалу времени, точки и режим автоматизации в независимый экземпляр |
| `console.remove` | `route`, `slot`. Удаляет эффект без боковой цепи, сохраняя состояние для отмены |
| `console.insert_chain` | `route`, `uris` из `console.snapshot.effects`, `target`. Вставить 1…16 эффектов в указанном порядке перед процессором с этим ID или в конец полосы (`end`). Повторы разрешены. Транспорт должен стоять. Одна ревизия, отмена через `edit.undo`. Черновик виден в `workspace.status.plugin_picker` с `uris`, `selected`, `post` и `pending`. |
| `console.insert_at` | `route`, `uri` из каталога, `target`. Поставить перед указанной вставкой или фейдером по ID. Значение `end` означает конец цепочки |
| `console.clone_at` | `route` полосы назначения, `slot` исходного эффекта и `target`. Копирует параметры и автоматизацию в новую вставку перед целью либо в конец |
| `console.place` | `route`, `slot`, `target`. Переставить эффект перед целью или в конец одним шагом с сохранением ID. Между исходным и новым местом допустимы только совместимые эффекты и фейдер |
| `console.move` | `route`, `slot`, `before`. Истина перемещает на одну позицию к началу, ложь к концу. Остановите транспорт |

Ответы `session.status` и `workspace.status` содержат `revision` снимка движка. Перед зависимым жестом дождитесь в окне ревизии, возвращённой правкой. Настройки времени находятся в `workspace.status.layout.timing`. Пример [reference.lua](../../tools/lab/engine/reference.lua) настраивает вид Studio.

Вызов `./run.sh --gpui --cut --mcp` открывает готовую секвенцию. В режиме чтения доступна `video.snapshot`. Собственные пути к медиа передаются локально при запуске. Для проверки через Lua выполните `./run.sh --gpui --cut --lua монтаж.lua` со следующим файлом.

```lua
local before = daw.video.snapshot({})
daw.transport.seek({frame=before.rate})
daw.video.step({forward=true})
local split = daw.video.edit({edit="split"})
assert(#split.video == #before.video + 1)
local restored = daw.video.edit({edit="undo"})
return #restored.video
```

Пример Lua для `./run.sh --gpui --workspace --lua показ.lua`. Он выбирает канал и открывает устройства рядом с видеомонитором. Скрипт меняет только вид.

```lua
local desk = daw.console.snapshot({})
for _, strip in ipairs(desk.strips) do
    if strip.name == "Ника" then
        daw.workspace.select({route = strip.id})
    end
end
daw.workspace.show({page = "split"})
daw.workspace.panel({panel = "devices", enabled = true})
daw.workspace.panel({panel = "video", enabled = true})
return daw.workspace.status({})
```

## Группа нот

В **F8** выбор возвращается в `workspace.status({}).piano`. В нём есть `clip`, `notes`, размер шага в тиках `step`, номер страницы от нуля `page`, нижняя нота `bottom`, признак копирования `copy` и временные строки `preview`. События в `music.snapshot` меняются только при отпускании кнопки.

Вызов `music.notes` получает строковый `clip`, режим `mode` из `change`, `copy`, `remove`, `insert`, `voicing` и два массива `before`, `after`. Каждая строка имеет вид `[тик, высота, длина, атака, канал, отпускание]`. Счёт от начала региона с точностью 1920 тиков в четверти, канал 0–15. Берите исходные строки целиком из снимка. Каждой ноте соответствует результат на той же позиции с прежней силой отпускания. Для удаления передайте пустой `after`. Ограничения на размер составляют 1024 ноты и 64 КиБ на всё сообщение в движок. Запись и транспорт должны быть остановлены. Одна команда входит в историю одним шагом.

Пример Lua повышает на полтона выделенные в F8 ноты. В скрипте запуска можно взять `daw.music.snapshot({}).clips[1]` вместо выделения и явно выбрать нужные строки.

```lua
local p = daw.workspace.status({}).piano
assert(p and #p.notes > 0)
local changes = {}
for i, n in ipairs(p.notes) do
    assert(n[2] < 127)
    changes[i] = {n[1], n[2]+1, n[3], n[4], n[5], n[6]}
end
return daw.music.notes({clip=p.clip, mode="change", before=p.notes, after=changes})
```

Команда отклоняет весь пакет при устаревшей ноте, выходе за границу или пересечении с событием той же высоты и канала, в том числе за обрезанным краем. Источник у связанных регионов общий.

### Квантизация и аккорды

В снимке `music.snapshot` для каждого клипа `cc` содержит строки `[tick,controller,value,channel]`, `expression` — `[tick,kind,value,channel,key]`, `programs` — `[tick,bank_msb,bank_lsb,program,channel]`. Два последних массива могут отсутствовать, когда пусты. Время относительно клипа в тиках, 1920 на четверть. Каналы в API от 0 до 15. Выбор полос виден в `workspace.status().piano.lanes`, текущий канал — в `piano.channel`.

Команда `music.expression` принимает `clip`, `tick`, `channel`, `kind`, `key` и `value`. Для `pitch` используйте `key=-1` и значение 0…16383 с центром 8192. Для `pressure` задайте `key=-1` и 0…127. Для `poly` укажите клавишу и значение в диапазоне 0…127. Удаление выполняется через `value=-1`.

Команда `music.midnam` читает установленные описания при остановленном транспорте. Пустые строки `model` и `mode`, `channel` 0…15 и значения `bank` и `program` равные −1 дают список `models` из пар [производитель, модель]. Передайте точное имя модели, режим (пусто для первого), банк 0…16383 и программу 0…127 или −1 для первого доступного значения. Списки `banks`, `programs`, `controls` и `notes` содержат пары [номер, имя] для выбранного канала. Банк равен 128×MSB+LSB. Для поиска по всем банкам используйте `patches` с рядами [банк, номер программы, имя, группа].

Команда `music.program` принимает `clip`, `tick`, `channel`, `bank_msb`, `bank_lsb` и `program`. Байты банка и программа от 0 до 127, для удаления всей тройки используйте `program=-1`. Отдельная запись CC0 и CC32 через `music.cc` запрещена, потому что при чтении MIDI Ardour объединяет их с программой. Для остальных контроллеров 1…119 используйте `music.cc`.

Обе новые операции требуют одноимённой возможности `hello.ops`. Остановите транспорт и снимите готовность к записи. Изменения попадают в общий источник связанных клипов. Пример для второго канала в Lua

```lua
daw.music.expression({clip="820", tick=960, channel=1, kind="pitch", key=-1, value=10001})
return daw.music.program({clip="820", tick=720, channel=1, bank_msb=5, bank_lsb=6, program=7})
```

### Паттерны сессии

`music.snapshot({}).patterns` содержит восемь банков. В протоколе банки нумеруются 0…7, в массиве Lua индекс начинается с 1. Пустой массив означает свободный банк. Хост с другой версией формата сохраняет незнакомый банк и возвращает `null` для него.

`music.pattern_store` сверяет точный `before` и сохраняет `after`. До восьми рядов в банке. В каждом ряду ровно 52 числа. Первые четыре — нота 0…127, канал 0…15, цикл 1…16, шаг 120, 240, 480, 960 или 1920 тиков. Далее идут 16 троек из силы 0…127, длины 1…100 процентов и добавки акцента 0…127. Нулевая сила задаёт паузу. Ячейки за концом цикла сохраняются.

`music.sequence` вставляет в регион до 32 разделов `[банк, длина в тиках, повторы]` за одну отменяемую операцию. Повторы 1…256, `tick` от начала целевого клипа. Фаза рядов сбрасывается в начале каждого повтора. Длина ноты округляется до ближайшего тика. Для партии сохраняются ноты, дальнейшая правка банка на них не влияет. При пересечении с существующей нотой, обрезке или превышении лимита 1024 нот отклоняется вся операция.

Пример для свободного банка A и пустого текущего клипа длиной от 30 720 тиков в F8.

```lua
local clip = daw.workspace.status({}).piano.clip
local function row(key, channel, cycle)
    local r = {key, channel, cycle, 120}
    for i = 1,16 do
        table.insert(r, i == 1 and 90 or 0)
        table.insert(r, 75)
        table.insert(r, 0)
    end
    return r
end
daw.music.pattern_store({bank=0, before={}, after={row(36,9,16), row(24,0,15)}})
return daw.music.sequence({clip=clip, tick=0, sections={{0,30720,1}}})
```

### Группы и пошаговый ввод

Для вставки группы нот `music.notes` с `mode="insert"` принимает пустой `before` и от 1 до 1024 строк `after`. Каждая строка задаёт тик, высоту, длительность, силу нажатия, канал 0…15 и скорость отпускания. Режим требует возможности `music.note_insert` у хоста. Наложение одинаковых нот на одном канале, включая скрытые обрезкой ноты, или выход за пределы клипа отменяет вставку целиком.

В **F8** при остановке `workspace.step_entry` управляет пошаговым вводом. Передайте `clip`, `action="configure"`, `tick` относительно начала текущего региона, `denominator` из 1, 2, 4, 8, 16, 32, 64, `shape` из `straight`, `dotted`, `triplet` и логический `chord`. Дождитесь `workspace.status({}).piano.step_entry.ready`. Источник событий — вход MIDI-дорожки, включая подключённую экранную клавиатуру. Учитывается фильтр входа. Для аккорда шаг завершается при отпускании последней клавиши.

Для `rest`, `tie`, `bar` и `stop` передайте с новым `action` те же пять полей из текущего состояния шага. При `pending > 0` дождитесь подтверждения хоста, при `held > 0` отпустите клавиши. `length` и `tick` измеряются в тиках при 1920 PPQN. Переход `bar` доступен при постоянном размере и темпе. Состояние курсора локально, изменения нот используют тот же `music.notes` с историей.

Команда `workspace.piano_selection` принимает `clip`, массив точных строк `notes` и флаг `tools` для инспектора F8. Пустой массив снимает выделение. При несовпадении активного региона или данных ноты текущий выбор сохраняется. В `workspace.status({}).piano.tools` возвращаются состояние панели, сеток, порога, силы и свинга.

Для голосов MPE используйте `music.mpe` с полями `clip`, `before`, `after`, `mode` и `zone`. Формат строк совпадает с `music.notes`. Зона `lower` допускает каналы 1–15 в протоколе, `upper` допускает 0–14. Режимы `change`, `copy` и `remove` переносят, копируют или удаляют бендер, давление, CC74 и полифоническое давление совпадающей клавиши внутри полуоткрытого интервала ноты. В режиме `insert` передайте пустой `before`. Для `remove` пустым должен быть `after`. Для квантизации используйте `music.mpe_quantize` с теми же полями, что у `music.quantize`, плюс `zone`.

В примере нота переносится на другой канал с удвоением длины. Точка давления клавиши 60 в тике 1320 перейдёт к клавише 62 в тике 2640.

```lua
return daw.music.mpe({clip="820",zone="lower",mode="change",
    before={{960,60,720,92,1,55}},after={{1920,62,1440,92,2,55}}})
```

Изменения затрагивают все связанные повторы. Команда не меняет устройство и не передаёт RPN. При совпадении голосов на одном канале, занятом назначении, невозможности сохранить интерполяцию или разрешение точек правка отклоняется целиком. Новые полосы бендера, давления и CC74 создаются с дискретной передачей, как при записи MIDI. Существующие кривые сохраняют режим. Состояние редактора доступно в `workspace.status().piano` через `mpe`, `solo_channel` и `channel_colors`.

Команда `music.quantize` принимает точные строки в `before`. Включите хотя бы одну из привязок `start` и `end`. Задайте оба шага `start_grid`, `end_grid` от 1 до 1920 тиков, `strength` от 0 до 100, `threshold` от −1920 до 1920 тиков, `swing` от −250 до 250. Алгоритм и позицию источника берём из libardour. Для отключения порога и свинга передайте 0. Пример для одной ноты первого региона работает в живом окне, даже если F8 закрыта.

```lua
local clip = daw.music.snapshot({}).clips[1]
local note = assert(clip.notes[1])
return daw.music.quantize({
    clip=clip.id, before={note}, start=true, ["end"]=false,
    start_grid=480, end_grid=480, threshold=20, strength=50, swing=0
})
```

У `music.notes` есть также режим `voicing` для изменения числа голосов. Он принимает от 1 до 16 исходных и от 1 до 16 новых строк. Высоты внутри каждого набора различны. Новые ноты начинаются одновременно. Все ноты имеют один и тот же канал. Начала исходных голосов должны находиться не далее 15 тиков от начала нового аккорда. Сила отпускания для общих высот сохраняется. Если требуется оставить исходную ноту, включите её в `after`. Для обращения с тем же количеством голосов подходит режим `change`.

## Регионы и автоматизация живого окна

В рабочей копии `--live` команда `session.regions` даёт строковые ID региона `id` и дорожки `track`. На остановке GPUI, Lua и MCP пользуются одной историей. Команды `edit.undo` и `edit.redo` меняют её позицию. Для сохранения служит `session.save`. Область применения и ограничения описаны в [руководстве](../../doc/lab/lanes/gpui-workspaces.md#регионы-и-автоматизация). Поле `edit` в `workspace.status` показывает регион или дорожку автоматизации, режим, диапазон, выбранную форму следующего фейда и длительность переходов.

Для `clip.*` нужен `region`, кроме `clip.time`, `clip.ripple_paste`, `clip.interval`, `clip.collect`, `clip.paste`, `clip.selection`, `clip.paste_group` и групповых операций `clip.objects`, `clip.relocate`, `clip.level`, `clip.normalize`. Всем `automation.*` нужен `track`. Все позиции измеряются в отсчётах сессии, кроме локальных точек огибающей региона. Указанная правая граница диапазона в него не входит.

| Операция | Остальные аргументы и результат |
|---|---|
| `clip.sources` | Только чтение. `first` с нуля, ответ `total` и до 256 строк `rows`. `id` целого региона отличается от `sources` с ID каналов. `channels=0` обозначает MIDI |
| `clip.bounce` | `tracks` от 1 до 32 аудиодорожек, `start` и `end` в отсчётах, `name` до 128 байт. `processed` включает цепочку до главного выхода. `replace` заменяет звук внутри границ одним новым регионом на каждой дорожке. При false создаются только целые регионы в списке источников |
| `clip.place` | `region` из `clip.sources` (аудио и MIDI) или активного аудиоплейлиста, `track`, `at` в отсчётах. Одно новое размещение без изменения буфера и сдвига соседей. Область должна помещаться в сессию |
| `clip.tags` | `region`, `tags` до 256 байт UTF-8. Пустая строка очищает метки активного аудиорегиона |
| `clip.snapshot` | `xrun_frames` — позиции предупреждений XRUN из сохранённых источников в отсчётах проекта внутри текущих границ региона. Повторы с нескольких каналов объединены. `tags`, число эффектов региона `effects`. Источники по ID, слой, начало, длина, смещение, уровень, заглушение, защита, активность фейдов и огибающей. У кривых `fade_in`, `fade_out`, `env` есть `mode`, `upper` и `points` из пар локального отсчёта и коэффициента. У сплайнов `knots` дополнительно хранит дробные позиции. У верхнего непрозрачного региона возможны `inverse_in` и `inverse_out` |
| `clip.stash` | `region`, `cut`. Копирует целый аудиорегион во внутренний буфер открытой копии сессии вместе с огибающей и фейдами. При `cut=true` снимает этот регион с дорожки |
| `clip.collect` | `track`, `start`, `end`, `cut`. Забирает части всех слоёв в интервале с паузами. При `cut=true` вырезает одним шагом без сдвига соседей. Ошибка сохраняет прежний буфер |
| `clip.paste` | `track` и `at`. Вставить из буфера на выбранную аудиодорожку, сохраняя смещения от левого края. Новые ID и независимые кривые при каждой вставке. Ограничения длины и слоёв те же, что для `clip.interval` |
| `clip.objects` | `regions` и `tracks` — уникальные ID выбранных регионов и ровно тех аудиодорожек, на которых они лежат, в порядке буфера. `mode` — `mute`, `unmute`, `copy`, `cut`, `delete`, `invert` (полярность) или `toggle_opaque` (непрозрачность каждого дубля). Соседние и нижележащие дубли сохраняются |
| `clip.relocate` | `regions` и `tracks` как у `clip.objects`. `targets` — столько же дорожек назначения в порядке соответствия, `at` — новое начало самого раннего региона в отсчётах, `copy` — создать копии. При переносе сохраняются ID |
| `clip.normalize` | `regions` и `tracks` как у `clip.objects`. `each` — отдельно или общим коэффициентом. `peak` от −112 до 0, `true_peak` — dBTP вместо dBFS. `use_rms`, `rms` от −112 до 0, `use_lufs`, `lufs` от −48 до 0. Все поля обязательны. Сравнение ограничений на исходном звуке как в Ardour. После команды прочитайте `gain` в `clip.snapshot`. Защита от зависания анализа срабатывает на границе блока после 270 с. Для `clip.normalize` тайм-аут клиента движка 300 с. |
| `clip.level` | `regions` и `tracks` как у `clip.objects`. `db` от −60 до +24. При превышении предела линейного усиления 16 у любого участника отклоняется вся правка |
| `clip.time` | `tracks` — явный набор аудиодорожек, `ranges` — полуоткрытые интервалы в отсчётах. `mode=delete` закрывает интервалы с тишиной, `cut` ещё и копирует звук с промежутками. `insert` вставляет длительность одного диапазона в его начале. Контроль положения, блокировок и края сессии выполняется до правки. |
| `clip.ripple_paste` | `tracks` — последовательность получателей, `at` — позиция, `all_audio` — сдвигать ли остальные аудиодорожки. Вставка учитывает полный размах скопированного времени. |
| `clip.selection` | `tracks` и `ranges` как у `workspace.select_ranges`. `mode` — `split`, `mute`, `unmute`, `delete`, `copy` или `cut`. Нужны аудиодорожки. Смежные и пересекающиеся интервалы объединяются перед правкой |
| `clip.paste_group` | `tracks` в порядке назначения, `at` в отсчётах. Нужна отдельная аудиодорожка для каждой полосы буфера. Используются первые N адресатов |
| `clip.interval` | `track`, `start`, `end`, `mode`. Разрезать по границам (`split`), заглушить (`mute`), вернуть звук (`unmute`) или очистить (`delete`) все слои одной дорожки в интервале без сдвига времени. Одна операция в истории |
| `clip.layer` | `direction` — `top`, `up`, `down` или `bottom`. При отмене восстанавливается исходный порядок всей стопки |
| `clip.opaque` | `enabled` — перекрывать нижний материал. При `false` он подмешивается к верхнему |
| `clip.position_lock` | `enabled` — штатная фиксация позиции данного региона, `clip.snapshot.position_locked`. Другие виды защиты не снимаются |
| `clip.sync` / `clip.clear_sync` | `at` в первом случае — позиция внутри региона на шкале сессии. `clip.snapshot.sync` — абсолютный отсчёт или `null`. Метка движется вместе со звуком |
| `clip.slip` | `offset` в отсчётах источника. Не меняет границы на шкале сессии, проверяет длину каждого канала |
| `clip.rename` | `name` до 256 байт UTF-8. Меняет имя региона, путь источника сохраняется |
| `clip.transfer` | `region`, `track` другой аудиодорожки, `at`, `copy`. Ложь перемещает с исходным ID, истина создаёт копию |
| `clip.move` / `clip.copy` / `clip.split` | `at` задаёт новое начало, начало копии или точку разреза |
| `clip.reverse` | `tracks` и `regions` задают явный набор. Новый файл для каждого выходного канала, исходный остаётся на диске |
| `clip.timefx` | `tracks` и `regions`, `length` в отсчётах первого региона, 0 сохраняет длительность. Общий коэффициент от 0,25 до 4, `cents` в пределах ±2400, `formants` сохраняет форманты, `fixed_end` закрепляет правую границу каждого региона. Обязательны все поля. Для растяжения по умолчанию используется StaffPad, для сдвига высоты или сохранения формант — Rubber Band R3 |
| `clip.trim_fade` | `region`, `start` и `end` задают абсолютный полуинтервал в отсчётах. Двигается ровно одна граница. Внутренний конец фейда остаётся на месте, форма и парная кривая сохраняются. Одна отмена |
| `clip.trim` / `clip.delete` | Для обрезки нужны `start` и `end`. Для удаления достаточно ID |
| `clip.gain` / `clip.mute` | `gain` от −16 до 16 в линейной шкале. Отрицательный знак меняет полярность. Для заглушения передайте `enabled` |
| `clip.find_silence` | Предпросмотр без правок. `tracks` и `regions` задают явный набор областей, `threshold` от −120 до 0 dBFS, `minimum` от 1 и `fade` от 0 в отсчётах. `regions[].gaps` содержит полуоткрытые интервалы относительно начала каждого региона. `gaps` — число пауз, `changed` — затронутых регионов, `pieces` — фрагментов после замены. |
| `clip.strip_silence` | Те же поля. Повторно считает паузы и вызывает штатный `StripSilence` на остановленном транспорте. Область без пауз остаётся целой, сплошная тишина снимается с плейлиста. Весь набор отменяется одним `edit.undo`. |
| `clip.repeat`, `clip.repeat_ranges` | `tracks` и соответственно `regions` или `ranges`, `times` от 1, `ripple` равен `off`, `selected` либо `all_audio`. Шаг равен ширине всей группы, включая паузы. Дробь отсекает последнее повторение в пределах общего шага с округлением до отсчёта. Минимум 64 отсчёта на создаваемый фрагмент. До 4096 новых регионов и 16384 на сессию. Буфер обмена остаётся прежним. В Lua вызов `daw.clip["repeat"]({...})` использует скобки из-за ключевого слова языка. |
| `clip.fade_range` | `tracks` и `ranges`, по одному или нескольким раздельным диапазонам в отсчётах. Растягивает затронутые края до границ выделения и ставит переходы постоянной мощности штатным `Playlist::fade_range`. Нужен запас у исходника и хотя бы один пересечённый край. |
| `clip.fades` | `tracks`, `regions`, `edge` (`in` или `out`), `length` от 64 отсчётов. Сохраняет форму каждого фейда и включает его. У всех выбранных областей должно хватать длины. Одна операция отмены на весь набор. |
| `clip.fade` | `edge` принимает `in` или `out`. `length` от 64 отсчётов, ноль отключает. `shape` принимает `keep`, `linear`, `power`, `fast`, `slow`, `symmetric` |
| `console.curve_splice` / `clip.splice` / `automation.splice` | Полоса (`route`, `slot`, `index`), регион (`region`) или фейдер (`track`). `mode` принимает `copy`, `cut`, `delete`, `paste` или `offset`. Для вставки `end=start`, иначе `start<end`. Время в отсчётах, для региона относительно его начала. Для `offset` задайте `delta` как долю хода регулятора от −1 до 1 либо как изменение уровня региона или фейдера в дБ от −60 до +24. В остальных режимах `delta=0`. Копирование не изменяет ревизию. Буфер отдельный от аудио и живёт только в процессе текущего окна |
| `clip.draw` / `automation.draw` | `region` либо `track`. Один штрих и одна отмена. В `times` строго возрастающие отсчёты, в `values` столько же линейных усилений. Для региона время от начала, для дорожки от нуля сессии. От 2 до 1024 точек |
| `console.curve_draw` | `route`, `slot`, `index`, `times` в абсолютных отсчётах, `values` от 0 до 1. Дискретные значения округляются. При совпадении музыкальных тиков последнее значение заменяет предыдущее. Нужно хотя бы два разных тика |
| `clip.points` / `automation.points` | `region` либо `track`. Параметры `first`, `last`, `from`, `at`, `write` и `value` как в `console.curve_values`. Здесь `value` — линейное усиление. Время относительно региона для `clip.points`, абсолютное для `automation.points`. Краевые точки региона закреплены по времени. |
| `clip.point` / `automation.point` | `from` и `at` задают прежнюю и новую позицию. Равные значения добавляют либо заменяют точку. `gain` задаёт линейный коэффициент. Локальное время только для `clip.point` |
| `clip.remove_point` / `automation.remove_point` | `from` задаёт точку в той же системе времени |
| `clip.range` / `automation.range` | `start`, `end`, `db` от −60 до +24 и `ramp_ms` от 0 до 5000. Границы **обоих** диапазонов абсолютные. Для региона они должны лежать в его пределах |
| `clip.envelope` / `automation.enable` | `enabled` включает либо обходит кривую, сохраняя точки |
| `clip.reset` / `automation.reset` | Очистить выбранную кривую с возможностью отмены |
| `automation.follow` | `enabled` меняет `session.status.follow_regions` при остановленном транспорте. По умолчанию включено. На той же дорожке `clip.move` и `clip.relocate` без копирования переносят точки дорожки в границах региона, включая оба края. Прежние точки назначения заменяются. Одна отмена возвращает регион и обе части кривой. Сам переключатель не правит проект и не попадает в историю |
| `automation.prepare` | `track, mode` из touch, latch, write, none. Подготовить на один явный запуск `transport.play` или снять подготовку, без изменения проекта. Состояние в `session.status.pending_fader` |
| `automation.pass_start` | `track, mode` из touch, latch, write. Немедленно запустить проход. Чтение исходной кривой должно быть включено, если она непустая. Во время прохода `analysis.fader_pass` содержит track, mode, start, held, writing, value. `analysis.moving_faders` передаёт текущие коэффициенты дорожек |
| `automation.touch` | `track, value, held` для того же фейдера. Линейный коэффициент, 1 равен 0 дБ. В последнем сообщении передать false для held. В latch запись продолжится до остановки |
| `automation.plugin_prepare` | `track, slot, index, mode`. Один параметр включённой вставки из `console.snapshot`. Режим touch, latch или write ждёт следующего явного Play. none снимает подготовку именно этого параметра. |
| `automation.plugin_pass` | `track, slot, index, mode` из touch, latch, write. Сразу начать линейный проход. Непустую кривую нужно включить для чтения. В `analysis.fader_pass` дополнительно возвращаются slot, index, unit (положение ручки), display и value (значение плагина). |
| `automation.plugin_touch` | `track, slot, index, value, held`. Передать положение в диапазоне 0…1. При отпускании передать последнее значение и held=false. Только для выбранного порта. |
| `automation.insert_prepare` / `automation.insert_pass` | `track, slot, mode`. Подготовить на один явный Play или начать сразу для всей вставки. Режимы как у одной ручки. В `analysis.fader_pass` поле indices перечисляет доступные порты, ports содержит данные затронутых ручек, held и writing означают активность хотя бы одной из них. В Write пишутся все доступные параметры. |
| `automation.insert_touch` | `track, slot, indices, values, held`. От 1 до 512 уникальных номеров порта и столько же значений в шкале интерфейса 0…1. При отпускании передавать held=false и последнее значение каждой отпускаемой оси. Пакет проверяется до применения. Шаговые значения округляются к ближайшей допустимой позиции. |
| `console.insert_mode` | `route, slot, mode`. Включить чтение (play) или выключить (manual) у всех редактируемых непустых кривых вставки. Остановленный транспорт, одна отмена. |
| `automation.strip_prepare` / `automation.strip_pass` | `track, slot, index, mode`. Подготовить или начать запись одного параметра микшера. В слоте fader номера 1, 2, 3, 4 означают Trim, Mute, положение и ширину. Для посыла используйте его собственный слот send и индекс 0. Для основного фейдера остаётся automation.prepare. Режимы touch, latch, write и none для снятия подготовки. |
| `automation.strip_touch` | `track, slot, index, value, held`. Передать положение ползунка 0…1 в шкале интерфейса. Для положения 1 соответствует левому краю, для ширины 0,5 означает моно. При отпускании передайте последнее значение и held=false. Завершение через automation.pass_end. |
| `automation.pass_end` | `cancel` возвращает прежнее состояние при true. При false или обычном стопе записывает весь проход одним шагом истории. Один фейдер аудиодорожки, параметр или группа параметров одной вставки, без записи с микрофона |
| `automation.snapshot` | Абсолютные точки фейдера в `curve`, состояние `enabled` и возможность правки `editable` |

Пример Lua на учебной сессии поднимает середину первого достаточно длинного аудиорегиона на 2 дБ и возвращает прежнее состояние.

```lua
for _,r in ipairs(daw.session.regions({})) do
    if r.length > 30000 and not daw.clip.snapshot({region=r.id}).locked then
        daw.clip.range({region=r.id, start=r.start+10000, ["end"]=r.start+20000, db=2, ramp_ms=5})
        local edited = daw.clip.snapshot({region=r.id})
        daw.edit.undo({})
        return #edited.env.points
    end
end
```

## Быстрая проверка Lua

Сохраните следующий текст в UTF-8 в файле `pattern.lua`.

```lua
local before = daw.session.status()
daw.view.show {panel = "sequencer"}
daw.midi.tempo {bpm = 112}
daw.midi.toggle {step = 3, note = 60}
daw.region.select {index = 0}
daw.region.gain {delta_db = -2}
daw.fx.rename {slot = 0, label = "Баланс"}
return {before = before, after = daw.session.status(), notes = daw.midi.pattern()}
```

Запуск из исходного дерева с Cargo в PATH без подключения к звуковому устройству выполняется так.

```sh
cargo run -p daw-lab -- --backend silent --lua pattern.lua
```

Команда `daw.midi.toggle` переключает ноту. Если в выбранной ячейке она уже есть, команда её выключит. Для вызова по строковому имени используйте `daw.call("midi.tempo", {bpm = 112})`. Вариант `daw.call("session.status")` эквивалентен `daw.session.status()`. Результат скрипта — первое значение после `return`, преобразованное в JSON. Для массивов в Lua используйте последовательные ключи от 1. Индексы регионов, слотов и шагов в аргументах DAW начинаются с 0.

Это встроенная Lua 5.4 через [mlua](https://docs.rs/mlua/0.11.6/mlua/struct.Lua.html). Скрипт выполняется один раз. Ошибка останавливает его, предыдущие выполненные команды остаются применёнными. Групповой транзакции пока нет. Глобальные объекты Ardour `Session`, `Editor`, `LuaSignal`, метаданные `ardour {...}` и обработчики `factory` пока требуют переноса вручную.

При запуске разрешены базовые операции над числами, строками, UTF-8 и таблицами. Выводите результат через `return`. Нет доступа к `os`, `io`, `require`, `debug`, загрузке байткода, динамической загрузке кода и перехвату ошибок. Отключены строковые функции `dump`, `gsub`, `match`, `gmatch`, `find`. Ограничения на запуск включают 256 КиБ исходного текста, 16 МиБ памяти Lua, 256 команд, примерно два миллиона инструкций и проверку времени в 10 секунд. Результат ограничен 65 536 узлами, глубиной 24 и суммарно 1 МиБ текстовых данных. Проверки между инструкциями и командами не прерывают уже идущий вызов Rust. Это ограниченная среда в процессе редактора. Запускайте только доверенные сценарии.

## Подключение клиента MCP

В настройках клиента выберите транспорт stdio, в поле программы укажите абсолютный путь к собранному `daw-lab`, в аргументах передайте `--mcp`. Для первого запуска можно ограничить права чтением. Пример конфигурации для клиентов с разделом `mcpServers` использует условный путь к бинарнику.

```json
{
  "mcpServers": {
    "daw-local": {
      "command": "/absolute/path/to/daw-lab",
      "args": ["--backend", "silent", "--mcp"],
      "env": {"DAW_MCP_READ_ONLY": "1"}
    }
  }
}
```

В этом режиме доступны только `session.status`, `session.regions` и `midi.pattern`. Остальные инструменты скрыты и отклоняются при прямом вызове. Даже при чтении клиент может увидеть текст регионов. Для разрешения редактирования уберите `DAW_MCP_READ_ONLY` и перезапустите экземпляр. Без переменной клиент может вызывать все 16 команд, включая воспроизведение. Внутреннего окна подтверждения каждой правки нет. Используйте ограничение разрешений самого клиента. Флаг чтения относится только к MCP и не ограничивает пользователя в GUI.

Клиенту нужен доступ к графической сессии. Сервер не открывает сетевой порт. Стандартный вывод предназначен для сообщений JSON-RPC, одна строка в UTF-8 на запрос. Имена инструментов содержат точки. Современный вариант следует [метаданным MCP 2026-07-28](https://modelcontextprotocol.io/specification/2026-07-28/basic) и [server/discover](https://modelcontextprotocol.io/specification/2026-07-28/server/discover). Пример обмена со стороны клиента приведён ниже.

```jsonl
{"jsonrpc":"2.0","id":1,"method":"server/discover","params":{"_meta":{"io.modelcontextprotocol/protocolVersion":"2026-07-28","io.modelcontextprotocol/clientCapabilities":{}}}}
{"jsonrpc":"2.0","id":2,"method":"tools/list","params":{"_meta":{"io.modelcontextprotocol/protocolVersion":"2026-07-28","io.modelcontextprotocol/clientCapabilities":{}}}}
{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"_meta":{"io.modelcontextprotocol/protocolVersion":"2026-07-28","io.modelcontextprotocol/clientCapabilities":{}},"name":"session.status","arguments":{}}}
```

Для клиента с [рукопожатием 2025-11-25](https://modelcontextprotocol.io/specification/2025-11-25/basic/lifecycle) первый запрос — `initialize`. После ответа отправьте уведомление `notifications/initialized`, затем выполняйте вызовы без обязательных метаданных нового профиля. Последний запрос ниже требует доступа на запись.

```jsonl
{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"local-test","version":"1"}}}
{"jsonrpc":"2.0","method":"notifications/initialized"}
{"jsonrpc":"2.0","id":2,"method":"tools/list"}
{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"view.show","arguments":{"panel":"piano"}}}
```

## Реестр

Все перечисленные поля обязательны. Числа задаются целыми значениями. Лишние поля отклоняются. Чтение состояния не требует пустого объекта в Lua.

| Имя | Аргументы JSON | Действие |
|---|---|---|
| `session.status` | `{}` | Текущее состояние сессии и транспорта |
| `session.regions` | `{}` | Регионы проекта |
| `midi.pattern` | `{}` | Текущий MIDI-паттерн |
| `transport.play` | `{"playing":true}` | Запустить, при false остановить |
| `transport.seek` | `{"frame":48000}` | Перейти к неотрицательному номеру аудиоотсчёта |
| `transport.loop` | `{"enabled":true}` | Установить режим повтора |
| `region.select` | `{"index":0}` | Выбрать регион с указанным индексом |
| `region.gain` | `{"delta_db":-2}` | Изменить усиление выбранного региона на заданное число дБ, от −24 до +24 за вызов |
| `mixer.fader` | `{"delta_db":-3}` | Изменить выходной фейдер на заданное число дБ, от −24 до +24 за вызов |
| `fx.bypass` | `{"enabled":true}` | Включить обход цепочки |
| `fx.rename` | `{"slot":1,"label":"Характер"}` | Переименовать слот 0 или 1, от 1 до 64 символов, без управляющих символов и пустых подписей |
| `edit.undo` | `{}` | Отменить последнее изменение проекта |
| `edit.redo` | `{}` | Вернуть отменённое изменение |
| `view.show` | `{"panel":"mixer"}` | Открыть editor, mixer, piano, sequencer, samples или video |
| `midi.toggle` | `{"step":3,"note":60}` | Переключить ноту 36…84 в шаге 0…15 |
| `midi.tempo` | `{"bpm":112}` | Установить темп паттерна в пределах 40…240 BPM |

Обычная команда возвращает снимок состояния. Поля `rate`, `frames` и `frame` означают частоту дискретизации, длину и позицию в аудиоотсчётах. Поле `selected` содержит индекс региона. Состояние микшера видно в `region_gain_db`, `fader_db`, `labels` и `bypass`. Отдельно доступны `playing`, `loop`, `panel`, `bpm`, `backend`, `name` и `pending`. При `pending=true` пересчёт звука ещё продолжается. Команда `session.regions` возвращает массив регионов с полями `start`, `end` и `text`. Команда `midi.pattern` возвращает объект с полями `bpm`, `notes`, `levels` и `muted`.

Общая проверка на входе дополняется правилами проекта. Выбор региона перемещает курсор в его начало и сбрасывает временное выделение. При наличии выделенного мышью диапазона `region.gain` работает с ним. Чтобы обработать целый регион, сначала вызовите `region.select`. Итоговый уровень ограничен диапазоном −24…+12 дБ, выходной фейдер — −48…+6 дБ. Правка усиления снимает обход обработки. Включение повтора перемещает курсор к началу выбранного фрагмента. При потере ответа перечитайте состояние перед повтором. Двойной вызов `region.gain` применит приращение дважды.

## Что можно проверять автоматически

```sh
cargo run -p daw-control
cargo test -p daw-control
```

Первый бинарник печатает каталог без запуска редактора. Это удобно для сравнения схем при обновлении. Модульные тесты вызывают обработчик с тестовым исполнителем. Они проверяют обнаружение, оба режима протокола, ограничения чтения, ошибки ввода, Lua и остановку бесконечного цикла. Для полной проверки с окном вызовите `session.status`, `view.show`, `midi.tempo`, затем перечитайте `midi.pattern` и сравните с секвенсором.

Обработчик stdio работает последовательно. Предел входного сообщения — 1 МиБ до разделителя строки, предел частоты — 60 вызовов инструментов за секундное окно. Успех возвращает `structuredContent` и текст в `content`, для массива или скаляра используется поле `value`. Неизвестный инструмент вызывает ошибку протокола. Недопустимое значение параметра или отказ исполнителя дают `isError: true`. Уведомления не получают ответа. При EOF чтение завершается. Отмена уже выполняемой команды, потоковые подписки, ресурсы, задания, авторизация по отдельным проектам и доступ по HTTP в этой версии отсутствуют.

При локальной записи `workspace.status.capture_wave` содержит только границы непрерывной видимой истории `start`, `end` в отсчётах общего файла, поправку `skip` на проход и число пропущенных визуализацией отсчётов `missed`. Вне записи счётчики равны нулю. Пропуски предпросмотра не являются показателем потери данных на диске. Значения доступны для чтения в Lua и MCP. Сами отсчёты поступают только из локального движка в окно GPUI. В сериализуемые состояния, ответы Lua и MCP они не входят.

### Поиск атак

`clip.find_onsets` анализирует выбранные аудиообласти в остановленном транспорте. Пример для Lua с идентификаторами из текущей копии

```lua
local function review(track, region)
    local q = {tracks={track}, regions={region}, mode="percussion",
        threshold=-35, sensitivity=40, ["function"]=3, peak=0.3,
        silence=-90, interval=4, gap=3}
    local result = daw.clip.find_onsets(q)
    return {tracks=q.tracks, regions=q.regions, times=result.times,
            preview_revision=result.revision}
end
```

`times` содержит уникальные позиции в отсчётах сессии. Ответ также включает `regions` с отдельными списками по областям. После проверки удалите лишние позиции из списка и вызовите `daw.clip.split_onsets(plan)` при непустом списке. Все выбранные области разрежутся на каждой строго внутренней позиции, даже если на соседнем микрофоне атака была тише порога. План от прежней редакции отклоняется. Для анализа начала нот используйте `mode="note"`, функция 0…7 в порядке меню Ardour, порог пика 0…1, порог тишины в дБ, интервал и зазор в миллисекундах.

`clip.next_transient` с полями `tracks`, `regions`, `frame` и логическим `forward` возвращает `frame` или null. Пустой массив регионов включает поиск по плейлистам. Для перемещения нужен отдельный `transport.seek`. Штатный анализ навигации и выбранные параметры Rhythm Ferret независимы.

`workspace.nudge` принимает `samples` от 0 до 4 294 967 295 и единицу отображения `unit` из timecode, samples, milliseconds, seconds, frames. Ноль восстанавливает пять секунд при текущей частоте. Например, `daw.workspace.nudge({samples=173,unit="samples"})`. Проверка через `workspace.status.nudge_samples`, задержка для пресета через `session.status.analysis.output_latency` в отсчётах. Сохранение и отмена шага входят в историю вида. Положение головки независимо меняется через `transport.seek`, положение областей через `clip.move` или `clip.relocate`.

### Свойства аудиообласти

При остановленном транспорте вызовите `clip.inspect` с `region` из `clip.snapshot`. Измерение читает исходный фрагмент всех каналов, поэтому на длинной записи может занять время. Ответ содержит `revision`, линейный `peak` до усиления, имена источников без пути в `files`, названия вставок в `processors` и признак `before_fx`. Убедитесь, что снимок относится к той же редакции.

Одна команда `clip.properties` задаёт все поля. Передайте идентификатор `region`, номер `preview_revision` из inspect, `name`, абсолютную позицию в сессии `start`, смещение от начала файла `offset`, длину `length`, `marked` и относительное положение синхроточки `sync_offset` (0 при выключенной метке). Единица времени — отсчёт. Коэффициент `gain` линейный со знаком, абсолютное значение до 16. `muted`, `opaque` и `before_fx` логические. Выход за границы источника или сессии, чужую редакцию и защищённые регионы движок отклоняет. При сдвиге учитывается `automation.follow`. Отмена единая. `workspace.status.properties` показывает состояние панели, включая поле ввода, пик и допустимость правки.

### Эффекты одной аудиообласти

В остановленной сессии `clip.fx_list` с `region` возвращает `chain`, `revision` и `before_fx` без анализа пика. В `clip.inspect` есть та же цепочка. Каждая запись содержит стабильный `id`, `uri`, имя, число каналов области и портов управления в `controls`. Значения нативные, `unit` показывает позицию в интерфейсе. Изменения затрагивают только экземпляр в этой области. Отмена и повтор общие с сессией через `edit.undo` и `edit.redo`.

| Команда | Аргументы помимо `region` |
|---|---|
| `clip.fx_insert` | `uri` из `console.snapshot.effects`. Добавляет в конец при совместимых каналах. До 16 вставок, внешние LSP SC исключены. |
| `clip.fx_move` | `slot` и конечный индекс `target` от нуля. |
| `clip.fx_remove` | `slot`. При отмене восстанавливаются состояние, порядок и ID. |
| `clip.fx_parameter` | `slot`, `index`, `value` от 0 до 1. Движок применяет шкалу порта. |
| `clip.fx_values` | `slot`, равные по длине массивы `indices` и `values` в единицах плагина. Все порты проверяются до записи. |
| `clip.fx_fade` | `before=true` ставит фейды перед обработкой. Для фейдов после неё передайте false. |

Команды `clip.split`, `clip.copy`, `clip.transfer`, вставка из буфера, повторы и частичные операции с интервалами сохраняют цепочку на каждой новой области. Для каждой копии снова запросите `clip.fx_list`. Идентификаторы вставок у копий разные. При переносе без копирования и при повторе отменённого действия ID сохраняются. Времена узлов на части области относительны её новому началу. Переносится состояние плагина, которое Ardour сохраняет в проекте. Состояние фильтров во время обработки и память прошлых блоков не копируются.

Для каждого доступного регулятора поле `automation` содержит флаги `play`, `step`, `beats` и массив точек `[отсчёт, значение от 0 до 1, значение плагина]`. Для правки нужен остановленный транспорт и временная шкала региона в отсчётах. Во всех командах ниже передавайте `region`, `slot`, `index`. Ноль времени совпадает с началом области. Границы линии закреплены, их значения можно менять. У первой правки автоматически включается Play.

| Команда | Дополнительные поля |
|---|---|
| `workspace.region_line` | Выбранная линия видна в `workspace.status.region_line`. Для возврата к усилению укажите пустой `slot` и `index=0`. |
| `clip.fx_curve_point` | `from`, `at` и нормированное `value`. Для добавления передайте одинаковые времена. |
| `clip.fx_curve_remove` | `from` для промежуточного узла. |
| `clip.fx_curve_draw` | От 2 до 1024 возрастающих `times` и столько же нормированных `values`. Одно действие. |
| `clip.fx_curve_range` | `start`, `end`, `value` и `ramp_ms` от 0 до 5000. Снаружи остаются прежние точки. |
| `clip.fx_curve_mode` | `mode` принимает `manual`, `play` или `clear`. Первый сохраняет узлы, последний заменяет их постоянной линией. |

Идентификатор `uri` в `console.snapshot.effects` имеет формат из `format`. Для LV2 это URI, для индексированного VST3 это UID класса (`ABCDEF019182FAEB5765726D526E6E31` у RNNoise). То же значение принимают `console.insert`, `console.insert_chain`, `console.insert_at`, фильтры, избранное и выбор редактора. Полоса возвращает `slots[].vst3` и `latency` в сэмплах. Задержка может обновиться после изменения параметра отдельным уведомлением без новой ревизии. Если `entry_steps` положителен, универсальный редактор показывает шаги, а `console.value`, `console.values` и автоматизация принимают исходные значения в диапазоне 0…1. Например, для Grace Period c `entry_steps=500` значение `0.09` даёт 45 шагов. Для LSP VST3 проверьте фактические `min`, `max` и `value`. У Compressor Mono (`647370206B316D202020202062677379`) Output gain с индексом 6 имеет единичное усиление при значении 1, а примерно 1.995262 соответствует +6 дБ. Через `console.value` передаётся это усиление. Метод `console.parameter` принимает нормированную позицию ручки. Ключи каталога 64…101 учитываются в профиле наравне с первыми 64.

Для открытой карточки области `workspace.status.properties.fx` показывает режим поиска, выбранный ID, видимую строку, ввод и историю. Вызов `workspace.native_editor` для этой карточки принимает `route` вида `region:801`, идентификатор `slot` и флаг `enabled`. Используйте фактический ID области. Изменения нативного окна передаются на завершении жеста при остановленном транспорте. После внешней правки откройте карточку заново.

### Явные группы регионов и меню

У `clip.objects` есть режимы `group` (не менее двух регионов) и `ungroup`. Передавайте идентификаторы областей в `regions` и ровно их аудиодорожки в `tracks`. Команда работает по перечисленным объектам. Для сценария с заранее определёнными идентификаторами она не расширяет список автоматически. `clip.snapshot.rgroup` соответствует полю Ardour rgroup, 0 означает отсутствие установленной группы, 1 явное отключение, нечётные числа больше 1 обозначают группы пользователя. Значения сравнивайте внутри одной сессии, не конструируйте их вручную. У копии появляется другой идентификатор. Одна отмена восстанавливает все старые идентификаторы.

`workspace.status.menu` показывает номер открытого меню, `menu_path` содержит индексы выбранных строк от нуля по уровням. Пустое значение внутри массива означает открытую колонку без выбранной строки. Для управления звуком вызывайте сами команды независимо от расположения строк.

Для подменю «Усиление» у `clip.objects` есть режимы `unity` (положительная единица, включая сброс полярности), `toggle_envelope` (отдельная инверсия активности каждого региона), `reset_envelope` (горизонталь на единице с сохранением активности). Каждый из этих режимов подходит и для одного региона. Для прежних скриптов сохранено поведение `clip.reset`, которое дополнительно выключает огибающую.

### Подрезка нескольких аудиообластей

Команда `clip.trim_edges` принимает `tracks`, `regions`, `edge` и `at` в отсчётах сессии. Для `front` и `back` укажите новую границу. Для `previous` и `next` можно передать 0, движок получает границы из соответствующего плейлиста. Если соседа нет, такая область остаётся без изменения. При выходе за источник, длине меньше 64 отсчётов, защищённой области или ошибке в идентификаторах отклоняется вся правка. Изменения не сдвигают материал за границами выделения.

## Создание и недавние сессии

В режиме live `daw.session.create({name="Сессия 01"})` создаёт пустой проект 48 кГц со стереомастером в отдельной папке. Транспорт должен быть остановлен. Возвращаются `name`, `id` и `rate`. Текущая сессия и её история сохраняются. Новую сессию можно открыть через **Ctrl+Shift+O**. Это отдельный документ на диске, обычный вызов отмены его не удалит. Команда `daw.session.recent({}).sessions` перечисляет до 128 закрытых рабочих копий с идентификатором, названием активного снимка и временем изменения в секундах Unix. Имена являются недоверенными пользовательскими данными.

Для работы со своей новой сессией через стандартные потоки сразу запустите `./run.sh --gpui --new "Сессия 01" --mcp`. Каждое окно получает независимый процесс. Команды одного процесса действуют в его окне.

## Импорт аудио и MIDI в рабочую сессию

Для MIDI подходят файлы SMF типов 0 и 1 с метрической шкалой времени. `clip.import` принимает их отдельным пакетом и оставляет темп сессии. Используйте `clip.import_midi`, чтобы выбрать инструмент для новых дорожек и разделение по каналам.

```lua
daw.clip.import_midi({files={"Band.mid"}, track="new", at=0, instrument="reasonable", split=true})
```

При `instrument="none"` создаются MIDI-дорожки без синтезатора. При `split=false` каналы каждой партии остаются вместе. Вариант `track="sources"` добавляет материал в список источников. ID существующей MIDI-дорожки вставляет партии подряд в свободное место. В `clip.place` можно передать ID целого источника MIDI и ID дорожки. Копии используют общий источник. Входные ограничения для MIDI составляют 64 МиБ и 64 дорожки на файл, до 32 партий и менее 50 000 канальных событий на пакет, дополнительно действуют пределы редактора сессии.

Вызов `clip.inbox({})` возвращает поле `files` с именами аудио- и MIDI-файлов из `Import` рядом с активным рабочим снимком. Положите файлы туда заранее или выберите их через Ctrl+I локально. `clip.import` принимает имена из этого списка, позицию `at` в сэмплах и `track`. Для последовательного размещения укажите ID аудиодорожки. Для параллельного размещения выберите `new`, для добавления только в источники укажите `sources`. Команда работает при остановленном транспорте. Лимит партии составляет 16 файлов общим размером до 2 ГиБ. Отмена действует сразу на всю вставку.

```lua
local list = daw.clip.inbox({})
if #list.files > 0 then
    daw.clip.import({files={list.files[1]}, track="new", at=daw.session.status({}).frame})
end
```
