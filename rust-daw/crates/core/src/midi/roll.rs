//! Offline piano-roll editing in source ticks. No device, session or audio callback.
use super::smf::{Error, Event, File, Message};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
#[path = "expression.rs"]
mod expression;
use expression::Control;
pub use expression::{Lane, Velocity};

/// Stable within a document, including undo/redo. SMF has no persistent note ID.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct NoteId(u64, u64);

/// Tracks and channels are zero-based. Velocity zero on attack is a note-off.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RollNote {
    pub track: usize,
    pub start: u64,
    pub length: u64,
    pub channel: u8,
    pub key: u8,
    pub velocity: u8,
    pub release: u8,
}

impl RollNote {
    fn validate(self, tracks: usize) -> Result<(), Error> {
        if self.track >= tracks
            || self.length == 0
            || self.channel > 15
            || self.key > 127
            || !(1..=127).contains(&self.velocity)
            || self.release > 127
        {
            return Err(Error::Invalid("note"));
        }
        self.start.checked_add(self.length).ok_or(Error::Limit)?;
        Ok(())
    }
}

/// Grid spacing and threshold in ticks. Strength 0..100, swing -250..250.
/// As in Ardour 9.8 Quantize, round to a straight grid first, then move
/// odd points by |swing|/300 of the spacing. The origin is SMF tick zero.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Grid {
    pub step: u32,
    pub swing: i16,
    pub strength: u8,
    pub threshold: u32,
}
impl Grid {
    fn validate(self) -> Result<(), Error> {
        if self.step == 0 || self.strength > 100 || !(-250..=250).contains(&self.swing) {
            return Err(Error::Invalid("quantize grid"));
        }
        Ok(())
    }

    pub fn snap(self, tick: u64) -> Result<u64, Error> {
        self.validate()?;
        let step = i128::from(self.step);
        let tick = i128::from(tick);
        let index = (tick + step / 2) / step;
        let mut target = index * step;
        if index % 2 == 1 {
            // Temporal::ratio_t takes absolute values, including negative swing.
            let swing = i128::from(self.swing).abs();
            target += (step * swing + 150) / 300;
        }
        let delta = target - tick;
        let shift = if delta.abs() < i128::from(self.threshold) {
            0
        } else {
            delta * i128::from(self.strength) / 100
        };
        u64::try_from(tick + shift).map_err(|_| Error::Limit)
    }
}

