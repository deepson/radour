// SPDX-License-Identifier: GPL-3.0-or-later
//! Dragging changes presentation order, not signal flow. The native owner
//! validates all IDs again and handles one atomic undo for a whole block.
use super::*;

#[derive(Clone)]
pub(super) struct Moving {
    id: String,
    title: String,
    color: u32,
}
impl Moving {
    pub fn from_strip(r: &Strip) -> Self {
        Self {
            id: r.id.clone(),
            title: r.name.clone(),
            color: mixer::color(r),
        }
    }
}

impl Render for Moving {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        label(format!("↕  {}", self.title), INK)
            .bg(rgb(tint(self.color, BLACK, 67)))
            .px_2()
            .py_1()
            .max_w(px(220.))
            .truncate()
            .shadow_md()
    }
}

impl Live {
    pub(super) fn shift_tracks(&mut self, key: &str) {
        let ids = self.marked_lanes();
        if self.state.as_ref().is_some_and(|s| {
            s.music
                .console
                .iter()
                .any(|r| r.master && ids.contains(&r.id))
        }) {
            self.status = crate::tr("Мастер закреплён").into();
            return;
        }
        self.send(Action::Console(
            json!({"op":"console.reorder","tracks":ids,"mode":key,"target":""}),
        ));
    }
    pub(super) fn drop_rows(cx: &Context<Self>, body: Div, strip: &Strip) -> Div {
        if strip.master || !cx.has_active_drag() {
            return body;
        }
        // Separate halves make the drop position unambiguous in either direction.
        body.relative().children([true, false].map(|before| {
            let target = strip.id.clone();
            div()
                .absolute()
                .left_0()
                .right_0()
                .h(relative(0.5))
                .when(before, |d| d.top_0().border_t_2())
                .when(!before, |d| d.bottom_0().border_b_2())
                .border_color(rgba(0))
                .drag_over::<Moving>(|s, _, _, _| s.border_color(rgb(GREEN)).bg(rgba(0x9de48125)))
                .on_drop(cx.listener(move |v, item: &Moving, _, cx| {
                    cx.stop_propagation();
                    let ids = if v.selected_lane(&item.id) {
                        v.marked_lanes()
                    } else {
                        vec![item.id.clone()]
                    };
                    if !ids.contains(&target) {
                        v.send(Action::Console(
                            json!({"op":"console.reorder","tracks":ids,"target":target,
                            "mode":if before{"before"}else{"after"}}),
                        ));
                    }
                    cx.notify();
                }))
        }))
    }
}
