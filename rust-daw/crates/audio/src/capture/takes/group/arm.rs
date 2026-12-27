// SPDX-License-Identifier: GPL-3.0-or-later
//! Control-thread selection. Stable track IDs are never used as file paths.
use serde::{Deserialize, Serialize};
use std::io::{self, ErrorKind};

/// One audio destination. Inputs are zero-based physical channel ordinals,
/// in file order. Deliberate fan-out across different tracks is allowed.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Track {
    pub id: String,
    pub inputs: Vec<u16>,
    pub armed: bool,
    pub record_safe: bool,
}

/// Immutable during a group recording. Use new() to validate restored
/// settings before making a selection available for recording.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ArmSet {
    ports: u16,
    tracks: Vec<Track>,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ArmReport {
    pub changed: Vec<String>,
    pub protected: Vec<String>,
}

impl ArmSet {
    /// Up to 64 available inputs, 64 destinations and 64 active channels.
    /// No duplicate IDs, repeated channels within a track or ambiguous
    /// simultaneous record-safe and armed flags are permitted.
    pub fn new(ports: u16, tracks: Vec<Track>) -> io::Result<Self> {
        if !(1..=64).contains(&ports) || !(1..=64).contains(&tracks.len()) {
            return Err(ErrorKind::InvalidInput.into());
        }
        for (i, track) in tracks.iter().enumerate() {
            if track.id.trim().is_empty()
                || track.id.len() > 256
                || track.id.chars().any(char::is_control)
                || tracks[..i].iter().any(|t| t.id == track.id)
                || !(1..=ports as usize).contains(&track.inputs.len())
                || track
                    .inputs
                    .iter()
                    .enumerate()
                    .any(|(j, &ch)| ch >= ports || track.inputs[..j].contains(&ch))
                || (track.armed && track.record_safe)
            {
                return Err(io::Error::new(
                    ErrorKind::InvalidInput,
                    "Invalid track, routing or arm state",
                ));
            }
        }
        let set = Self { ports, tracks };
        set.check_capacity(0)?;
        Ok(set)
    }

    pub fn inputs(&self) -> u16 {
        self.ports
    }

    pub fn tracks(&self) -> &[Track] {
        &self.tracks
    }

    pub(super) fn selected(&self) -> impl Iterator<Item = (usize, &Track)> {
        self.tracks
            .iter()
            .enumerate()
            .filter(|(_, track)| track.armed)
    }

    pub(super) fn order(&self) -> Vec<u16> {
        self.selected()
            .flat_map(|(_, track)| track.inputs.iter().copied())
            .collect()
    }

    fn index(&self, id: &str) -> io::Result<usize> {
        self.tracks
            .iter()
            .position(|track| track.id == id)
            .ok_or_else(|| io::Error::new(ErrorKind::NotFound, "Unknown recording track"))
    }

    fn check_capacity(&self, extra: usize) -> io::Result<()> {
        let active = self.selected().map(|(_, t)| t.inputs.len()).sum::<usize>();
        if active + extra > 64 {
            return Err(io::Error::new(
                ErrorKind::InvalidInput,
                "More than 64 recording channels",
            ));
        }
        Ok(())
    }

    /// Mirrors Track::can_be_record_safe. Disarm before protecting a track.
    pub fn set_record_safe(&mut self, id: &str, enabled: bool) -> io::Result<()> {
        let index = self.index(id)?;
        if enabled && self.tracks[index].armed {
            return Err(io::Error::new(
                ErrorKind::PermissionDenied,
                "Disarm track first",
            ));
        }
        self.tracks[index].record_safe = enabled;
        Ok(())
    }

    /// A single explicit arm request on a protected track is an error.
    pub fn set_armed(&mut self, id: &str, enabled: bool) -> io::Result<()> {
        let track = &self.tracks[self.index(id)?];
        if enabled && track.record_safe {
            return Err(io::Error::new(
                ErrorKind::PermissionDenied,
                "Track is Record Safe",
            ));
        }
        self.arm_group(&[id], enabled)?;
        Ok(())
    }

    /// Bulk selection skips protected tracks. Unknown or repeated IDs
    /// and capacity errors leave every previous setting unchanged.
    pub fn arm_group(&mut self, ids: &[&str], enabled: bool) -> io::Result<ArmReport> {
        if ids.is_empty() || ids.len() > self.tracks.len() {
            return Err(ErrorKind::InvalidInput.into());
        }
        let mut selected = [false; 64];
        let mut report = ArmReport::default();
        let mut extra = 0;
        for &id in ids {
            let i = self.index(id)?;
            if selected[i] {
                return Err(io::Error::new(
                    ErrorKind::InvalidInput,
                    "Track selected twice",
                ));
            }
            selected[i] = true;
            let track = &self.tracks[i];
            if track.record_safe {
                report.protected.push(track.id.clone());
            } else if enabled != track.armed {
                report.changed.push(track.id.clone());
                if enabled {
                    extra += track.inputs.len();
                }
            }
        }
        self.check_capacity(extra)?;
        for (track, selected) in self.tracks.iter_mut().zip(selected) {
            if selected && !track.record_safe {
                track.armed = enabled;
            }
        }
        Ok(report)
    }
}
