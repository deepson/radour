// SPDX-License-Identifier: GPL-3.0-or-later
use super::*;
use daw_lab_audio::capture::{Capture, peak_step};
use std::path::Path;

fn db(v: f32) -> String {
    if v > 0. {
        format!("{:+.1}", 20. * v.log10())
    } else {
        "−∞".into()
    }
}

fn strip(
    title: &str,
    color: u32,
    data: Vec<f32>,
    scale: Scale,
    now: u64,
    rate: u32,
    height: f32,
) -> Div {
    let mut area = div()
        .flex_1()
        .h_full()
        .relative()
        .overflow_hidden()
        .bg(rgb(0x232527));
    for (x, _) in scale.ticks(rate) {
        area = area.child(line(x, 0x414347));
    }
    let slot = peak_step(rate) as f32 * scale.width / scale.len as f32;
    let wave = canvas(
        |_, _, _| (),
        move |b, _, w, _| {
            let mid = f32::from(b.size.height) / 2.;
            w.paint_quad(fill(
                Bounds::new(
                    b.origin + point(px(0.), px(mid)),
                    size(b.size.width, px(1.)),
                ),
                rgb(0x525458),
            ));
            for (i, &v) in data.iter().enumerate() {
                let half = (v.min(1.) * mid).max(0.5);
                w.paint_quad(fill(
                    Bounds::new(
                        b.origin + point(px(i as f32 * slot), px(mid - half)),
                        size(px(slot.ceil()), px(2. * half)),
                    ),
                    rgb(if v >= 1. { RED } else { color }),
                ));
            }
        },
    )
    .size_full();
    div()
        .flex()
        .flex_none()
        .w_full()
        .h(px(height))
        .border_b_1()
        .border_color(rgb(0x151619))
        .child(
            div()
                .w(px(SIDE))
                .h_full()
                .flex()
                .items_center()
                .px_3()
                .border_l_4()
                .border_color(rgb(color))
                .bg(rgb(0x383a3d))
                .child(label(title.to_owned(), INK).font_weight(FontWeight::MEDIUM)),
        )
        .child(area.child(wave).child(line(scale.x(now), RED)))
}

impl Editor {
    pub(super) fn live_take(
        &self,
        cx: &Context<Self>,
        stream: &Capture,
        path: &Path,
        at: u64,
        peaks: &[f32],
        size: Size<Pixels>,
    ) -> Div {
        let rate = self.session.rate;
        let time = stream.take_frames();
        let now = at + time as u64;
        let guide = matches!(self.input, Some(Input::Mic { guide: Some(_), .. }));
        let step = peak_step(rate);
        let first = time.saturating_sub(2 * rate as usize) / step;
        let count = (6 * rate as usize).div_ceil(step);
        let scale = Scale {
            start: at + (first * step) as u64,
            len: 6 * u64::from(rate),
            width: (f32::from(size.width) - SIDE).max(1.),
        };
        let height =
            ((f32::from(size.height) - 255.) / if guide { 2. } else { 1. }).clamp(72., 230.);
        let mut ruler = div()
            .flex_1()
            .h_full()
            .relative()
            .overflow_hidden()
            .bg(rgb(0x141517));
        for (x, text) in scale.ticks(rate) {
            ruler = ruler.child(line(x, 0x696b6f)).child(
                label(text, DIM)
                    .absolute()
                    .top(px(7.))
                    .left(px(x + 4.))
                    .text_size(px(12.)),
            );
        }
        let status = if stream.frames() == 0 {
            crate::tr("Ожидание входа…")
        } else if !guide {
            crate::tr("Без фонограммы")
        } else if stream.guide_playing() {
            crate::tr("Играет фонограмма")
        } else if time == 0 {
            crate::tr("Синхронизация…")
        } else {
            crate::tr("Фонограмма закончилась")
        };
        let peak = stream.peak();
        let highest = stream.peak_hold();
        let level = |v: f32| ((20. * v.log10() + 60.) / 60.).clamp(0., 1.);
        let bar = div()
            .relative()
            .flex_1()
            .h(px(12.))
            .bg(rgb(0x121314))
            .overflow_hidden()
            .child(
                div()
                    .h_full()
                    .w(relative(level(peak)))
                    .bg(rgb(if peak >= 1. {
                        RED
                    } else if peak > 0.7 {
                        AMBER
                    } else {
                        GREEN
                    })),
            )
            .child(
                div()
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .left(relative(level(highest).min(0.997)))
                    .w(px(2.))
                    .bg(rgb(if highest >= 1. { RED } else { INK })),
            );
        let bins = time.div_ceil(step).saturating_sub(first).min(count);
        div().size_full().flex().flex_col().bg(rgb(BG))
            .child(row().h(px(36.)).px_3().bg(rgb(0x202123))
                .on_mouse_down(MouseButton::Left,|_,w,_|w.start_window_move())
                .child(label("RUDOUR",GREEN).font_weight(FontWeight::BOLD))
                .child(label(crate::i18n::message("    /    {}    ·    Новый дубль", &[format_args!("{}",self.session.name)]),INK).flex_1().truncate())
                .child(label(crate::i18n::message("{} Гц    ·    {}    ·    моно", &[format_args!("{}",rate),format_args!("{}",self.capture_backend)]),DIM)))
            .child(row().h(px(58.)).px_3().bg(rgb(BAR))
                .child(label(crate::tr("●  Запись   "),RED).text_size(px(17.)))
                .child(label(clock(time as u64,rate),0x92db56).font_family("monospace").text_size(px(23.))
                    .bg(rgb(0x101212)).px_3().rounded_sm())
                .child(label(crate::i18n::message("    Позиция   {}", &[format_args!("{}",clock(now,rate))]),INK).text_size(px(16.)))
                .child(div().flex_1())
                .child(label(format!("{status}    "),DIM))
                .child(btn(cx,"finish",if self.input.as_ref().is_some_and(Input::bwf){crate::tr("■  Остановить и сохранить WAV")}else{crate::tr("■  Остановить и добавить в копию")},true,|v,_,_|v.take_action())))
            .child(div().flex().h(px(32.)).flex_none()
                .child(div().w(px(SIDE)).h_full().flex().items_center().px_3().bg(rgb(BAR))
                    .child(label(crate::i18n::message("Начало   {}", &[format_args!("{}",clock(at,rate))]),DIM)))
                .child(ruler.child(line(scale.x(now),RED))))
            .when(guide,|lane|lane.child(strip(crate::tr("Фонограмма"),0x9ac1de,
                peaks.get(first..).unwrap_or_default().iter().copied().take(count).collect(),scale,now,rate,height)))
            .child(strip(crate::tr("Вход   ·   моно"),0xecba92,stream.input_peaks(first*step,bins),scale,now,rate,height))
            .child(row().px_3().h(px(42.)).bg(rgb(0x333537))
                .child(label(crate::i18n::message("Вход   {} дБFS", &[format_args!("{}",db(peak))]),INK).w(px(SIDE-16.)))
                .child(bar)
                .child(label(crate::i18n::message("    Максимум   {} дБFS", &[format_args!("{}",db(highest))]),if highest>=1.{RED}else{INK})))
            .child(div().flex_1())
            .child(row().h(px(32.)).px_3()
                .child(label(crate::tr("Пробел   Остановить      ·      До 3 минут      ·      Мониторинг входа выключен"),DIM))
                .child(div().flex_1())
                .when(highest>=1.,|b|b.child(label(crate::tr("Пик достиг 0 дБFS"),RED))))
            .child(label(path.display().to_string(),DIM).px_3().py_2().bg(rgb(0x202123)).truncate())
    }
}
