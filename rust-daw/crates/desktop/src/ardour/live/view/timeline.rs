// SPDX-License-Identifier: GPL-3.0-or-later
use super::*;
mod layers;
impl Live {
    pub(super) fn timeline(
        &self,
        cx: &Context<Self>,
        s: &State,
        scale: Scale,
        height: f32,
        video: bool,
    ) -> Div {
        let session = &s.snap.session;
        let here = self.visible_head(session.transport.sample);
        let full = session.end.max(here).max(1);
        let at =
            (scale.x(self.visible_head(self.display_sample)) * self.factor).round() / self.factor;
        let timing = self.views.current.timing;
        let (header, grid) = self.rulers(cx, s, scale);
        let modern = self.cinema();
        let colors = self.colors();
        let title = |text| {
            label(text, if modern { colors.sub } else { MUTED })
                .text_right()
                .pr_2()
                .text_size(px(11.))
                .h(px(18.))
        };
        let film = self.video.as_ref().filter(|_| video).map(|film| {
            let mut cells = div()
                .flex()
                .flex_1()
                .min_w_0()
                .h_full()
                .bg(rgb(BLACK))
                .overflow_hidden()
                .relative()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |v, e: &MouseDownEvent, _, cx| {
                        if e.click_count == 2 {
                            let at = v.snap_pointer(scale, e.position.x, e.modifiers.alt);
                            v.begin_add(at, false, e.position);
                        } else {
                            v.begin_scrub(scale, e);
                        }
                        cx.notify();
                    }),
                );
            for (a, b, thumb) in film.thumbnails() {
                if b <= a {
                    continue;
                }
                // Round shared edges once at device resolution. Keep the
                // full tile off-screen and let the viewport clip it.
                let edge = |sample| (scale.x(sample) * scale.dpi).round() / scale.dpi;
                let (x, right) = (edge(a), edge(b));
                if right <= x {
                    continue;
                }
                cells = cells.child(
                    div()
                        .absolute()
                        .left(px(x))
                        .top_0()
                        .w(px(right - x))
                        .overflow_hidden()
                        .h_full()
                        .border_r_1()
                        .border_color(rgb(0x1b1b1b))
                        .when_some(thumb, |d, frame| {
                            d.child(img(frame.clone()).size_full().object_fit(ObjectFit::Cover))
                        }),
                );
            }
            if let Some(segments) = s.film.as_ref().and_then(|f| f["video"].as_array()) {
                let first = segments
                    .partition_point(|c| c["end"].as_i64().unwrap_or_default() <= scale.start);
                for (i, c) in segments.iter().enumerate().skip(first) {
                    let a = c["start"].as_i64().unwrap_or_default();
                    let b = c["end"].as_i64().unwrap_or_default();
                    let x = scale.x(a).max(0.);
                    if x >= scale.width {
                        break;
                    }
                    let w = scale.x(b).min(scale.width) - x;
                    let current = (a..b).contains(&here);
                    let color = if current { GOLD } else { 0x85adc1 };
                    cells = cells.child(line(x, color));
                    if w > 8. {
                        cells = cells.child(
                            label(
                                format!(" {}  {}", i + 1, c["name"].as_str().unwrap_or("")),
                                if current { BLACK } else { INK },
                            )
                            .absolute()
                            .left(px(x + 1.))
                            .bottom_0()
                            .h(px(16.))
                            .w(px(w - 1.))
                            .bg(rgb(if current { GOLD } else { 0x344d58 }))
                            .text_size(px(11.))
                            .truncate(),
                        );
                    }
                }
            }
            pack()
                .gap_0()
                .h(px((scale.width / 14.22).clamp(38., 68.)))
                .child(title(crate::tr("Видеолинейка")).w(px(SIDE)).flex_none())
                .child(cells.child(line(at, if modern { colors.needle } else { RED })))
        });
        let cue_strip = s
            .cues
            .as_ref()
            .filter(|c| timing.dialogue && c.visible)
            .map(|sheet| {
                let mut strip = div()
                    .flex_1()
                    .h_full()
                    .relative()
                    .bg(rgb(if modern { colors.panel } else { 0x222325 }))
                    .overflow_hidden();
                for i in sheet
                    .window(scale.start, scale.start + scale.span)
                    .take(1000)
                {
                    let (begin, end, _) = sheet.bounds(i);
                    if end <= scale.start {
                        continue;
                    }
                    let x = scale.x(begin).max(0.);
                    let width = (scale.x(end).min(scale.width) - x).max(2.);
                    let cue = sheet.row(i);
                    let actor = colors.actor(&cue.actor);
                    let text = format!("{}  {}", cue.actor, cue.text.replace('\n', " "));
                    strip = strip.child(
                        div()
                            .absolute()
                            .left(px(x))
                            .w(px(width))
                            .h_full()
                            .overflow_hidden()
                            .when(modern, |b| b.rounded(px(4.)))
                            .bg(rgb(if modern {
                                tint(
                                    actor,
                                    colors.base,
                                    if sheet.selected == Some(i) || (begin..end).contains(&here) {
                                        34
                                    } else {
                                        17
                                    },
                                )
                            } else if sheet.selected == Some(i) {
                                0x89662c
                            } else {
                                0x514b38
                            }))
                            .border_l_1()
                            .border_color(rgb(if modern { actor } else { 0xe4bd65 }))
                            .cursor_pointer()
                            .child(
                                label(text, if modern { colors.text } else { 0xffe6aa })
                                    .truncate()
                                    .px_1()
                                    .py_1(),
                            )
                            .on_mouse_down(
                                MouseButton::Right,
                                cx.listener(move |v, e: &MouseDownEvent, _, cx| {
                                    cx.stop_propagation();
                                    v.open_cue_menu(i, e.position);
                                    cx.notify();
                                }),
                            )
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |v, _, _, cx| {
                                    v.send(Action::Cue(i));
                                    cx.notify();
                                }),
                            ),
                    );
                }
                row()
                    .gap_0()
                    .h(px(28.))
                    .child(
                        label(
                            crate::tr("   Реплики     Alt + ← / →"),
                            if modern { colors.sub } else { 0xe4bd65 },
                        )
                        .w(px(SIDE))
                        .flex_none(),
                    )
                    .child(strip.child(line(at, if modern { colors.needle } else { RED })))
            });
        let height = height.max(56.);
        let wave_scale = waves::moving_view(
            scale,
            self.factor,
            scale.span < full && self.camera.moving(self.views.current.follow),
        );
        let ids = self.lane_ids(s);
        // During capture the session snapshot already has the disk writer's
        // new track. The full console is refreshed only once recording stops.
        let punch = s.punch.filter(|_| self.record_targets.is_empty()).map(|p| {
            let marker = s.music.punch_range.as_ref();
            let x = scale
                .x(marker.filter(|_| s.music.punch_in).map_or(p, |m| m.frame))
                .max(0.);
            let right = marker
                .filter(|_| s.music.punch_out)
                .map_or(at, |m| at.min(scale.x(m.end)));
            let title = session
                .tracks
                .iter()
                .find(|t| t.audio && !s.music.console.iter().any(|r| r.id == t.id))
                .map_or(crate::tr("Дубль"), |t| &t.name);
            pack()
                .gap_0()
                .h(px(36.))
                .child(
                    label(format!("   ●   {title}"), INK)
                        .w(px(SIDE))
                        .flex_none()
                        .truncate(),
                )
                .child(
                    div()
                        .relative()
                        .flex_1()
                        .h_full()
                        .bg(rgb(0x302020))
                        .overflow_hidden()
                        .child(
                            div()
                                .absolute()
                                .left(px(x))
                                .w(px((right - x).max(0.)))
                                .h_full()
                                .bg(rgb(0x963936)),
                        )
                        .children(self.trace.draw(s, scale, self.views.current))
                        .child(line(at, if modern { colors.needle } else { RED })),
                )
        });
        if self.scroll.item_count() != ids.len() {
            self.scroll.reset(ids.len());
        }
        if let Some(id) = self.reveal_lane.take()
            && let Some(i) = ids.iter().position(|k| *k == id)
        {
            // After a visibility change the virtual list may not have measured
            // any row yet. Anchor by item index instead of a guessed y offset.
            self.scroll.scroll_to(ListOffset {
                item_ix: i,
                offset_in_item: px(0.),
            });
        }
        // Draw the same single-pixel grid under the virtual list. It remains
        // visible below the last track, just like the editor canvas in Ardour.
        // Draw the same translucent range below regions in every lane.
        // Clipping before converting to GPUI bounds avoids huge offscreen quads.
        let music = &s.music;
        let shading = if session
            .transport
            .analysis
            .as_ref()
            .is_some_and(|a| a.loop_play)
        {
            music
                .cycle
                .as_ref()
                .map(|m| (self.marker_bounds(m), 0x5075af40))
        } else if music.punch_in || music.punch_out {
            music.punch_range.as_ref().map(|m| {
                let (a, b) = self.marker_bounds(m);
                (
                    (
                        if music.punch_in { a } else { 0 },
                        if music.punch_out {
                            b
                        } else {
                            scale.start + scale.span
                        },
                    ),
                    0xe52d2f40,
                )
            })
        } else {
            None
        };
        let transport_band = move || {
            shading.and_then(|((a, b), color)| {
                let left = scale.x(a).max(0.);
                let right = scale.x(b).min(scale.width);
                (right > left).then(|| {
                    div()
                        .absolute()
                        .top_0()
                        .bottom_0()
                        .left(px(left))
                        .w(px(right - left))
                        .bg(rgba(color))
                })
            })
        };
        let grid: Arc<[(f32, u32)]> = grid.into();
        let (bar, padding) = if self.views.current.vertical_summary {
            let (bar, h) = self.vertical_bar(cx, s, &ids, height);
            (Some(bar), h)
        } else {
            (None, 0.)
        };
        let base = grid.clone();
        let hit_edges = edit::Edges::default();
        let painted = hit_edges.clone();
        let lanes = list(
            self.scroll.clone(),
            cx.processor(move |view, i: usize, _, cx| {
                let Some(s) = &view.state else {
                    return div().into_any_element();
                };
                let Some(id) = ids.get(i) else {
                    return div().into_any_element();
                };
                let Some(t) = s.music.console.iter().find(|r| r.id == *id) else {
                    return div().into_any_element();
                };
                let height = view.lane_size(s, id, height);
                let model = s.model.tracks.iter().find(|r| r.id == *id);
                let color = Self::route_tint(s, t);
                let modern = view.cinema();
                let c = view.colors();
                let tone = c.track(t.color, i);
                let background = |selected: bool, muted: bool| {
                    let hue = if muted { c.dim } else { tone };
                    let mix = if selected {
                        38
                    } else if muted {
                        10
                    } else {
                        20
                    };
                    (tint(hue, c.base, mix + 3), tint(hue, c.base, mix - 3))
                };
                let selected = view.selected_lane(id);
                let route = id.clone();
                let context = route.clone();
                let external = route.clone();
                let destination = route.clone();
                let gap_edges = painted.clone();
                let mut lane = div()
                    .when(model.is_some() || t.midi_track, |b| {
                        b.drag_over::<ExternalPaths>(|b, _, _, _| b.bg(rgb(0x405e4b)))
                            .on_drop(cx.listener(move |v, item: &ExternalPaths, w, cx| {
                                cx.stop_propagation();
                                let at = v.drop_position(
                                    scale,
                                    w.mouse_position().x,
                                    w.modifiers().alt,
                                    item.paths(),
                                );
                                let destination = if v.state.as_ref().is_some_and(|s| {
                                    s.music.console.iter().any(|r| {
                                        r.id == external
                                            && r.midi_track
                                                != item.paths().first().is_some_and(|p| {
                                                    super::super::import_audio::midi_path(p)
                                                })
                                    })
                                }) {
                                    "new".to_owned()
                                } else {
                                    external.clone()
                                };
                                v.drop_audio(item.paths(), destination, at, cx);
                                cx.notify();
                            }))
                            .drag_over::<browser::Material>(|b, _, _, _| b.bg(rgb(0x405e4b)))
                            .on_drop(cx.listener(move |v, item: &browser::Material, w, cx| {
                                cx.stop_propagation();
                                let at =
                                    v.snap_pointer(scale, w.mouse_position().x, w.modifiers().alt);
                                v.drop_material(item, &destination, at);
                                cx.notify();
                            }))
                    })
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |v, e: &MouseDownEvent, _, cx| {
                            let t = scale.time(e.position.x);
                            if v.selected_lane(&context) && v.activate_interval(t) {
                                v.selection_popup(e.position);
                            } else if v.state.as_ref().is_some_and(|s| {
                                s.music
                                    .console
                                    .iter()
                                    .any(|r| r.id == context && !r.bus && !r.midi_track)
                            }) {
                                v.choose(&context);
                                v.menus.begin(true, e.position);
                                v.menus.empty_lane = true;
                                v.menu = Some(7);
                                v.menu_at = e.position;
                                v.menu_sample =
                                    Some(v.snap_pointer(scale, e.position.x, e.modifiers.alt));
                                v.floating = None;
                            } else {
                                v.track_popup(&context, e.position);
                            }
                            cx.notify()
                        }),
                    )
                    .flex_none()
                    .w(px(scale.width))
                    .min_w_0()
                    .relative()
                    .h_full()
                    .bg(rgb(if modern {
                        c.base
                    } else if t.master {
                        0x343537
                    } else {
                        LANE
                    }))
                    .overflow_hidden()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |v, e: &MouseDownEvent, _, cx| {
                            if gap_edges.take(v, e) {
                                cx.stop_propagation()
                            } else {
                                v.start_range(&route, scale, e, None, None);
                            }
                            cx.notify();
                        }),
                    );
                lane = lane
                    .child(grid_canvas(grid.clone()))
                    .children(transport_band());
                let has_automation =
                    !view.views.tracks.automation(id).is_empty() || view.temp_lane(id).is_some();
                let fader_preview = view.mix_curve(t, 0);
                let trim = view.mix_curve(t, 1);
                let muted_spans = view.mix_curve(t, 2);
                let mut ghosts = Vec::new();
                if let Some(track) = model {
                    // Paint the upper playlist layer last. A later source
                    // position is not necessarily the upper region.
                    let stacked = view.views.tracks.stacked(id);
                    let (layers, rows) = s.region_index.visible(
                        id,
                        track.regions.clone(),
                        wave_scale.start,
                        wave_scale.start.saturating_add(wave_scale.span),
                        view.edit.selected_ids(),
                    );
                    let count = if stacked { layers } else { 1 };
                    let mut visible: Vec<_> = rows
                        .into_iter()
                        .map(|j| {
                            let r = &s.model.regions[j];
                            (s.shapes.get(&r.id).map_or(0, |h| h.layer), j)
                        })
                        .collect();
                    if let Some(drag) = view.moving_target() {
                        drag.project_layer(id, s, &mut visible);
                    }
                    visible.sort_by_key(|item| item.0);
                    let layout = layers::Stack::project(s, count, &visible);
                    let original_edit = edit::Editor::default();
                    let mut short = edit::Run::default();
                    for (layer, j) in visible {
                        let r = &s.model.regions[j];
                        let original = layer != u32::MAX
                            && view.moving_target().is_some_and(|d| d.is_original(&r.id));
                        let editor = if original { &original_edit } else { &view.edit };
                        let Some(target) = view.clip_target(r, s, id, scale, original) else {
                            continue;
                        };
                        let projected = target.project(r);
                        let r = projected.as_ref();
                        let start = target.start();
                        let Some(grid) = waves::Grid::new(wave_scale, view.factor, start, r) else {
                            continue;
                        };
                        let (x, width) = grid.rect(wave_scale.width);
                        let left = x + (wave_scale.left - scale.left);
                        let muted = (t.mute && muted_spans.is_none()) || r.state.muted;
                        let ink = if modern {
                            if muted {
                                c.dim
                            } else if editor.selected(&r.id) {
                                tint(tone, c.text, 50)
                            } else {
                                tone
                            }
                        } else if editor.selected(&r.id) && !muted {
                            0xaa6215
                        } else if muted {
                            0x98999a
                        } else {
                            tint(color, 0xacb2b1, 40)
                        };
                        let p = view.views.current;
                        let dragging = view.moving_target().is_some() && editor.selected(&r.id);
                        let mut shape = target.shape();
                        let rendered = if !p.raw_wave
                            && !p.hide_fx_waves
                            && shape.effects > 0
                            && matches!(projected, std::borrow::Cow::Borrowed(_))
                            && s.shapes.get(&r.id).is_some_and(|o| Arc::ptr_eq(&shape, o))
                        {
                            view.fx_waves.source(s, r)
                        } else {
                            None
                        };
                        let after_fx = rendered.is_some();
                        let wave_source = rendered.unwrap_or(r);
                        let grid = if after_fx {
                            // The clone already includes region gain, fades (before or
                            // after FX), envelope and FX automation. Track gain stays live.
                            let computed = Arc::make_mut(&mut shape);
                            computed.fades = false;
                            computed.enabled = false;
                            grid.without_offset()
                        } else {
                            grid
                        };
                        let style = waves::Style {
                            dragging,
                            copy: target.copy,
                            scale: wave_scale,
                            ink,
                            gain: wave_source.state.gain,
                            magnify: p.wave,
                            log: p.log_wave,
                            rms: p.rms,
                            rectified: p.rectified,
                            zero: !p.hide_zero,
                        };
                        if has_automation {
                            ghosts.push((r.id.clone(), r.channels.len(), grid, style, left, width));
                        }
                        // The stored fader curve already lives in Shape, including
                        // native knot precision. Only replace during a lane gesture.
                        if let Some(gain) = &fader_preview {
                            Arc::make_mut(&mut shape).fader = Some((start, gain.clone()));
                        }
                        if let Some(trim) = &trim {
                            Arc::make_mut(&mut shape).trim = Some((start, trim.clone()));
                        }
                        if !stacked
                            && !original
                            && view.floating.is_none()
                            && layer != u32::MAX
                            && edit::Run::compatible(editor, &target, width)
                            && let Some(mini) = view.waves.mini(
                                wave_source,
                                s.model.rate,
                                (!p.raw_wave).then_some(&shape),
                                grid,
                                style,
                            )
                        {
                            let ink = if modern {
                                background(false, muted)
                            } else if muted {
                                (0x494949, 0x393939)
                            } else {
                                (tint(color, 0x4e4f4e, 2), tint(color, 0x343534, 1))
                            };
                            if !short.accepts(left, &mini, ink) {
                                lane = short.append(lane, &painted, cx);
                            }
                            short.push(left, width, ink, mini, target);
                            continue;
                        }
                        lane = short.append(lane, &painted, cx);
                        let mut waves = stack().flex_1();
                        for channel in 0..r.channels.len() {
                            waves = waves.child(view.waves.lane(
                                wave_source,
                                channel,
                                (s.model.rate, (!p.raw_wave).then(|| shape.clone())),
                                grid,
                                style,
                                cx,
                            ));
                        }
                        let selected_object = editor.selected(&r.id);
                        let info = target.shape();
                        let (above, below) = layout.row(info.layer);
                        let alpha = if info.opaque || stacked { 0xff } else { 0x92 };
                        let (top, bottom) = if modern {
                            background(selected_object, muted)
                        } else if selected_object {
                            (0x9a2c2c, 0x611f1f)
                        } else if muted {
                            (0x494949, 0x393939)
                        } else {
                            (tint(color, 0x4e4f4e, 2), tint(color, 0x343534, 1))
                        };
                        let fx_line = view.display_region_line(&r.id);
                        let body = div()
                            .absolute()
                            .top(relative(above))
                            .bottom(relative(below))
                            .left(px(left))
                            .w(px(width))
                            .map(|b| {
                                if alpha == 255 && width * view.factor > 120. {
                                    b.child(region_fill(top, bottom))
                                } else {
                                    b.bg(gpui::linear_gradient(
                                        180.,
                                        gpui::linear_color_stop(rgba((top << 8) | alpha), 0.),
                                        gpui::linear_color_stop(rgba((bottom << 8) | alpha), 1.),
                                    ))
                                }
                            })
                            .overflow_hidden()
                            // Keep the entire physical column grid. An inset border
                            // compressed the right half of each waveform by one bin.
                            .flex()
                            .flex_col()
                            .child(waves)
                            .child(
                                label(
                                    {
                                        let prefix = if info.position_locked {
                                            crate::tr("[Б] ")
                                        } else if !info.opaque {
                                            "[+] "
                                        } else {
                                            ""
                                        };
                                        let mut text = match target.xrun_count() {
                                            0 => format!("{prefix}{}", info.name),
                                            n => format!("[XRUN ×{n}] {prefix}{}", info.name),
                                        };
                                        if info.effects > 0 {
                                            text.push_str(if after_fx {
                                                " (Fx ✓)"
                                            } else {
                                                " (Fx)"
                                            });
                                        }
                                        if (r.state.gain - 1.).abs() > 0.00001 {
                                            let level =
                                                format!("{:.1}", 20. * r.state.gain.abs().log10())
                                                    .replace('.', ",");
                                            let polarity =
                                                if r.state.gain < 0. { " Ø" } else { "" };
                                            text.push_str(&format!(" ({level}dB{polarity})"));
                                        }
                                        if let Some(line) = fx_line.as_ref() {
                                            format!("{}  ·  {}", line.name, text)
                                        } else {
                                            text
                                        }
                                    },
                                    if modern {
                                        c.text
                                    } else if fx_line.is_some() {
                                        0xa3ceff
                                    } else {
                                        0xcacaca
                                    },
                                )
                                .absolute()
                                .top_0()
                                .left_0()
                                .right_0()
                                .h(px(17.))
                                .flex_none()
                                .ml(px((-left).clamp(0., width)))
                                .pl(px(7.))
                                .text_size(px(10.))
                                .truncate(),
                            );
                        let body = if layer != u32::MAX {
                            layout.shade(body, j, scale, left, width)
                        } else {
                            body
                        };
                        let body = view.onset_marks(
                            body,
                            &r.id,
                            start,
                            start + r.frames as i64,
                            left,
                            scale,
                        );
                        lane = lane.child(target.attach(
                            body,
                            editor,
                            view.silence_gaps(&r.id),
                            Some(painted.clone()),
                            fx_line,
                            cx,
                        ));
                    }
                    lane = short.append(lane, &painted, cx);
                }
                let pitch = t.midi_track.then(|| view.midi_preview.pitch(s, id));
                if let Some(pitch) = pitch {
                    lane = view.midi_lane(lane, id, scale, height, pitch, cx);
                }
                if let Some(curve) = muted_spans {
                    // A route mute does not remove source material. Dim only
                    // the audible time interval on the main path, including
                    // any plateau running into the viewport from the left.
                    lane = lane.child(
                        canvas(
                            |_, _, _| (),
                            move |b, _, win, _| {
                                let mut begin = scale.start;
                                let end = scale.start + scale.span;
                                let mut muted = curve.at(begin) >= 0.5;
                                let lo = curve.points.partition_point(|p| p.0 <= begin);
                                for &(stamp, value) in curve.points[lo..]
                                    .iter()
                                    .take_while(|p| p.0 < end)
                                    .chain(std::iter::once(&(end, 0.)))
                                {
                                    if muted {
                                        let x = scale.x(begin).max(0.);
                                        let width = (scale.x(stamp).min(scale.width) - x)
                                            .max(1. / win.scale_factor());
                                        win.paint_quad(fill(
                                            Bounds::new(
                                                b.origin + point(px(x), px(0.)),
                                                size(px(width), b.size.height),
                                            ),
                                            rgba(0x12161a98),
                                        ));
                                    }
                                    begin = stamp;
                                    muted = value >= 0.5;
                                }
                            },
                        )
                        .absolute()
                        .size_full(),
                    );
                }
                let active = s.cues.as_ref().is_some_and(|c| c.scope == t.id);
                if let Some(cues) = s
                    .cues
                    .as_ref()
                    .filter(|c| timing.dialogue && c.visible && c.scope == t.id)
                {
                    for n in cues
                        .window(scale.start, scale.start + scale.span)
                        .take(1000)
                    {
                        let (a, b, _) = cues.bounds(n);
                        if b <= scale.start {
                            continue;
                        }
                        let left = scale.x(a).max(0.);
                        lane = lane.child(
                            div()
                                .absolute()
                                .left(px(left))
                                .w(px((scale.x(b).min(scale.width) - left).max(1.)))
                                .top_0()
                                .bottom_0()
                                .border_b_4()
                                .border_x_1()
                                .border_color(rgb(0xf5c777))
                                .bg(rgba(0xf5c77719)),
                        );
                    }
                }
                if let Some(overlay) = view.gain_overlay(id, s, scale, cx) {
                    lane = lane.child(overlay);
                }
                if selected && view.edit.lane_range().is_some() {
                    for (a, b) in view.edit.spans() {
                        let x = scale.x(a).max(0.);
                        let width = scale.x(b).min(scale.width) - x;
                        if width > 0. {
                            lane = lane.child(
                                div()
                                    .absolute()
                                    .left(px(x))
                                    .w(px(width))
                                    .h_full()
                                    .bg(rgba(0xff000028))
                                    .border(px(1. / view.factor))
                                    .border_color(rgb(0xff0000)),
                            );
                            for (edge, opposite) in [(a, b), (b, a)] {
                                let x = scale.x(edge);
                                if !(0.0..=scale.width).contains(&x) {
                                    continue;
                                }
                                let route = id.clone();
                                let grip = (width / 2.).min(7.);
                                lane = lane.child(
                                    div()
                                        .absolute()
                                        .left(px(x - grip / 2.))
                                        .h_full()
                                        .w(px(grip))
                                        .cursor_col_resize()
                                        .hover(|d| d.bg(rgba(0xbde4ff7a)))
                                        .on_mouse_down(
                                            MouseButton::Left,
                                            cx.listener(move |v, e: &MouseDownEvent, _, cx| {
                                                cx.stop_propagation();
                                                v.start_range(
                                                    &route,
                                                    scale,
                                                    e,
                                                    Some((edge, opposite)),
                                                    None,
                                                );
                                                cx.notify();
                                            }),
                                        ),
                                );
                            }
                        }
                    }
                }
                let route = id.clone();
                let t_bus = t.bus;
                let name = label(
                    if t.frozen {
                        format!("❄ {}", t.name)
                    } else if t.active {
                        t.name.clone()
                    } else {
                        format!("({})", t.name)
                    },
                    if modern { c.text } else { INK },
                )
                .when(modern, |b| {
                    b.text_size(px(13.)).font_weight(FontWeight::MEDIUM)
                })
                .id(("order-header", i))
                .when(!t.master, |d| {
                    d.on_drag(order::Moving::from_strip(t), |item, _, _, cx| {
                        cx.new(|_| item.clone())
                    })
                })
                .flex_1()
                .min_w_0()
                .truncate()
                .cursor_pointer()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |v, e: &MouseDownEvent, _, cx| {
                        cx.stop_propagation();
                        v.select_header(&route, e);
                        if e.click_count == 2 {
                            v.rename_route(&route, e.position);
                        }
                        cx.notify();
                    }),
                );
                let route = id.clone();
                let bottom = div()
                    .absolute()
                    .bottom_0()
                    .left_0()
                    .right_0()
                    .h(px(5.))
                    .cursor_row_resize()
                    .hover(|b| b.bg(rgb(GREEN)))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |v, e: &MouseDownEvent, _, cx| {
                            cx.stop_propagation();
                            if e.click_count == 2 {
                                v.channel_view(&route, |l| l.height = 0);
                            } else {
                                v.gesture = Some(Gesture::Lane(
                                    route.clone(),
                                    e.position.y.into(),
                                    height as u16,
                                    i,
                                    v.views.tracks.clone(),
                                ));
                            }
                            cx.notify();
                        }),
                    );
                let route = id.clone();
                let mut controls = stack()
                    .h_full()
                    .flex_1()
                    .px(px(if modern { 5. } else { 3. }))
                    .pt(px(if modern && height >= 52. { 5. } else { 2. }))
                    .gap(px(if modern && height >= 52. { 4. } else { 2. }))
                    .overflow_hidden()
                    .child(
                        pack()
                            .child(name)
                            .when(t.active && !t.bus && !t.master, |b| {
                                b.child(view.arm_button(cx, t, false))
                            })
                            .when(
                                t.active && timing.dialogue && !t_bus && s.cues.is_some(),
                                |b| {
                                    let target = id.clone();
                                    b.child(
                                        view.panel_tool(
                                            cx,
                                            SharedString::from(format!("cue-scope-{id}")),
                                            "CC",
                                            active,
                                            move |v, _, _| {
                                                v.send(Action::Scope(if active {
                                                    String::new()
                                                } else {
                                                    target.clone()
                                                }));
                                            },
                                        )
                                        .w(px(21.))
                                        .px_0()
                                        .text_size(px(10.)),
                                    )
                                },
                            )
                            .when(t.active, |b| b.child(view.header_switches(cx, t))),
                    );
                if t.active && height >= 45. {
                    let mut lower = pack().child(view.level(cx, t));
                    if !t.playlists.is_empty() {
                        let channel = id.clone();
                        let anchor =
                            std::rc::Rc::new(std::cell::Cell::new(point(px(236.), px(190.))));
                        let writer = anchor.clone();
                        lower = lower.child(
                            view.panel_tool(
                                cx,
                                SharedString::from(format!("lane-p-{id}")),
                                crate::tr("П"),
                                false,
                                move |v, _, _| {
                                    v.choose(&channel);
                                    v.playlists_at(&channel, anchor.get());
                                },
                            )
                            .w(px(21.))
                            .relative()
                            .child(
                                canvas(
                                    move |b, _, _| {
                                        writer.set(point(b.origin.x, b.origin.y + b.size.height))
                                    },
                                    |_, _, _, _| {},
                                )
                                .absolute()
                                .inset_0(),
                            )
                            .px_0(),
                        );
                    }
                    if s.shapes.lanes.contains_key(id)
                        || t.slots.iter().any(|fx| !fx.controls.is_empty())
                    {
                        let on = view.edit.status()["track"] == *id || has_automation;
                        lower = lower.child(
                            view.panel_tool(
                                cx,
                                SharedString::from(format!("lane-a-{id}")),
                                crate::tr("А"),
                                on,
                                move |v, _, _| {
                                    v.choose(&route);
                                    let pos = v.pointer.unwrap_or(point(px(260.), px(190.)));
                                    v.pick(patchbay::Picker::Automation(route.clone()), pos);
                                },
                            )
                            .w(px(21.))
                            .px_0(),
                        );
                    }
                    let channel = id.clone();
                    lower = lower.child(
                        view.panel_tool(
                            cx,
                            SharedString::from(format!("lane-fx-{id}")),
                            "FX",
                            selected && view.views.current.devices,
                            move |v, _, _| {
                                let close = v.selected == channel && v.views.current.devices;
                                v.choose(&channel);
                                v.show_devices(!close)
                            },
                        )
                        .w(px(21.))
                        .px_0()
                        .text_size(px(10.)),
                    );
                    controls = controls.child(lower);
                    if modern && height >= 72. && (t.inputs > 0 || t.outputs > 0) {
                        let mut ports = pack().mt_auto().mb_1().h(px(19.));
                        for (input, count, text, caption) in [
                            (true, t.inputs, &t.input, crate::tr("Вход")),
                            (false, t.outputs, &t.output, crate::tr("Выход")),
                        ] {
                            if count == 0 {
                                continue;
                            }
                            if !input && t.inputs > 0 {
                                ports = ports.child(label("›", c.dim));
                            }
                            let title = if text.is_empty() {
                                format!("{caption} × {count}")
                            } else {
                                text.clone()
                            };
                            ports = ports.child(
                                view.port_button(
                                    cx,
                                    id,
                                    input,
                                    label(title, c.sub)
                                        .text_size(px(11.))
                                        .flex_1()
                                        .min_w_0()
                                        .px_1()
                                        .truncate()
                                        .rounded(px(3.)),
                                ),
                            );
                        }
                        controls = controls.child(ports)
                    }
                }
                let channel = id.clone();
                let popup = channel.clone();
                let side = pack()
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |v, e: &MouseDownEvent, _, cx| {
                            v.track_popup(&popup, e.position);
                            cx.notify()
                        }),
                    )
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |v, e: &MouseDownEvent, _, cx| {
                            v.select_header(&channel, e);
                            cx.notify();
                        }),
                    )
                    .w(px(SIDE))
                    .h_full()
                    .relative()
                    .pl(px(if modern { 4. } else { 17. }))
                    .bg(rgb(if modern { tone } else { BLACK }))
                    .child(
                        controls
                            .bg(rgb(if modern {
                                if selected {
                                    c.hot()
                                } else if t.active {
                                    c.raised
                                } else {
                                    c.panel
                                }
                            } else if !t.active {
                                if selected { 0x523d3d } else { 0x303030 }
                            } else if selected {
                                0x7b3939
                            } else if t.master {
                                0x202327
                            } else {
                                0x383838
                            }))
                            .when(active && timing.dialogue, |b| {
                                b.border_l_2().border_color(rgb(GOLD))
                            }),
                    )
                    .child(view.meter(cx, s, t, 0.))
                    .child(bottom);
                let side = Self::drop_rows(cx, side, t);
                if let Some(punch) = s.punch
                    && view.armed_for(id)
                {
                    let marker = s.music.punch_range.as_ref();
                    let x = scale
                        .x(marker
                            .filter(|_| s.music.punch_in)
                            .map_or(punch, |m| m.frame))
                        .max(0.);
                    let right = marker
                        .filter(|_| s.music.punch_out)
                        .map_or(at, |m| at.min(scale.x(m.end)));
                    lane = lane.when(right > x, |lane| {
                        lane.child(
                            div()
                                .absolute()
                                .left(px(x))
                                .top_0()
                                .bottom_0()
                                .w(px((right - x).max(1.)))
                                .bg(rgba(0xbb333390))
                                .overflow_hidden()
                                .border_1()
                                .border_color(rgb(RED))
                                .when(s.midi_take.as_ref() != Some(id), |div| {
                                    div.child(label(
                                        if s.snap.session.transport.recording {
                                            crate::tr("  ● Запись")
                                        } else {
                                            crate::tr("  Дубль")
                                        },
                                        INK,
                                    ))
                                }),
                        )
                    });
                    if let Some(pitch) = pitch
                        && s.midi_take.as_ref() == Some(id)
                    {
                        lane = lane.child(view.midi_preview.draw(
                            scale,
                            pitch,
                            x,
                            right.min(scale.width),
                            height,
                        ))
                    } else if s.group_take.is_empty() {
                        lane = lane.children(view.trace.draw(s, scale, view.views.current));
                    } else if s.midi_take.as_ref() != Some(id) {
                        let first = s
                            .group_take
                            .iter()
                            .take_while(|(key, _)| key != id)
                            .map(|(_, width)| *width as usize)
                            .sum();
                        lane = lane.children(view.trace.draw_channels(
                            s,
                            scale,
                            view.views.current,
                            first,
                            t.inputs as usize,
                        ));
                    }
                }
                if let Some((a, b)) = view.stretch_span(id) {
                    let x = scale.x(a);
                    lane = lane.child(
                        div()
                            .absolute()
                            .left(px(x))
                            .top_0()
                            .bottom_0()
                            .w(px((scale.x(b) - x).max(1.)))
                            .border_1()
                            .border_color(rgb(0xadecc8))
                            .bg(rgba(0x77edb13c)),
                    );
                }
                let body = row()
                    .gap_0()
                    .flex_none()
                    .w(px(SIDE + scale.width))
                    .h(px(height))
                    // A styled GPUI bottom border runs the border shader over
                    // the entire transparent row. Keep its layout inset but
                    // send only one physical line to the renderer.
                    .pb(px(1. / view.factor))
                    .relative()
                    .child(side)
                    .child(lane)
                    .child(
                        div()
                            .absolute()
                            .left_0()
                            .right_0()
                            .bottom_0()
                            .h(px(1. / view.factor))
                            .bg(rgb(0x161717)),
                    );
                if !has_automation {
                    return body.into_any_element();
                }
                let mut all = stack().flex_none().w(px(SIDE + scale.width)).child(body);
                for key in view.shown_lanes(id).iter() {
                    if key.find(t).is_none() {
                        continue;
                    }
                    // Reuse cached channel projections. Never run plugins, read PCM or
                    // approximate the effect's output on a GUI automation lane.
                    let mut ghost = div()
                        .absolute()
                        .top_0()
                        .left_0()
                        .size_full()
                        .child(grid_canvas(grid.clone()))
                        .children(transport_band());
                    for (id, channels, raster, style, x, width) in &ghosts {
                        let mut rows = stack()
                            .absolute()
                            .top_0()
                            .bottom_0()
                            .left(px(*x))
                            .w(px(*width))
                            .overflow_hidden();
                        for ch in 0..*channels {
                            rows = rows.child(view.waves.ghost(id, ch, *raster, *style));
                        }
                        ghost = ghost.child(rows);
                    }
                    if let Some(strip) = view.parameter_lane(cx, t, key, scale, ghost, at) {
                        all = all.child(strip);
                    }
                }
                all.into_any_element()
            }),
        )
        .w_full()
        .pb(px(padding))
        .flex_1()
        .min_h_0();
        div()
            .flex()
            .flex_col()
            .min_w_0()
            .flex_1()
            .min_h_0()
            .relative()
            .drag_over::<ExternalPaths>(|b, _, _, _| b.bg(rgb(0x30443b)))
            .on_drop(cx.listener(move |v, item: &ExternalPaths, w, cx| {
                cx.stop_propagation();
                let at =
                    v.drop_position(scale, w.mouse_position().x, w.modifiers().alt, item.paths());
                v.drop_audio(item.paths(), "new".into(), at, cx);
                cx.notify()
            }))
            .when(self.cinema(), |b| b.bg(rgb(self.colors().base)))
            .child(self.wheel_layer(cx, scale))
            .child(header)
            .children(cue_strip)
            .children(film)
            .children(punch)
            .child(
                div()
                    .relative()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .overflow_hidden()
                    .child(
                        div()
                            .absolute()
                            .left(px(SIDE))
                            .right_0()
                            .top_0()
                            .bottom_0()
                            .overflow_hidden()
                            .child(grid_canvas(base))
                            .children(transport_band()),
                    )
                    .when(bar.is_some(), |b| b.pr(px(vertical_summary::WIDTH)))
                    .child(lanes)
                    .child(self.channel_hint())
                    .children(bar)
                    // One device-aligned playhead over all lanes, including automation.
                    .when((0.0..scale.width).contains(&at), |b| {
                        b.child(
                            line(
                                SIDE + at,
                                if self.cinema() {
                                    self.colors().needle
                                } else {
                                    0xf10000
                                },
                            )
                            .w(px(1. / self.factor)),
                        )
                    })
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|v, e: &MouseDownEvent, _, cx| {
                            if e.click_count == 2 {
                                v.empty_header(e, cx)
                            }
                        }),
                    )
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(|v, e: &MouseDownEvent, _, cx| v.empty_header(e, cx)),
                    )
                    .when(
                        self.edit.can_drag_head() && (0.0..scale.width).contains(&at),
                        |b| {
                            // Leave right-click, range and automation gestures to the lane.
                            b.child(
                                div()
                                    .absolute()
                                    .left(px(SIDE + at - 1.5))
                                    .top_0()
                                    .bottom_0()
                                    .w(px(3.))
                                    .cursor_col_resize()
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(move |v, e: &MouseDownEvent, _, cx| {
                                            if !e.modifiers.control && !e.modifiers.shift {
                                                cx.stop_propagation();
                                                if !hit_edges.take(v, e) {
                                                    v.begin_scrub(scale, e);
                                                }
                                                cx.notify();
                                            }
                                        }),
                                    ),
                            )
                        },
                    ),
            )
            .children(self.timeline_highlight(scale))
    }
    fn timeline_highlight(&self, scale: Scale) -> Option<Div> {
        let (a, b) = self.edit.selection.timeline?;
        let (x, y) = (scale.x(a), scale.x(b));
        if y <= 0. || x >= scale.width {
            return None;
        }
        let w = px(1. / self.factor);
        Some(
            div()
                .absolute()
                .left(px(SIDE + x.max(0.)))
                .top_0()
                .bottom_0()
                .w(px((y.min(scale.width) - x.max(0.)).max(0.)))
                .bg(rgba(0xff000028))
                .when(x >= 0., |d| d.border_l(w))
                .when(y <= scale.width, |d| d.border_r(w))
                .border_color(rgb(0xff0000)),
        )
    }
}
// Large region gradients span millions of fragments. A vertical RGB ramp
// only needs a few distinct rows at 8 bits per channel. Paint solid runs
// into GPUI's opaque pass. Leave alpha layers and tiny regions on the native
// gradient path so that compositing and z-order don't change.
fn ramp_color(a: u32, b: u32, row: u32, h: u32) -> u32 {
    let n = 2 * h;
    let t = 2 * row + 1;
    [0, 8, 16]
        .iter()
        .map(|s| {
            let c = ((a >> s) & 255) * (n - t) + ((b >> s) & 255) * t;
            ((c + h) / n) << s
        })
        .sum()
}

