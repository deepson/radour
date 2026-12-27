//! Local sample catalog. All operations (including preview and save) are non-realtime.
//! A saved path is a search result, never permission to access the file. Only a
//! successfully applied scan enables preview for its newly discovered paths.
mod audio;
mod scan;
mod store;
mod wave;

pub use wave::{BLOCK_FRAMES, Column, MinMax, WaveCache, Waveform};

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::io::{self, Error, ErrorKind};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Weak};

pub(crate) use audio::Reader as LibraryReader;
pub use audio::{Format, Metadata, Preview};
pub use scan::{Report, Scan, SourceVersion};

type Files = BTreeMap<PathBuf, Arc<Entry>>;

#[derive(Serialize, Deserialize)]
struct Entry {
    stamp: scan::Stamp,
    id: String,
    metadata: Metadata,
}

#[derive(Default, Serialize, Deserialize)]
struct Catalog {
    files: Arc<Files>,
    // Exact copies share annotations. Keep them if the volume goes offline.
    notes: BTreeMap<String, Notes>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Notes {
    pub tags: Vec<String>,
    pub favorite: bool,
}

#[derive(Default)]
pub struct Query<'a> {
    /// All words must occur in the path, embedded metadata or user tags.
    pub text: &'a str,
    /// All of these whole tags must be present. Case insensitive.
    pub tags: &'a [&'a str],
    pub favorites_only: bool,
}

pub struct Hit<'a> {
    pub path: &'a Path,
    /// Lowercase BLAKE3 of the original file bytes.
    pub id: &'a str,
    pub metadata: &'a Metadata,
    pub notes: &'a Notes,
}

pub struct Library {
    index: PathBuf,
    revision: Option<blake3::Hash>,
    catalog: Catalog,
    scanned: bool,
    latest: Weak<scan::Progress>,
}

impl Library {
    /// Open a private index or start empty if missing. Does not access audio.
    pub fn open(index: &Path) -> io::Result<Self> {
        let index = std::path::absolute(index)?;
        let (catalog, revision) = store::read(&index)?;
        Ok(Self {
            index,
            revision,
            catalog,
            scanned: false,
            latest: Weak::new(),
        })
    }

    /// Atomically checkpoint the catalog. Reject stale writers.
    pub fn save(&mut self) -> io::Result<()> {
        self.revision = Some(store::save(&self.index, self.revision, &self.catalog)?);
        Ok(())
    }

    /// Replace the selection. Only absolute directories without symlinks are
    /// accepted. Empty selection clears the file list when applied.
    pub fn start_scan(&mut self, roots: Vec<PathBuf>) -> io::Result<Scan> {
        let job = Scan::start(roots, self.catalog.files.clone())?;
        if let Some(old) = self.latest.upgrade() {
            old.cancel();
        }
        self.latest = Arc::downgrade(&job.progress);
        Ok(job)
    }

    /// Wait for a complete snapshot. Cancellation, stale jobs and traversal
    /// errors leave the last snapshot untouched. Notes can change during a scan.
    pub fn apply(&mut self, job: Scan) -> io::Result<Report> {
        if !self.latest.ptr_eq(&Arc::downgrade(&job.progress)) {
            return Err(Error::new(
                ErrorKind::InvalidInput,
                "foreign or superseded scan",
            ));
        }
        let (files, report) = job.finish()?;
        self.catalog.files = Arc::new(files);
        self.scanned = true;
        Ok(report)
    }

    /// Results are in path order. Search is also available on the offline cache.
    pub fn search<'a>(&'a self, query: Query<'_>) -> impl Iterator<Item = Hit<'a>> + 'a {
        static EMPTY: Notes = Notes {
            tags: Vec::new(),
            favorite: false,
        };
        let terms: Vec<_> = query
            .text
            .split_whitespace()
            .map(str::to_lowercase)
            .collect();
        let tags: Vec<_> = query.tags.iter().map(|s| s.trim().to_lowercase()).collect();
        self.catalog.files.iter().filter_map(move |(path, entry)| {
            let notes = self.catalog.notes.get(&entry.id).unwrap_or(&EMPTY);
            if query.favorites_only && !notes.favorite {
                return None;
            }
            if !tags.iter().all(|tag| notes.tags.contains(tag)) {
                return None;
            }
            let metadata = &entry.metadata;
            if !terms.is_empty() {
                let text = format!(
                    "{} {} {} {} {}",
                    path.display(),
                    metadata.title,
                    metadata.artist,
                    metadata.key,
                    notes.tags.join(" ")
                )
                .to_lowercase();
                if !terms.iter().all(|term| text.contains(term)) {
                    return None;
                }
            }
            Some(Hit {
                path,
                id: &entry.id,
                metadata,
                notes,
            })
        })
    }

    /// Set all marks as one edit. The returned old value can be used to undo it.
    pub fn set_notes(&mut self, id: &str, mut notes: Notes) -> io::Result<Notes> {
        if !self.catalog.files.values().any(|e| e.id == id) {
            return Err(Error::new(ErrorKind::NotFound, "unknown sample"));
        }
        for tag in &mut notes.tags {
            *tag = tag.trim().to_lowercase();
            if tag.is_empty() || tag.len() > 256 || tag.contains(char::is_control) {
                return Err(Error::new(ErrorKind::InvalidInput, "invalid tag"));
            }
        }
        notes.tags.sort_unstable();
        notes.tags.dedup();
        let old = if notes == Notes::default() {
            self.catalog.notes.remove(id)
        } else {
            self.catalog.notes.insert(id.to_owned(), notes)
        };
        Ok(old.unwrap_or_default())
    }

    fn selected(&self, path: &Path, id: &str) -> io::Result<(&PathBuf, &Arc<Entry>)> {
        self.catalog
            .files
            .get_key_value(path)
            .filter(|(_, e)| self.scanned && e.id == id)
            .ok_or_else(|| Error::new(ErrorKind::NotFound, "scan first or refresh selection"))
    }

    /// Read interleaved audio at source rate. Check both the selection and the
    /// identity that the client saw before dispatching its preview request.
    /// Up to 10 seconds and 4 million interleaved samples. Truncate at EOF.
    /// Gain is -96..=-12 dB, with extra attenuation for over-range sources.
    pub fn preview(
        &self,
        path: &Path,
        id: &str,
        start: u64,
        frames: u32,
        db: f32,
    ) -> io::Result<Preview> {
        let (path, entry) = self.selected(path, id)?;
        let info = &entry.metadata;
        if start >= info.frames
            || frames == 0
            || frames > info.rate.saturating_mul(10)
            || (frames as usize).saturating_mul(info.channels) > 4_000_000
            || !(-96.0..=-12.0).contains(&db)
        {
            return Err(Error::new(
                ErrorKind::InvalidInput,
                "invalid preview range or gain",
            ));
        }
        let file = scan::reopen(path, &entry.stamp)?;
        let clip = audio::preview(&file, info, start, frames, db)?;
        entry.stamp.check(&file)?;
        Ok(clip)
    }
}
