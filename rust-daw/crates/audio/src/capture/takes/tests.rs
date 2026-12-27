// SPDX-License-Identifier: GPL-3.0-or-later
use super::*;
use std::{
    fs,
    sync::mpsc::{self, Receiver},
};

const CONFIG: Config = Config {
    channels: 2,
    rate: 48000,
    start: 101,
    end: None,
    max_block: 4,
    queue_frames: 4,
};

const PCM: [f32; 8] = [1., -1., 0.125, -0.75, 0.75, 1.5, 0.25, 0.5];

fn samples(path: &Path) -> Vec<f32> {
    hound::WavReader::open(path)
        .unwrap()
        .samples::<f32>()
        .collect::<Result<_, _>>()
        .unwrap()
}

struct Paused {
    file: File,
    resume: Receiver<()>,
}
impl Write for Paused {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        self.resume
            .recv_timeout(Duration::from_secs(5))
            .map_err(io::Error::other)?;
        self.file.write(data)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.file.flush()
    }
}

#[test]
fn disk_stall_rejects_a_whole_block_and_preserves_a_readable_prefix() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("unpublished.wav");
    let (release, resume) = mpsc::channel();
    let (recorder, mut input) =
        start_with(&path, CONFIG, None, |file| Paused { file, resume }).unwrap();
    assert_eq!(input.push_interleaved(101, &PCM), Ok(4));
    assert_eq!(input.free_frames(), 0);
    assert_eq!(
        input.push_planar(105, &[&[1.; 3], &[2.; 3]]),
        Err(InputError::Overrun)
    );
    assert_eq!(input.push_interleaved(108, &PCM), Err(InputError::Stopped));
    let live = recorder.progress();
    assert_eq!((live.accepted, live.written, live.high_water), (4, 0, 4));
    assert_eq!(
        live.loss,
        Some(Loss {
            cause: InputError::Overrun,
            expected: 105,
            observed: 105,
            frames: 3
        })
    );
    release.send(()).unwrap();
    let failure = recorder.finish().unwrap_err();
    assert_eq!(failure.progress.loss, live.loss);
    assert_eq!(failure.progress.written, 4);
    assert!(!failure.progress.io_failed);
    let recovery = failure.partial.unwrap();
    assert_eq!(samples(recovery.path()), PCM);
    let saved = dir.path().join("salvaged.wav");
    recovery.save_as(&saved).unwrap();
    assert_eq!(samples(&saved), PCM);
    assert!(!path.exists());
}

// Force a short write inside a frame, then either ENOSPC or zero progress.
struct LimitedFile {
    file: File,
    limit: usize,
    zero: bool,
}
impl Write for LimitedFile {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if self.limit == 0 && !self.zero {
            return Err(ErrorKind::StorageFull.into());
        }
        let count = self.file.write(&bytes[..bytes.len().min(self.limit)])?;
        self.limit -= count;
        Ok(count)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.file.flush()
    }
}

#[test]
fn torn_frame_never_reaches_a_new_take_and_recovery_checks_the_prefix() {
    let dir = tempfile::tempdir().unwrap();
    let other = tempfile::tempdir().unwrap();
    let path = dir.path().join("new.wav");
    for (name, zero, kind) in [
        ("full.wav", false, ErrorKind::StorageFull),
        ("zero.wav", true, ErrorKind::WriteZero),
    ] {
        let (recorder, mut input) = start_with(&path, CONFIG, None, |file| LimitedFile {
            file,
            limit: 2 * 8 + 5,
            zero,
        })
        .unwrap();
        assert_eq!(input.push_interleaved(101, &PCM), Ok(4));
        // A dead writer closes admission even before the owner calls Stop.
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while !recorder.progress().stopping {
            assert!(std::time::Instant::now() < deadline);
            thread::sleep(Duration::from_millis(1));
        }
        assert!(recorder.progress().io_failed);
        assert_eq!(input.push_interleaved(105, &PCM), Err(InputError::Stopped));
        let failure = recorder.finish().unwrap_err();
        assert_eq!(failure.error.kind(), kind);
        assert!(failure.progress.io_failed);
        assert_eq!(
            (
                failure.progress.accepted,
                failure.progress.written,
                failure.prefix_end
            ),
            (4, 2, 103)
        );
        assert_eq!(input.push_interleaved(105, &PCM), Err(InputError::Stopped));
        assert!(!path.exists());
        let recovery = failure.partial.unwrap();
        assert_eq!(recovery.frames(), 2);
        let mut raw = fs::read(recovery.path()).unwrap();
        assert_eq!(raw.len(), bwf::HEADER + 21);
        let saved = other.path().join(name);
        recovery.save_as(&saved).unwrap();
        assert_eq!(samples(&saved), PCM[..4]);
        assert_eq!(fs::read(recovery.path()).unwrap(), raw);
        assert_eq!(
            recovery.save_as(&saved).unwrap_err().kind(),
            ErrorKind::AlreadyExists
        );
        raw[bwf::HEADER + 4] ^= 1;
        fs::write(recovery.path(), raw).unwrap();
        assert_eq!(
            recovery.save_as(&path).unwrap_err().kind(),
            ErrorKind::InvalidData
        );
        assert!(!path.exists());
        assert_eq!(samples(&saved), PCM[..4]);
    }
    // A new take can use the original name after the disk is available.
    let (recorder, mut input) = start(&path, CONFIG).unwrap();
    assert_eq!(input.push_interleaved(101, &PCM), Ok(4));
    recorder.finish().unwrap();
    assert_eq!(samples(&path), PCM);
}

