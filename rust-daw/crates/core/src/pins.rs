/*
 * Original Ardour libs/ardour/ardour/chan_mapping.h
 * Copyright (C) 2009-2011 David Robillard <d@drobilla.net>
 * Copyright (C) 2016 Robin Gareus <robin@gareus.org>
 *
 * Original Ardour libs/ardour/chan_mapping.cc
 * Copyright (C) 2009-2011 David Robillard <d@drobilla.net>
 * Copyright (C) 2016-2017 Robin Gareus <robin@gareus.org>
 * Copyright (C) 2016-2017 Tim Mayberry <mojofunk@gmail.com>
 *
 * Original Ardour libs/ardour/plugin_insert.cc
 * Copyright (C) 2000-2017 Paul Davis <paul@linuxaudiosystems.com>
 * Copyright (C) 2007-2012 Carl Hetherington <carl@carlh.net>
 * Copyright (C) 2007-2014 David Robillard <d@drobilla.net>
 * Copyright (C) 2008-2009 Sampo Savolainen <v2@iki.fi>
 * Copyright (C) 2013-2023 Robin Gareus <robin@gareus.org>
 * Copyright (C) 2016-2017 Tim Mayberry <mojofunk@gmail.com>
 * Copyright (C) 2018 Johannes Mueller <github@johannes-mueller.org>
 *
 * This program is free software; you can redistribute it and/or modify
 * it under the terms of the GNU General Public License as published by
 * the Free Software Foundation; either version 2 of the License, or
 * (at your option) any later version.
 *
 * This program is distributed in the hope that it will be useful,
 * but WITHOUT ANY WARRANTY; without even the implied warranty of
 * MERCHANTABILITY or FITNESS FOR A PARTICULAR PURPOSE.  See the
 * GNU General Public License for more details.
 *
 * You should have received a copy of the GNU General Public License along
 * with this program; if not, write to the Free Software Foundation, Inc.,
 * 51 Franklin Street, Fifth Floor, Boston, MA 02110-1301 USA.
 */
// SPDX-License-Identifier: GPL-2.0-or-later
// Modified 2026-12-17 for DAW Lab. Direct Rust port from Ardour 9.8,
// 22ed8656c2533e325322ff11831448e5123e0d4b. Adapted ChanMapping and parts
// of PluginInsert::input_map, output_map and reset_map. See docs/pins.md.

//! Editable pin maps for the control thread. Editing these maps can allocate.
//! A plugin pin is the key for both input and output maps. In an input map
//! several pins may read the same buffer. Different instances own separate maps.

use std::collections::BTreeMap;

