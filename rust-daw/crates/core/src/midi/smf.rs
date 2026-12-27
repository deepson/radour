//! Strict SMF 0/1 framing. Keep borrowed chunks and payloads, including those
//! with no typed representation. Delta times and running status are contextual.
use std::fmt;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    Invalid(&'static str),
    Unsupported(&'static str),
    Limit,
    MissingNote,
    AmbiguousPairing,
}
impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Invalid(s) => write!(f, "invalid MIDI data: {s}"),
            Self::Unsupported(s) => write!(f, "unsupported MIDI format: {s}"),
            Self::Limit => f.write_str("MIDI size, time or delta limit exceeded"),
            Self::MissingNote => f.write_str("unknown note ID"),
            Self::AmbiguousPairing => f.write_str("edit would change note-on/off pairing"),
        }
    }
}
impl std::error::Error for Error {}

// Leave room for one CC64 before the track's events on each channel
// and one after a Reset All Controllers. IDs are local to the document.
pub(super) const SOURCE_STRIDE: u64 = 2;
fn source_order(index: u64) -> u64 {
    16 + SOURCE_STRIDE * index
}

const MAX_DELTA: u64 = 0x0fff_ffff;
pub(super) const MAX_EVENTS: usize = 1_000_000;
pub(super) const MAX_BYTES: usize = 64 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Message<'a> {
    Channel(u8, u8, u8),
    Tempo(u32),
    Raw(&'a [u8]),
}

impl Message<'_> {
    // Evoral::SMF::append_event_delta emits FF 7F len 99 01 <VLQ id>
    // with zero delta immediately before the identified channel event.
    pub fn is_evoral_id(self) -> bool {
        let Self::Raw([0xff, 0x7f, len, 0x99, 1, mut_id @ ..]) = self else {
            return false;
        };
        let mut id = mut_id;
        usize::from(*len) == id.len() + 2 && vlq(&mut id).is_ok() && id.is_empty()
    }

    pub fn meter(self) -> Option<(u8, u8)> {
        let Self::Raw([0xff, 0x58, rest @ ..]) = self else {
            return None;
        };
        let mut bytes = rest;
        let _ = vlq(&mut bytes).ok()?;
        match bytes {
            [n, pow, _, _] if *n > 0 && *pow < 8 => Some((*n, 1 << pow)),
            _ => None,
        }
    }

    pub fn write(self, out: &mut Vec<u8>) {
        match self {
            Message::Channel(status, a, b) => {
                out.extend([status, a]);
                if !(0xc0..0xe0).contains(&status) {
                    out.push(b);
                }
            }
            Message::Tempo(us) => {
                out.extend([0xff, 0x51, 3]);
                out.extend(&us.to_be_bytes()[1..]);
            }
            Message::Raw(bytes) => out.extend(bytes),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Event<'a> {
    pub tick: u64,
    pub order: u64,
    pub msg: Message<'a>,
}

pub(super) struct Track<'a> {
    prefix: &'a [u8],
    raw: &'a [u8],
    pub events: Vec<Event<'a>>,
    pub end: u64,
}

pub(super) struct File<'a> {
    pub format: u16,
    pub ppqn: u16,
    pub tracks: Vec<Track<'a>>,
    tail: &'a [u8],
    pub next: u64,
}

fn take<'a>(input: &mut &'a [u8], n: usize) -> Result<&'a [u8], Error> {
    let (data, rest) = input
        .split_at_checked(n)
        .ok_or(Error::Invalid("truncated SMF"))?;
    *input = rest;
    Ok(data)
}

fn vlq(input: &mut &[u8]) -> Result<u32, Error> {
    let mut value = 0;
    for _ in 0..4 {
        let b = take(input, 1)?[0];
        value = (value << 7) | u32::from(b & 127);
        if b < 128 {
            return Ok(value);
        }
    }
    Err(Error::Invalid("VLQ exceeds four bytes"))
}

pub(super) fn put_delta(output: &mut Vec<u8>, delta: u64) -> Result<(), Error> {
    if delta > MAX_DELTA {
        return Err(Error::Limit);
    }
    for shift in [21, 14, 7] {
        if delta >> shift != 0 {
            output.push((delta >> shift) as u8 | 128);
        }
    }
    output.push(delta as u8 & 127);
    Ok(())
}

