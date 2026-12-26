# M2 · Динамика и педаль sustain в выделении

Код и тесты `98227306b57acaedab58c10137064bf7f4035537` поверх `848d928`. Продолжение [редактора SMF](midi.md). Частичная реализация ROLL-05, MIDI-05 и MIDI-04 из [очереди](../../../rust-daw/docs/backlog.csv). Изменения локальны для `daw_lab_core::midi`, консольного примера и его тестов.

## Приёмка

Linux x86-64, Rust 1.100.1, Python 3, C++17, pkg-config, GLib и готовая библиотека libsmf из сборки Ardour. Запускать в отдельной оболочке из корня форка. Пути ниже соответствуют машине проверки. Для другого стенда подставьте его кэш, компилятор и архив.

```sh
set -eu
base=/path/to/lab
tmp=$(mktemp -d)
export TMPDIR="$tmp" HOME="$tmp/home" CARGO_HOME="$tmp/cargo"
mkdir "$HOME" "$CARGO_HOME"
ln -s "$base/work/cargo/registry" "$base/work/cargo/git" "$CARGO_HOME"
export PATH="$base/work/rustup/toolchains/stable-x86_64-unknown-linux-gnu/bin:$PATH"
export CARGO_TARGET_DIR="$tmp/target" CARGO_BUILD_JOBS=1 CARGO_NET_OFFLINE=true
unset DISPLAY WAYLAND_DISPLAY
manifest=rust-daw/Cargo.toml
archive="$base/outputs/ArdourFork/build/libs/evoral/libsmf.a"
cargo fmt --manifest-path "$manifest" -p daw-lab-core -- --check
cargo test --offline --locked --manifest-path "$manifest" -p daw-lab-core --test midi_expression --test midi_roll
cargo test --offline --locked --manifest-path "$manifest" -p daw-lab-core --lib midi::
cargo clippy --offline --locked --manifest-path "$manifest" -p daw-lab-core --all-targets -- -D warnings
cargo build --offline --locked --manifest-path "$manifest" -p daw-lab-core --example midi_roll
roll="$CARGO_TARGET_DIR/debug/examples/midi_roll"
sh rust-daw/crates/core/tests/midi_ardour.sh "$roll" "$archive"
python3 -B rust-daw/crates/core/tests/midi_bytes.py "$roll"
```

[CLI](../../../rust-daw/crates/core/examples/midi_roll.rs) принимает индексы дорожек и каналов с нуля, время в исходных тиках. Выходные файлы должны быть новыми. В той же оболочке проверьте совместную правку и результат двух отдельных команд.

```sh
"$roll" pedal-demo "$tmp/keys.mid"
"$roll" perform "$tmp/keys.mid" "$tmp/performed.mid" 0 2 0 80 40 120 127
"$roll" velocity "$tmp/keys.mid" "$tmp/ramp.mid" 0 2 0 80 40 120
"$roll" pedal "$tmp/ramp.mid" "$tmp/split.mid" 0 2 0 80 127
cmp "$tmp/performed.mid" "$tmp/split.mid"
"$roll" dump "$tmp/keys.mid" > "$tmp/before"
"$roll" dump "$tmp/performed.mid" > "$tmp/after"
diff -u "$tmp/before" "$tmp/after" || test $? -eq 1
sha256sum "$tmp/keys.mid" "$tmp/performed.mid"
```

Параметры после имён файлов — дорожка 0, канал 2, полуоткрытый интервал [0, 80), начальная и конечная velocity 40 и 120, педаль 127. Команда `perform` выполняет обе операции одним пакетом. При изменении байтов до записи она проверяет побайтовое восстановление входа через Undo и результата через Redo.

