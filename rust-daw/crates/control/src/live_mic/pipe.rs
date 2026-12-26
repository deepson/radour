// SPDX-License-Identifier: GPL-3.0-or-later
//! Blocking test transport on inherited pipes. Never call it in an audio
//! callback. One bounded batch (possibly empty) and one feedback per tick.
use super::{End, Feedback, MAX_FRAMES, MAX_PACKETS, Packet, Plan};
use crate::local_collab::Link;
use std::io::{self, Read, Write};

fn invalid() -> io::Error {
    io::ErrorKind::InvalidData.into()
}

fn hello(p: Plan, sender: bool) -> Vec<u8> {
    let mut data = b"DLMI\x01".to_vec();
    data.push(u8::from(sender));
    let s = p.stream;
    for id in [s.project, s.source, s.listener, s.epoch] {
        data.extend(id.to_le_bytes());
    }
    data.extend(s.rate.get().to_le_bytes());
    data.extend(p.local_rate.get().to_le_bytes());
    data.extend(p.source.to_le_bytes());
    data.extend(p.local.to_le_bytes());
    data.extend((p.buffering.frames as u16).to_le_bytes());
    data.push(p.buffering.window as u8);
    data.push(p.buffering.delay as u8);
    data.extend(p.buffering.timeout.get().to_le_bytes());
    data
}

fn join(mut link: Link, plan: Plan, sender: bool) -> io::Result<Link> {
    let mut buf = hello(plan, sender);
    link.outbound.write_all(&buf)?;
    link.inbound.read_exact(&mut buf)?;
    if buf != hello(plan, !sender) {
        return Err(invalid());
    }
    Ok(link)
}

const WORDS: usize = 10;

fn encode(f: Feedback) -> [u64; WORDS] {
    [
        f.latency_frames,
        f.local_frames,
        f.silent_frames,
        u64::from(f.buffered),
        u64::from(f.peak_buffered),
        f.played,
        f.lost,
        f.last_gap.unwrap_or_default(),
        f.late,
        match f.end {
            None => 0,
            Some(End::TimedOut) => 1,
            Some(End::Revoked) => 2,
            Some(End::Exhausted) => 3,
        },
    ]
}

fn decode(words: [u64; WORDS], plan: Plan) -> io::Result<Feedback> {
    let [
        latency_frames,
        local_frames,
        silent_frames,
        buffered,
        peak,
        played,
        lost,
        gap,
        late,
        end,
    ] = words;
    if latency_frames != plan.latency_frames()
        || silent_frames > local_frames.saturating_sub(latency_frames)
        || buffered > peak
        || peak > plan.buffering.window as u64
        || (lost == 0 && gap != 0)
        || (lost != 0 && (gap < lost - 1 || gap >= played.saturating_add(lost)))
    {
        return Err(invalid());
    }
    Ok(Feedback {
        latency_frames,
        local_frames,
        silent_frames,
        buffered: buffered as u32,
        peak_buffered: peak as u32,
        played,
        lost,
        last_gap: (lost != 0).then_some(gap),
        late,
        end: match end {
            0 => None,
            1 => Some(End::TimedOut),
            2 => Some(End::Revoked),
            3 => Some(End::Exhausted),
            _ => return Err(invalid()),
        },
    })
}

pub struct Source {
    link: Option<Link>,
    last: Feedback,
    plan: Plan,
    bytes: Box<[u8]>,
}

impl Source {
    pub fn join(link: Link, plan: Plan) -> io::Result<Self> {
        Ok(Self {
            link: Some(join(link, plan, true)?),
            last: Feedback::default(),
            plan,
            bytes: vec![0; plan.buffering.frames * 4].into_boxed_slice(),
        })
    }

