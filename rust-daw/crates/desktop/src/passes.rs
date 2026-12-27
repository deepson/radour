// SPDX-License-Identifier: GPL-3.0-or-later
//! Local offline pass operations. Run before opening a GPUI window or engine.
use daw_lab_audio::media::Result;
use std::ffi::OsString;

#[cfg(not(all(unix, target_has_atomic = "64")))]
pub(crate) fn run(_: impl Iterator<Item = OsString>) -> Result<()> {
    Err("Для работы с дублями нужен Unix с 64-битными атомарными операциями".into())
}

#[cfg(all(unix, target_has_atomic = "64"))]
pub(crate) fn run(args: impl Iterator<Item = OsString>) -> Result<()> {
    use daw_lab_audio::capture::takes::{
        PassLimits,
        group::{GroupLimits, list_group, recover_group},
        list_passes, recover_passes, split_passes,
    };
    use serde_json::{Value, json};
    use std::{
        ffi::OsStr,
        io::{self, ErrorKind, Write},
        os::unix::ffi::OsStrExt,
    };

    const USAGE: &str = "Укажите одну команду и пути без дополнительных ключей\n  \
        --list-passes FILE\n  --split-passes FILE --out NEW_DIR\n  \
        --recover-passes PARTIAL --out NEW_FILE\n  \
        --list-group DIR\n  --recover-group SPOOL --out NEW_DIR";

    // Keep native paths intact, even if an existing file has a non-UTF-8
    // name. A path beginning with two hyphens can be supplied as ./--name.
    fn path(arg: &OsStr) -> Result<&OsStr> {
        if arg.is_empty() || arg.as_bytes().starts_with(b"--") {
            return Err(USAGE.into());
        }
        Ok(arg)
    }

    fn name(path: &OsStr) -> Value {
        match path.to_str() {
            Some(s) => json!(s),
            None => json!({"bytes": path.as_bytes()}),
        }
    }

    fn explain(error: io::Error) -> String {
        let hint = match error.kind() {
            ErrorKind::AlreadyExists => {
                "Выберите новое выходное имя. Замена файлов и папок запрещена"
            }
            ErrorKind::InvalidData | ErrorKind::UnexpectedEof => {
                "Проверьте обычный файл Radour, таблицу rdtk и целостность звука"
            }
            ErrorKind::FileTooLarge => {
                "Превышен лимит в 1 024 прохода или 64 ГиБ на вход либо выход"
            }
            ErrorKind::WouldBlock => "Файл занят. Дождитесь остановки записи",
            ErrorKind::NotFound => "Проверьте входной файл и родительский каталог результата",
            ErrorKind::InvalidInput => {
                "Для .partial используйте --recover-passes и новое имя без суффикса .partial"
            }
            ErrorKind::Unsupported => "Система не поддерживает запрошенную файловую операцию",
            _ => "Не удалось обработать запись",
        };
        format!("{hint}. {error}")
    }

    fn print_json(report: &Value, published: bool) -> Result<()> {
        let mut stdout = io::stdout().lock();
        writeln!(stdout, "{report}")
            .and_then(|_| stdout.flush())
            .map_err(|error| {
                if published {
                    format!("Результат сохранён, но вывести отчёт JSON не удалось. {error}")
                } else {
                    format!("Не удалось вывести отчёт JSON. {error}")
                }
            })?;
        Ok(())
    }

    fn group_error(error: io::Error) -> String {
        let hint = match error.kind() {
            ErrorKind::InvalidData | ErrorKind::UnexpectedEof => {
                "Проверьте состав папки, целостность аудио и связанного плана или манифеста. Восстановление требует plan.json версии 2 и одного исходника"
            }
            ErrorKind::FileTooLarge => "Превышен лимит 64 ГиБ аудио или 256 КиБ метаданных",
            ErrorKind::InvalidInput => "Выберите новую папку вне папки исходной записи",
            ErrorKind::NotFound => "Проверьте папку группы и родительский каталог результата",
            _ => return explain(error),
        };
        format!("{hint}. {error}")
    }

    // Parse the whole command before creating any files. Never ignore a
    // trailing flag that might change the user's choice of destination.
    let args: Vec<_> = args.take(5).collect();
    if args
        .first()
        .is_some_and(|cmd| cmd == "--list-group" || cmd == "--recover-group")
    {
        let limits = GroupLimits::default();
        let (input, output, group) = match args.as_slice() {
            [cmd, dir] if cmd == "--list-group" => {
                let input = path(dir)?;
                (input, None, list_group(input, limits).map_err(group_error)?)
            }
            [cmd, dir, flag, dest] if cmd == "--recover-group" && flag == "--out" => {
                let (input, output) = (path(dir)?, path(dest)?);
                (
                    input,
                    Some(output),
                    recover_group(input, output, limits).map_err(group_error)?,
                )
            }
            _ => return Err(USAGE.into()),
        };
        let mut report = json!(group);
        report["status"] = json!(if output.is_some() {
            "recovered"
        } else {
            "listed"
        });
        report["input"] = name(input);
        report["output"] = output.map_or(Value::Null, name);
        return print_json(&report, output.is_some());
    }
    let limits = PassLimits::default();
    let (status, input, output, info) = match args.as_slice() {
        [cmd, file] if cmd == "--list-passes" => {
            let input = path(file)?;
            let info = list_passes(input, limits).map_err(explain)?;
            ("listed", input, None, info)
        }
        [cmd, file, flag, dest] if flag == "--out" => {
            let (input, output) = (path(file)?, path(dest)?);
            let (status, info) = if cmd == "--split-passes" {
                (
                    "split",
                    split_passes(input, output, limits).map_err(explain)?,
                )
            } else if cmd == "--recover-passes" {
                (
                    "recovered",
                    recover_passes(input, output, limits).map_err(explain)?,
                )
            } else {
                return Err(USAGE.into());
            };
            (status, input, Some(output), info)
        }
        _ => return Err(USAGE.into()),
    };

    let table = info.passes;
    let punch = table.punch();
    let passes: Vec<_> = table
        .iter()
        .map(|pass| {
            json!({
                "index": pass.index,
                "file": pass.file_name(),
                "frames": pass.source.end - pass.source.start,
                "partial": pass.partial,
                "time_reference": pass.timeline.start,
                "source": pass.source,
                "input": pass.input,
                "timeline": pass.timeline,
            })
        })
        .collect();
    let report = json!({
        "status": status,
        "input": name(input),
        "output": output.map(name),
        "rate": info.rate,
        "channels": info.channels,
        "frames": table.frames(),
        "time_reference": punch.start,
        "pass_count": table.len(),
        "split_bytes": info.split_bytes()?,
        "punch": { "start": punch.start, "end": punch.end, "repeat_every": punch.repeat_every },
        "passes": passes,
    });
    print_json(&report, output.is_some())
}
