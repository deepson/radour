// SPDX-License-Identifier: GPL-3.0-or-later
//! REC-01/02/03. Local destinations only. Revalidate all physical connections
//! before starting the disk writers. Selecting tracks never starts recording.
use super::*;

type Plan = (String, Vec<(String, u32)>);

impl Live {
    pub(super) fn armed_for(&self, id: &str) -> bool {
        self.record_targets.iter().any(|key| key == id)
    }
    pub(super) fn batch_plan(&self, ids: &[String]) -> Result<Plan, String> {
        let s = self.state.as_ref().ok_or(crate::tr("Нет сессии"))?;
        if !(2..=9).contains(&ids.len()) {
            return Err(crate::tr(
                "Одновременно доступны до восьми аудиовходов и одна MIDI-дорожка",
            )
            .into());
        }
        let mut lanes = Vec::new();
        let mut payload = Vec::new();
        let mut channels = 0;
        let mut midi = false;
        for (i, id) in ids.iter().enumerate() {
            if ids[..i].contains(id) {
                return Err(crate::tr("Дорожка уже включена в дубль").into());
            }
            let r = s
                .music
                .console
                .iter()
                .find(|r| &r.id == id)
                .ok_or(crate::tr("Нет дорожки"))?;
            self.check_writer(id, true)
                .map_err(|why| format!("{} · {why}", r.name))?;
            if r.midi_track {
                if midi {
                    return Err(crate::tr("Вместе с аудио можно записать одну дорожку MIDI").into());
                }
                midi = true;
                payload.push(json!({"id":id,"midi":true}));
                lanes.push((id.clone(), 0));
            } else {
                channels += r.inputs;
                if channels > 8 {
                    return Err(crate::tr("Одновременно доступны до восьми каналов аудио").into());
                }
                let ports = if r.inputs == 1 {
                    vec![r.external_in[0].1.as_str()]
                } else {
                    mixer::take_ports(r).ok_or(crate::tr("Проверьте подключения дорожки"))?
                };
                payload.push(json!({"id":id,"ports":ports}));
                lanes.push((id.clone(), r.inputs));
            }
        }
        Ok((format!("@TAKES:{}", Value::Array(payload)), lanes))
    }
    pub(super) fn set_take_target(&mut self, id: &str) -> Result<(), String> {
        self.set_take_targets(if id.is_empty() {
            vec![]
        } else {
            vec![id.to_owned()]
        })
    }
    pub(super) fn set_take_targets(&mut self, ids: Vec<String>) -> Result<(), String> {
        if self.arming || self.waiting || self.state.as_ref().is_none_or(|s| s.punch.is_some()) {
            return Err(crate::tr("Сначала завершите текущую операцию").into());
        }
        self.status = match ids.as_slice() {
            [] => crate::tr("Следующий дубль на новой дорожке").into(),
            [id] => {
                let s = self.state.as_ref().ok_or(crate::tr("Нет сессии"))?;
                let r = s
                    .music
                    .console
                    .iter()
                    .find(|r| &r.id == id)
                    .ok_or(crate::tr("Нет дорожки"))?;
                if !r.midi_track && r.inputs == 1 && !r.external_in.is_empty() {
                    self.check_writer(id, true)?;
                    let port = &r.external_in[0].1;
                    if s.ports.inputs.contains(port) {
                        self.input = Some(port.clone());
                    } else if !s.ports.app_sources.contains(port)
                        && !r
                            .io_processors
                            .iter()
                            .any(|p| p.input && p.local == *port && p.connected)
                    {
                        return Err(crate::tr("Обновите список входов").into());
                    }
                } else {
                    self.check_take_target(id)?;
                }
                crate::i18n::message(
                    "Следующий дубль на дорожке «{}»   ·   Shift+Space — запись",
                    &[format_args!("{}", r.name)],
                )
            }
            _ => {
                self.batch_plan(&ids)?;
                crate::i18n::message(
                    "Подготовлено дорожек   ·   {}   ·   Shift+Space — запись",
                    &[format_args!("{}", ids.len())],
                )
            }
        };
        self.record_targets = ids;
        Ok(())
    }
    fn toggle_members(&mut self, ids: Vec<String>) {
        if ids.is_empty() {
            self.status = crate::tr("Выберите доступные для записи дорожки").into();
            return;
        }
        let mut next = self.record_targets.clone();
        if ids.iter().all(|id| self.armed_for(id)) {
            next.retain(|id| !ids.contains(id));
        } else {
            next.extend(ids.into_iter().filter(|id| !self.armed_for(id)));
        }
        if let Err(message) = self.set_take_targets(next) {
            self.status = message;
        }
    }
    pub(super) fn toggle_member(&mut self, id: &str) {
        self.toggle_members(vec![id.to_owned()]);
    }
    pub(super) fn toggle_track_record(&mut self) {
        let mut ids = self.marked_lanes();
        if ids.len() > 1
            && let Some(s) = self.state.as_ref()
        {
            ids.retain(|id| {
                s.music
                    .console
                    .iter()
                    .any(|r| &r.id == id && r.recordable && !r.record_safe)
            });
        }
        self.toggle_members(ids);
    }
    pub(super) fn arm_connected(&mut self) {
        let Some(s) = self.state.as_ref() else { return };
        let ids: Vec<_> = s
            .music
            .console
            .iter()
            .filter(|r| self.check_writer(&r.id, true).is_ok())
            .map(|r| r.id.clone())
            .collect();
        if ids.is_empty() {
            self.status = crate::tr("Подключите входы доступных для записи дорожек").into();
        } else if let Err(message) = self.set_take_targets(ids) {
            self.status = message;
        }
    }
}
