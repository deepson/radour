use super::{Entry, Files, audio};
use rustix::fs::{AtFlags, Dir, FileType, Mode, OFlags, openat, statat};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::ffi::OsStr;
use std::fs::File;
use std::io::{self, Error, ErrorKind, Read, Seek};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::thread::{self, JoinHandle};

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Stamp {
    device: u64,
    inode: u64,
    size: u64,
    modified: (i64, i64),
    changed: (i64, i64),
}

impl Stamp {
    fn read(file: &File) -> io::Result<Self> {
        let m = file.metadata()?;
        if !m.is_file() {
            return Err(Error::new(ErrorKind::InvalidData, "expected regular file"));
        }
        Ok(Self {
            device: m.dev(),
            inode: m.ino(),
            size: m.len(),
            modified: (m.mtime(), m.mtime_nsec()),
            changed: (m.ctime(), m.ctime_nsec()),
        })
    }

    pub(super) fn check(&self, file: &File) -> io::Result<()> {
        if self != &Self::read(file)? {
            return Err(Error::new(ErrorKind::InvalidData, "source changed, rescan"));
        }
        Ok(())
    }
}

#[derive(Default, Debug)]
pub struct Report {
    pub indexed: usize,
    pub reused: usize,
    pub removed: usize,
    pub failed: usize,
    /// First 32 file errors. A directory error aborts the scan.
    pub errors: Vec<(PathBuf, io::Error)>,
}

#[derive(Default)]
pub(super) struct Progress {
    cancelled: AtomicBool,
    candidates: AtomicUsize,
}

impl Progress {
    pub(super) fn cancel(&self) {
        self.cancelled.store(true, Ordering::Relaxed);
    }

    pub(super) fn check(&self) -> io::Result<()> {
        if self.cancelled.load(Ordering::Relaxed) {
            return Err(Error::new(ErrorKind::Interrupted, "scan cancelled"));
        }
        Ok(())
    }
}

type Output = io::Result<(Files, Report)>;

#[must_use = "dropping a scan cancels it"]
pub struct Scan {
    pub(super) progress: Arc<Progress>,
    worker: Option<JoinHandle<Output>>,
}

impl Scan {
    pub(super) fn start(roots: Vec<PathBuf>, old: Arc<Files>) -> io::Result<Self> {
        let progress = Arc::<Progress>::default();
        let state = progress.clone();
        let worker = thread::Builder::new()
            .name("sample-index".into())
            .spawn(move || walk(roots, &old, &state))?;
        Ok(Self {
            progress,
            worker: Some(worker),
        })
    }

    /// WAV and FLAC paths reached so far, including failures and cache hits.
    pub fn candidates(&self) -> usize {
        self.progress.candidates.load(Ordering::Relaxed)
    }

    pub fn is_finished(&self) -> bool {
        self.worker.as_ref().is_none_or(JoinHandle::is_finished)
    }

    pub fn cancel(&self) {
        self.progress.cancel();
    }

    pub(super) fn finish(mut self) -> Output {
        let result = self
            .worker
            .take()
            .unwrap()
            .join()
            .map_err(|_| Error::other("sample worker panicked"))?;
        self.progress.check()?;
        result
    }
}

impl Drop for Scan {
    fn drop(&mut self) {
        self.cancel();
    }
}

// Pin each component while opening the next one. canonicalize followed by
// File::open would follow links substituted after the check.
pub(super) fn directory(path: &Path) -> io::Result<File> {
    if !path.is_absolute() || path.parent().is_none() {
        return Err(Error::new(
            ErrorKind::InvalidInput,
            "select an absolute subdirectory",
        ));
    }
    let mut dir = File::open("/")?;
    for part in path.components().skip(1) {
        let Component::Normal(name) = part else {
            return Err(Error::new(
                ErrorKind::InvalidInput,
                "invalid root component",
            ));
        };
        dir = openat(
            &dir,
            name,
            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::empty(),
        )?
        .into();
    }
    Ok(dir)
}

fn source(dir: &File, name: &OsStr) -> io::Result<File> {
    let fd = openat(
        dir,
        name,
        OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::NOCTTY | OFlags::CLOEXEC,
        Mode::empty(),
    )?;
    Ok(fd.into())
}

