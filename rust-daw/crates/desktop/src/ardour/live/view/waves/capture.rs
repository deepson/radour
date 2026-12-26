// SPDX-License-Identifier: GPL-3.0-or-later
//! REC-01 / UX-06. The same source buckets, pixel grid and renderer as the
//! finished region. Only the local disk writer supplies samples, never a meter.
use super::*;
use base64::prelude::{BASE64_STANDARD, Engine as _};
use daw_control::engine::CaptureTrace;

const HISTORY: usize = 256; // ~32 MiB of recent mono PCM. Never pin a whole session.

#[derive(Default)]
pub(in crate::ardour::live::view) struct Capture {
    blocks: VecDeque<Block>,
    extra: Vec<Capture>,
    history: usize,
    first: u64,
    end: u64,
    skip: u64,
    missed: u64,
}

impl Capture {
    pub(in crate::ardour::live::view) fn status(&self) -> Value {
        let range = |s: &Self| json!({"start":s.first,"end":s.end,"skip":s.skip,"missed":s.missed});
        let mut v = range(self);
        v["channels"] = Value::Array(
            std::iter::once(self)
                .chain(&self.extra)
                .map(range)
                .collect(),
        );
        v
    }

    pub(in crate::ardour::live::view) fn append_channels(
        &mut self,
        first: Option<CaptureTrace>,
        extra: Vec<Option<CaptureTrace>>,
    ) {
        if extra.len() > 7 {
            return;
        }
        self.history = HISTORY / (1 + extra.len());
        self.extra.resize_with(extra.len(), Default::default);
        if let Some(packet) = first {
            self.append(packet)
        }
        for (tr, p) in self.extra.iter_mut().zip(extra) {
            tr.history = self.history;
            if let Some(packet) = p {
                tr.append(packet)
            }
        }
    }

    fn append(&mut self, packet: CaptureTrace) {
        let Ok(payload) = BASE64_STANDARD.decode(packet.data) else {
            return;
        };
        let (words, tail) = payload.as_chunks::<4>();
        if words.is_empty()
            || !tail.is_empty()
            || packet.offset < self.end
            || packet.offset.checked_add(words.len() as u64).is_none()
            || words.iter().any(|b| !f32::from_ne_bytes(*b).is_finite())
        {
            return;
        }
        if packet.offset != self.end {
            // A full host/UI queue must not time-compress the trace or invent silence.
            self.missed += packet.offset - self.end;
            self.blocks.clear();
            self.first = packet.offset;
            self.end = packet.offset;
        }
        self.skip = packet.skip;
        let mut words = words;
        while !words.is_empty() {
            if self
                .blocks
                .back()
                .is_none_or(|b| b.data.len() == BLOCK as usize)
            {
                if self.blocks.len()
                    == if self.history == 0 {
                        HISTORY
                    } else {
                        self.history
                    }
                {
                    self.blocks.pop_front();
                    self.first += BLOCK;
                }
                self.blocks.push_back(Block {
                    data: Vec::with_capacity(BLOCK as usize),
                    summaries: Vec::with_capacity(BLOCK as usize / GROUP),
                });
            }
            let b = self.blocks.back_mut().unwrap();
            let n = words.len().min(BLOCK as usize - b.data.len());
            b.data
                .extend(words[..n].iter().map(|s| f32::from_ne_bytes(*s)));
            let begin = b.summaries.len() * GROUP;
            b.summaries.extend(
                b.data[begin..]
                    .as_chunks::<GROUP>()
                    .0
                    .iter()
                    .map(|g| Stats::read(g)),
            );
            self.end += n as u64;
            words = &words[n..];
        }
    }

    fn column(&self, mut a: u64, b: u64) -> Column {
        debug_assert!(self.first <= a && a < b && b <= self.end);
        let count = b - a;
        let mut stats = Stats::default();
        while a < b {
            let at = a - self.first;
            let block = &self.blocks[(at / BLOCK) as usize];
            let j = (at % BLOCK) as usize;
            let n = (b - a).min(BLOCK - j as u64);
            stats.add(block.stats(j, j + n as usize));
            a += n;
        }
        stats.finish(count, 1.)
    }

    fn grid(&self, scale: Scale, start: i64, source: u64, length: u64) -> Option<Grid> {
        let base = source.checked_add(self.skip)?;
        let first = base.max(self.first);
        let end = self.end.min(source.saturating_add(length));
        let frame = start.checked_add(i64::try_from(first - base).ok()?)?;
        let width = ((scale.width * scale.dpi).round() as usize).clamp(1, MAX_COLS);
        Grid::crop(
            frame - scale.start,
            end.checked_sub(first)?,
            first,
            scale.span,
            width,
        )
    }

    fn project(&self, grid: Grid) -> Arc<[Column]> {
        let origin = grid.offset;
        if grid.trace() {
            return grid
                .range()
                .map(|i| self.column(origin + i, origin + i + 1))
                .collect();
        }
        (grid.first..grid.last)
            .map(|i| self.column(origin + grid.boundary(i), origin + grid.boundary(i + 1)))
            .collect()
    }