#[test]
fn failure_before_one_complete_frame_cannot_be_salvaged() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("empty.wav");
    let (recorder, mut input) = start_with(&path, CONFIG, None, |file| LimitedFile {
        file,
        limit: 7,
        zero: false,
    })
    .unwrap();
    input.push_interleaved(101, &PCM).unwrap();
    let recovery = recorder.finish().unwrap_err().partial.unwrap();
    assert_eq!(recovery.frames(), 0);
    assert!(recovery.save_as(&path).is_err());
    assert!(!path.exists());
}

struct FlushError(File);

impl Write for FlushError {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        self.0.write(data)
    }

    fn flush(&mut self) -> io::Result<()> {
        Err(ErrorKind::StorageFull.into())
    }
}

#[test]
fn matching_frame_counts_do_not_hide_a_failed_flush() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("not-flushed.wav");
    let (recorder, mut input) = start_with(&path, CONFIG, None, FlushError).unwrap();
    input.push_interleaved(101, &PCM).unwrap();
    let failure = recorder.finish().unwrap_err();
    assert_eq!(failure.error.kind(), ErrorKind::StorageFull);
    assert_eq!(failure.progress.written, failure.progress.accepted);
    assert!(!path.exists());
    let saved = dir.path().join("verified.wav");
    failure.partial.unwrap().save_as(&saved).unwrap();
    assert_eq!(samples(&saved), PCM);
}

#[test]
fn short_write_in_third_pass_recovers_only_whole_frames_in_source_order() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("broken-laps.wav");
    let window = Punch {
        start: 102,
        end: Some(105),
        repeat_every: Some(5),
    };
    let config = Config {
        max_block: 16,
        queue_frames: 16,
        ..CONFIG
    };
    let (recorder, mut input) = start_with(&path, config, Some(window), |file| LimitedFile {
        file,
        limit: 7 * 8 + 3,
        zero: false,
    })
    .unwrap();
    let pcm: Vec<f32> = (0..32).map(|i| i as f32).collect();
    assert_eq!(input.push_interleaved(101, &pcm), Ok(9));
    let failure = recorder.finish().unwrap_err();
    assert_eq!(failure.error.kind(), ErrorKind::StorageFull);
    assert_eq!(failure.progress.received, 16);
    assert_eq!(failure.progress.accepted, 9);
    assert_eq!(failure.progress.written, 7);
    assert_eq!(failure.prefix_end, 113);
    let recovery = failure.partial.unwrap();
    let table = recovery.passes();
    assert_eq!(table.len(), 3);
    assert_eq!(
        table.get(2).unwrap(),
        Pass {
            index: 2,
            source: 6..7,
            input: 112..113,
            timeline: 102..103,
            partial: true
        }
    );
    let saved = dir.path().join("salvaged.wav");
    recovery.save_as(&saved).unwrap();
    assert_eq!(PassTable::read(&saved).unwrap(), table);
    assert_eq!(
        samples(&saved),
        [
            2., 3., 4., 5., 6., 7., 12., 13., 14., 15., 16., 17., 22., 23.
        ]
    );
    assert!(!path.exists());
}

mod disk_faults;
