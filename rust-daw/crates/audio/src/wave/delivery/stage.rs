// SPDX-License-Identifier: GPL-3.0-or-later
use super::{Codec, invalid};
use crate::wave::{Encoding, WaveLayout};
use rustix::fs::{
    AtFlags, CWD, Mode, OFlags, RenameFlags, ResolveFlags, openat2, renameat_with, statat,
};
use std::fs::{self, File, Metadata, Permissions};
use std::io::{self, ErrorKind, Read, Seek, SeekFrom, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};

const MAX_INPUT_BYTES: u64 = 2 << 30;
pub(super) const RAW: &str = "source.pcm";
const PACKAGE: &str = "package";

fn descriptor(file: &File) -> PathBuf {
    PathBuf::from(format!("/proc/self/fd/{}", file.as_raw_fd()))
}

// No symlink in any user-supplied path. O_PATH lets us check the file type
// without opening a device for I/O or waiting for the writer of a FIFO.
fn open(path: &Path, flags: OFlags) -> io::Result<File> {
    Ok(openat2(
        CWD,
        path,
        flags | OFlags::CLOEXEC,
        Mode::empty(),
        ResolveFlags::NO_SYMLINKS,
    )?
    .into())
}

fn same(a: &Metadata, b: &Metadata) -> bool {
    a.dev() == b.dev() && a.ino() == b.ino()
}

pub(super) struct Source<'a> {
    path: &'a Path,
    // Pin the original inode through publication.
    _handle: File,
    stamp: Metadata,
    pub layout: WaveLayout,
    pub raw: &'static str,
}

impl<'a> Source<'a> {
    pub fn snapshot(path: &'a Path, folder: &Path, formats: &[Codec]) -> io::Result<Self> {
        let handle = open(path, OFlags::PATH)?;
        let stamp = handle.metadata()?;
        if !stamp.is_file() || stamp.len() > MAX_INPUT_BYTES {
            return Err(invalid("Expected a regular WAV file up to 2 GiB"));
        }
        let mut file = File::open(descriptor(&handle))?;
        let mut magic = [0; 4];
        file.read_exact(&mut magic)?;
        if magic != *b"RIFF" {
            return Err(invalid("Expected a RIFF WAV file"));
        }
        let layout = WaveLayout::inspect(&mut file)?;
        if layout.channels() > 2 || !matches!(layout.rate(), 44100 | 48000) {
            return Err(invalid("Expected mono or stereo WAV at 44100 or 48000 Hz"));
        }
        let raw = match layout.encoding() {
            Encoding::I16 => "s16le",
            Encoding::I24 => "s24le",
            Encoding::F32 if !formats.contains(&Codec::Flac) => "f32le",
            _ => return Err(invalid("Expected PCM16 or PCM24, or Float32 without FLAC")),
        };
        // Feed only checked PCM bytes to the encoder. Arbitrary user chunks,
        // tags, paths and trailing data never reach the external demuxer.
        let mut output = File::create_new(folder.join(RAW))?;
        file.seek(SeekFrom::Start(layout.offset))?;
        let mut remaining = layout.frames() * layout.format.stride() as u64;
        let mut buffer = vec![0; 65536];
        while remaining != 0 {
            let count = remaining.min(buffer.len() as u64) as usize;
            let block = &mut buffer[..count];
            file.read_exact(block)?;
            if layout.encoding() == Encoding::F32
                && block.as_chunks::<4>().0.iter().any(|&b| {
                    let sample = f32::from_le_bytes(b);
                    !sample.is_finite() || sample.abs() > 1.
                })
            {
                return Err(invalid(
                    "Float32 delivery requires finite samples in [-1, 1]",
                ));
            }
            output.write_all(block)?;
            remaining -= count as u64;
        }
        output.sync_data()?;
        let source = Self {
            path,
            _handle: handle,
            stamp,
            layout,
            raw,
        };
        source.check()?;
        Ok(source)
    }

    pub fn check(&self) -> io::Result<()> {
        let now = open(self.path, OFlags::PATH)?.metadata()?;
        if !same(&self.stamp, &now)
            || now.len() != self.stamp.len()
            || now.mtime() != self.stamp.mtime()
            || now.mtime_nsec() != self.stamp.mtime_nsec()
            || now.ctime() != self.stamp.ctime()
            || now.ctime_nsec() != self.stamp.ctime_nsec()
        {
            return Err(io::Error::other("Source WAV changed during encoding"));
        }
        Ok(())
    }
}

pub(super) struct Stage<'a> {
    destination: &'a Path,
    parent_path: &'a Path,
    // Drop the private tree while its parent descriptor still exists.
    temp: tempfile::TempDir,
    parent: File,
}

impl<'a> Stage<'a> {
    pub fn new(destination: &'a Path) -> io::Result<Self> {
        let parent_path = destination
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        let name = destination
            .file_name()
            .ok_or_else(|| invalid("Expected a new folder name"))?;
        let parent = open(parent_path, OFlags::RDONLY | OFlags::DIRECTORY)?;
        match statat(&parent, name, AtFlags::SYMLINK_NOFOLLOW) {
            Ok(_) => return Err(ErrorKind::AlreadyExists.into()),
            Err(rustix::io::Errno::NOENT) => (),
            Err(e) => return Err(e.into()),
        }
        // Pin the destination parent throughout creation and cleanup, even
        // if its path is moved. This also keeps rename on one filesystem.
        let temp = tempfile::Builder::new()
            .prefix(".radour-encode-")
            .permissions(Permissions::from_mode(0o700))
            .tempdir_in(descriptor(&parent))?;
        fs::DirBuilder::new()
            .mode(0o700)
            .create(temp.path().join(PACKAGE))?;
        Ok(Self {
            destination,
            parent_path,
            parent,
            temp,
        })
    }

    pub fn root(&self) -> &Path {
        self.temp.path()
    }
    pub fn package(&self) -> PathBuf {
        self.root().join(PACKAGE)
    }

    pub fn publish(&self, source: &Source<'_>) -> io::Result<bool> {
        fs::remove_file(self.root().join(RAW))?;
        let folder = File::open(self.root())?;
        File::open(self.package())?.sync_all()?;
        let current = open(self.parent_path, OFlags::RDONLY | OFlags::DIRECTORY)?;
        if !same(&self.parent.metadata()?, &current.metadata()?) {
            return Err(io::Error::other("Export folder moved during encoding"));
        }
        source.check()?;
        renameat_with(
            &folder,
            PACKAGE,
            &self.parent,
            self.destination
                .file_name()
                .ok_or(ErrorKind::InvalidInput)?,
            RenameFlags::NOREPLACE,
        )?;
        // Publication is final. A failed durability check is reported without
        // trying to remove a folder that another process may already be using.
        Ok(self.parent.sync_all().is_ok())
    }
}