fn regular_source(path: &Path) -> io::Result<File> {
    let bad_path = || Error::new(ErrorKind::InvalidInput, "expected absolute file path");
    let dir = directory(path.parent().ok_or_else(bad_path)?)?;
    let name = path.file_name().ok_or_else(bad_path)?;
    let mode = statat(&dir, name, AtFlags::SYMLINK_NOFOLLOW)?.st_mode;
    if FileType::from_raw_mode(mode) != FileType::RegularFile {
        return Err(Error::new(ErrorKind::InvalidData, "expected regular file"));
    }
    source(&dir, name)
}

/// Snapshot of the file actually opened, for validating a completed offline read.
/// Re-open through the same chain of directories to catch path rebindings too.
pub struct SourceVersion {
    path: PathBuf,
    stamp: Stamp,
}

impl SourceVersion {
    /// Use a validated absolute path. Does not follow symlinks.
    pub fn open(path: &Path) -> io::Result<(File, Self)> {
        let file = regular_source(path)?;
        let stamp = Stamp::read(&file)?;
        Ok((
            file,
            Self {
                path: path.into(),
                stamp,
            },
        ))
    }

    pub fn verify(&self) -> io::Result<()> {
        reopen(&self.path, &self.stamp).map(drop)
    }
}

pub(super) fn reopen(path: &Path, stamp: &Stamp) -> io::Result<File> {
    let file = regular_source(path)?;
    stamp.check(&file)?;
    Ok(file)
}

fn walk(mut pending: Vec<PathBuf>, old: &Files, progress: &Progress) -> Output {
    let mut seen = HashSet::new();
    let mut files = Files::new();
    let mut report = Report::default();
    while let Some(path) = pending.pop() {
        progress.check()?;
        let dir = directory(&path)
            .map_err(|e| Error::new(e.kind(), format!("{}: {e}", path.display())))?;
        let m = dir.metadata()?;
        if !seen.insert((m.dev(), m.ino())) {
            continue;
        }
        for item in Dir::read_from(&dir)? {
            progress.check()?;
            let item = item?;
            let name = OsStr::from_bytes(item.file_name().to_bytes());
            if name == "." || name == ".." {
                continue;
            }
            let child = path.join(name);
            let mode = statat(&dir, name, AtFlags::SYMLINK_NOFOLLOW)?.st_mode;
            match FileType::from_raw_mode(mode) {
                FileType::Directory => pending.push(child),
                FileType::RegularFile if audio::Format::from_path(&child).is_some() => {
                    progress.candidates.fetch_add(1, Ordering::Relaxed);
                    match inspect(&dir, &child, old.get(&child), progress) {
                        Ok((entry, reused)) => {
                            files.insert(child, entry);
                            report.reused += usize::from(reused);
                        }
                        Err(e) => {
                            progress.check()?;
                            report.failed += 1;
                            if report.errors.len() < 32 {
                                report.errors.push((child, e));
                            }
                        }
                    }
                }
                _ => {}
            }
        }
    }
    report.indexed = files.len();
    report.removed = old.keys().filter(|p| !files.contains_key(*p)).count();
    Ok((files, report))
}

fn inspect(
    dir: &File,
    path: &Path,
    old: Option<&Arc<Entry>>,
    progress: &Progress,
) -> io::Result<(Arc<Entry>, bool)> {
    if path.to_str().is_none() {
        return Err(Error::new(ErrorKind::InvalidData, "non-UTF-8 path"));
    }
    let mut file = source(dir, path.file_name().unwrap())?;
    let stamp = Stamp::read(&file)?;
    if let Some(entry) = old.filter(|e| e.stamp == stamp) {
        return Ok((entry.clone(), true));
    }
    let id = hash_file(&mut file, || progress.check())?
        .to_hex()
        .to_string();
    let metadata = audio::analyze(&file, audio::Format::from_path(path).unwrap(), progress)?;
    stamp.check(&file)?;
    Ok((
        Arc::new(Entry {
            stamp,
            id,
            metadata,
        }),
        false,
    ))
}

pub(super) fn hash_file(
    file: &mut File,
    check: impl Fn() -> io::Result<()>,
) -> io::Result<blake3::Hash> {
    let mut hasher = blake3::Hasher::new();
    let mut buf = [0; 65536];
    loop {
        check()?;
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    file.rewind()?;
    Ok(hasher.finalize())
}
