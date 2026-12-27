// SPDX-License-Identifier: GPL-3.0-or-later
//! ROLL-02/04. Follow the selection through confirmed native note edits.
//! The host owns Undo and Redo. This is only a bounded view cache, keyed by
//! exact note rows in clip ticks. Sample positions can change with the tempo.
use super::{Clip, MusicNote, Roll, State};
use std::collections::VecDeque;

const MAX_FRAMES: usize = 32;
const MAX_ROWS: usize = 100_000;

struct Frame {
    rows: Vec<MusicNote>,
    // Selections on either side of the edit that produced these rows. The
    // user may have picked a different group between two successive edits.
    before: Vec<MusicNote>,
    after: Vec<MusicNote>,
}

struct Request {
    picked: Vec<MusicNote>,
    removed: Vec<MusicNote>,
    // Only the engine knows the final positions of a native quantization.
    expected: Option<Vec<MusicNote>>,
}

#[derive(Default)]
struct Trail {
    frames: VecDeque<Frame>,
    at: usize,
    pending: Option<Request>,
}

pub(super) struct History {
    instance: String,
    clip: String,
    source: String,
    offset: i64,
    length: i64,
    revision: u64,
    trail: Trail,
}

// The host sorts all six fields. Subtract a multiset rather than treating
// "same number of new notes" as evidence that our edit was accepted.
fn subtract(rows: &[MusicNote], mut removed: Vec<MusicNote>) -> Option<Vec<MusicNote>> {
    let mut rest = Vec::with_capacity(rows.len().checked_sub(removed.len())?);
    removed.sort_unstable();
    let mut it = removed.iter().peekable();
    for row in rows {
        if it.peek().copied() == Some(row) {
            it.next();
        } else {
            rest.push(*row);
        }
    }
    it.next().is_none().then_some(rest)
}

impl Request {
    fn confirm(self, old: &[MusicNote], rows: &[MusicNote]) -> Option<Frame> {
        let after = if let Some(expected) = self.expected {
            if subtract(old, self.removed)? != subtract(rows, expected.clone())? {
                return None;
            }
            expected // preserve the grab/inspector lead even after reordering
        } else {
            let shape = |notes: &[MusicNote]| {
                let mut ids: Vec<_> = notes.iter().map(|n| (n[1], n[3], n[4], n[5])).collect();
                ids.sort_unstable();
                ids
            };
            let original = shape(&self.removed);
            let fresh = subtract(rows, subtract(old, self.removed)?)?;
            if shape(&fresh) != original {
                return None;
            }
            fresh
        };
        Some(Frame {
            rows: rows.to_vec(),
            before: self.picked,
            after,
        })
    }
}

impl Trail {
    fn request(&mut self, rows: &[MusicNote], request: Request) {
        if self.frames.get(self.at).is_none_or(|f| f.rows != rows) {
            self.frames.clear();
            self.frames.push_back(Frame {
                rows: rows.to_vec(),
                before: vec![],
                after: vec![],
            });
            self.at = 0;
        }
        self.pending = Some(request);
    }

    // Only adjacent, fully matching snapshots may move the view cursor. A
    // controller edit, a tempo change and transport updates leave rows alone.
    fn advance(
        &mut self,
        rows: &[MusicNote],
        can_undo: bool,
        can_redo: bool,
    ) -> Option<(&[MusicNote], &[MusicNote])> {
        // A no-op quantize can be followed by a controller revision. Do
        // not let the unchanged rows create a spurious step in the trail.
        let pending = self.pending.take();
        let current = self.frames.get(self.at)?;
        if current.rows == rows {
            return Some((&[], &[]));
        }
        // A rejected edit need not advance the revision. In that case the
        // next changed snapshot may already be Undo of the previous edit.
        if let Some(request) = pending
            && let Some(next) = request.confirm(&current.rows, rows)
        {
            self.frames.truncate(self.at + 1);
            self.frames.push_back(next);
            let size_of = |f: &Frame| f.rows.len() + f.before.len() + f.after.len();
            let mut size = self.frames.iter().map(size_of).sum::<usize>();
            while self.frames.len() > MAX_FRAMES || size > MAX_ROWS && self.frames.len() > 2 {
                size -= size_of(&self.frames.pop_front()?);
            }
            self.at = self.frames.len() - 1;
            let frame = &self.frames[self.at];
            return Some((&frame.before, &frame.after));
        }
        let undo = can_redo && self.at > 0 && self.frames[self.at - 1].rows == rows;
        let redo = can_undo && self.frames.get(self.at + 1).is_some_and(|f| f.rows == rows);
        // The engine exposes availability, not its cursor. If both directions
        // lead to identical notes we cannot safely infer which was requested.
        if undo && redo {
            return None;
        }
        if undo {
            let current = &self.frames[self.at];
            self.at -= 1;
            return Some((&current.after, &current.before));
        }
        if redo {
            self.at += 1;
            let frame = &self.frames[self.at];
            return Some((&frame.before, &frame.after));
        }
        None
    }
}