/// Ardour returns uint32_t(-1) for a missing key. Use Option for new code.
pub const INVALID: u32 = u32::MAX;

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum DataType {
    Audio,
    Midi,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ChanCount {
    pub audio: u32,
    pub midi: u32,
}

impl ChanCount {
    pub fn get(self, kind: DataType) -> u32 {
        match kind {
            DataType::Audio => self.audio,
            DataType::Midi => self.midi,
        }
    }
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ChanMapping {
    mappings: BTreeMap<DataType, BTreeMap<u32, u32>>,
}

impl ChanMapping {
    pub fn identity(channels: ChanCount) -> Self {
        let mut map = Self::default();
        for kind in [DataType::Audio, DataType::Midi] {
            for pin in 0..channels.get(kind) {
                map.set(kind, pin, pin);
            }
        }
        map
    }

    /// Preserves the distinction between an absent key and a stored u32::MAX.
    pub fn lookup(&self, kind: DataType, from: u32) -> Option<u32> {
        self.mappings.get(&kind)?.get(&from).copied()
    }

    pub fn get(&self, kind: DataType, from: u32) -> u32 {
        self.lookup(kind, from).unwrap_or(INVALID)
    }

    /// Iterates matching keys in ascending pin order, including fan-out.
    pub fn sources(&self, kind: DataType, to: u32) -> impl Iterator<Item = u32> + '_ {
        self.mappings
            .get(&kind)
            .into_iter()
            .flatten()
            .filter_map(move |(&from, &buffer)| (buffer == to).then_some(from))
    }

    pub fn lookup_src(&self, kind: DataType, to: u32) -> Option<u32> {
        self.sources(kind, to).next()
    }

    pub fn get_src(&self, kind: DataType, to: u32) -> u32 {
        self.lookup_src(kind, to).unwrap_or(INVALID)
    }

    /// Ardour uses std::map::insert. An existing key keeps its original value.
    /// Call unset before changing an assignment.
    pub fn set(&mut self, kind: DataType, from: u32, to: u32) {
        self.mappings
            .entry(kind)
            .or_default()
            .entry(from)
            .or_insert(to);
    }

    pub fn unset(&mut self, kind: DataType, from: u32) {
        if let Some(row) = self.mappings.get_mut(&kind) {
            row.remove(&from);
            if row.is_empty() {
                self.mappings.remove(&kind);
            }
        }
    }

    /// Remove all assignments of one data type, preserving the other type.
    pub fn clear_type(&mut self, kind: DataType) {
        self.mappings.remove(&kind);
    }

    pub fn entries(&self) -> impl Iterator<Item = (DataType, u32, u32)> + '_ {
        self.mappings
            .iter()
            .flat_map(|(&kind, row)| row.iter().map(move |(&from, &to)| (kind, from, to)))
    }

    /// Preserve C++ unsigned arithmetic, including wraparound for negative deltas.
    pub fn offset_from(&mut self, kind: DataType, delta: i32) {
        if let Some(row) = self.mappings.get_mut(&kind) {
            *row = row
                .iter()
                .map(|(&from, &to)| (from.wrapping_add_signed(delta), to))
                .collect();
        }
    }

    pub fn offset_to(&mut self, kind: DataType, delta: i32) {
        if let Some(row) = self.mappings.get_mut(&kind) {
            for to in row.values_mut() {
                *to = to.wrapping_add_signed(delta);
            }
        }
    }

    pub fn is_subset(&self, superset: &Self) -> bool {
        self.entries()
            .all(|(kind, pin, buffer)| superset.lookup(kind, pin) == Some(buffer))
    }

    /// Mirrors the exact 9.8 predicate. In-place processing needs more checks.
    pub fn is_monotonic(&self) -> bool {
        for row in self.mappings.values() {
            let mut prev = INVALID;
            for (&from, &to) in row {
                if from < to || to == prev {
                    return false;
                }
                prev = to;
            }
        }
        true
    }

    /// Only present assignments participate. Gaps and empty maps are allowed.
    pub fn is_identity(&self, offset: ChanCount) -> bool {
        self.entries()
            .all(|(kind, pin, buffer)| pin.wrapping_add(offset.get(kind)) == buffer)
    }

    pub fn n_total(&self) -> u32 {
        self.mappings
            .values()
            .fold(0_u32, |n, row| n.wrapping_add(row.len() as u32))
    }

    pub fn count(&self) -> ChanCount {
        let len = |kind| self.mappings.get(&kind).map_or(0, |row| row.len() as u32);
        ChanCount {
            audio: len(DataType::Audio),
            midi: len(DataType::Midi),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum InputRole {
    Main,
    Sidechain,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LayoutError {
    Overflow,
    PinOutsideInstance,
    OutputConflict,
}

/// Non-Split input branch of PluginInsert::reset_map. Replaces only the
/// selected data type. Sidechain buffers follow the main buffers and rotate
/// across all instances, even when detector pins occur between main pins.
pub fn assign_inputs(
    instances: &mut [ChanMapping],
    kind: DataType,
    pins: &[InputRole],
    main_buffers: u32,
    sidechain_buffers: u32,
) -> Result<(), LayoutError> {
    main_buffers
        .checked_add(sidechain_buffers)
        .ok_or(LayoutError::Overflow)?;
    let width = u32::try_from(pins.len()).map_err(|_| LayoutError::Overflow)?;
    let count = u32::try_from(instances.len()).map_err(|_| LayoutError::Overflow)?;
    let stride = width - pins.iter().filter(|&&p| p == InputRole::Sidechain).count() as u32;
    stride.checked_mul(count).ok_or(LayoutError::Overflow)?;
    let mut sc = 0;
    for (pc, map) in instances.iter_mut().enumerate() {
        map.clear_type(kind);
        let mut shift = 0;
        for (index, role) in pins.iter().enumerate() {
            let pin = index as u32;
            if *role == InputRole::Sidechain {
                if sidechain_buffers > 0 {
                    map.set(kind, pin, main_buffers + sc);
                    sc = (sc + 1) % sidechain_buffers;
                }
                shift += 1;
            } else {
                let buffer = stride * pc as u32 + (pin - shift);
                if buffer < main_buffers {
                    map.set(kind, pin, buffer);
                }
            }
        }
    }
    Ok(())
}

/// Output branch of PluginInsert::reset_map followed by its range filter.
/// The natural width is the stride, even for a partially connected last copy.
/// Validate the complete layout before replacing any existing assignments.
pub fn assign_outputs(
    instances: &mut [ChanMapping],
    kind: DataType,
    width: u32,
    buffers: u32,
) -> Result<(), LayoutError> {
    let count = u32::try_from(instances.len()).map_err(|_| LayoutError::Overflow)?;
    width.checked_mul(count).ok_or(LayoutError::Overflow)?;
    for (index, map) in instances.iter_mut().enumerate() {
        map.clear_type(kind);
        let start = width * index as u32;
        for pin in 0..width.min(buffers.saturating_sub(start)) {
            map.set(kind, pin, start + pin);
        }
    }
    Ok(())
}

/// Combine input or output maps using the per-type natural plugin pin width.
/// Disconnected pins leave holes. The caller handles MIDI bypass separately.
pub fn combine_instances(
    instances: &[ChanMapping],
    width: ChanCount,
) -> Result<ChanMapping, LayoutError> {
    let mut combined = ChanMapping::default();
    for (index, instance) in instances.iter().enumerate() {
        let pc = u32::try_from(index).map_err(|_| LayoutError::Overflow)?;
        for (kind, pin, buffer) in instance.entries() {
            let stride = width.get(kind);
            if pin >= stride {
                return Err(LayoutError::PinOutsideInstance);
            }
            let key = stride
                .checked_mul(pc)
                .and_then(|offset| offset.checked_add(pin))
                .filter(|&key| key != INVALID)
                .ok_or(LayoutError::Overflow)?;
            combined.set(kind, key, buffer);
        }
    }
    Ok(combined)
}

/// Swap the drivers of two strip outputs in a single data type. The plugin
/// map is indexed by pin, while thru is indexed by destination buffer.
/// Nothing is changed on an invalid layout or an implicit MIDI bypass.
pub fn swap_outputs(
    outgoing: &mut [Vec<Option<u32>>],
    thru: &mut [Option<u32>],
    first: usize,
    second: usize,
    midi_bypass: bool,
) -> Result<(), LayoutError> {
    if first >= thru.len() || second >= thru.len() {
        return Err(LayoutError::PinOutsideInstance);
    }
    let mut occupied: Vec<_> = thru.iter().map(Option::is_some).collect();
    if midi_bypass {
        if first == 0 || second == 0 || occupied[0] {
            return Err(LayoutError::OutputConflict);
        }
        occupied[0] = true;
    }
    for &dest in outgoing.iter().flatten().flatten() {
        let used = occupied
            .get_mut(dest as usize)
            .ok_or(LayoutError::PinOutsideInstance)?;
        if *used {
            return Err(LayoutError::OutputConflict);
        }
        *used = true;
    }
    let a = u32::try_from(first).map_err(|_| LayoutError::Overflow)?;
    let b = u32::try_from(second).map_err(|_| LayoutError::Overflow)?;
    for dest in outgoing.iter_mut().flatten().flatten() {
        if *dest == a {
            *dest = b;
        } else if *dest == b {
            *dest = a;
        }
    }
    thru.swap(first, second);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use DataType::{Audio, Midi};
    use InputRole::{Main, Sidechain};

    #[test]
    fn swap_instances_thru_and_sparse_outputs_atomically() {
        let mut out = vec![vec![Some(0), None], vec![Some(1), None]];
        let mut thru = vec![None, None, Some(0), None];
        swap_outputs(&mut out, &mut thru, 0, 1, false).unwrap();
        swap_outputs(&mut out, &mut thru, 1, 2, false).unwrap();
        assert_eq!(out, [vec![Some(2), None], vec![Some(0), None]]);
        assert_eq!(thru, [None, Some(0), None, None]);
        let before = out.clone();
        assert_eq!(
            swap_outputs(&mut out, &mut thru, 0, 1, true),
            Err(LayoutError::OutputConflict)
        );
        thru[2] = Some(2);
        assert_eq!(
            swap_outputs(&mut out, &mut thru, 0, 3, false),
            Err(LayoutError::OutputConflict)
        );
        assert_eq!(out, before);
        assert_eq!(thru, [None, Some(0), Some(2), None]);
    }

    #[test]
    fn first_insert_wins_and_types_are_independent() {
        let mut map = ChanMapping::default();
        map.set(Audio, 0, 7);
        map.set(Audio, 0, 8);
        map.set(Midi, 0, 9);
        assert_eq!(map.get(Audio, 0), 7);
        assert_eq!(map.get(Midi, 0), 9);
        map.unset(Audio, 0);
        map.set(Audio, 0, 8);
        assert_eq!(map.get(Audio, 0), 8);
        assert_eq!(map.n_total(), 2);
    }

    #[test]
    fn fan_out_reverse_lookup_is_ordered() {
        let mut map = ChanMapping::default();
        for pin in [7, 3, 5] {
            map.set(Audio, pin, 1);
        }
        assert_eq!(map.get_src(Audio, 1), 3);
        assert_eq!(map.sources(Audio, 1).collect::<Vec<_>>(), [3, 5, 7]);
        assert_eq!(map.count(), ChanCount { audio: 3, midi: 0 });
        map.unset(Audio, 3);
        assert_eq!(map.get_src(Audio, 1), 5);
        assert_eq!(map.get_src(Midi, 1), INVALID);
    }

    #[test]
    fn valid_flag_survives_sentinel_and_unsigned_offsets() {
        let mut map = ChanMapping::default();
        assert_eq!(map.get(Audio, 0), INVALID);
        assert_eq!(map.lookup(Audio, 0), None);
        map.set(Audio, 0, 0);
        map.offset_to(Audio, -1);
        assert_eq!(map.lookup(Audio, 0), Some(INVALID));
        assert!(!map.is_subset(&ChanMapping::default()));
        map.offset_from(Audio, -1);
        assert_eq!(map.lookup_src(Audio, INVALID), Some(INVALID));
        map.offset_from(Audio, 1);
        map.offset_to(Audio, 1);
        assert_eq!(map.get(Audio, 0), 0);
    }

    #[test]
    fn identity_subset_and_type_specific_offsets() {
        let mut map = ChanMapping::identity(ChanCount { audio: 3, midi: 1 });
        map.offset_to(Audio, 2);
        let all = map.clone();
        map.unset(Audio, 1);
        assert!(map.is_identity(ChanCount { audio: 2, midi: 0 }));
        assert!(!map.is_identity(ChanCount::default()));
        assert!(map.is_subset(&all));
        assert!(!all.is_subset(&map));
        assert!(ChanMapping::default().is_identity(ChanCount::default()));
    }

    #[test]
    fn monotonic_matches_ardour_neighbor_test() {
        let mut map = ChanMapping::default();
        map.set(Audio, 2, 1);
        map.set(Audio, 3, 0);
        map.set(Audio, 4, 1);
        assert!(map.is_monotonic());
        map.set(Audio, 5, 1);
        assert!(!map.is_monotonic());
        map.unset(Audio, 5);
        map.set(Midi, 0, 1);
        assert!(!map.is_monotonic());
    }

    #[test]
    fn two_stereo_instances_share_a_voice_detector() {
        let mut maps = vec![ChanMapping::default(); 2];
        assign_inputs(&mut maps, Audio, &[Main, Sidechain, Main], 4, 1).unwrap();
        let all = combine_instances(&maps, ChanCount { audio: 3, midi: 0 }).unwrap();
        assert_eq!(
            all.entries().map(|(_, _, b)| b).collect::<Vec<_>>(),
            [0, 4, 1, 2, 4, 3]
        );
        assert_eq!(all.sources(Audio, 4).collect::<Vec<_>>(), [1, 4]);
        assert_eq!(all.get_src(Audio, 4), 1);
    }

    #[test]
    fn sidechain_rotates_across_instances_and_hidden_pins_leave_gaps() {
        let mut maps = vec![ChanMapping::default(); 3];
        let roles = [Main, Sidechain];
        assign_inputs(&mut maps, Midi, &[Main], 3, 0).unwrap();
        assign_inputs(&mut maps, Audio, &roles, 2, 2).unwrap();
        assert_eq!(
            maps.iter().map(|map| map.get(Audio, 1)).collect::<Vec<_>>(),
            [2, 3, 2]
        );
        assert_eq!(maps[2].lookup(Audio, 0), None);
        assign_inputs(&mut maps, Audio, &roles, 2, 0).unwrap();
        let all = combine_instances(&maps, ChanCount { audio: 2, midi: 1 }).unwrap();
        assert_eq!(all.lookup(Audio, 1), None);
        assert_eq!(all.lookup(Audio, 2), Some(1));
        assert_eq!(all.lookup(Midi, 2), Some(2));
        assert_eq!(all.count(), ChanCount { audio: 2, midi: 3 });
    }

    #[test]
    fn reset_outputs_clips_last_copy_and_leaves_midi_alone() {
        let mut copies = vec![ChanMapping::default(); 3];
        copies[1].set(Midi, 1, 4);
        copies[2].set(Audio, 0, 7);
        assign_outputs(&mut copies, Audio, 2, 3).unwrap();
        assert_eq!(copies[0].lookup(Audio, 1), Some(1));
        assert_eq!(copies[1].lookup(Audio, 0), Some(2));
        assert_eq!(copies[1].lookup(Audio, 1), None);
        assert_eq!(copies[1].lookup(Midi, 1), Some(4));
        assert_eq!(copies[2].n_total(), 0);
        let old = copies.clone();
        assert_eq!(
            assign_outputs(&mut copies, Audio, u32::MAX, 1),
            Err(LayoutError::Overflow)
        );
        assert_eq!(copies, old);
    }

    #[test]
    fn invalid_layout_does_not_mutate_existing_assignments() {
        let mut maps = [ChanMapping::default()];
        maps[0].set(Audio, 4, 7);
        assert_eq!(
            assign_inputs(&mut maps, Audio, &[Main], u32::MAX, 1),
            Err(LayoutError::Overflow)
        );
        assert_eq!(maps[0].get(Audio, 4), 7);
        assert_eq!(
            combine_instances(&maps, ChanCount { audio: 4, midi: 0 }),
            Err(LayoutError::PinOutsideInstance)
        );
    }
}