fn region_fill(top: u32, bottom: u32) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |bounds, _, w, _| {
            let dpi = w.scale_factor();
            let y0 = (f32::from(bounds.origin.y) * dpi).round();
            let h = ((f32::from(bounds.bottom()) * dpi).round() - y0) as u32;
            let mut y = 0;
            while y < h {
                let c = ramp_color(top, bottom, y, h);
                let mut end = y + 1;
                while end < h && ramp_color(top, bottom, end, h) == c {
                    end += 1;
                }
                let origin = point(bounds.origin.x, px((y0 + y as f32) / dpi));
                w.paint_quad(fill(
                    Bounds::new(origin, size(bounds.size.width, px((end - y) as f32 / dpi))),
                    rgb(c),
                ));
                y = end;
            }
        },
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full()
}

fn grid_canvas(lines: Arc<[(f32, u32)]>) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            let hair = px(1. / window.scale_factor());
            for &(x, c) in lines.iter() {
                if x >= 0. && px(x) < bounds.size.width {
                    window.paint_quad(fill(
                        Bounds::new(
                            bounds.origin + point(px(x), px(0.)),
                            size(hair, bounds.size.height),
                        ),
                        rgb(c),
                    ));
                }
            }
        },
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full()
}

pub(super) struct Scrub {
    pub scale: Scale,
    pub original: i64,
    pub x: Pixels,
    pub bypass: bool,
}