impl History {
    fn same_clip(&self, c: &Clip, instance: &str) -> bool {
        self.instance == instance
            && self.clip == c.id
            && self.source == c.source
            && self.offset == c.offset
            && self.length == c.length
    }
}

impl Roll {
    pub(super) fn expect_notes(
        &mut self,
        s: &State,
        c: &Clip,
        removed: &[MusicNote],
        expected: Option<&[MusicNote]>,
    ) {
        let picked = self.picked(c);
        let version = &s.snap.version;
        if self
            .history
            .as_ref()
            .is_some_and(|h| !h.same_clip(c, &version.instance))
        {
            self.history = None;
        }
        let history = self.history.get_or_insert_with(|| History {
            instance: version.instance.clone(),
            clip: c.id.clone(),
            source: c.source.clone(),
            offset: c.offset,
            length: c.length,
            revision: version.revision,
            trail: Trail::default(),
        });
        history.revision = version.revision;
        history.trail.request(
            &c.notes,
            Request {
                picked,
                removed: removed.to_vec(),
                expected: expected.map(<[_]>::to_vec),
            },
        );
    }

    pub(crate) fn after_notes(&mut self, s: &State) {
        self.after_crop(s);
        let Some(mut history) = self.history.take() else {
            return;
        };
        let version = &s.snap.version;
        let Some(c) = self
            .clip(s)
            .filter(|c| history.same_clip(c, &version.instance))
        else {
            self.set_notes(&[]);
            return;
        };
        if version.revision == history.revision {
            self.history = Some(history);
            return;
        }
        let session = &s.snap.session;
        if history.revision.checked_add(1) == Some(version.revision)
            && let Some((from, to)) = history.trail.advance(&c.notes, session.undo, session.redo)
        {
            // Do not steal a newer selection or resurrect manually cleared keys.
            if from != to
                && self.selection == from.first().copied()
                && self.keys.len() == from.len()
                && from.iter().all(|n| self.keys.contains(n))
                && (!self.channels.solo || to.windows(2).all(|pair| pair[0][4] == pair[1][4]))
            {
                self.set_notes(to);
            }
            history.revision = version.revision;
            self.history = Some(history);
        }
        // Never allow a later delete or nudge to operate on an accidental
        // subset of a group after an unrelated edit or missed revision.
        if !self.keys.is_empty() && self.picked(c).len() != self.keys.len() {
            self.set_notes(&[]);
        }
    }

