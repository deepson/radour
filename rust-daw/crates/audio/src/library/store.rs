use super::Catalog;
use rustix::fs::{Mode, OFlags, open};
use std::fs::File;
use std::io::{self, BufReader, BufWriter, Error, ErrorKind, Read, Seek, SeekFrom, Write};
use std::path::Path;
use tempfile::NamedTempFile;

const MAGIC: &[u8] = b"DAWLab Samples 1\n";
const DIGEST: u64 = 32;

fn digest(file: &mut File) -> io::Result<blake3::Hash> {
    file.seek(SeekFrom::Start(MAGIC.len() as u64 + DIGEST))?;
    Ok(blake3::Hasher::new().update_reader(file)?.finalize())
}

fn current(index: &Path) -> io::Result<Option<(File, blake3::Hash)>> {
    let flags = OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NOFOLLOW | OFlags::NONBLOCK;
    let mut file = match open(index, flags, Mode::empty()) {
        Ok(fd) => File::from(fd),
        Err(rustix::io::Errno::NOENT) => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    let mut header = [0; MAGIC.len()];
    let mut hash = [0; DIGEST as usize];
    file.read_exact(&mut header)?;
    file.read_exact(&mut hash)?;
    if header != MAGIC || digest(&mut file)? != hash {
        return Err(Error::new(
            ErrorKind::InvalidData,
            "invalid sample index or checksum",
        ));
    }
    file.seek(SeekFrom::Start(MAGIC.len() as u64 + DIGEST))?;
    Ok(Some((file, hash.into())))
}

pub(super) fn read(index: &Path) -> io::Result<(Catalog, Option<blake3::Hash>)> {
    match current(index)? {
        None => Ok((Catalog::default(), None)),
        Some((file, revision)) => Ok((
            serde_json::from_reader(BufReader::new(file))?,
            Some(revision),
        )),
    }
}

pub(super) fn save(
    index: &Path,
    revision: Option<blake3::Hash>,
    catalog: &Catalog,
) -> io::Result<blake3::Hash> {
    let parent = index.parent().ok_or(ErrorKind::InvalidInput)?;
    let dir = File::open(parent)?;
    let mut tmp = NamedTempFile::new_in(parent)?;
    let file = tmp.as_file_mut();
    file.write_all(MAGIC)?;
    file.write_all(&[0; DIGEST as usize])?;
    {
        let mut writer = BufWriter::new(&mut *file);
        serde_json::to_writer(&mut writer, catalog)?;
        writer.flush()?;
    }
    let hash = digest(file)?;
    file.seek(SeekFrom::Start(MAGIC.len() as u64))?;
    file.write_all(hash.as_bytes())?;
    file.sync_all()?;

    // Lock the stable parent, not the inode we are about to replace.
    dir.try_lock()?;
    if current(index)?.map(|(_, hash)| hash) != revision {
        return Err(Error::new(
            ErrorKind::AlreadyExists,
            "sample index changed on disk",
        ));
    }
    if revision.is_some() {
        tmp.persist(index)?;
    } else {
        tmp.persist_noclobber(index)?;
    }
    dir.sync_all()?;
    Ok(hash)
}