| События на дорожке 0 в канале 2 | Вход | Результат |
|---|---|---|
| Атаки на тиках 0, 10, 10, 40 | 55, 65, 75, 90 | 40, 60, 60, 120 |
| CC64, пары (тик, значение) | (0, 23), (20, 0), (50, 63), (50, 7) | (0, 127), (80, 7) |
| Реальные отпускания клавиш | 20, 30, 30, 60 | 20, 30, 30, 60 |
| Концы удержания с педалью | 20, 30, 30, 60 | 80, 80, 80, 80 |

При сравнении `dump` сохраняются CC1, CC7, Note On с нулевой скоростью, сообщение `ff70031380ff`, SysEx `f0047d0102f7` и EOT на тике 120. Канал 3 и дорожка 1 с тем же каналом 2 остаются без изменений. SHA-256 исходника `8b4bcb377541fec3f2e53024f4dae8affeb81a0bb76c493fc958de3421eaf314`, результата `4d45e89d7ce762ef852aff6a614e32bd83cc74141dd5d992cc49297a3ddd884a`.

## API и границы

- [Edit::Velocity](../../../rust-daw/crates/core/src/midi/roll.rs) принимает ID и независимые `attack` и `release`. Варианты `Velocity::Set`, `Offset` и `Ramp { from, to }` задают значение, сдвиг с ограничением и линейное изменение по времени атаки. Диапазон атаки 1–127, отпускания 0–127. Повторный ID учитывается один раз. В аккорде с единственным временем атаки применяется `from`. CLI выбирает атаки внутри интервала, API позволяет передать произвольное выделение.
- [Edit::Sustain](../../../rust-daw/crates/core/src/midi/expression.rs) принимает `Lane { track, channel }`, `ticks` и `value` от 0 до 127. Заменяются точки CC64 внутри диапазона. На правой границе восстанавливается значение исходной кривой непосредственно перед границей. Если там уже стоит CC64 или CC121 перед событиями канала, лишняя точка не нужна. Если Note Off идёт раньше, восстановление предшествует ему. При сбросе CC121 внутри диапазона исходный сброс остаётся, за ним повторяется ненулевое значение педали.
- `pedal_events` возвращает CC64 с повторами в порядке сообщений. `pedal_at` учитывает все события указанного тика, включая CC121. `sustained_end` оценивает удержание от физического Note Off до первого значения ниже 64, сброса или EOT. Длины нот не меняются. Перекрытия одной высоты сопоставляются FIFO. При записи точка за прежним концом дорожки продлевает EOT. Исходная нажатая педаль в конце файла автоматически не сбрасывается.
- Пакет `PianoRoll::apply` с несколькими дорожками и каналами имеет один шаг отмены. Ошибка в любом действии сохраняет исходные данные и оба стека истории.

## Проверено и не проверено

Пройдены [9 новых тестов](../../../rust-daw/crates/core/tests/midi_expression.rs), 13 прежних тестов MIDI, форматирование и Clippy. Включены 96 последовательных правок с независимой таблицей значений для 16 каналов, соседние выделения, одинаковые тики, совпадающие высоты, граница 63/64, сброс, недопустимые параметры, переполнение дельты, отмена и повторная загрузка.

[Стенд сравнения](../../../rust-daw/crates/core/tests/midi_ardour.sh) подключает оригинальный читатель Ardour `libsmf.a`. Совпали заголовок, темп, тики, порядок и байты сообщений после раскрытия running status в 7 новых и 12 прежних SMF. В том числе проверены восстановление перед EOT и продление с тика 120 до 240. Повторно прошли 50 сравнений атак со swing и 64 независимые побайтовые проверки. При отдельном просмотре diff проверены слоты порядка сообщений при CC121, неизменность Evoral ID, история и границы выбора атак в CLI.

Это проверка MIDI-сообщений. Звучание инструмента, поведение при поиске и Panic, CC120/123, другие педали, огибающие и голосовое ограничение синтезатора не моделировались. Дорожки считаются раздельными даже при совпадении каналов. Слияние через физический порт, нативная сессия, GPUI и устройства не проверялись. Внешнее ревью и общая сборка остаются за интегратором.
