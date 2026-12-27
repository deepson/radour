// SPDX-License-Identifier: GPL-3.0-or-later
//! VIDEO-08. A review position is an integer frame number times a fixed
//! period. FilmCraft instead rounds each frame boundary up to a native tick.
use super::{Result, Sequence, TICKS_PER_SECOND, Tick};
use filmcraft_time::FrameRate;

#[derive(Clone, Copy)]
pub(super) struct Timebase {
    fps: FrameRate,
    pub scale: i64,
    pub period: i64,
}

impl Timebase {
    pub fn new(q: &Sequence) -> Result<Self> {
        q.settings.validate()?;
        let raw = q.settings.frame_rate;
        let fps = FrameRate::new(raw.num, raw.den);
        // The closest multiple of the reduced numerator preserves the
        // native clock whenever the frame period is already integral.
        // Validation bounds both positive components to u32.
        let multiple = (TICKS_PER_SECOND + fps.num / 2) / fps.num;
        let scale = multiple.checked_mul(fps.num).ok_or("Масштаб времени")?;
        let period = multiple.checked_mul(fps.den).ok_or("Длительность кадра")?;
        Ok(Self { fps, scale, period })
    }

    /// The difference of two rounded frame boundaries is not a reusable
    /// frame duration. Rebase exact cuts in frames and keep sub-frame
    /// audio and cue offsets in native ticks.
    pub fn rebase(self, t: Tick, origin: Tick, dest: Tick) -> Tick {
        let fps = self.fps;
        if self.scale == TICKS_PER_SECOND
            || origin == dest
            || t == origin
            || fps.snap(t) != t
            || fps.snap(origin) != origin
            || fps.snap(dest) != dest
        {
            dest + (t - origin)
        } else {
            fps.tick_of(fps.frame_at(dest) + (fps.frame_at(t) - fps.frame_at(origin)))
        }
    }

    /// Keep a sub-frame cue's distance to the nearest picture edge. A
    /// moved frame can be one tick shorter, so measuring only from its
    /// start could move a cue on the final tick to the exclusive end.
    pub fn rebase_cue(self, t: Tick, origin: Tick, dest: Tick) -> Tick {
        if self.scale == TICKS_PER_SECOND || origin == dest {
            return dest + (t - origin);
        }
        let edge = self.fps.snap_nearest(t);
        self.rebase(edge, origin, dest) + (t - edge)
    }

    /// Keep a sub-frame address in its original units. At a frame edge,
    /// recover the exact rational time before rounding to audio or UI units.
    fn time(self, t: Tick) -> Result<(i128, i128)> {
        if !(Tick::ZERO..=Tick::MAX).contains(&t) {
            return Err("Позиция вне диапазона".into());
        }
        if self.scale != TICKS_PER_SECOND && self.fps.snap(t) == t {
            let frame = i128::from(self.fps.frame_at(t));
            return Ok((frame * i128::from(self.period), i128::from(self.scale)));
        }
        Ok((i128::from(t.0), i128::from(TICKS_PER_SECOND)))
    }

    pub fn ticks(self, t: Tick) -> Result<i64> {
        let (num, den) = self.time(t)?;
        let scale = i128::from(self.scale);
        let value = if den == scale { num } else { num * scale / den };
        i64::try_from(value).map_err(|_| "Переполнение позиции".into())
    }

    pub fn sample(self, t: Tick, rate: u64) -> Result<i64> {
        if !(1..=768000).contains(&rate) {
            return Err("rate".into());
        }
        let (num, den) = self.time(t)?;
        i64::try_from((num * i128::from(rate) + den / 2) / den)
            .map_err(|_| "Переполнение позиции звука".into())
    }
}