    /// The caller can delay, reorder or omit packets before handing them
    /// here. No feedback ever alters the source recording or render clock.
    pub fn send(&mut self, packets: &[Packet<'_>]) -> io::Result<Feedback> {
        let mut link = self.link.take().ok_or_else(invalid)?;
        if packets.len() > self.plan.buffering.window
            || packets.iter().any(|p| {
                p.stream != self.plan.stream
                    || p.pcm.len() != self.plan.buffering.frames
                    || p.pcm.iter().any(|v| !v.is_finite())
            })
        {
            return Err(invalid());
        }
        link.outbound.write_all(&[packets.len() as u8])?;
        for p in packets {
            link.outbound.write_all(&p.seq.to_le_bytes())?;
            for (dest, s) in self.bytes.as_chunks_mut::<4>().0.iter_mut().zip(p.pcm) {
                dest.copy_from_slice(&s.to_le_bytes());
            }
            link.outbound.write_all(&self.bytes)?;
        }
        let mut data = [0; WORDS * 8];
        link.inbound.read_exact(&mut data)?;
        let words = data.as_chunks::<8>().0;
        let result = decode(
            std::array::from_fn(|i| u64::from_le_bytes(words[i])),
            self.plan,
        )?;
        // Each reply covers exactly one nonempty listener callback.
        let prev = self.last;
        let elapsed = result.local_frames.saturating_sub(prev.local_frames);
        if !(1..=MAX_FRAMES as u64).contains(&elapsed)
            || result.silent_frames < prev.silent_frames
            || result.silent_frames - prev.silent_frames > elapsed
            || result.peak_buffered < prev.peak_buffered
            || result.played < prev.played
            || result.lost < prev.lost
            || result.late < prev.late
            || (result.lost == prev.lost && result.last_gap != prev.last_gap)
            || (result.lost > prev.lost && result.last_gap <= prev.last_gap)
            || (prev.end.is_some() && result.end != prev.end)
        {
            return Err(invalid());
        }
        self.last = result;
        self.link = Some(link);
        Ok(result)
    }
}

pub struct Listener {
    link: Option<Link>,
    plan: Plan,
    seq: [u64; MAX_PACKETS],
    samples: Box<[f32]>,
    bytes: Box<[u8]>,
    pending: bool,
}

impl Listener {
    pub fn join(link: Link, plan: Plan) -> io::Result<Self> {
        let b = plan.buffering;
        Ok(Self {
            link: Some(join(link, plan, false)?),
            plan,
            seq: [0; MAX_PACKETS],
            samples: vec![0.0; b.frames * b.window].into_boxed_slice(),
            bytes: vec![0; b.frames * 4].into_boxed_slice(),
            pending: false,
        })
    }

    /// Publish only complete batches to the monitor. Buffers are valid until
    /// the next mutable operation on the listener.
    pub fn receive(&mut self) -> io::Result<impl ExactSizeIterator<Item = Packet<'_>>> {
        let mut link = self.link.take().ok_or_else(invalid)?;
        if self.pending {
            return Err(invalid());
        }
        let mut size = [0];
        link.inbound.read_exact(&mut size)?;
        let count = usize::from(size[0]);
        let b = self.plan.buffering;
        if count > b.window {
            return Err(invalid());
        }
        for (seq, pcm) in self.seq[..count]
            .iter_mut()
            .zip(self.samples.chunks_exact_mut(b.frames))
        {
            let mut word = [0; 8];
            link.inbound.read_exact(&mut word)?;
            *seq = u64::from_le_bytes(word);
            link.inbound.read_exact(&mut self.bytes)?;
            for (sample, bytes) in pcm.iter_mut().zip(self.bytes.as_chunks::<4>().0) {
                *sample = f32::from_le_bytes(*bytes);
                if !sample.is_finite() {
                    return Err(invalid());
                }
            }
        }
        self.link = Some(link);
        self.pending = true;
        let stream = self.plan.stream;
        Ok(self.seq[..count]
            .iter()
            .zip(self.samples.chunks_exact(b.frames))
            .map(move |(&seq, pcm)| Packet { stream, seq, pcm }))
    }

    pub fn reply(&mut self, feedback: Feedback) -> io::Result<()> {
        let mut link = self.link.take().ok_or_else(invalid)?;
        if !self.pending {
            return Err(invalid());
        }
        let words = encode(feedback);
        if decode(words, self.plan)? != feedback {
            return Err(invalid());
        }
        let mut data = [0; WORDS * 8];
        for (chunk, n) in data.as_chunks_mut::<8>().0.iter_mut().zip(words) {
            chunk.copy_from_slice(&n.to_le_bytes());
        }
        link.outbound.write_all(&data)?;
        self.pending = false;
        self.link = Some(link);
        Ok(())
    }
}
