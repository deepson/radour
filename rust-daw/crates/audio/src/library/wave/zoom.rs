use super::super::Entry;
use super::{
    BLOCK_FRAMES, Column, FANOUT, Library, MinMax, Reader, Waveform, add_frame, check, scan,
};
use std::io::{self, Error, ErrorKind};
use std::ops::Range;
use std::path::Path;

impl Library {
    /// Exact zoom on a selected source or a byte-identical alias. Read source
    /// frames only for parts of blocks that cannot be answered by cached extrema.
    pub fn wave_columns(
        &self,
        path: &Path,
        wave: &Waveform,
        range: Range<u64>,
        width: u64,
        cancel: &dyn Fn() -> bool,
    ) -> io::Result<Vec<Column>> {
        check(cancel)?;
        let (path, entry) = self.selected(path, &wave.id())?;
        wave.header.verify(&entry.metadata)?;
        wave.resolve(range, width, Some((path, entry)), cancel)
    }
}

impl Waveform {
    /// Offline query in frames. Each boundary must align to a cached block
    /// or EOF. Use Library::wave_columns for arbitrary sample-accurate zoom.
    pub fn columns(
        &self,
        range: Range<u64>,
        width: u64,
        cancel: &dyn Fn() -> bool,
    ) -> io::Result<Vec<Column>> {
        self.resolve(range, width, None, cancel)
    }

    /// Greedily take the largest aligned subtree that fits the requested span.
    fn merge_blocks(&self, mut first: usize, end: usize, peaks: &mut [MinMax]) {
        while first < end {
            let mut level = 0;
            let mut step = 1;
            while step * FANOUT <= end - first && first.is_multiple_of(step * FANOUT) {
                step *= FANOUT;
                level += 1;
            }
            let offset = first / step * self.channels();
            for (dst, &src) in peaks.iter_mut().zip(&self.levels[level][offset..]) {
                dst.merge(src);
            }
            first += step;
        }
    }

    fn resolve(
        &self,
        range: Range<u64>,
        width: u64,
        source: Option<(&Path, &Entry)>,
        cancel: &dyn Fn() -> bool,
    ) -> io::Result<Vec<Column>> {
        check(cancel)?;
        if range.is_empty() || range.end > self.frames() || width == 0 {
            return Err(Error::new(
                ErrorKind::InvalidInput,
                "invalid waveform interval",
            ));
        }
        let count = (range.end - range.start).div_ceil(width);
        if count > 8192 || count * self.channels() as u64 > 131072 {
            return Err(Error::new(
                ErrorKind::InvalidInput,
                "too many waveform columns",
            ));
        }

        let mut output = Vec::with_capacity(count as usize);
        let mut gaps = Vec::new();
        let mut start = range.start;
        while start < range.end {
            check(cancel)?;
            let end = start.saturating_add(width).min(range.end);
            let mut channels = vec![MinMax::EMPTY; self.channels()];
            let left = start.div_ceil(BLOCK_FRAMES) * BLOCK_FRAMES;
            let right = if end == self.frames() {
                end
            } else {
                end / BLOCK_FRAMES * BLOCK_FRAMES
            };
            if left < right {
                gap(&mut gaps, start..left);
                self.merge_blocks(
                    (left / BLOCK_FRAMES) as usize,
                    right.div_ceil(BLOCK_FRAMES) as usize,
                    &mut channels,
                );
                gap(&mut gaps, right..end);
            } else {
                gap(&mut gaps, start..end);
            }
            output.push(Column {
                range: start..end,
                channels,
            });
            start = end;
        }

        if let Some((path, entry)) = source {
            let file = scan::reopen(path, &entry.stamp)?;
            if !gaps.is_empty() {
                let mut reader = Reader::checked(&file, &entry.metadata)?;
                for missing in gaps {
                    check(cancel)?;
                    let mut pos = missing.start;
                    reader.read(pos, missing.end, |pcm| {
                        check(cancel)?;
                        for frame in pcm.chunks_exact(self.channels()) {
                            let col = ((pos - range.start) / width) as usize;
                            add_frame(&mut output[col].channels, frame);
                            pos += 1;
                        }
                        Ok(())
                    })?;
                }
                entry.stamp.check(&file)?;
                scan::reopen(path, &entry.stamp)?;
            }
        } else if !gaps.is_empty() {
            return Err(Error::new(
                ErrorKind::Unsupported,
                "partial waveform blocks need the source",
            ));
        }
        check(cancel)?;
        Ok(output)
    }
}

// Adjacent partial edges share one decode. At sample zoom this becomes a
// single streaming read, even for thousands of one-frame columns.
fn gap(gaps: &mut Vec<Range<u64>>, span: Range<u64>) {
    if span.is_empty() {
        return;
    }
    if let Some(last) = gaps.last_mut()
        && last.end == span.start
    {
        last.end = span.end;
    } else {
        gaps.push(span);
    }
}
