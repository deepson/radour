// SPDX-License-Identifier: GPL-3.0-or-later
//! UX-01/03/06/09. Scope the palette to synchronous GPUI element construction.
//! Multiple windows can have different profiles. Do not retain it in a callback:
//! capture resolved colours for deferred canvas/drag painting.
use super::{cinema::Palette, *};
use std::cell::Cell;

thread_local! {
    static CURRENT: Cell<Option<Palette>> = const { Cell::new(None) };
}
#[must_use]
pub(super) struct Scope(Option<Palette>);
pub(super) fn enter(palette: Option<Palette>) -> Scope {
    Scope(CURRENT.replace(palette))
}
impl Drop for Scope {
    fn drop(&mut self) {
        CURRENT.set(self.0);
    }
}
pub(super) fn current() -> Option<Palette> {
    CURRENT.get()
}

impl Palette {
    // Only shared UI tokens. Audio channel colours and illustrations are literal.
    pub(crate) fn ui(self, color: u32) -> u32 {
        match color {
            INK => self.text,
            MUTED => self.sub,
            GREEN => self.mint(),
            RED => self.alert(),
            GOLD => self.accent,
            BLACK => self.base,
            LANE => self.panel,
            BAR => self.raised,
            0x285473 => self.hot(),
            0x35485a => self.hover_fill(),
            0x191b1d => self.edge,
            _ => color,
        }
    }
    fn hover_fill(self) -> u32 {
        tint(self.accent, self.button, if self.light() { 8 } else { 14 })
    }
}
pub(super) fn surface(color: u32) -> u32 {
    current().map_or(color, |c| c.ui(color))
}
pub(super) fn label(text: impl Into<SharedString>, color: u32) -> Div {
    crate::ardour::view::paint::label(text, surface(color))
}

macro_rules! role {
    ($name:ident, $color:expr) => {
        pub(super) fn $name(classic: u32) -> Rgba {
            rgb(current().map_or(classic, $color))
        }
    };
}
role!(panel, |c| c.panel);
role!(raised, |c| c.raised);
role!(entry, |c| c.base);
role!(button, |c| c.button);
role!(edge, |c| c.edge);
role!(selected, |c| c.hot());
role!(hover, |c| c.hover_fill());
role!(accent, |c| c.accent);
role!(mint, |c| c.mint());
role!(quiet, |c| c.dim);
role!(connected, |c| tint(c.mint(), c.base, 22));
pub(super) fn primary(b: Stateful<Div>) -> Stateful<Div> {
    b.when_some(current(), |b, c| {
        b.bg(rgb(c.accent))
            .border_color(rgb(c.accent))
            .text_color(rgb(if c.light() { 0xffffff } else { c.base }))
            .font_weight(FontWeight::MEDIUM)
            .px_2()
    })
}
pub(super) fn scrim(classic: u32) -> Rgba {
    rgba(current().map_or(classic, |c| if c.light() { 0x121b303d } else { 0x03061575 }))
}

#[cfg(test)]
mod tests {
    use super::{BLACK, GREEN, INK, cinema, current, enter, surface};
    #[test]
    fn nested_profiles_restore_their_own_controls() {
        assert_eq!(surface(INK), INK);
        let c = cinema::Theme::Studio.palette();
        {
            let _studio = enter(Some(c));
            assert_eq!(surface(INK), c.text);
            assert_eq!(surface(GREEN), c.mint());
            assert_eq!(surface(0xd58b19), 0xd58b19);
            {
                let _classic = enter(None);
                assert_eq!(surface(BLACK), BLACK);
            }
            assert_eq!(surface(BLACK), c.base);
        }
        assert!(current().is_none());
    }
    #[test]
    fn readable_text_on_dialog_fields_and_selection() {
        fn luminance(c: u32) -> f64 {
            let part = |shift: u32| {
                let x = f64::from((c >> shift) & 255) / 255.;
                if x <= 0.04045 {
                    x / 12.92
                } else {
                    ((x + 0.055) / 1.055).powf(2.4)
                }
            };
            0.2126 * part(16) + 0.7152 * part(8) + 0.0722 * part(0) + 0.05
        }
        for (theme, _) in cinema::Theme::ALL {
            let c = theme.palette();
            for bg in [c.base, c.panel, c.raised, c.button, c.hot(), c.hover_fill()] {
                let ratio = luminance(c.text) / luminance(bg);
                assert!(ratio.max(1. / ratio) >= 4.5, "{theme:?} on {bg:#x}");
            }
        }
    }
}