    pub(in crate::ardour::live::view) fn draw(
        &self,
        s: &State,
        scale: Scale,
        layout: Layout,
    ) -> Option<Div> {
        self.draw_channels(s, scale, layout, 0, self.extra.len() + 1)
    }
    pub(in crate::ardour::live::view) fn draw_channels(
        &self,
        s: &State,
        scale: Scale,
        layout: Layout,
        first: usize,
        n: usize,
    ) -> Option<Div> {
        let mut channels = std::iter::once(self).chain(&self.extra).skip(first).take(n);
        if n < 2 {
            return channels.next()?.channel(s, scale, layout);
        }
        let count = n as f32;
        Some(
            div()
                .absolute()
                .inset_0()
                .children(channels.enumerate().map(|(i, ch)| {
                    div()
                        .absolute()
                        .left_0()
                        .right_0()
                        .top(relative(i as f32 / count))
                        .h(relative(1. / count))
                        .overflow_hidden()
                        .children(ch.channel(s, scale, layout))
                })),
        )
    }
    fn channel(&self, s: &State, scale: Scale, layout: Layout) -> Option<Div> {
        let pass = s
            .snap
            .session
            .transport
            .analysis
            .as_ref()
            .map_or(0, |a| a.pass);
        let (start, source, length) = if pass > 0 {
            let cycle = s.music.cycle.as_ref()?;
            let n = u64::try_from(cycle.end - cycle.frame).ok()?;
            (cycle.frame, n.checked_mul(u64::from(pass - 1))?, n)
        } else {
            let marker = s.music.punch_range.as_ref();
            let start = marker
                .filter(|_| s.music.punch_in)
                .map_or(s.punch?, |m| m.frame);
            let length = marker
                .filter(|_| s.music.punch_out)
                .map_or(u64::MAX, |m| m.end.saturating_sub(start) as u64);
            // The native disk source includes the hidden pre-roll material.
            // Start the visible projection at the same offset as Track::use_captured_sources.
            let lead = s
                .snap
                .session
                .transport
                .analysis
                .as_ref()
                .map_or(0, |a| a.record_lead.max(0) as u64);
            (start, lead, length)
        };
        let grid = self.grid(scale, start, source, length)?;
        let (left, width) = grid.rect(scale.width);
        let style = Style {
            copy: false,
            dragging: false,
            scale,
            ink: 0xf2ccbc,
            gain: 1.,
            magnify: layout.wave,
            log: layout.log_wave,
            rms: layout.rms,
            rectified: layout.rectified,
            zero: !layout.hide_zero,
        };
        Some(
            div()
                .absolute()
                .left(px(left))
                .w(px(width))
                .top_0()
                .bottom_0()
                .overflow_hidden()
                .bg(rgb(0x763333))
                .child(plot(grid, self.project(grid), style, None, None)),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{BASE64_STANDARD, BLOCK, Capture, CaptureTrace, Scale, Stats};
    use base64::Engine as _;
    fn packet(offset: u64, data: &[f32]) -> CaptureTrace {
        CaptureTrace {
            offset,
            skip: 17,
            data: BASE64_STANDARD.encode(
                data.iter()
                    .flat_map(|x| x.to_ne_bytes())
                    .collect::<Vec<_>>(),
            ),
        }
    }

    #[test]
    fn exact_extrema_rms_and_samples_through_odd_periods_and_loop_boundaries() {
        let mut t = Capture::default();
        let mut data = vec![0.125; BLOCK as usize * 2 + 71];
        data[BLOCK as usize - 1] = -0.875;
        data[BLOCK as usize] = 1.25;
        for (i, p) in data.chunks(509).enumerate() {
            t.append(packet((509 * i) as u64, p))
        }
        let scale = Scale {
            start: 0,
            span: 80000,
            width: 503.,
            dpi: 2.,
            left: 0.,
        };
        let g = t.grid(scale, 12000, 0, 48000).unwrap();
        assert_eq!((g.start, g.offset, g.frames), (12000, 17, 47983));
        for (i, c) in t.project(g).iter().enumerate() {
            let a = (17 + g.boundary(g.first + i)) as usize;
            let b = (17 + g.boundary(g.first + i + 1)) as usize;
            let expected = Stats::read(&data[a..b]).finish((b - a) as u64, 1.);
            assert_eq!(
                (c.lo, c.hi, c.rms),
                (expected.lo, expected.hi, expected.rms)
            );
        }
        let fine = Scale {
            start: 12000 + BLOCK as i64 - 20,
            span: 8,
            ..scale
        };
        let g = t.grid(fine, 12000, 0, 48000).unwrap();
        let v = t.project(g);
        assert_eq!((v[3].lo, v[4].hi), (-0.875, 1.25));
        let g = t.grid(scale, 12000, 48000, 48000).unwrap();
        assert_eq!((g.start, g.offset, g.frames), (12000, 48017, t.end - 48017));
    }

    #[test]
    fn missed_periods_do_not_hide_time_or_draw_future_passes() {
        let mut t = Capture::default();
        let scale = Scale {
            start: 0,
            span: 768000,
            width: 1600.,
            dpi: 2.,
            left: 0.,
        };
        t.append(packet(0, &[0.; 503]));
        t.append(packet(503, &[f32::NAN]));
        t.append(packet(1012, &[-0.25; 511]));
        let g = t.grid(scale, 120000, 0, 48000).unwrap();
        assert_eq!(
            (g.start, g.offset, g.frames, t.missed),
            (120995, 1012, 511, 509)
        );
        assert!(t.grid(scale, 120000, 48000, 48000).is_none());
        assert_eq!(t.project(g)[0].hi, -0.25);
    }
}
