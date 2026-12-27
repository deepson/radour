// SPDX-License-Identifier: GPL-3.0-or-later
use super::{bad, invalid};
use rustix::fs::{
    AtFlags, CWD, Mode, OFlags, RenameFlags, ResolveFlags, openat2, renameat_with, statat,
};
use std::fs::{File, Metadata};
use std::io::{self, ErrorKind, Read};
use std::os::fd::AsRawFd;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use tempfile::NamedTempFile;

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

fn descriptor(file: &File) -> PathBuf {
    PathBuf::from(format!("/proc/self/fd/{}", file.as_raw_fd()))
}

fn same(a: &Metadata, b: &Metadata) -> bool {
    a.dev() == b.dev() && a.ino() == b.ino()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Container {
    Matroska,
    Mov,
    Ogg,
    Mp3,
    Flac,
}

impl Container {
    fn detect(bytes: [u8; 12]) -> io::Result<Self> {
        match &bytes[..4] {
            [0x1a, 0x45, 0xdf, 0xa3] => Ok(Self::Matroska),
            b"OggS" if bytes[4] == 0 => Ok(Self::Ogg),
            b"fLaC" => Ok(Self::Flac),
            [b'I', b'D', b'3', 2..=4] => Ok(Self::Mp3),
            [0xff, b, ..] if b & 0xe6 == 0xe2 => Ok(Self::Mp3),
            _ if &bytes[4..8] == b"ftyp" => Ok(Self::Mov),
            _ => Err(invalid("Expected Matroska/WebM, MP4/MOV, Ogg, MP3 or FLAC")),
        }
    }

    pub fn demuxer(self) -> &'static str {
        match self {
            Self::Matroska => "matroska",
            Self::Mov => "mov",
            Self::Ogg => "ogg",
            Self::Mp3 => "mp3",
            Self::Flac => "flac",
        }
    }
}

pub(super) struct Input<'a> {
    path: &'a Path,
    handle: File,
    stamp: Metadata,
    pub container: Container,
}

impl<'a> Input<'a> {
    pub fn new(path: &'a Path) -> io::Result<Self> {
        // Check the file type without touching devices or blocking on FIFOs.
        let handle = open(path, OFlags::PATH)?;
        let stamp = handle.metadata()?;
        if !stamp.is_file() || stamp.len() > 16 << 30 {
            return Err(invalid("Expected a regular media file up to 16 GiB"));
        }
        let mut bytes = [0; 12];
        File::open(descriptor(&handle))?.read_exact(&mut bytes)?;
        Ok(Self {
            path,
            handle,
            stamp,
            container: Container::detect(bytes)?,
        })
    }

    // Open a new seekable cursor onto the same inode for every child. The
    // external programs never receive the source path, even as a file URL.
    pub fn cursor(&self) -> io::Result<File> {
        self.check()?;
        File::open(descriptor(&self.handle))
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
            return Err(bad("Source media changed while reading audio streams"));
        }
        Ok(())
    }
}

pub(super) struct Destination<'a> {
    path: &'a Path,
    parent_path: &'a Path,
    dir: File,
}

impl<'a> Destination<'a> {
    pub fn new(path: &'a Path) -> io::Result<Self> {
        let parent_path = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        let name = path
            .file_name()
            .ok_or_else(|| invalid("Expected a new WAV file name"))?;
        let dir = open(parent_path, OFlags::RDONLY | OFlags::DIRECTORY)?;
        match statat(&dir, name, AtFlags::SYMLINK_NOFOLLOW) {
            Ok(_) => return Err(ErrorKind::AlreadyExists.into()),
            Err(rustix::io::Errno::NOENT) => (),
            Err(e) => return Err(e.into()),
        }
        Ok(Self {
            path,
            parent_path,
            dir,
        })
    }

    pub fn scratch(&self) -> io::Result<File> {
        tempfile::tempfile_in(descriptor(&self.dir))
    }

    pub fn wav(&self) -> io::Result<NamedTempFile> {
        tempfile::Builder::new()
            .prefix(".radour-audio-")
            .tempfile_in(descriptor(&self.dir))
    }

    pub fn publish(&self, mut temp: NamedTempFile, input: &Input<'_>) -> io::Result<bool> {
        let dir = open(self.parent_path, OFlags::RDONLY | OFlags::DIRECTORY)?;
        if !same(&self.dir.metadata()?, &dir.metadata()?)
            || !same(
                &temp.as_file().metadata()?,
                &temp.path().symlink_metadata()?,
            )
        {
            return Err(bad(
                "Destination directory or staged WAV changed during extraction",
            ));
        }
        input.check()?;
        renameat_with(
            &self.dir,
            temp.path().file_name().ok_or(ErrorKind::InvalidInput)?,
            &self.dir,
            self.path.file_name().ok_or(ErrorKind::InvalidInput)?,
            RenameFlags::NOREPLACE,
        )?;
        temp.disable_cleanup(true);
        // A post-publication sync failure cannot safely undo the rename.
        Ok(self.dir.sync_all().is_ok())
    }
}
