// SPDX-License-Identifier: GPL-3.0-or-later
use super::{CueMap, Error, MAX_BYTES, VERSION};
use crate::local_collab::{Link, Pair};
use std::io::{Read, Write};

/// One edit phase over the same private pipe pair as LocalCollab. Lower peer
/// writes first. Even a journal larger than the pipe can be exchanged safely.
pub struct Exchange {
    pair: Pair,
    link: Option<Link>,
    other_cursor: Option<u64>,
}

impl Exchange {
    pub fn join(mut link: Link, pair: Pair) -> Result<Self, Error> {
        if pair.me == pair.other {
            return Err(Error::WrongWriter);
        }
        let hello = |from: u128, to: u128| {
            let mut data = b"DLCE".to_vec();
            data.push(VERSION);
            for n in [pair.project, pair.epoch, from, to] {
                data.extend(n.to_le_bytes());
            }
            data
        };
        link.outbound.write_all(&hello(pair.me.0, pair.other.0))?;
        let mut received = [0; 69];
        link.inbound.read_exact(&mut received)?;
        if received[..] != hello(pair.other.0, pair.me.0) {
            return Err(Error::Protocol);
        }
        Ok(Self {
            pair,
            link: Some(link),
            other_cursor: None,
        })
    }

    pub fn other_cursor(&self) -> Option<u64> {
        self.other_cursor
    }

    /// The two callers must agree on the transition before handing these
    /// descriptors to another protocol. No buffered reads across phases.
    pub fn into_link(mut self) -> Result<Link, Error> {
        self.link.take().ok_or(Error::Closed)
    }

    /// Commit only a fully validated round. On error the local map is intact,
    /// including any offline work. Reconnect with a fresh epoch and sync again.
    pub fn sync(&mut self, map: &mut CueMap) -> Result<usize, Error> {
        let result = self.round(map);
        if result.is_err() {
            self.link.take();
            self.other_cursor = None;
        }
        result
    }

    fn round(&mut self, map: &mut CueMap) -> Result<usize, Error> {
        let link = self.link.as_mut().ok_or(Error::Closed)?;
        let pair = self.pair;
        if map.me != pair.me
            || !map.writers.contains(&pair.other.0)
            || map.base.project != pair.project
        {
            return Err(Error::WrongDocument);
        }
        let payload = map.save()?;
        let send = |link: &mut Link| -> Result<(), Error> {
            link.outbound.write_all(&map.cursor.to_le_bytes())?;
            link.outbound
                .write_all(&(payload.len() as u32).to_le_bytes())?;
            link.outbound.write_all(&payload)?;
            Ok(())
        };
        if pair.me < pair.other {
            send(link)?;
        }
        let mut cursor = [0; 8];
        let mut size = [0; 4];
        link.inbound.read_exact(&mut cursor)?;
        link.inbound.read_exact(&mut size)?;
        let cursor = u64::from_le_bytes(cursor);
        if cursor > map.base.end {
            return Err(Error::InvalidValue);
        }
        let size = u32::from_le_bytes(size) as usize;
        if size > MAX_BYTES {
            return Err(Error::TooLarge);
        }
        let mut input = vec![0; size];
        link.inbound.read_exact(&mut input)?;
        // A complete peer journal must stand on its own. Local entries must
        // never supply a missing dependency during validation.
        let mut staged = CueMap::restore(&input, pair.me)?;
        if staged.base != map.base || staged.writers != map.writers {
            return Err(Error::WrongDocument);
        }
        // The peer may echo a known local stamp, never mint one for us.
        // Replaying the local copy also checks the contents of echoed stamps.
        for stamp in staged.edits.keys() {
            if stamp.author == pair.me.0 && !map.edits.contains_key(stamp) {
                return Err(Error::WrongWriter);
            }
        }
        for edit in map.history() {
            match staged.edits.get(&edit.stamp) {
                Some(echo) if echo != edit => return Err(Error::Collision),
                Some(_) => continue,
                None => staged.apply(edit.clone())?,
            }
        }
        staged.cursor = map.cursor;
        if pair.me > pair.other {
            send(link)?;
        }
        let added = staged.edits.len() - map.edits.len();
        *map = staged;
        self.other_cursor = Some(cursor);
        Ok(added)
    }
}
