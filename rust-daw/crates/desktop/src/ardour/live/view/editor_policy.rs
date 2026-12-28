// SPDX-License-Identifier: GPL-3.0-or-later
//! HOST-04/10. Preferences only affect future double clicks. DSP, current
//! editors, session data and the explicit workspace commands are independent.
use super::*;
use serde::{Deserialize, Serialize};
#[derive(Clone, Copy, PartialEq, Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Policy {
    // Keys are the permanent, append-only indices in effects.inc.h. Do not
    // use the row in a filtered catalogue. The two sets must be disjoint.
    generic_default: bool,
    generic: PluginMask,
    native: PluginMask,
}
#[derive(Clone, Copy, Debug, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum Mode {
    Default,
    Native,
    Generic,
}
use Mode::*;
impl Mode {
    pub(super) fn label(self) -> &'static str {
        match self {
            Default => crate::tr("По умолчанию"),
            Native => crate::tr("Своё окно"),
            Generic => crate::tr("Регуляторы"),
        }
    }
}
impl Policy {
    pub(super) fn valid(self) -> bool {
        self.generic.disjoint(&self.native)
    }
    pub(super) fn current(self, key: Option<u16>) -> Mode {
        if let Some(key) = key {
            if self.generic.contains(key) {
                Generic
            } else if self.native.contains(key) {
                Native
            } else {
                Default
            }
        } else if self.generic_default {
            Generic
        } else {
            Native
        }
    }
    pub(super) fn set(&mut self, key: Option<u16>, mode: Mode) {
        if let Some(key) = key {
            self.generic.set(key, mode == Generic);
            self.native.set(key, mode == Native);
        } else {
            self.generic_default = mode == Generic
        }
    }
    fn prefers_native(self, key: u16) -> bool {
        match self.current(Some(key)) {
            Native => true,
            Generic => false,
            Default => !self.generic_default,
        }
    }
    pub(super) fn status(self, s: &State) -> Value {
        let mut overrides = serde_json::Map::new();
        for e in &s.music.effects {
            let mode = self.current(Some(e.key));
            if mode != Default {
                overrides.insert(e.uri.clone(), json!(mode));
            }
        }
        json!({"default":self.current(None),"overrides":overrides,"external_enabled":native_ui::available()})
    }
}
impl Live {
    pub(super) fn editor_mode(&mut self, args: &Value) -> Result<(), String> {
        let uri = args["uri"]
            .as_str()
            .ok_or(crate::tr("Укажите URI плагина или пустую строку"))?;
        let mode: Mode = serde_json::from_value(args["mode"].clone())
            .map_err(|_| crate::tr("Нет такого режима окна"))?;
        let key = if uri.is_empty() {
            if mode == Default {
                return Err(crate::tr("Задайте тип окна по умолчанию").into());
            }
            None
        } else {
            let effect = self
                .state
                .as_ref()
                .and_then(|s| s.music.effects.iter().find(|e| e.uri == uri))
                .ok_or(crate::tr("Эффект отсутствует"))?;
            if !effect.format.starts_with("Windows ") && !native_ui::has_module(uri) {
                return Err(crate::tr("У этой вставки доступны только общие регуляторы").into());
            }
            Some(effect.key)
        };
        self.change(|p| p.editors.set(key, mode));
        Ok(())
    }
    pub(super) fn preferred_window(&self, slot: &Slot) -> bool {
        native_ui::supported(slot)
            && self.state.as_ref().is_some_and(|s| {
                s.music
                    .effects
                    .iter()
                    .any(|e| e.uri == slot.uri && self.views.current.editors.prefers_native(e.key))
            })
    }
    pub(super) fn editor_options(
        &self,
        cx: &Context<Self>,
        content: Stateful<Div>,
    ) -> Stateful<Div> {
        let policy = self.views.current.editors;
        let row = |name: &str, key: Option<u16>| {
            let mut r = pack()
                .h(px(28.))
                .flex_none()
                .child(label(name.to_owned(), INK).truncate().flex_1().min_w_0());
            for (i, mode) in [Default, Native, Generic].into_iter().enumerate() {
                if mode == Default && key.is_none() {
                    continue;
                }
                r = r.child(
                    tool(
                        cx,
                        ("editor-policy", key.map_or(0, |x| x as usize + 1) * 3 + i),
                        mode.label(),
                        policy.current(key) == mode,
                        move |v, _, _| v.change(|p| p.editors.set(key, mode)),
                    )
                    .text_size(px(11.))
                    .flex_none(),
                );
            }
            r
        };
        let mut list = content
            .child(row(crate::tr("Открывать двойным щелчком"), None))
            .child(
                label(
                    if native_ui::available() {
                        crate::tr("Alt + двойной щелчок открывает регуляторы.")
                    } else {
                        crate::tr("Внешние окна отключены. Доступны общие регуляторы.")
                    },
                    MUTED,
                )
                .flex_none(),
            )
            .child(
                label(
                    crate::tr("У ACE доступны общие регуляторы. Настройки не меняют звук."),
                    MUTED,
                )
                .flex_none(),
            )
            .child(
                pack()
                    .h(px(30.))
                    .flex_none()
                    .child(label(crate::tr("Отдельные плагины"), GOLD).flex_1())
                    .child(tool(
                        cx,
                        "prefs-windows",
                        crate::tr("Плагины и Windows VST…"),
                        false,
                        |v, _, _| v.windows_vst(),
                    ))
                    .child(tool(
                        cx,
                        "reset-editor-policy",
                        crate::tr("Убрать исключения"),
                        false,
                        |v, _, _| {
                            v.change(|p| {
                                p.editors.generic = PluginMask::default();
                                p.editors.native = PluginMask::default()
                            })
                        },
                    )),
            );
        if let Some(s) = self.state.as_ref() {
            for effect in &s.music.effects {
                if effect.format.starts_with("Windows ") || native_ui::has_module(&effect.uri) {
                    list = list.child(row(&effect.name, Some(effect.key)));
                }
            }
        }
        list
    }
}
#[cfg(test)]
mod tests {
    use super::{Mode::*, Policy};
    #[test]
    fn editor_policy_roundtrips_and_follows_default_only_without_explicit_override() {
        let mut p = Policy::default();
        assert!(p.prefers_native(3));
        p.set(Some(3), Native);
        p.set(None, Generic);
        assert!(p.prefers_native(3));
        assert!(!p.prefers_native(4));
        p.set(Some(63), Generic);
        p.set(Some(3), Default);
        assert!(!p.prefers_native(3));
        p.set(None, Native);
        assert!(!p.prefers_native(63));
        assert_eq!(
            p,
            serde_json::from_slice(&serde_json::to_vec(&p).unwrap()).unwrap()
        );
        p.set(Some(63), Native);
        assert!(p.valid() && p.prefers_native(63));
        p.set(Some(127), Generic);
        p.set(Some(255), Native);
        assert!(p.prefers_native(63) && !p.prefers_native(127) && p.prefers_native(255));
        assert_eq!(
            p,
            serde_json::from_slice(&serde_json::to_vec(&p).unwrap()).unwrap()
        );
        p.generic.set(255, true);
        assert!(!p.valid());
    }
}