impl Live {
    fn drop_position(&self, scale: Scale, x: Pixels, bypass: bool, files: &[PathBuf]) -> i64 {
        if files
            .iter()
            .any(|f| super::super::import_audio::midi_path(f))
        {
            return self.snap_pointer(scale, x, bypass);
        }
        self.grid_position(scale, x, bypass)
            .max(self.state.as_ref().map_or(0, |s| s.snap.session.start))
    }
    pub(super) fn snap_pointer(&self, scale: Scale, x: Pixels, bypass: bool) -> i64 {
        self.grid_position(scale, x, bypass).clamp(
            0,
            self.state.as_ref().map_or(0, |s| s.snap.session.end.max(0)),
        )
    }
    fn grid_position(&self, scale: Scale, x: Pixels, bypass: bool) -> i64 {
        let Some(s) = self.state.as_ref() else {
            return 0;
        };
        let t = scale.time(x);
        self.views
            .current
            .timing
            .magnet(s, bypass, &self.anchors)
            .map_or(t, |step| step.snap(t, scale))
    }
    pub(super) fn visible_head(&self, sample: i64) -> i64 {
        if let Some(Gesture::Overview {
            seek: true,
            x,
            scale,
            ..
        }) = &self.gesture
        {
            scale
                .time(*x)
                .clamp(0, self.state.as_ref().map_or(0, |s| s.snap.session.end))
        } else if let Some(Gesture::Scrub(d)) = &self.gesture {
            self.snap_pointer(d.scale, d.x, d.bypass)
        } else {
            self.seeking.unwrap_or(sample).max(0)
        }
    }
    pub(super) fn begin_scrub(&mut self, scale: Scale, e: &MouseDownEvent) {
        self.camera.scroll(scale.start);
        self.gesture = Some(Gesture::Scrub(Scrub {
            scale,
            original: scale.start,
            x: e.position.x,
            bypass: e.modifiers.alt,
        }));
    }
    pub(super) fn advance_scrub(&mut self, scale: Scale) -> bool {
        let now = Instant::now();
        let dt = now
            .saturating_duration_since(self.last_pan)
            .as_secs_f64()
            .min(0.06);
        self.last_pan = now;
        let mut vertical = false;
        let moving = match &self.gesture {
            Some(Gesture::MidiClip(d)) if d.vertical() => Some(d.at),
            Some(Gesture::Clip(d)) if d.vertical_move() => Some(d.at),
            Some(Gesture::Selection(d)) if d.ruler.is_none() => Some(d.at),
            _ => None,
        };
        if let Some(at) = moving {
            let bounds = self.scroll.viewport_bounds();
            let y = f32::from(at.y - bounds.top());
            let h = f32::from(bounds.size.height);
            if h > 60. {
                let edge = y - y.clamp(16., h - 16.);
                if edge != 0. {
                    let top = -f32::from(self.scroll.scroll_px_offset_for_scrollbar().y);
                    let limit = f32::from(self.scroll.max_offset_for_scrollbar().y).max(0.);
                    let speed = (edge.abs() * 14. + 100.).min(1350.);
                    let next = (top + edge.signum() * speed * dt as f32).clamp(0., limit);
                    if (next - top).abs() > 0.01 {
                        self.scroll.scroll_by(px(next - top));
                        vertical = true;
                    }
                }
            }
        }
        let position = match &mut self.gesture {
            Some(Gesture::Scrub(d)) => {
                d.scale = scale;
                d.x
            }
            Some(Gesture::Selection(d)) => d.at.x,
            Some(Gesture::MidiClip(d)) => d.at.x,
            Some(Gesture::Clip(d)) => {
                if let Some(x) = d.edge_pointer() {
                    x
                } else {
                    return false;
                }
            }
            Some(Gesture::CurveSpan(d)) => match d.edge_pointer() {
                Some(at) => at.x,
                None => return false,
            },
            Some(Gesture::RegionParameter(d)) => match d.edge_pointer() {
                Some(at) => at.x,
                None => return false,
            },
            Some(Gesture::Parameter(d)) => match d.edge_pointer() {
                Some(at) => at.x,
                None => return false,
            },
            _ => return false,
        };
        let x = f32::from(position) - scale.left;
        let beyond = x - x.clamp(1., scale.width.max(2.) - 1.);
        if beyond == 0. {
            if vertical && let Some(at) = moving {
                self.drag(at, false);
            }
            return vertical;
        }
        let limit = (self.state.as_ref().map_or(0, |s| s.snap.session.end) - scale.span).max(0);
        let speed = (0.24 + f64::from(beyond.abs()) / 85.).min(2.5);
        let step = (dt * scale.span as f64 * speed).round().max(1.) as i64;
        let start = if beyond < 0. {
            (scale.start - step).max(0)
        } else {
            scale.start.saturating_add(step).min(limit).max(scale.start)
        };
        if start == scale.start && !vertical {
            return false;
        }
        self.camera.scroll(start);
        match &mut self.gesture {
            Some(Gesture::Scrub(d)) => d.scale.start = start,
            Some(Gesture::Selection(d)) => {
                let at = d.at;
                self.drag(at, false);
            }
            Some(Gesture::MidiClip(d)) => {
                let at = d.at;
                self.drag(at, false);
            }
            Some(Gesture::Clip(d)) => {
                d.pan(start);
                let at = d.at;
                self.drag(at, false);
            }
            Some(Gesture::CurveSpan(d)) => {
                if let Some(at) = d.edge_pointer() {
                    d.pan(start);
                    self.drag(at, false);
                }
            }
            Some(Gesture::RegionParameter(d)) => {
                if let Some(at) = d.edge_pointer() {
                    d.pan(start);
                    self.drag(at, false);
                }
            }
            Some(Gesture::Parameter(d)) => {
                if let Some(at) = d.edge_pointer() {
                    d.pan(start);
                    self.drag(at, false);
                }
            }
            _ => (),
        }
        true
    }
    // GPUI's virtual list consumes vertical deltas in the bubble phase,
    // before any parent div.on_scroll. Capture only editor gestures here.
    fn wheel_layer(&self, cx: &Context<Self>, scale: Scale) -> impl IntoElement {
        let handle = cx.listener(move |v, e: &ScrollEvent, _, cx| {
            if v.menu.is_some() || v.floating.is_some() {
                cx.stop_propagation();
                return;
            }
            let delta = e.delta.pixel_delta(px(28.));
            let (dx, dy) = (f32::from(delta.x), f32::from(delta.y));
            let ctrl = e.modifiers.control || e.modifiers.platform;
            if !ctrl && !e.modifiers.shift && dx.abs() <= dy.abs() {
                return;
            }
            cx.stop_propagation();
            if v.gesture.is_some() {
                return;
            }
            let amount = if dx.abs() > dy.abs() { dx } else { dy };
            if ctrl {
                let steps = match e.delta {
                    ScrollDelta::Lines(_) => amount.signum() as i32,
                    ScrollDelta::Pixels(_) => {
                        v.wheel_remainder += amount / 28.;
                        let n = v.wheel_remainder.trunc();
                        v.wheel_remainder -= n;
                        (n as i32).clamp(-3, 3)
                    }
                };
                if amount == 0. || steps == 0 || (steps > 0 && scale.span <= 1) {
                    return;
                }
                v.frames.gesture(true);
                v.zoom_at(scale, steps, Some(e.position.x));
            } else {
                let fraction = match e.delta {
                    ScrollDelta::Lines(_) => f64::from(amount.signum()) / 10.,
                    ScrollDelta::Pixels(_) => f64::from(amount) / f64::from(scale.width),
                };
                let delta = (fraction * scale.span as f64).round() as i64;
                v.camera.scroll(v.camera.start.saturating_sub(delta));
            }
            cx.notify()
        });
        canvas(
            |_, _, _| (),
            move |bounds, _, w, _| {
                w.on_mouse_event(move |e: &ScrollEvent, phase, w, cx| {
                    if phase == DispatchPhase::Capture && bounds.contains(&e.position) {
                        handle(e, w, cx);
                    }
                });
            },
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full()
    }
}

#[cfg(test)]
mod ramp_tests {
    use super::ramp_color;
    #[test]
    fn ramp_uses_pixel_centres_and_does_not_bleed_across_channels() {
        for h in [1, 2, 7, 64, 111, 200, 641, 2159] {
            for row in 0..h {
                assert_eq!(
                    ramp_color(0x9a2c2c, 0x611f1f, row, h),
                    ramp_color(0x611f1f, 0x9a2c2c, h - row - 1, h)
                );
                let x = (255. * (f64::from(row) + 0.5) / f64::from(h)).round() as u32;
                assert_eq!(ramp_color(0x00a400, 0xffa4ff, row, h), x << 16 | 0xa400 | x);
            }
        }
    }
}