#[derive(Clone, Debug)]
pub enum Edit {
    Insert(RollNote),
    Set(NoteId, RollNote),
    Delete(NoteId),
    /// Start alone preserves length. End alone preserves start.
    Quantize {
        ids: Vec<NoteId>,
        start: Option<Grid>,
        end: Option<Grid>,
    },
    /// Edit one or both velocities of each selected note exactly once.
    Velocity {
        ids: Vec<NoteId>,
        attack: Option<Velocity>,
        release: Option<Velocity>,
    },
    /// Paint CC64 across [start, end), restoring the prior curve on exit.
    Sustain {
        lane: Lane,
        ticks: std::ops::Range<u64>,
        value: u8,
    },
    /// Replace the effective event, or insert a new one on track zero.
    SetTempo {
        tick: u64,
        micros_per_quarter: u32,
    },
    /// Explicitly remove all tempo events at this tick, across tracks.
    RemoveTempo {
        tick: u64,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Tempo {
    pub tick: u64,
    pub micros_per_quarter: u32,
}

/// Step tempos. Accumulate exact tick × microsecond products before rounding.
pub struct TempoMap {
    ppqn: u16,
    points: Vec<(Tempo, u128)>,
}
impl TempoMap {
    fn new(ppqn: u16, events: &Tempos) -> Self {
        let mut points = vec![(
            Tempo {
                tick: 0,
                micros_per_quarter: 500_000,
            },
            0,
        )];
        for (&(tick, _, _), &us) in events {
            let (last, sum) = points.last_mut().unwrap();
            if last.tick == tick {
                last.micros_per_quarter = us;
            } else {
                let elapsed =
                    *sum + u128::from(tick - last.tick) * u128::from(last.micros_per_quarter);
                points.push((
                    Tempo {
                        tick,
                        micros_per_quarter: us,
                    },
                    elapsed,
                ));
            }
        }
        Self { ppqn, points }
    }

    pub fn points(&self) -> impl Iterator<Item = Tempo> + '_ {
        self.points.iter().map(|p| p.0)
    }

    /// Nearest frame at a positive sample rate. Half frames round up.
    pub fn frame_at(&self, tick: u64, rate: u32) -> Result<u64, Error> {
        if rate == 0 {
            return Err(Error::Invalid("sample rate"));
        }
        let i = self.points.partition_point(|(p, _)| p.tick <= tick);
        let (p, sum) = self.points[i - 1];
        let time = sum + u128::from(tick - p.tick) * u128::from(p.micros_per_quarter);
        let scale = 1_000_000 * u128::from(self.ppqn);
        u64::try_from((time * u128::from(rate) + scale / 2) / scale).map_err(|_| Error::Limit)
    }

    /// Nearest musical tick at a frame, using the same unrounded boundaries.
    pub fn tick_at(&self, frame: u64, rate: u32) -> Result<u64, Error> {
        if rate == 0 {
            return Err(Error::Invalid("sample rate"));
        }
        let rate = u128::from(rate);
        let time = u128::from(frame) * 1_000_000 * u128::from(self.ppqn);
        let i = self.points.partition_point(|(_, sum)| *sum * rate <= time);
        let (p, sum) = self.points[i - 1];
        let scale = u128::from(p.micros_per_quarter) * rate;
        u64::try_from(u128::from(p.tick) + (time - sum * rate + scale / 2) / scale)
            .map_err(|_| Error::Limit)
    }
}

// Duplicate tempos are ordered by (tick, track, event order). Last wins.
type TempoKey = (u64, usize, u64);
type Tempos = BTreeMap<TempoKey, u32>;

#[derive(Default, Clone, PartialEq, Eq)]
struct State {
    notes: BTreeMap<NoteId, RollNote>,
    tempos: Tempos,
    controls: BTreeMap<expression::Key, Control>,
}

// Store just the previous values of changed entries. Swapping them again
// implements redo without re-evaluating the grid or re-allocating IDs.
struct Change {
    notes: Vec<(NoteId, Option<RollNote>)>,
    tempos: Vec<(TempoKey, Option<u32>)>,
    controls: Vec<(expression::Key, Option<Control>)>,
}

fn changes<K: Ord + Copy, V: Eq + Copy>(
    old: &BTreeMap<K, V>,
    new: &BTreeMap<K, V>,
) -> Vec<(K, Option<V>)> {
    old.iter()
        .filter(|(k, v)| new.get(k) != Some(*v))
        .map(|(&k, &v)| (k, Some(v)))
        .chain(
            new.keys()
                .filter(|k| !old.contains_key(k))
                .map(|&k| (k, None)),
        )
        .collect()
}

fn swap<K: Ord + Copy, V: Copy>(values: &mut BTreeMap<K, V>, entries: &mut [(K, Option<V>)]) {
    for (key, value) in entries {
        *value = match *value {
            Some(v) => values.insert(*key, v),
            None => values.remove(key),
        };
    }
}

impl Change {
    fn swap(&mut self, state: &mut State) {
        swap(&mut state.notes, &mut self.notes);
        swap(&mut state.tempos, &mut self.tempos);
        swap(&mut state.controls, &mut self.controls);
    }
}

/// The source bytes stay immutable. Unpaired events and unrecognised messages
/// belong to the source, never to the undo stack.
pub struct PianoRoll<'a> {
    file: File<'a>,
    fixed: Vec<Vec<Event<'a>>>,
    zero_off: BTreeSet<u64>,
    evoral_ids: BTreeMap<u64, Event<'a>>,
    state: State,
    next: u64,
    undo: Vec<Change>,
    redo: Vec<Change>,
}