    pub(crate) fn clear_pending(&mut self) {
        self.cancel_crop();
        if let Some(h) = &mut self.history {
            h.trail.pending = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{MAX_FRAMES, MusicNote, Request, Trail};
    const A: MusicNote = [0, 60, 480, 92, 0, 33];
    const B: MusicNote = [480, 60, 480, 79, 0, 61];
    const C: MusicNote = [960, 60, 480, 71, 0, 62];

    fn request(old: &[MusicNote], new: &[MusicNote]) -> Request {
        Request {
            picked: old.to_vec(),
            removed: old.to_vec(),
            expected: Some(new.to_vec()),
        }
    }

    #[test]
    fn undo_of_adjacent_group_move_does_not_leave_only_the_shared_onset_selected() {
        let mut trail = Trail::default();
        let mut a = A;
        let mut b = B;
        a[0] += 480;
        b[0] += 480;
        // Grab B. The engine sorts by onset, but B must remain the lead.
        trail.request(&[A, B], request(&[B, A], &[b, a]));
        assert_eq!(trail.advance(&[a, b], true, false).unwrap().1, [b, a]);
        assert_eq!(trail.advance(&[A, B], false, true).unwrap().1, [B, A]);
        assert_eq!(trail.advance(&[a, b], true, false).unwrap().1, [b, a]);
    }

    #[test]
    fn copy_delete_undo_redo_and_branch_keep_pairs_of_selections() {
        let mut trail = Trail::default();
        let mut copy = request(&[A], &[B]);
        copy.removed.clear();
        trail.request(&[A], copy);
        assert_eq!(trail.advance(&[A, B], true, false).unwrap().1, [B]);
        trail.request(&[A, B], request(&[A, B], &[]));
        assert!(trail.advance(&[], true, false).unwrap().1.is_empty());
        assert_eq!(trail.advance(&[A, B], true, true).unwrap().1, [A, B]);
        assert_eq!(trail.advance(&[A], false, true).unwrap().1, [A]);
        assert_eq!(trail.advance(&[A, B], true, true).unwrap().1, [B]);
        trail.request(&[A, B], request(&[B], &[C]));
        assert_eq!(trail.advance(&[A, C], true, false).unwrap().1, [C]);
        assert_eq!(trail.frames.len(), 3);
        assert!(trail.advance(&[], true, true).is_none());
    }

    #[test]
    fn mismatch_cannot_select_an_unrelated_note_or_swallow_a_duplicate() {
        let mut trail = Trail::default();
        trail.request(&[A], request(&[A], &[B]));
        assert!(trail.advance(&[C], true, false).is_none());
        assert!(request(&[A], &[B]).confirm(&[A, A], &[B]).is_none());
        assert!(request(&[A], &[B]).confirm(&[A, A], &[A, B]).is_some());
        let mut quantize = request(&[B], &[]);
        quantize.expected = None;
        let mut changed = B;
        changed[0] += 1;
        changed[2] -= 1;
        let fresh = quantize.confirm(&[A, B], &[A, changed]).unwrap();
        assert_eq!(fresh.after, [changed]);
    }

    #[test]
    fn no_op_quantize_does_not_hide_the_previous_undo() {
        let mut trail = Trail::default();
        trail.request(&[A], request(&[A], &[B]));
        trail.advance(&[B], true, false).unwrap();
        let mut quantize = request(&[B], &[]);
        quantize.expected = None;
        trail.request(&[B], quantize);
        assert!(trail.advance(&[B], true, false).unwrap().1.is_empty());
        assert_eq!(trail.advance(&[A], false, true).unwrap().1, [A]);
    }

    #[test]
    fn refused_insert_does_not_consume_the_next_native_undo() {
        let mut trail = Trail::default();
        trail.request(&[A], request(&[A], &[B]));
        trail.advance(&[B], true, false).unwrap();
        trail.request(&[B], request(&[], &[C]));
        assert_eq!(trail.advance(&[A], false, true).unwrap().1, [A]);
    }

    #[test]
    fn identical_neighbors_on_both_sides_of_the_cursor_are_ambiguous() {
        let mut trail = Trail::default();
        trail.request(&[A], request(&[A], &[B]));
        trail.advance(&[B], true, false).unwrap();
        trail.request(&[B], request(&[B], &[A]));
        trail.advance(&[A], true, false).unwrap();
        trail.advance(&[B], true, true).unwrap();
        assert!(trail.advance(&[A], true, true).is_none());
    }

    #[test]
    fn history_has_a_bound_and_keeps_unrelated_controller_edits_out() {
        let mut trail = Trail::default();
        let mut old = A;
        for _ in 0..MAX_FRAMES + 4 {
            let mut new = old;
            new[0] += 1;
            trail.request(&[old], request(&[old], &[new]));
            assert_eq!(trail.advance(&[new], true, false).unwrap().1, [new]);
            assert!(trail.advance(&[new], true, false).unwrap().1.is_empty());
            old = new;
        }
        assert_eq!(trail.frames.len(), MAX_FRAMES);
        assert_eq!(trail.at, MAX_FRAMES - 1);
    }
}
