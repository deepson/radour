// SPDX-License-Identifier: GPL-3.0-or-later
//! EXP-01/02/03/04/05/06/08. Render on a private Dummy session. Never
//! freewheel the user's JACK graph or attach physical I/O to an offline job.
use super::*;
use daw_control::engine::ExportReport;
use std::fs;

use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;

struct Batch {
    _root: tempfile::TempDir,
    folder: PathBuf,
    from: PathBuf,
}

type Outcome = Result<(Batch, ExportReport), String>;
pub(super) struct Render {
    source_revision: u64,
    worker: Option<thread::JoinHandle<Outcome>>,
    stop: Arc<AtomicBool>,
    progress: mpsc::Receiver<ExportReport>,
}
impl Drop for Render {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(thread) = self.worker.take() {
            let _ = thread.join();
        }
    }
}

fn duplicate(from: &Path, to: &Path, top: bool, cancel: &AtomicBool) -> std::io::Result<()> {
    fs::create_dir(to)?;
    for item in fs::read_dir(from)? {
        if cancel.load(Ordering::Acquire) {
            return Err(std::io::Error::other("Отмена"));
        }
        let i = item?;
        let name = i.file_name();
        let kind = i.file_type()?;
        if top && name == "export" {
            continue;
        }
        if kind.is_dir() {
            duplicate(&i.path(), &to.join(name), false, cancel)?;
        } else if kind.is_file() {
            // fs::copy uses copy_file_range when supported on Linux. On
            // Btrfs this shares data extents, never mutable file identities.
            fs::copy(i.path(), to.join(name))?;
        } else {
            return Err(std::io::Error::other("Недопустимая ссылка в копии"));
        }
    }
    Ok(())
}

fn publish(render: &Batch, report: &mut ExportReport) -> DawResult<()> {
    let name = report.folder.as_ref().ok_or("Нет папки экспорта")?;
    if name.starts_with('.') || name.is_empty() || name.contains(['\\', '/']) {
        return Err("Недопустимое имя папки".into());
    }
    let from = render.from.join(name);
    if !from.symlink_metadata()?.is_dir() {
        return Err("Отсутствует результат экспорта".into());
    }
    for i in 1..=10000 {
        let leaf = if i == 1 {
            name.to_owned()
        } else {
            format!("{name}-{i}")
        };
        let destination = render.folder.join(&leaf);
        #[cfg(target_os = "linux")]
        {
            use rustix::fs::{CWD, RenameFlags, renameat_with};
            match renameat_with(CWD, &from, CWD, &destination, RenameFlags::NOREPLACE) {
                Ok(()) => {}
                Err(rustix::io::Errno::EXIST) => continue,
                Err(e) => return Err(e.into()),
            }
        }
        #[cfg(not(target_os = "linux"))]
        {
            if destination.try_exists()? {
                continue;
            }
            fs::rename(&from, &destination)?;
        }
        report.folder = Some(leaf);
        return Ok(());
    }
    Err("Нет свободного имени результата".into())
}