/// Pair like Evoral::Sequence::append_note_off_unlocked, FIFO by channel/key.
/// Send non-editable messages and unpaired notes back to the caller.
fn scan<'a>(
    track: usize,
    events: &[Event<'a>],
    state: &mut State,
    mut fixed: impl FnMut(Event<'a>),
    mut zero_off: impl FnMut(u64),
) {
    let mut active = BTreeMap::<_, VecDeque<(Event<'a>, u8)>>::new();
    for &e in events {
        match e.msg {
            Message::Tempo(us) => {
                state.tempos.insert((e.tick, track, e.order), us);
            }
            Message::Channel(status @ 0xb0..=0xbf, cc @ (64 | 121), value) => {
                let lane = Lane {
                    track,
                    channel: status & 15,
                };
                let control = if cc == 64 {
                    Control::Pedal(value)
                } else {
                    Control::Reset(value)
                };
                state.controls.insert((lane, e.tick, e.order), control);
            }
            Message::Channel(status, key, vel) if (0x80..0xa0).contains(&status) => {
                let channel = status & 15;
                let queue = active.entry((channel, key)).or_default();
                if status >= 0x90 && vel != 0 {
                    queue.push_back((e, vel));
                } else if let Some((on, velocity)) = queue.pop_front() {
                    if status >= 0x90 {
                        zero_off(e.order);
                    }
                    state.notes.insert(
                        NoteId(on.order, e.order),
                        RollNote {
                            track,
                            start: on.tick,
                            length: e.tick - on.tick,
                            channel,
                            key,
                            velocity,
                            release: vel,
                        },
                    );
                } else {
                    fixed(e);
                }
            }
            _ => fixed(e),
        }
    }
    for (e, _) in active.into_values().flatten() {
        fixed(e);
    }
}

impl<'a> PianoRoll<'a> {
    /// Upper bound for an SMF, also enforced on export.
    pub const MAX_BYTES: usize = super::smf::MAX_BYTES;

    pub fn read(bytes: &'a [u8]) -> Result<Self, Error> {
        let file = File::read(bytes)?;
        let mut state = State::default();
        let mut zero_off = BTreeSet::new();
        let mut evoral_ids = BTreeMap::new();
        let mut fixed = vec![vec![]; file.tracks.len()];
        for (i, t) in file.tracks.iter().enumerate() {
            let mut previous_tick = 0;
            for pair in t.events.windows(2) {
                let tag = pair[0];
                if tag.tick == previous_tick
                    && tag.msg.is_evoral_id()
                    && matches!(pair[1].msg, Message::Channel(..))
                {
                    evoral_ids.insert(pair[1].order, tag);
                }
                previous_tick = tag.tick;
            }
            scan(
                i,
                &t.events,
                &mut state,
                |e| {
                    if !evoral_ids.contains_key(&(e.order + super::smf::SOURCE_STRIDE)) {
                        fixed[i].push(e);
                    }
                },
                |id| {
                    zero_off.insert(id);
                },
            );
        }
        Ok(Self {
            next: file.next,
            file,
            fixed,
            zero_off,
            evoral_ids,
            state,
            undo: vec![],
            redo: vec![],
        })
    }

    pub fn format(&self) -> u16 {
        self.file.format
    }
    pub fn ppqn(&self) -> u16 {
        self.file.ppqn
    }
    pub fn track_count(&self) -> usize {
        self.file.tracks.len()
    }
    pub fn notes(&self) -> &BTreeMap<NoteId, RollNote> {
        &self.state.notes
    }
    /// Rectangle selection, including sustained notes crossing the left edge.
    /// Ticks are half-open, pitch bounds inclusive. No implicit grid rounding.
    pub fn select(
        &self,
        track: usize,
        ticks: std::ops::Range<u64>,
        keys: std::ops::RangeInclusive<u8>,
        channel: Option<u8>,
    ) -> Vec<NoteId> {
        if ticks.is_empty() {
            return vec![];
        }
        self.state
            .notes
            .iter()
            .filter(|(_, n)| {
                n.track == track
                    && keys.contains(&n.key)
                    && channel.is_none_or(|c| c == n.channel)
                    && n.start < ticks.end
                    && (n.start >= ticks.start || n.start + n.length > ticks.start)
            })
            .map(|(&id, _)| id)
            .collect()
    }
    pub fn tempo_map(&self) -> TempoMap {
        TempoMap::new(self.ppqn(), &self.state.tempos)
    }

    fn events(&self, state: &State) -> Vec<Vec<Event<'a>>> {
        let mut tracks = self.fixed.clone();
        for (&NoteId(on, off), n) in &state.notes {
            let track = &mut tracks[n.track];
            track.push(Event {
                tick: n.start,
                order: on,
                msg: Message::Channel(0x90 | n.channel, n.key, n.velocity),
            });
            let status = if self.zero_off.contains(&off) && n.release == 0 {
                0x90
            } else {
                0x80
            };
            track.push(Event {
                tick: n.start + n.length,
                order: off,
                msg: Message::Channel(status | n.channel, n.key, n.release),
            });
        }
        for (&(tick, i, order), &us) in &state.tempos {
            tracks[i].push(Event {
                tick,
                order,
                msg: Message::Tempo(us),
            });
        }
        for (&(lane, tick, order), &control) in &state.controls {
            tracks[lane.track].push(Event {
                tick,
                order,
                msg: control.message(lane.channel),
            });
        }
        for track in &mut tracks {
            track.sort_unstable_by_key(|e| (e.tick, e.order));
            // An ID belongs to the following event even if it moves to
            // another track. Keep delta zero, not the old absolute tick.
            if !self.evoral_ids.is_empty() {
                let mut tick = 0;
                let ordered = std::mem::take(track);
                for e in ordered {
                    if let Some(&tag) = self.evoral_ids.get(&e.order) {
                        track.push(Event { tick, ..tag });
                    }
                    track.push(e);
                    tick = e.tick;
                }
            }
        }
        tracks
    }

    /// Visit events in track order with absolute ticks and explicit status.
    /// Meta and SysEx include their SMF lengths. EOT is included.
    pub fn visit_events(&self, mut visit: impl FnMut(usize, u64, &[u8])) {
        let mut bytes = Vec::new();
        for (i, events) in self.events(&self.state).into_iter().enumerate() {
            let mut end = self.file.tracks[i].end;
            for e in events {
                end = end.max(e.tick);
                bytes.clear();
                e.msg.write(&mut bytes);
                visit(i, e.tick, &bytes);
            }
            visit(i, end, &[0xff, 0x2f, 0]);
        }
    }

    pub fn smf(&self) -> Result<Vec<u8>, Error> {
        self.file.write(&self.events(&self.state))
    }

    /// One group, one undo step. Returns the new IDs in insertion order.
    /// No-op groups and failed edits preserve both history stacks.
    pub fn apply(&mut self, edits: &[Edit]) -> Result<Vec<NoteId>, Error> {
        let mut state = self.state.clone();
        let mut next = self.next;
        let mut added = Vec::new();
        for edit in edits {
            match *edit {
                Edit::Insert(n) => {
                    n.validate(self.track_count())?;
                    next = next.checked_add(2).ok_or(Error::Limit)?;
                    let id = NoteId(next - 2, next - 1);
                    state.notes.insert(id, n);
                    added.push(id);
                }
                Edit::Set(id, n) => {
                    n.validate(self.track_count())?;
                    *state.notes.get_mut(&id).ok_or(Error::MissingNote)? = n;
                }
                Edit::Delete(id) => {
                    state.notes.remove(&id).ok_or(Error::MissingNote)?;
                }
                Edit::Quantize {
                    ref ids,
                    start,
                    end,
                } => {
                    if start.is_none() && end.is_none() {
                        return Err(Error::Invalid("no quantize target"));
                    }
                    for grid in [start, end].into_iter().flatten() {
                        grid.validate()?;
                    }
                    for id in ids.iter().collect::<BTreeSet<_>>() {
                        let n = state.notes.get_mut(id).ok_or(Error::MissingNote)?;
                        let old_end = n.start + n.length;
                        if let Some(g) = start {
                            n.start = g.snap(n.start)?;
                        }
                        if let Some(g) = end {
                            n.length = g
                                .snap(old_end)?
                                .checked_sub(n.start)
                                .filter(|l| *l > 0)
                                .unwrap_or(u64::from(g.step));
                        }
                        n.validate(self.track_count())?;
                    }
                }
                Edit::Velocity {
                    ref ids,
                    attack,
                    release,
                } => {
                    expression::velocities(&mut state.notes, ids, attack, release)?;
                }
                Edit::Sustain {
                    lane,
                    ref ticks,
                    value,
                } => {
                    self.sustain(&mut state, lane, ticks, value)?;
                }
                Edit::SetTempo {
                    tick,
                    micros_per_quarter: us,
                } => {
                    if !(1..=0xff_ffff).contains(&us) {
                        return Err(Error::Invalid("tempo"));
                    }
                    if let Some((_, value)) = state
                        .tempos
                        .range_mut((tick, 0, 0)..=(tick, usize::MAX, u64::MAX))
                        .next_back()
                    {
                        *value = us;
                    } else {
                        state.tempos.insert((tick, 0, next), us);
                        next = next.checked_add(1).ok_or(Error::Limit)?;
                    }
                }
                Edit::RemoveTempo { tick } => state.tempos.retain(|(t, _, _), _| *t != tick),
            }
        }
        if state == self.state {
            return Ok(added);
        }
        let tracks = self.events(&state);
        // Delta limits apply even to a deletion. Reject before committing.
        self.file.write(&tracks)?;
        let mut check = State::default();
        for (i, events) in tracks.iter().enumerate() {
            scan(i, events, &mut check, |_| {}, |_| {});
        }
        if check != state {
            return Err(Error::AmbiguousPairing);
        }
        self.undo.push(Change {
            notes: changes(&self.state.notes, &state.notes),
            tempos: changes(&self.state.tempos, &state.tempos),
            controls: changes(&self.state.controls, &state.controls),
        });
        self.redo.clear();
        self.state = state;
        self.next = next;
        Ok(added)
    }

    pub fn undo(&mut self) -> bool {
        let Some(mut change) = self.undo.pop() else {
            return false;
        };
        change.swap(&mut self.state);
        self.redo.push(change);
        true
    }

    pub fn redo(&mut self) -> bool {
        let Some(mut change) = self.redo.pop() else {
            return false;
        };
        change.swap(&mut self.state);
        self.undo.push(change);
        true
    }
}
