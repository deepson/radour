// SPDX-License-Identifier: GPL-3.0-or-later
//! Floating tool windows observe the owner snapshot, never the audio engine.
use super::*;

pub(super) trait Companion: Render + Sized + 'static {
    const TITLE: &'static str;
    const MIN: (f32, f32);
    const OFFSET_Y: f32 = 0.;
    fn panel(owner: &mut Live) -> &mut Panel<Self>;
    fn initial(s: &State) -> (f32, f32);
    fn deactivate(&mut self, _cx: &mut Context<Self>) {}
    fn create(owner: WeakEntity<Live>, focus: FocusHandle) -> Self;
}
pub(super) struct Panel<T: Companion> {
    pub visible: bool,
    opening: bool,
    handle: Option<WindowHandle<T>>,
}
impl<T: Companion> Default for Panel<T> {
    fn default() -> Self {
        Self {
            visible: false,
            opening: false,
            handle: None,
        }
    }
}
impl<T: Companion> Panel<T> {
    pub fn status(&self) -> Value {
        json!({"visible":self.handle.is_some(),"pending":self.opening||self.handle.is_some()!=self.visible})
    }
}
impl<T: Companion> Panel<T> {
    pub(super) fn sync(&mut self, cx: &mut Context<Live>, state: Option<&State>, closing: bool) {
        if let Some(window) = self.handle {
            if window.read(cx).is_err() {
                *self = Panel::default();
                cx.notify();
            } else if !self.visible || closing {
                *self = Panel::default();
                let _ = window.update(cx, |_, w, _| w.remove_window());
                cx.notify();
            }
            return;
        }
        if !self.visible || self.opening || closing {
            return;
        }
        let Some(s) = state else { return };
        let (width, height) = T::initial(s);
        let area = display_size(cx).unwrap_or(size(px(1024.), px(768.)));
        let mut bounds = Bounds::centered(
            None,
            size(px(width).min(area.width), px(height).min(area.height)),
            cx,
        );
        let margin = ((area.height - bounds.size.height) * 0.5).max(px(0.));
        bounds.origin.y += px(T::OFFSET_Y).clamp(-margin, margin);
        self.opening = true;
        let owner = cx.weak_entity();
        let pending = cx.open_window(
            WindowOptions {
                titlebar: None,
                kind: WindowKind::Floating,
                window_decorations: Some(WindowDecorations::Client),
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                window_min_size: Some(size(px(T::MIN.0), px(T::MIN.1))),
                ..Default::default()
            },
            move |w, cx| {
                w.set_window_title(crate::tr(T::TITLE));
                cx.new(|cx: &mut Context<T>| {
                    if let Some(live) = owner.upgrade() {
                        cx.observe(&live, |_, _, cx| cx.notify()).detach();
                    }
                    let focus = cx.focus_handle();
                    focus.focus(w, cx);
                    cx.observe_window_activation(w, |tool, w, cx| {
                        if !w.is_window_active() {
                            tool.deactivate(cx);
                        }
                    })
                    .detach();
                    T::create(owner, focus)
                })
            },
        );
        cx.spawn(async move |this, cx| {
            let opened = pending.await;
            let _ = this.update(cx, |v, cx| {
                let panel = T::panel(v);
                panel.opening = false;
                match opened {
                    Ok(handle) if panel.visible => panel.handle = Some(handle),
                    Ok(handle) => {
                        let _ = handle.update(cx, |_, w, _| w.remove_window());
                    }
                    Err(e) => {
                        panel.visible = false;
                        v.status = format!("{} · {e}", crate::tr(T::TITLE));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
}

/// Resolve during render from the owning editor. Tool windows can belong to
/// different sessions, and a theme change does not recreate any of them.
#[derive(Clone, Copy)]
pub(super) struct Chrome {
    palette: cinema::Palette,
    pub classic: bool,
}
impl std::ops::Deref for Chrome {
    type Target = cinema::Palette;
    fn deref(&self) -> &Self::Target {
        &self.palette
    }
}
impl Chrome {
    pub fn from_live(live: &Live) -> Self {
        if live.cinema() {
            Self {
                palette: live.colors(),
                classic: false,
            }
        } else {
            Self {
                palette: cinema::Palette {
                    base: LANE,
                    panel: BAR,
                    raised: 0x282828,
                    button: 0x494949,
                    dark: BLACK,
                    edge: BLACK,
                    sub: MUTED,
                    text: INK,
                    accent: GREEN,
                    ..live.colors()
                },
                classic: true,
            }
        }
    }
    pub fn bar(self, height: f32) -> Div {
        pack()
            .h(px(height))
            .flex_none()
            .w_full()
            .px(px(4.))
            .items_center()
            .bg(rgb(self.raised))
            .border_b_1()
            .border_color(rgb(self.edge))
    }
    pub fn title(self, title: impl Into<SharedString>) -> Div {
        pack()
            .h_full()
            .flex_1()
            .min_w_0()
            .gap(px(6.))
            .pl(px(2.))
            .cursor_move()
            .when(!self.classic, |bar| {
                bar.child(
                    div()
                        .flex_none()
                        .w(px(2.))
                        .h(px(12.))
                        .rounded(px(1.))
                        .bg(rgb(self.accent)),
                )
            })
            .child(
                label(title, self.text)
                    .min_w_0()
                    .flex_1()
                    .truncate()
                    .text_size(px(12.))
                    .font_weight(FontWeight::MEDIUM),
            )
            .on_mouse_down(MouseButton::Right, |e, w, _| w.show_window_menu(e.position))
            .on_mouse_down(MouseButton::Left, |e, w, _| {
                if e.click_count == 2 {
                    w.zoom_window()
                } else {
                    w.start_window_move()
                }
            })
    }
    pub fn dismiss(self) -> Div {
        label("×", self.sub)
            .w(px(23.))
            .h(px(20.))
            .flex_none()
            .rounded(px(4.))
            .text_size(px(16.))
            .line_height(px(19.))
            .text_center()
            .cursor_pointer()
            .hover(|b| b.bg(rgb(0xb13954)).text_color(rgb(0xffffff)))
    }
    pub fn close(self) -> Div {
        self.dismiss().on_mouse_down(MouseButton::Left, |_, w, cx| {
            cx.stop_propagation();
            w.remove_window();
        })
    }
    pub fn control(self, text: impl Into<SharedString>, active: bool) -> Div {
        label(
            text,
            if active && !self.classic {
                self.accent
            } else {
                self.text
            },
        )
        .text_center()
        .h(px(21.))
        .line_height(px(19.))
        .px(px(4.))
        .rounded(px(4.))
        .border_1()
        .border_color(rgb(if active && !self.classic {
            self.accent
        } else {
            self.edge
        }))
        .cursor_pointer()
        .when(self.classic, |b| {
            b.bg(if active {
                shade(0x478f50, 0x366b3e)
            } else {
                shade(0x565656, 0x383838)
            })
        })
        .when(!self.classic, |b| {
            b.bg(rgb(if active { self.hot() } else { self.button }))
        })
        .hover(move |b| b.border_color(rgb(self.accent)))
    }
}