fn read_message<'a>(
    input: &mut &'a [u8],
    running: &mut Option<u8>,
) -> Result<Option<Message<'a>>, Error> {
    let start = *input;
    let first = *input.first().ok_or(Error::Invalid("missing status"))?;
    let status = if first < 128 {
        running.ok_or(Error::Invalid("missing running status"))?
    } else {
        take(input, 1)?[0]
    };
    if status < 0xf0 {
        *running = Some(status);
        let len = if (0xc0..0xe0).contains(&status) { 1 } else { 2 };
        let data = take(input, len)?;
        if data.iter().any(|b| *b > 127) {
            return Err(Error::Invalid("channel data byte"));
        }
        return Ok(Some(Message::Channel(
            status,
            data[0],
            data.get(1).copied().unwrap_or(0),
        )));
    }

    *running = None;
    let meta = match status {
        0xff => Some(take(input, 1)?[0]),
        0xf0 | 0xf7 => None,
        _ => return Err(Error::Invalid("system status outside SMF escape")),
    };
    let len = vlq(input)? as usize;
    let bytes = take(input, len)?;
    match meta {
        Some(0x2f) if len == 0 && input.is_empty() => Ok(None),
        Some(0x2f) => Err(Error::Invalid("end of track")),
        Some(0x51) => match bytes {
            [a, b, c] if *a | *b | *c != 0 => {
                Ok(Some(Message::Tempo(u32::from_be_bytes([0, *a, *b, *c]))))
            }
            _ => Err(Error::Invalid("tempo")),
        },
        _ => Ok(Some(Message::Raw(&start[..start.len() - input.len()]))),
    }
}

fn chunk<'a>(input: &mut &'a [u8]) -> Result<(&'a [u8], &'a [u8]), Error> {
    let head = take(input, 8)?;
    let len = u32::from_be_bytes(head[4..].try_into().unwrap());
    Ok((&head[..4], take(input, len as usize)?))
}

impl<'a> File<'a> {
    pub fn read(mut input: &'a [u8]) -> Result<Self, Error> {
        if input.len() > MAX_BYTES {
            return Err(Error::Limit);
        }
        let mut prefix = input;
        let (tag, head) = chunk(&mut input)?;
        if tag != b"MThd" || head.len() < 6 {
            return Err(Error::Invalid("header"));
        }
        let format = u16::from_be_bytes([head[0], head[1]]);
        let count = u16::from_be_bytes([head[2], head[3]]);
        let ppqn = u16::from_be_bytes([head[4], head[5]]);
        if format > 1 || ppqn & 0x8000 != 0 {
            return Err(Error::Unsupported("requires SMF 0/1 and metrical time"));
        }
        if ppqn == 0 || count == 0 || (format == 0 && count != 1) {
            return Err(Error::Invalid("division or track count"));
        }
        let mut next = 0u64;
        let mut tracks = Vec::new();
        while !input.is_empty() {
            let start = input;
            let (tag, raw) = chunk(&mut input)?;
            if tag == b"MThd" {
                return Err(Error::Invalid("duplicate header"));
            }
            if tag != b"MTrk" {
                continue;
            }
            if tracks.len() == usize::from(count) {
                return Err(Error::Invalid("extra track"));
            }
            let mut data = raw;
            let mut events = Vec::new();
            let mut running = None;
            let mut tick = 0;
            loop {
                tick += u64::from(vlq(&mut data)?);
                let Some(msg) = read_message(&mut data, &mut running)? else {
                    break;
                };
                if next >= MAX_EVENTS as u64 {
                    return Err(Error::Limit);
                }
                events.push(Event {
                    tick,
                    order: source_order(next),
                    msg,
                });
                next += 1;
            }
            tracks.push(Track {
                prefix: &prefix[..prefix.len() - start.len()],
                raw,
                events,
                end: tick,
            });
            prefix = input;
        }
        if tracks.len() != usize::from(count) {
            return Err(Error::Invalid("missing track"));
        }
        Ok(Self {
            format,
            ppqn,
            tracks,
            tail: prefix,
            next: source_order(next),
        })
    }

    pub fn write(&self, tracks: &[Vec<Event<'_>>]) -> Result<Vec<u8>, Error> {
        if tracks.iter().map(Vec::len).sum::<usize>() > MAX_EVENTS {
            return Err(Error::Limit);
        }
        let mut out = Vec::new();
        for (src, events) in self.tracks.iter().zip(tracks) {
            out.extend(src.prefix);
            out.extend(b"MTrk");
            let pos = out.len();
            out.extend([0; 4]);
            if &src.events == events {
                out.extend(src.raw);
            } else {
                let mut prev = 0;
                for e in events {
                    put_delta(&mut out, e.tick - prev)?;
                    prev = e.tick;
                    e.msg.write(&mut out);
                }
                put_delta(&mut out, src.end.saturating_sub(prev))?;
                out.extend([0xff, 0x2f, 0]);
            }
            let size = (out.len() - pos - 4) as u32;
            out[pos..pos + 4].copy_from_slice(&size.to_be_bytes());
        }
        out.extend(self.tail);
        if out.len() > MAX_BYTES {
            return Err(Error::Limit);
        }
        Ok(out)
    }
}
