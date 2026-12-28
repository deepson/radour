// SPDX-License-Identifier: GPL-3.0-or-later
//! HOST-05/06/15/16. Match Ardour's opt-in plug-in keyboard focus.
//! Only the focused GPUI window supplies events. No global keyboard hooks.
use super::*;
use std::cell::Cell;
use std::rc::Rc;

/// Several inserts may accept keys, but just one card can have focus in
/// the main window. Detached editors have their own window focus.
pub(super) struct Keyboard {
    token: u64,
    enabled: Cell<bool>,
    target: Rc<Cell<Option<u64>>>,
}
impl Keyboard {
    pub fn new(token: u64, target: Rc<Cell<Option<u64>>>) -> Self {
        Self {
            token,
            target,
            enabled: Cell::new(false),
        }
    }
    pub fn enabled(&self) -> bool {
        self.enabled.get()
    }
    pub fn set(&self, enabled: bool, detached: bool) {
        self.enabled.set(enabled);
        if enabled && !detached {
            self.select();
        } else {
            self.blur();
        }
    }
    pub fn select(&self) {
        self.target.set(self.enabled().then_some(self.token));
    }
    pub fn blur(&self) {
        if self.target.get() == Some(self.token) {
            self.target.set(None);
        }
    }
    pub fn button(self: &Rc<Self>, id: impl Into<ElementId>, detached: bool) -> Stateful<Div> {
        let keys = self.clone();
        let plugin = self.enabled();
        let hint = if plugin {
            crate::tr("Клавиши получает плагин. Нажмите, чтобы вернуть горячие клавиши Radour.")
        } else {
            crate::tr("Клавиши получает Radour. Нажмите для ввода текста и сочетаний в плагине.")
        };
        label(
            if plugin {
                crate::tr("Клав. FX")
            } else {
                crate::tr("Клав. DAW")
            },
            INK,
        )
        .id(id)
        .flex_none()
        .text_size(px(11.))
        .line_height(px(18.))
        .px_1()
        .rounded(px(3.))
        .border_1()
        .border_color(rgb(0x17181a))
        .bg(if plugin {
            shade(0x488b43, 0x356b39)
        } else {
            shade(0x585656, 0x3c3a3a)
        })
        .cursor_pointer()
        .hover(|v| v.border_color(rgb(0xabbccb)))
        .tooltip(move |_, app| app.new(|_| icons::Hint(hint.into())).into())
        .on_click(move |_, w, cx| {
            keys.set(!plugin, detached);
            w.refresh();
            cx.stop_propagation();
        })
    }
}

// X keysyms for the private Xvfb display. A whole chord, including releases,
// travels in one packet. Changing focus mid-chord cannot leave Ctrl held on a
// shared display. Unknown multi-character names must not type their first letter.
pub(super) fn chord(k: &Keystroke) -> Option<String> {
    let m = k.modifiers;
    let mut shift = m.shift;
    let sym = match k.key.as_str() {
        "backspace" => 0xff08,
        "tab" => 0xff09,
        "enter" | "return" => 0xff0d,
        "escape" => 0xff1b,
        "space" | " " => 32,
        "home" => 0xff50,
        "left" => 0xff51,
        "up" => 0xff52,
        "right" => 0xff53,
        "down" => 0xff54,
        "pageup" => 0xff55,
        "pagedown" => 0xff56,
        "end" => 0xff57,
        "insert" => 0xff63,
        "delete" => 0xffff,
        f if f.starts_with('f') && f.len() > 1 => {
            let n = f[1..].parse::<u32>().ok()?;
            if !(1..=24).contains(&n) {
                return None;
            }
            0xffbd + n
        }
        key => {
            let printable = |s: &str| {
                let mut cs = s.chars();
                let c = cs.next()?;
                (c.is_ascii_graphic() && cs.next().is_none()).then_some(c)
            };
            let c = k
                .key_char
                .as_deref()
                .and_then(printable)
                .or_else(|| printable(key))?;
            shift |= c.is_ascii_uppercase() || "~!@#$%^&*()_+{}|:\"<>?".contains(c);
            c.to_ascii_lowercase() as u32
        }
    };
    let mods = [
        (m.control, 0xffe3),
        (m.alt, 0xffe9),
        (shift, 0xffe1),
        (m.platform, 0xffeb),
    ];
    let mut packet = String::new();
    for (down, code) in mods {
        if down {
            packet += &format!("k{code} 1\n");
        }
    }
    packet += &format!("k{sym} 1\nk{sym} 0\n");
    for (down, code) in mods.into_iter().rev() {
        if down {
            packet += &format!("k{code} 0\n");
        }
    }
    Some(packet)
}

#[cfg(test)]
mod tests {
    use super::{Cell, Keyboard, Keystroke, Rc, chord};
    #[test]
    fn inline_selection_does_not_follow_hover_or_another_window() {
        let target = Rc::new(Cell::new(None));
        let a = Keyboard::new(1, target.clone());
        let b = Keyboard::new(2, target.clone());
        assert!(!a.enabled());
        a.select();
        assert_eq!(target.get(), None);
        a.set(true, false);
        b.set(true, true);
        assert_eq!(target.get(), Some(1));
        b.set(true, false);
        a.blur();
        assert_eq!(target.get(), Some(2));
        b.blur();
        assert_eq!(target.get(), None);
        a.select();
        assert_eq!(target.get(), Some(1));
        a.set(false, false);
        assert_eq!(target.get(), None);
    }
    #[test]
    fn private_display_gets_balanced_chords_and_no_spurious_letters() {
        let key = |s: &'static str| chord(&Keystroke::parse(s).unwrap());
        assert_eq!(key("space").as_deref(), Some("k32 1\nk32 0\n"));
        assert_eq!(
            key("ctrl-shift-s").as_deref(),
            Some("k65507 1\nk65505 1\nk115 1\nk115 0\nk65505 0\nk65507 0\n")
        );
        assert_eq!(key("f6").as_deref(), Some("k65475 1\nk65475 0\n"));
        assert!(key("capslock").is_none());
    }
}
