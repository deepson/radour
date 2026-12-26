//! CPAL output. A pair of SPSC queues keeps final PCM destruction off the audio callback.
use super::{Pcm, amp};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use rtrb::{Consumer, Producer, RingBuffer};
use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::*},
};
const NO_SEEK: u64 = u64::MAX;
pub struct Transport {
    pub playing: AtomicBool,
    pub position: AtomicU64,
    request: AtomicU64,
    range: AtomicU64,
    gain: AtomicU32,
    pub errors: AtomicU64,
}
impl Default for Transport {
    fn default() -> Self {
        Self {
            playing: AtomicBool::new(false),
            position: AtomicU64::new(0),
            request: AtomicU64::new(NO_SEEK),
            range: AtomicU64::new(0),
            gain: AtomicU32::new(1f32.to_bits()),
            errors: AtomicU64::new(0),
        }
    }
}
impl Transport {
    pub fn seek(&self, f: u64) {
        self.request.store(f, Release);
        self.position.store(f, Release)
    }
    pub fn set_loop(&self, range: Option<(u64, u64)>) {
        let packed = range
            .filter(|&(a, b)| a < b && b <= u32::MAX as u64)
            .map_or(0, |(a, b)| a << 32 | b);
        self.range.store(packed, Release);
    }
    pub fn set_gain(&self, db: i16) {
        self.gain.store(amp(db as f32).to_bits(), Release)
    }
}
struct Player {
    t: Arc<Transport>,
    pos: usize,
    pcm: Pcm,
    rx: Consumer<Pcm>,
    retire: Producer<Pcm>,
    level: f32,
}
impl Player {
    fn fill(&mut self, out: &mut [f32]) {
        // Observe Play before draining queued PCM. A seek made while stopped
        // belongs to the next buffer, which may not have arrived yet.
        let active = self.t.playing.load(Acquire);
        if self.retire.slots() > 0
            && let Ok(buffer) = self.rx.pop()
        {
            let old = std::mem::replace(&mut self.pcm, buffer);
            // The producer has exclusive access to this free slot.
            let _ = self.retire.push(old);
        }
        out.fill(0.);
        if !active {
            return;
        }
        let t = &self.t;
        let seek = t.request.swap(NO_SEEK, AcqRel);
        if seek != NO_SEEK {
            self.pos = seek.min(self.pcm.len() as u64) as usize
        }
        let packed = t.range.load(Acquire);
        let (a, b) = ((packed >> 32) as usize, (packed as u32) as usize);
        let gain = f32::from_bits(t.gain.load(Acquire));
        for frame in out.as_chunks_mut::<2>().0 {
            if a < b && b <= self.pcm.len() && (self.pos >= b || self.pos < a) {
                self.pos = a
            }
            if self.pos >= self.pcm.len() {
                t.playing.store(false, Release);
                break;
            }
            self.level += (gain - self.level) * 0.004;
            frame.fill((self.pcm[self.pos] * self.level).clamp(-1., 1.));
            self.pos += 1;
        }
        if t.request.load(Acquire) == NO_SEEK {
            t.position.store(self.pos as u64, Release)
        }
    }
}
pub(crate) fn host(host_name: &str) -> super::media::Result<cpal::Host> {
    Ok(match host_name {
        #[cfg(target_os = "linux")]
        "pipewire" => cpal::host_from_id(cpal::HostId::PipeWire)?,
        #[cfg(target_os = "linux")]
        "jack" => cpal::host_from_id(cpal::HostId::Jack)?,
        #[cfg(target_os = "linux")]
        "alsa" => cpal::host_from_id(cpal::HostId::Alsa)?,
        "default" => cpal::default_host(),
        _ => return Err(format!("Недоступный бэкенд {host_name}").into()),
    })
}
pub struct Device {
    _stream: cpal::Stream,
    send: Producer<Pcm>,
    retired: Consumer<Pcm>,
    pending: Option<Pcm>,
}
impl Device {
    pub fn open(
        host_name: &str,
        rate: u32,
        pcm: Pcm,
        t: Arc<Transport>,
    ) -> super::media::Result<Self> {
        let host = host(host_name)?;
        let device = host
            .default_output_device()
            .ok_or("Нет устройства вывода")?;
        let (send, rx) = RingBuffer::new(2);
        let (retire, retired) = RingBuffer::new(2);
        let mut player = Player {
            t: t.clone(),
            pos: 0,
            pcm,
            rx,
            retire,
            level: 0.,
        };
        let cfg = cpal::StreamConfig {
            channels: 2,
            sample_rate: rate,
            buffer_size: cpal::BufferSize::Default,
        };
        let stream = device.build_output_stream(
            cfg,
            move |buf: &mut [f32], _| player.fill(buf),
            move |_| {
                t.errors.fetch_add(1, Relaxed);
            },
            None,
        )?;
        stream.play()?;
        Ok(Self {
            _stream: stream,
            send,
            retired,
            pending: None,
        })
    }
    pub fn publish(&mut self, pcm: Pcm) {
        self.pending = Some(pcm);
        self.collect()
    }
    pub fn collect(&mut self) {
        while self.retired.pop().is_ok() {}
        if self.send.slots() > 0
            && let Some(data) = self.pending.take()
        {
            let _ = self.send.push(data);
        }
    }
    pub fn pending(&self) -> bool {
        self.pending.is_some()
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn stopped_seek_survives_an_empty_preview_buffer() {
        let t = Arc::new(Transport::default());
        let (mut tx, rx) = RingBuffer::new(2);
        let (retire, _trash) = RingBuffer::new(2);
        let mut p = Player {
            t: t.clone(),
            pos: 0,
            pcm: Arc::from([]),
            rx,
            retire,
            level: 1.,
        };
        let mut buf = [1.; 2];
        t.seek(2);
        p.fill(&mut buf);
        assert_eq!(buf, [0.; 2]);
        assert_eq!(t.position.load(Acquire), 2);
        tx.push(vec![0., 0.1, 0.2, 0.3].into()).unwrap();
        t.playing.store(true, Release);
        p.fill(&mut buf);
        assert_eq!(buf, [0.2; 2]);
    }
    #[test]
    fn transport_loop_and_swap() {
        let t = Arc::new(Transport::default());
        let (mut tx, rx) = RingBuffer::new(2);
        let (retire, mut trash) = RingBuffer::new(2);
        let mut p = Player {
            t: t.clone(),
            pos: 0,
            pcm: vec![0., 0.1, 0.2, 0.3].into(),
            rx,
            retire,
            level: 1.,
        };
        t.seek(2);
        t.set_loop(Some((1, 3)));
        t.playing.store(true, Release);
        let mut buf = [0.; 6];
        p.fill(&mut buf);
        assert_eq!(buf, [0.2, 0.2, 0.1, 0.1, 0.2, 0.2]);
        tx.push(vec![0.4; 4].into()).unwrap();
        t.set_loop(None);
        t.seek(3);
        p.fill(&mut buf);
        assert_eq!(buf, [0.4, 0.4, 0., 0., 0., 0.]);
        assert!(!t.playing.load(Acquire));
        assert_eq!(trash.pop().unwrap()[2], 0.2);
    }
}