fn render_job(
    source: &Path,
    host: &Path,
    prefix: Option<&Path>,
    plan: Value,
    stop: Arc<AtomicBool>,
    progress: SyncSender<ExportReport>,
) -> DawResult<(Batch, ExportReport)> {
    let dir = source.parent().ok_or("Нет папки сессии")?;
    let folder = dir.join("export");
    if !folder.try_exists()? {
        fs::create_dir(&folder)?;
    }
    if !folder.symlink_metadata()?.is_dir() {
        return Err("Проверьте папку export".into());
    }
    let root = tempfile::Builder::new()
        .prefix(".mix-")
        .tempdir_in(&folder)?;
    let dest = root.path().join(dir.file_name().ok_or("Нет имени сессии")?);
    duplicate(dir, &dest, true, &stop)?;
    let path = dest.join(source.file_name().ok_or("Нет снимка")?);
    let mut worker = Engine::render_with_prefix(host, &path, prefix)?;
    if stop.load(Ordering::Acquire) {
        return Err("Отмена".into());
    }
    let mut report = worker.start_export(plan)?;
    while report.state == "running" {
        let _ = progress.try_send(report);
        thread::sleep(Duration::from_millis(40));
        report = worker.poll_export(stop.load(Ordering::Acquire))?;
    }
    worker.close()?;
    Ok((
        Batch {
            _root: root,
            folder,
            from: dest.join("export"),
        },
        report,
    ))
}
impl Desk {
    fn validate_export(&self, a: &Value) -> Result<(), &'static str> {
        let s = &self.state.snap.session;
        if s.transport.rolling
            || !s.transport.stopped
            || s.transport.adjusting
            || self.render.is_some()
            || s.transport.analysis.as_ref().is_some_and(|x| x.row >= 0)
        {
            return Err("Сначала остановите транспорт");
        }
        let (start, end) = (
            a["start"].as_i64().unwrap_or(-1),
            a["end"].as_i64().unwrap_or(-1),
        );
        if start < 0 || start >= end || end > s.end {
            return Err("Недопустимый диапазон");
        }
        if self
            .state
            .music
            .console
            .iter()
            .flat_map(|r| &r.slots)
            .any(|s| s.soundfont_missing)
        {
            return Err(
                "Нет банка SoundFont. Выберите другой SF2 в меню инструмента перед экспортом",
            );
        }
        // The worker reopens the session on the offline backend. A
        // live insert would have no external return there.
        if a["format"] != "midi"
            && self
                .state
                .music
                .console
                .iter()
                .flat_map(|r| &r.slots)
                .any(|slot| slot.port_insert.is_some() && slot.enabled)
        {
            return Err("Запишите живой возврат и выключите внешнюю вставку перед экспортом");
        }
        if a["format"] == "analysis" {
            if !self
                .state
                .music
                .console
                .iter()
                .any(|r| r.master && r.outputs == 2)
            {
                return Err("Для анализа нужен стереомастер");
            }
            return Ok(());
        }
        let label = a["label"].as_str().unwrap_or("");
        if label.is_empty()
            || label.trim() != label
            || label.len() > 96
            || label.starts_with('.')
            || label.ends_with('.')
            || label
                .chars()
                .any(|c| c.is_control() || "/\\:*?\"<>|".contains(c))
        {
            return Err("Недопустимое имя экспорта");
        }
        let routes = a["routes"].as_array().ok_or("Нужен список полос")?;
        let midi = a["format"] == "midi";
        if (midi && routes.is_empty())
            || routes.len() > 32
            || routes.iter().enumerate().any(|(i, id)| {
                routes[..i].contains(id)
                    || !self.state.music.console.iter().any(|r| {
                        r.id == *id
                            && if midi {
                                r.midi_outputs == 1
                            } else {
                                (1..=32).contains(&r.outputs)
                            }
                    })
            })
        {
            return Err("Проверьте полосы для экспорта");
        }
        if a["bits"] == 32 && (a["format"] == "flac" || a["dither"] == true) {
            return Err("Для FLAC или дизеринга выберите 16 или 24 бита");
        }
        Ok(())
    }
    pub(super) fn export_audio(&mut self, plan: Option<Value>) -> DawResult<String> {
        let Some(plan) = plan else {
            self.advance_export(true);
            return Ok("Экспорт остановлен".into());
        };
        self.validate_export(&plan)?;
        // Synchronize MIDI, LV2 state and automation through the native save
        // path, just as on close. Only the private working copy is saved.
        if self.changed {
            self.execute(Action::Save)?;
        }

        let source = self.state.model.file.clone();
        let host = self.host.clone();
        let prefix = self.state.music.windows_prefix.clone();
        let pending = ExportReport {
            measurement: None,
            measured_revision: None,
            state: "running".into(),
            start: plan["start"].as_i64().unwrap(),
            total: plan["end"].as_i64().unwrap() - plan["start"].as_i64().unwrap(),
            done: 0,
            post: false,
            format: plan["format"].as_str().unwrap_or("").into(),
            bits: plan["bits"].as_u64().unwrap_or_default() as u8,
            files: vec![],
            reason: None,
            folder: None,
        };
        let stop = Arc::new(AtomicBool::new(false));
        let flag = stop.clone();
        let (notify, progress) = mpsc::sync_channel(2);
        // Keep disk copies, plugin instantiation and shutdown off the
        // controller so callers can observe and cancel the job at any time.
        let worker = thread::Builder::new()
            .name("offline-export".into())
            .spawn(move || {
                render_job(&source, &host, prefix.as_deref(), plan, flag, notify)
                    .map_err(|e| e.to_string())
            })?;
        self.render = Some(Render {
            source_revision: self.state.snap.version.revision,
            worker: Some(worker),
            stop,
            progress,
        });
        let analysis = pending.format == "analysis";
        let midi = pending.format == "midi";
        self.report = Some(pending);
        self.sync_report();
        Ok(if analysis {
            "Анализ громкости"
        } else if midi {
            "Экспорт MIDI"
        } else {
            "Экспорт аудио"
        }
        .into())
    }
    fn sync_report(&mut self) {
        if let Some(a) = self.state.snap.session.transport.analysis.as_mut() {
            a.export = self.report.clone();
        }
    }
    pub(super) fn advance_export(&mut self, cancel: bool) {
        let Some(mut render) = self.render.take() else {
            return;
        };
        while let Ok(update) = render.progress.try_recv() {
            self.report = Some(update);
        }
        if !cancel && render.worker.as_ref().is_some_and(|t| !t.is_finished()) {
            self.render = Some(render);
            self.sync_report();
            return;
        }
        render.stop.store(cancel, Ordering::Release);
        let result = render
            .worker
            .take()
            .unwrap()
            .join()
            .unwrap_or_else(|_| Err("Сбой процесса экспорта".into()));
        if cancel {
            if let Some(report) = &mut self.report {
                report.state = "cancelled".into();
            }
        } else {
            // The controller is the only publisher. Until this point even a
            // fully rendered job can safely be cancelled without visible files.
            let result = result.and_then(|(batch, mut report)| {
                if report.state == "finished" {
                    if report.format == "analysis" {
                        if report.measurement.is_none() {
                            return Err("Нет данных измерителя".to_owned());
                        }
                        report.measured_revision = Some(render.source_revision);
                    } else {
                        publish(&batch, &mut report).map_err(|e| e.to_string())?;
                    }
                }
                Ok(report)
            });
            match result {
                Ok(report) => self.report = Some(report),
                Err(message) => {
                    if let Some(report) = &mut self.report {
                        report.state = "failed".into();
                        report.reason = Some(message);
                    }
                }
            }
        }
        self.sync_report();
    }
}
