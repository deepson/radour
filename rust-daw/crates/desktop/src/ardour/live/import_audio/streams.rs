// SPDX-License-Identifier: GPL-3.0-or-later
//! Local Ctrl+I only. Keep the stream choice and the source it describes
//! together, including while the import is queued on the engine worker.
use super::{Arc, DawResult, Path, PathBuf};

pub fn container(path: &Path) -> bool {
    cfg!(target_os = "linux")
        && path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|ext| {
                matches!(
                    ext.to_ascii_lowercase().as_str(),
                    "mkv" | "webm" | "mka" | "mov" | "mp4"
                )
            })
}

pub fn inbox(file: &Path) -> DawResult<Vec<PathBuf>> {
    super::inbox_matching(file, |name| {
        super::allowed(name) || super::short_name(name) && container(Path::new(name))
    })
}

#[derive(PartialEq, Eq)]
pub struct Track {
    pub index: u32,
    pub codec: String,
    pub supported: bool,
    pub language: Option<String>,
    pub title: Option<String>,
    pub rate: u32,
    pub channels: u16,
    pub start_frames: Option<i64>,
}

#[derive(Clone)]
pub struct Pick {
    media: Arc<Media>,
    position: usize,
}

struct Media {
    path: PathBuf,
    tracks: Vec<Track>,
    #[cfg(target_os = "linux")]
    source: linux::Source,
}

impl Pick {
    pub fn path(&self) -> &Path {
        &self.media.path
    }
    pub fn selected(&self) -> &Track {
        &self.media.tracks[self.position]
    }
    pub fn position(&self) -> usize {
        self.position
    }
    pub fn count(&self) -> usize {
        self.media.tracks.len()
    }
    pub fn step(&mut self, reverse: bool) {
        let n = self.count();
        self.position = (self.position + if reverse { n - 1 } else { 1 }) % n;
    }
}

#[cfg(target_os = "linux")]
pub(super) use linux::Source;

#[cfg(target_os = "linux")]
mod linux {
    use super::*;
    use daw_lab_audio::wave::streams;
    use rustix::fs::{CWD, Mode, OFlags, ResolveFlags, openat2};
    use std::{
        fs::{File, Metadata},
        os::unix::fs::MetadataExt,
    };

    const CHANGED: &str = "Файл или звуковая дорожка изменились. Выберите файл заново";

    pub(in super::super) struct Source {
        // Pin the inode, preventing reuse between the dialog and confirmation.
        file: File,
        stamp: Metadata,
    }
    impl Source {
        pub(in super::super) fn open(path: &Path) -> DawResult<Self> {
            let file: File = openat2(
                CWD,
                path,
                OFlags::PATH | OFlags::CLOEXEC,
                Mode::empty(),
                ResolveFlags::NO_SYMLINKS,
            )?
            .into();
            let stamp = file.metadata()?;
            if !stamp.is_file() || !(12..=16 << 30).contains(&stamp.len()) {
                return Err("Нужен обычный медиафайл до 16 ГиБ".into());
            }
            Ok(Self { file, stamp })
        }
        pub(in super::super) fn cursor(&self) -> DawResult<File> {
            use std::os::fd::AsRawFd;
            Ok(File::open(format!(
                "/proc/self/fd/{}",
                self.file.as_raw_fd()
            ))?)
        }
        pub(in super::super) fn check(&self, path: &Path) -> DawResult<()> {
            let a = &self.stamp;
            let b = Self::open(path).map_err(|_| CHANGED)?.stamp;
            if a.dev() != b.dev()
                || a.ino() != b.ino()
                || a.len() != b.len()
                || a.mtime() != b.mtime()
                || a.mtime_nsec() != b.mtime_nsec()
                || a.ctime() != b.ctime()
                || a.ctime_nsec() != b.ctime_nsec()
            {
                return Err(CHANGED.into());
            }
            Ok(())
        }
    }

    impl From<streams::Stream> for Track {
        fn from(s: streams::Stream) -> Self {
            Self {
                index: s.index,
                codec: s.codec,
                supported: s.decoder.is_some(),
                language: s.language,
                title: s.title,
                rate: s.rate,
                channels: s.channels,
                start_frames: s.start_frames,
            }
        }
    }

    impl Pick {
        pub fn probe(path: &Path) -> DawResult<Self> {
            if !container(path) {
                return Err("Выберите MKV, MP4, MOV, MKA или WebM".into());
            }
            let source = Source::open(path)?;
            let info =
                streams::probe(path).map_err(|e| format!("Не удалось прочитать дорожки · {e}"))?;
            source.check(path)?;
            if info.streams.is_empty() {
                return Err("Нет звуковых дорожек".into());
            }
            let position = info.streams.iter().position(|t| t.is_default).unwrap_or(0);
            let tracks = info.streams.into_iter().map(Track::from).collect();
            Ok(Self {
                media: Arc::new(Media {
                    path: path.into(),
                    source,
                    tracks,
                }),
                position,
            })
        }

        pub fn stage(&self, path: &Path, dir: &Path) -> DawResult<String> {
            let track = self.selected();
            if path != self.path() || !track.supported {
                return Err("Выберите доступную звуковую дорожку заново".into());
            }
            self.media.source.check(path)?;
            let name = path
                .file_stem()
                .and_then(|s| s.to_str())
                .map(|s| format!("{s}-a{}.wav", track.index))
                .filter(|s| super::super::allowed(s))
                .unwrap_or_else(|| format!("audio-a{}.wav", track.index));
            // extract probes again and rejects a missing absolute index.
            let report = streams::extract(path, track.index, &dir.join(&name))
                .map_err(|e| format!("Не удалось извлечь дорожку #{} · {e}", track.index))?;
            self.media.source.check(path)?;
            if Track::from(report.stream) != *track {
                return Err(CHANGED.into());
            }
            Ok(name)
        }
    }
}

#[cfg(not(target_os = "linux"))]
impl Pick {
    pub fn probe(_: &Path) -> DawResult<Self> {
        Err("Выбор звуковой дорожки доступен в Linux".into())
    }
    pub fn stage(&self, _: &Path, _: &Path) -> DawResult<String> {
        Err("Выбор звуковой дорожки доступен в Linux".into())
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use std::{fs, os::unix::fs::symlink};

    #[test]
    fn only_the_local_picker_accepts_movies() {
        let session = tempfile::tempdir().unwrap();
        let file = session.path().join("Mix.ardour");
        let dir = session.path().join("Import");
        fs::create_dir(&dir).unwrap();
        for name in [
            "1.MKV",
            "2.mp4",
            "3.mOv",
            "4.mka",
            "5.WEBM",
            "6.wav",
            "7.mid",
            ".hidden.mp4",
            "x:y.mov",
            "8.mkv.txt",
            "9.m3u",
            "10.mp4\n",
        ] {
            fs::write(dir.join(name), name).unwrap();
        }
        symlink(dir.join("1.MKV"), dir.join("link.mkv")).unwrap();
        fs::create_dir(dir.join("dir.webm")).unwrap();
        let paths = inbox(&file).unwrap();
        assert_eq!(
            paths,
            [
                "1.MKV", "2.mp4", "3.mOv", "4.mka", "5.WEBM", "6.wav", "7.mid"
            ]
            .map(|p| dir.join(p))
        );
        assert!(paths[..5].iter().all(|p| container(p)));
        assert!(paths[5..].iter().all(|p| !container(p)));
        assert_eq!(super::super::inbox(&file).unwrap(), paths[3..]);
        assert!(Pick::probe(&dir.join("link.mkv")).is_err());
        assert!(Pick::probe(&dir.join("dir.webm")).is_err());
    }
}
