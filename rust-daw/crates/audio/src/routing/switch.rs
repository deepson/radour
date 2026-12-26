// SPDX-License-Identifier: GPL-3.0-or-later
use super::{BlockError, Plan, plan::Keys};
use rtrb::{Consumer, Producer, RingBuffer};
use std::collections::BTreeMap;
use std::mem;

struct Update {
    plan: Plan,
    delays: Vec<(usize, usize)>,
    processors: Vec<(usize, usize)>,
}

/// Single control-thread owner. Keep this alive until the engine is stopped.
pub struct Publisher {
    send: Producer<Box<Update>>,
    retire: Consumer<Box<Update>>,
    last: Keys,
    max_block: usize,
    in_flight: bool,
}

/// Audio-thread owner. Return it to the control thread before destruction.
pub struct Engine {
    receive: Consumer<Box<Update>>,
    retire: Producer<Box<Update>>,
    active: Plan,
}

impl Plan {
    /// Allocate the one-slot publication and retirement queues off the callback.
    pub fn into_engine(mut self) -> (Publisher, Engine) {
        let (send, receive) = RingBuffer::new(1);
        let (retire, collect) = RingBuffer::new(1);
        let last = mem::take(&mut self.keys);
        let max_block = self.max_block;
        (
            Publisher {
                send,
                retire: collect,
                last,
                max_block,
                in_flight: false,
            },
            Engine {
                receive,
                retire,
                active: self,
            },
        )
    }
}

fn matches<K: Ord>(old: &BTreeMap<K, usize>, new: &BTreeMap<K, usize>) -> Vec<(usize, usize)> {
    new.iter()
        .filter_map(|(key, &to)| old.get(key).map(|&from| (from, to)))
        .collect()
}

impl Publisher {
    /// Publish at most one pending plan. A busy queue returns the unmodified
    /// candidate to the caller. For continuous edits keep compatible processor
    /// state and matching delay histories. Use false on seek, sample-rate
    /// changes or ID reuse. A block-size or binding change forces fresh state.
    pub fn publish(&mut self, mut plan: Plan, continuous: bool) -> Result<(), Box<Plan>> {
        self.collect();
        // A free send slot alone is insufficient: the audio thread may have
        // popped the last plan but not yet returned its predecessor.
        if self.in_flight {
            return Err(Box::new(plan));
        }
        let keys = mem::take(&mut plan.keys);
        let (delays, processors) = if continuous
            && plan.max_block == self.max_block
            && self.last.bindings == keys.bindings
        {
            (
                matches(&self.last.delays, &keys.delays),
                matches(&self.last.processors, &keys.processors),
            )
        } else {
            (vec![], vec![])
        };
        self.max_block = plan.max_block;
        self.last = keys;
        self.in_flight = true;
        // The previous update is retired, so the send slot must be free.
        let result = self.send.push(Box::new(Update {
            plan,
            delays,
            processors,
        }));
        debug_assert!(result.is_ok());
        Ok(())
    }

    /// Release the retired plan and its DSP objects off the audio thread.
    pub fn collect(&mut self) -> bool {
        if self.retire.pop().is_ok() {
            self.in_flight = false;
            true
        } else {
            false
        }
    }
}

impl Engine {
    /// Call once at a period boundary, before binding the driver's channel slices.
    /// If control has not yet reclaimed the previous plan, continue the old one.
    pub fn begin_block(&mut self) -> &Plan {
        if !self.retire.is_full()
            && let Ok(mut next) = self.receive.pop()
        {
            for &(from, to) in &next.delays {
                mem::swap(&mut self.active.delays[from], &mut next.plan.delays[to]);
            }
            for &(from, to) in &next.processors {
                mem::swap(
                    &mut self.active.processors[from],
                    &mut next.plan.processors[to],
                );
            }
            mem::swap(&mut self.active, &mut next.plan);
            // The sole producer reserved this slot before popping. Return the
            // entire container including both transfer lists to the control side.
            let result = self.retire.push(next);
            debug_assert!(result.is_ok());
        }
        &self.active
    }

    pub fn process(
        &mut self,
        frames: usize,
        capture: &[&[f32]],
        playback: &mut [&mut [f32]],
    ) -> Result<(), BlockError> {
        self.active.process(frames, capture, playback)
    }
}
